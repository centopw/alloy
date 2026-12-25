//! Keyset paging through the public store API.
//!
//! The cursor predicate is deliberately written as a range (`sent_at <= ?2 AND (...)`) so SQLite
//! seeks `idx_messages_chat_sent` instead of walking it from the newest message down to the
//! cursor. These tests pin the behaviour half of that change: pages must stay identical to one
//! unpaged ordering, including rows that share a `sent_at` across a page boundary. The query-plan
//! half lives in `src/messages.rs`, where the SQL constants are visible.

use alloy_store::{
    AccountState, ChatKind, ChatUpsert, MessageKind, Network, NewAccount, NewMessage,
    RoomMediaQuery, Store,
};

const KEY: [u8; 32] = [4; 32];

async fn chat(store: &Store) -> String {
    let account = store
        .insert_account(NewAccount {
            account_id: None,
            network: Network::Telegram,
            remote_user_id: Some("remote-user-1".to_owned()),
            display_name: Some("Tester".to_owned()),
            state: AccountState::Active,
        })
        .await
        .expect("insert account");
    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account.account_id.clone(),
            remote_chat_id: "remote-chat-1".to_owned(),
            kind: ChatKind::Direct,
            title: Some("Chat".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(1_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("upsert chat")
}

async fn seed(store: &Store, chat_id: &str, rows: &[(&str, i64)]) {
    for (message_id, sent_at) in rows {
        store
            .upsert_message(NewMessage {
                chat_id: chat_id.to_owned(),
                message_id: Some((*message_id).to_owned()),
                remote_msg_id: None,
                txn_id: None,
                sender_remote_id: "remote-user-1".to_owned(),
                is_own: false,
                sent_at: *sent_at,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some((*message_id).to_owned()),
                formatted: None,
                reply_to_message_id: None,
                media_id: None,
                send_state: None,
                extra: None,
            })
            .await
            .expect("seed message");
    }
}

/// Page a chat to exhaustion at `page`, returning ids in delivery order.
///
/// Bounded by `rows`, and every page's cursor must move strictly downward: a cursor that repeats
/// the last row would otherwise re-serve the same page forever and hang the suite instead of
/// failing it.
async fn drain(store: &Store, chat_id: &str, page: u32, rows: usize) -> Vec<String> {
    let mut ids = Vec::new();
    let mut cursor: Option<(i64, String)> = None;
    for _ in 0..=rows {
        let page_rows = store
            .page_messages(chat_id, cursor.clone(), page)
            .await
            .expect("page");
        if page_rows.is_empty() {
            return ids;
        }
        let next = page_rows
            .last()
            .map(|m| (m.sent_at, m.message_id.clone()))
            .expect("a non-empty page has a last row");
        if let Some(previous) = &cursor {
            assert!(
                next.0 < previous.0 || (next.0 == previous.0 && next.1 < previous.1),
                "the cursor must move strictly downward: {next:?} came after {previous:?}"
            );
        }
        cursor = Some(next);
        ids.extend(page_rows.into_iter().map(|m| m.message_id));
    }
    panic!("paging by {page} did not drain {rows} rows within {rows} pages");
}

/// Three rows share `sent_at = 2000` and straddle a page boundary at every page size.
const TIED: &[(&str, i64)] = &[
    ("m1", 1_000),
    ("m2", 2_000),
    ("m3", 2_000),
    ("m4", 2_000),
    ("m5", 3_000),
    ("m6", 3_000),
    ("m7", 4_000),
];

/// `sent_at DESC, message_id DESC`: the order the index and every page must agree on.
const EXPECTED: &[&str] = &["m7", "m6", "m5", "m4", "m3", "m2", "m1"];

#[tokio::test]
async fn every_page_size_yields_the_same_order_without_gaps_or_repeats() {
    let store = Store::open_in_memory(KEY).expect("open");
    let chat_id = chat(&store).await;
    seed(&store, &chat_id, TIED).await;

    let unpaged: Vec<String> = store
        .page_messages(&chat_id, None, 100)
        .await
        .expect("unpaged")
        .into_iter()
        .map(|m| m.message_id)
        .collect();
    assert_eq!(unpaged, EXPECTED, "single page is the reference order");

    for page in 1..=TIED.len() as u32 {
        let paged = drain(&store, &chat_id, page, TIED.len()).await;
        assert_eq!(
            paged, unpaged,
            "paging by {page} must reproduce the unpaged order exactly"
        );
    }
}

#[tokio::test]
async fn a_cursor_inside_a_tied_sent_at_resumes_at_the_next_message_id() {
    let store = Store::open_in_memory(KEY).expect("open");
    let chat_id = chat(&store).await;
    seed(&store, &chat_id, TIED).await;

    // Cursor on m3 (sent_at 2000) must resume at m2 (same sent_at, lower id), not skip to 1000.
    let page = store
        .page_messages(&chat_id, Some((2_000, "m3".to_owned())), 2)
        .await
        .expect("page");
    assert_eq!(
        page.iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m2", "m1"],
        "rows tied on sent_at continue below the cursor's message_id"
    );

    // The cursor row itself is never returned twice.
    let page = store
        .page_messages(&chat_id, Some((2_000, "m4".to_owned())), 3)
        .await
        .expect("page");
    assert_eq!(
        page.iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m3", "m2", "m1"]
    );
}

#[tokio::test]
async fn a_cursor_at_the_oldest_message_ends_the_chat() {
    let store = Store::open_in_memory(KEY).expect("open");
    let chat_id = chat(&store).await;
    seed(&store, &chat_id, TIED).await;

    let page = store
        .page_messages(&chat_id, Some((1_000, "m1".to_owned())), 5)
        .await
        .expect("page");
    assert!(page.is_empty(), "nothing sits below the oldest message");
}

#[tokio::test]
async fn an_empty_chat_pages_to_nothing() {
    let store = Store::open_in_memory(KEY).expect("open");
    let chat_id = chat(&store).await;

    assert!(
        store
            .page_messages(&chat_id, None, 10)
            .await
            .expect("page")
            .is_empty()
    );
    assert!(
        store
            .page_messages(&chat_id, Some((5_000, "m9".to_owned())), 10)
            .await
            .expect("page")
            .is_empty()
    );
}

#[tokio::test]
async fn room_media_cursor_resumes_across_a_tied_sent_at() {
    let store = Store::open_in_memory(KEY).expect("open");
    let chat_id = chat(&store).await;
    for (message_id, sent_at) in [("m1", 1_000), ("m2", 2_000), ("m3", 2_000), ("m4", 3_000)] {
        store
            .upsert_message(NewMessage {
                chat_id: chat_id.clone(),
                message_id: Some(message_id.to_owned()),
                remote_msg_id: None,
                txn_id: None,
                sender_remote_id: "remote-user-1".to_owned(),
                is_own: false,
                sent_at,
                edited_at: None,
                kind: MessageKind::Image,
                body: None,
                formatted: None,
                reply_to_message_id: None,
                media_id: None,
                send_state: None,
                extra: None,
            })
            .await
            .expect("seed message");
    }

    let all = store
        .room_media(&chat_id, RoomMediaQuery::Media, None, 10)
        .await
        .expect("unpaged");
    assert_eq!(
        all.iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m4", "m3", "m2", "m1"]
    );

    let rest = store
        .room_media(
            &chat_id,
            RoomMediaQuery::Media,
            Some((2_000, "m3".to_owned())),
            10,
        )
        .await
        .expect("page");
    assert_eq!(
        rest.iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m2", "m1"],
        "room media keeps the tied rows below the cursor's message_id"
    );
}
