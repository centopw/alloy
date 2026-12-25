//! The store side of the room list: one ordered query for the whole view, and one batched read
//! for the last-message previews (PERF-4, PERF-9).

use alloy_store::{
    AccountState, ChatFlagsUpdate, ChatKind, ChatUpsert, MessageKind, Network, NewAccount,
    NewMedia, NewMessage, Store,
};

const KEY: [u8; 32] = [11; 32];

async fn store() -> Store {
    Store::open_in_memory(KEY).expect("in-memory store")
}

async fn account(store: &Store) -> String {
    store
        .insert_account(NewAccount {
            account_id: None,
            network: Network::Telegram,
            remote_user_id: Some("me".to_owned()),
            display_name: Some("Me".to_owned()),
            state: AccountState::Active,
        })
        .await
        .expect("insert account")
        .account_id
}

async fn chat(
    store: &Store,
    account_id: &str,
    remote_chat_id: &str,
    last_activity_at: Option<i64>,
    archived: bool,
) -> String {
    let chat_id = store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.to_owned(),
            remote_chat_id: remote_chat_id.to_owned(),
            kind: ChatKind::Direct,
            title: Some(remote_chat_id.to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at,
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("upsert chat");
    if archived {
        store
            .update_chat_flags(
                &chat_id,
                ChatFlagsUpdate {
                    is_archived: Some(true),
                    ..ChatFlagsUpdate::default()
                },
            )
            .await
            .expect("archive chat");
    }
    chat_id
}

async fn message(
    store: &Store,
    chat_id: &str,
    body: &str,
    sent_at: i64,
) -> alloy_store::MessageRecord {
    store
        .upsert_message(NewMessage {
            chat_id: chat_id.to_owned(),
            message_id: None,
            remote_msg_id: Some(format!("remote-{body}")),
            txn_id: None,
            sender_remote_id: "me".to_owned(),
            is_own: true,
            sent_at,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some(body.to_owned()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("upsert message")
}

fn ids(chats: Vec<alloy_store::ChatRecord>) -> Vec<String> {
    chats.into_iter().map(|chat| chat.chat_id).collect()
}

#[tokio::test]
async fn the_room_list_query_orders_live_and_archived_chats_together() {
    let store = store().await;
    let account_id = account(&store).await;
    let old = chat(&store, &account_id, "old", Some(1_000), false).await;
    let archived = chat(&store, &account_id, "archived", Some(5_000), true).await;
    let new = chat(&store, &account_id, "new", Some(9_000), false).await;
    let pinned_low = chat(&store, &account_id, "pinned-low", Some(100), false).await;
    let pinned_high = chat(&store, &account_id, "pinned-high", Some(200), false).await;

    // Each new pin goes to the top: the network's order, not activity, decides among pinned chats.
    for chat_id in [&pinned_low, &pinned_high] {
        store
            .update_chat_flags(
                chat_id,
                ChatFlagsUpdate {
                    is_pinned: Some(true),
                    ..ChatFlagsUpdate::default()
                },
            )
            .await
            .expect("pin chat");
    }
    // The network then reported an order that is neither the pin sequence nor the activity
    // sequence, so the `pin_order` half of the room-list ORDER BY is what decides.
    store
        .set_pin_order(&pinned_high, 1)
        .await
        .expect("reorder high");
    store
        .set_pin_order(&pinned_low, 0)
        .await
        .expect("reorder low");

    let listed = store
        .list_room_list_chats(100)
        .await
        .expect("list the room list");
    // Pinned chats follow `pin_order` first; the archived chat keeps its activity place instead
    // of being appended as a second list.
    assert_eq!(
        ids(listed),
        vec![pinned_low, pinned_high, new, archived, old]
    );
}

#[tokio::test]
async fn the_room_list_query_applies_the_limit_to_each_archive_state() {
    let store = store().await;
    let account_id = account(&store).await;
    let live = [
        chat(&store, &account_id, "live-old", Some(100), false).await,
        chat(&store, &account_id, "live-mid", Some(200), false).await,
        chat(&store, &account_id, "live-new", Some(300), false).await,
    ];
    let archived = [
        chat(&store, &account_id, "arch-old", Some(400), true).await,
        chat(&store, &account_id, "arch-mid", Some(500), true).await,
        chat(&store, &account_id, "arch-new", Some(600), true).await,
    ];

    let listed = store
        .list_room_list_chats(2)
        .await
        .expect("list the room list");
    // Two of each state: a live list that grew past the cap must not crowd archived chats out of
    // the window, which a single global LIMIT would do.
    assert_eq!(
        ids(listed),
        vec![
            archived[2].clone(),
            archived[1].clone(),
            live[2].clone(),
            live[1].clone()
        ],
        "each archive state keeps its own limit"
    );
}

#[tokio::test]
async fn messages_by_ids_reads_every_requested_message_in_one_call() {
    let store = store().await;
    let account_id = account(&store).await;
    let first_chat = chat(&store, &account_id, "first", Some(1_000), false).await;
    let second_chat = chat(&store, &account_id, "second", Some(2_000), false).await;
    let first = message(&store, &first_chat, "one", 1_000).await;
    let second = message(&store, &second_chat, "two", 2_000).await;

    let read = store
        .messages_by_ids(&[first.message_id.clone(), second.message_id.clone()])
        .await
        .expect("read the previews");
    assert_eq!(read.len(), 2);
    assert_eq!(
        read.get(&first.message_id).and_then(|row| row.body.clone()),
        Some("one".to_owned())
    );
    assert_eq!(
        read.get(&second.message_id)
            .and_then(|row| row.body.clone()),
        Some("two".to_owned())
    );
}

#[tokio::test]
async fn messages_by_ids_ignores_unknown_ids_and_an_empty_request() {
    let store = store().await;
    let account_id = account(&store).await;
    let chat_id = chat(&store, &account_id, "chat", Some(1_000), false).await;
    let known = message(&store, &chat_id, "known", 1_000).await;

    let read = store
        .messages_by_ids(&[known.message_id.clone(), "missing".to_owned()])
        .await
        .expect("read the previews");
    assert_eq!(read.len(), 1, "an unknown id is simply absent");

    let empty = store.messages_by_ids(&[]).await.expect("empty read");
    assert!(empty.is_empty());
}

#[tokio::test]
async fn messages_by_ids_skips_connection_on_empty_and_handles_duplicates_and_chunks_over_500() {
    let store = store().await;
    let account_id = account(&store).await;
    let chat_id = chat(&store, &account_id, "bulk", Some(1_000), false).await;

    let before = store.query_count();
    let empty = store.messages_by_ids(&[]).await.expect("empty read");
    assert!(empty.is_empty());
    assert_eq!(
        store.query_count(),
        before,
        "empty slice must not acquire the store connection"
    );

    // Insert 1,050 messages (> 2 chunks of 500) to exercise multi-chunk IN (...) queries.
    let mut ids = Vec::with_capacity(1_050);
    for i in 0..1_050_i64 {
        let msg = message(&store, &chat_id, &format!("msg-{i}"), 1_000 + i).await;
        ids.push(msg.message_id);
    }

    // Include duplicate IDs and a missing ID alongside all 1,050 real IDs.
    let mut requested = ids.clone();
    requested.push(ids[0].clone());
    requested.push(ids[500].clone());
    requested.push("missing-message-id".to_owned());

    let read = store
        .messages_by_ids(&requested)
        .await
        .expect("chunked messages_by_ids");
    assert_eq!(read.len(), 1_050);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(
            read.get(id).and_then(|row| row.body.as_deref()),
            Some(format!("msg-{i}").as_str())
        );
    }
}

#[tokio::test]
async fn media_by_ids_skips_connection_on_empty_and_handles_missing_duplicates_and_chunks_over_500()
{
    let store = store().await;
    let account_id = account(&store).await;

    let before = store.query_count();
    let empty = store.media_by_ids(&[]).await.expect("empty read");
    assert!(empty.is_empty());
    assert_eq!(
        store.query_count(),
        before,
        "empty slice must not acquire the store connection"
    );

    // Insert 1,050 media rows (> 2 chunks of 500).
    let mut ids = Vec::with_capacity(1_050);
    for i in 0..1_050_i64 {
        let id = store
            .insert_media(NewMedia {
                catalogue_sticker_id: None,
                account_id: account_id.clone(),
                remote_ref: format!("ref-{i}"),
                mime: Some("image/png".to_owned()),
                size_bytes: Some(100 + i),
                width: Some(640),
                height: Some(480),
                duration_ms: None,
                file_name: Some(format!("file-{i}.png")),
                thumbnail_ref: None,
                thumbnail_mime: None,
            })
            .await
            .expect("insert media");
        ids.push(id);
    }

    // Include duplicate IDs and a missing ID alongside all 1,050 real IDs.
    let mut requested = ids.clone();
    requested.push(ids[0].clone());
    requested.push(ids[500].clone());
    requested.push("missing-media-id".to_owned());

    let read = store
        .media_by_ids(&requested)
        .await
        .expect("chunked media_by_ids");
    assert_eq!(read.len(), 1_050);
    for (i, id) in ids.iter().enumerate() {
        let row = read.get(id).expect("media row present");
        assert_eq!(row.remote_ref, format!("ref-{i}"));
        assert_eq!(row.size_bytes, Some(100 + i as i64));
    }
}
