//! Behavioural tests for the M0 store contract (issue #127).
//!
//! Every test runs against a real SQLite database: either in memory or a `tempfile` file when the
//! test needs to reopen or tamper with the file between opens.

use alloy_store::{
    AccountState, CURRENT_SCHEMA_VERSION, ChatFlagsUpdate, ChatKind, ChatUpsert, MessageKind,
    Network, NewAccount, NewEvent, NewMedia, NewMessage, NewOutboxItem, OutboxOp, OutboxState,
    ReclaimOutcome, SendState, Store, StoreError,
};
use serde_json::json;
use tempfile::TempDir;

const KEY: [u8; 32] = [9; 32];

async fn account_and_chat(store: &Store) -> (String, String) {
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
    let chat_id = store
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
        .expect("upsert chat");
    (account.account_id, chat_id)
}

fn text_message(chat_id: &str, sent_at: i64) -> NewMessage {
    NewMessage {
        chat_id: chat_id.to_owned(),
        message_id: None,
        remote_msg_id: None,
        txn_id: None,
        sender_remote_id: "remote-user-1".to_owned(),
        is_own: false,
        sent_at,
        edited_at: None,
        kind: MessageKind::Text,
        body: Some("hello".to_owned()),
        formatted: None,
        reply_to_message_id: None,
        media_id: None,
        send_state: None,
        extra: None,
    }
}

#[tokio::test]
async fn migrate_reaches_current_version_and_is_idempotent_on_reopen() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("alloy.db");

    let store = Store::open(&path, KEY).expect("first open");
    assert_eq!(
        store.schema_version().await.expect("schema version"),
        CURRENT_SCHEMA_VERSION
    );
    account_and_chat(&store).await;
    drop(store);

    let store = Store::open(&path, KEY).expect("reopen");
    assert_eq!(
        store.schema_version().await.expect("schema version"),
        CURRENT_SCHEMA_VERSION
    );
}

#[tokio::test]
async fn tampered_migration_checksum_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("alloy.db");
    drop(Store::open(&path, KEY).expect("create"));

    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute(
        "UPDATE schema_migrations SET checksum = 'tampered' WHERE version = 1",
        [],
    )
    .expect("tamper");
    drop(conn);

    match Store::open(&path, KEY) {
        Err(StoreError::MigrationChecksumMismatch { version }) => assert_eq!(version, 1),
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("expected the checksum mismatch to be reported"),
    }
}

#[tokio::test]
async fn newer_database_version_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("alloy.db");
    drop(Store::open(&path, KEY).expect("create"));

    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute(
        "INSERT INTO schema_migrations (version, name, checksum, applied_at)
         VALUES (999, 'future', 'unknown', 0)",
        [],
    )
    .expect("insert future migration");
    drop(conn);

    match Store::open(&path, KEY) {
        Err(StoreError::SchemaTooNew { db, binary }) => {
            assert_eq!(db, 999);
            assert_eq!(binary, CURRENT_SCHEMA_VERSION);
        }
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("expected SchemaTooNew"),
    }
}

#[tokio::test]
async fn deleting_an_account_cascades_everything_it_owns() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;
    let message = store
        .upsert_message(text_message(&chat_id, 1_000))
        .await
        .expect("message");
    store
        .put_secret(&account_id, b"session")
        .await
        .expect("secret");
    store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-cascade".to_owned()),
            account_id: account_id.clone(),
            chat_id: chat_id.clone(),
            op: OutboxOp::Send,
            payload: json!({ "text": "queued" }),
            next_attempt_at: 1_000,
            created_at: 1_000,
        })
        .await
        .expect("outbox");
    // Mutations no longer append on their own, so plant one explicitly: deleting the account
    // must still cascade its change-feed rows away.
    store
        .append_event(NewEvent {
            account_id: account_id.clone(),
            chat_id: Some(chat_id.clone()),
            kind: "chat.upsert".to_owned(),
            payload: json!({ "planted": true }),
        })
        .await
        .expect("plant an event");
    assert!(!store.events_since(0, 100).await.expect("events").is_empty());

    store
        .delete_account(&account_id)
        .await
        .expect("delete account");

    assert!(
        store
            .get_account(&account_id)
            .await
            .expect("account")
            .is_none()
    );
    assert!(store.get_chat(&chat_id).await.expect("chat").is_none());
    assert!(
        store
            .page_messages(&chat_id, None, 10)
            .await
            .expect("messages")
            .is_empty()
    );
    assert!(
        store
            .get_secret(&account_id)
            .await
            .expect("secret")
            .is_none()
    );
    assert!(
        store
            .claim_due_outbox(&account_id, i64::MAX, 10)
            .await
            .expect("outbox")
            .is_empty()
    );
    assert!(store.events_since(0, 100).await.expect("events").is_empty());
    assert_eq!(message.message_id.len(), 36);
}

#[tokio::test]
async fn secrets_round_trip_and_wrong_key_is_a_decrypt_error() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("alloy.db");

    let store = Store::open(&path, KEY).expect("open");
    let (account_id, _chat_id) = account_and_chat(&store).await;
    store
        .put_secret(&account_id, b"opaque-connector-session")
        .await
        .expect("put secret");
    assert_eq!(
        store
            .get_secret(&account_id)
            .await
            .expect("get secret")
            .as_deref(),
        Some(&b"opaque-connector-session"[..])
    );
    drop(store);

    let store = Store::open(&path, [1; 32]).expect("open with wrong key");
    match store.get_secret(&account_id).await {
        Err(StoreError::Decrypt {
            account_id: reported,
        }) => assert_eq!(reported, account_id),
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("expected a decrypt error"),
    }
}

#[tokio::test]
async fn remote_echo_reconciles_the_queued_message_by_txn_id() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (_account_id, chat_id) = account_and_chat(&store).await;

    let mut local = text_message(&chat_id, 1_000);
    local.txn_id = Some("txn-1".to_owned());
    local.sender_remote_id = "me".to_owned();
    local.is_own = true;
    local.body = Some("outgoing".to_owned());
    local.send_state = Some(SendState::Queued);
    let queued = store.upsert_message(local).await.expect("queued message");

    let mut echo = text_message(&chat_id, 1_050);
    echo.txn_id = Some("txn-1".to_owned());
    echo.remote_msg_id = Some("remote-1".to_owned());
    echo.sender_remote_id = "me".to_owned();
    echo.is_own = true;
    echo.body = Some("outgoing".to_owned());
    echo.send_state = Some(SendState::Sent);
    let reconciled = store.upsert_message(echo).await.expect("echo");

    assert_eq!(queued.message_id, reconciled.message_id);
    assert_eq!(reconciled.remote_msg_id.as_deref(), Some("remote-1"));
    assert_eq!(reconciled.send_state, Some(SendState::Sent));
    assert_eq!(reconciled.sent_at, 1_050);

    let page = store.page_messages(&chat_id, None, 50).await.expect("page");
    assert_eq!(page.len(), 1, "echo must not duplicate the queued row");
}

#[tokio::test]
async fn send_ack_folds_in_an_echo_that_arrived_first() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (_account_id, chat_id) = account_and_chat(&store).await;

    // The user's queued copy of a message this device is sending.
    let mut local = text_message(&chat_id, 1_000);
    local.txn_id = Some("txn-1".to_owned());
    local.sender_remote_id = "me".to_owned();
    local.is_own = true;
    local.body = Some("outgoing".to_owned());
    local.send_state = Some(SendState::Queued);
    let queued = store.upsert_message(local).await.expect("queued message");

    // The network echoes it before the send ack is applied; the echo carries no txn id, so it is
    // stored as its own row under the remote id.
    let mut echo = text_message(&chat_id, 1_050);
    echo.remote_msg_id = Some("remote-1".to_owned());
    echo.sender_remote_id = "me".to_owned();
    echo.is_own = true;
    echo.body = Some("outgoing".to_owned());
    echo.send_state = Some(SendState::Sent);
    let echoed = store.upsert_message(echo).await.expect("echo");

    // The ack then tries to attach the same remote id to the queued row: it must fold the echo
    // into the queued row instead of failing the uniqueness constraint and marking it failed.
    store
        .set_send_state(
            &queued.message_id,
            SendState::Sent,
            Some("remote-1".to_owned()),
            Some(1_050),
        )
        .await
        .expect("send ack");

    let page = store.page_messages(&chat_id, None, 50).await.expect("page");
    assert_eq!(page.len(), 1, "echo must not survive beside the queued row");
    assert_eq!(page[0].message_id, queued.message_id);
    assert_eq!(page[0].remote_msg_id.as_deref(), Some("remote-1"));
    assert_eq!(page[0].send_state, Some(SendState::Sent));
    assert_eq!(page[0].sent_at, 1_050);
    assert!(
        store
            .get_message(&echoed.message_id)
            .await
            .expect("lookup")
            .is_none(),
        "the folded-in echo row is gone"
    );
}

#[tokio::test]
async fn keyset_pagination_orders_newest_first_without_gaps() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (_account_id, chat_id) = account_and_chat(&store).await;

    for (id, sent_at) in [
        ("m1", 1_000),
        ("m2", 2_000),
        ("m3", 2_000),
        ("m4", 4_000),
        ("m5", 5_000),
    ] {
        let mut message = text_message(&chat_id, sent_at);
        message.message_id = Some(id.to_owned());
        store.upsert_message(message).await.expect("seed message");
    }

    let first = store
        .page_messages(&chat_id, None, 2)
        .await
        .expect("page 1");
    assert_eq!(
        first
            .iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m5", "m4"]
    );

    let cursor = first.last().map(|m| (m.sent_at, m.message_id.clone()));
    let second = store
        .page_messages(&chat_id, cursor, 2)
        .await
        .expect("page 2");
    assert_eq!(
        second
            .iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m3", "m2"]
    );

    let cursor = second.last().map(|m| (m.sent_at, m.message_id.clone()));
    let third = store
        .page_messages(&chat_id, cursor, 2)
        .await
        .expect("page 3");
    assert_eq!(
        third
            .iter()
            .map(|m| m.message_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1"]
    );

    let cursor = third.last().map(|m| (m.sent_at, m.message_id.clone()));
    assert!(
        store
            .page_messages(&chat_id, cursor, 2)
            .await
            .expect("page 4")
            .is_empty()
    );
}

#[tokio::test]
async fn outbox_claims_each_row_once_and_retries_increment_attempts() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;

    let first_txn = store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-a".to_owned()),
            account_id: account_id.clone(),
            chat_id: chat_id.clone(),
            op: OutboxOp::Send,
            payload: json!({ "text": "a" }),
            next_attempt_at: 900,
            created_at: 900,
        })
        .await
        .expect("enqueue a");
    let second_txn = store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-b".to_owned()),
            account_id: account_id.clone(),
            chat_id,
            op: OutboxOp::Read,
            payload: json!({ "up_to_message_id": "m1" }),
            next_attempt_at: 950,
            created_at: 950,
        })
        .await
        .expect("enqueue b");

    let claimed = store
        .claim_due_outbox(&account_id, 1_000, 10)
        .await
        .expect("claim");
    assert_eq!(claimed.len(), 2);
    assert_eq!(claimed[0].txn_id, first_txn);
    assert_eq!(claimed[1].txn_id, second_txn);
    assert!(
        claimed
            .iter()
            .all(|item| item.state == OutboxState::InFlight)
    );
    assert!(
        store
            .claim_due_outbox(&account_id, 1_000, 10)
            .await
            .expect("claim again")
            .is_empty(),
        "in-flight rows must not be handed out twice"
    );

    store
        .fail_outbox(&first_txn, "flood wait", 2_000)
        .await
        .expect("fail");
    assert!(
        store
            .claim_due_outbox(&account_id, 1_999, 10)
            .await
            .expect("too early")
            .is_empty()
    );
    let retried = store
        .claim_due_outbox(&account_id, 2_000, 10)
        .await
        .expect("retry");
    assert_eq!(retried.len(), 1);
    assert_eq!(retried[0].attempts, 1);
    assert_eq!(retried[0].last_error.as_deref(), Some("flood wait"));

    store.complete_outbox(&second_txn).await.expect("complete");
    assert!(
        store
            .claim_due_outbox(&account_id, i64::MAX, 10)
            .await
            .expect("after complete")
            .is_empty()
    );
}

#[tokio::test]
async fn an_account_claims_only_its_own_due_rows() {
    // Each account has its own outbox worker. A cross-account claim is what strands a sibling's
    // rows in `in_flight` when one account is stopped mid-batch (ENG-9).
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_a, chat_a) = account_and_chat(&store).await;
    let other = store
        .insert_account(NewAccount {
            account_id: None,
            network: Network::Telegram,
            remote_user_id: Some("remote-user-2".to_owned()),
            display_name: Some("Tester 2".to_owned()),
            state: AccountState::Active,
        })
        .await
        .expect("insert second account");
    let chat_b = store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: other.account_id.clone(),
            remote_chat_id: "remote-chat-2".to_owned(),
            kind: ChatKind::Direct,
            title: Some("Chat 2".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(1_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("upsert chat 2");
    for (txn_id, account, chat) in [
        ("txn-a", account_a.as_str(), chat_a.as_str()),
        ("txn-b", other.account_id.as_str(), chat_b.as_str()),
    ] {
        store
            .enqueue_outbox(NewOutboxItem {
                txn_id: Some(txn_id.to_owned()),
                account_id: account.to_owned(),
                chat_id: chat.to_owned(),
                op: OutboxOp::Send,
                payload: json!({ "text": txn_id }),
                next_attempt_at: 900,
                created_at: 900,
            })
            .await
            .expect("enqueue");
    }

    let mine = store
        .claim_due_outbox(&account_a, 1_000, 10)
        .await
        .expect("claim mine");
    assert_eq!(
        mine.iter()
            .map(|item| item.txn_id.as_str())
            .collect::<Vec<_>>(),
        vec!["txn-a"],
        "a worker must not claim a sibling account's rows"
    );
    let theirs = store
        .claim_due_outbox(&other.account_id, 1_000, 10)
        .await
        .expect("claim theirs");
    assert_eq!(
        theirs
            .iter()
            .map(|item| item.txn_id.as_str())
            .collect::<Vec<_>>(),
        vec!["txn-b"],
        "the sibling's rows stay pending for its own worker"
    );
}

#[tokio::test]
async fn mutations_leave_the_change_feed_empty() {
    // PERF-2: the write-amplification appends are gone. Every mutation that used to append now
    // writes only its own row, and the feed stays empty until a caller appends explicitly.
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;

    let message = store
        .upsert_message(text_message(&chat_id, 1_000))
        .await
        .expect("message");
    store
        .update_chat_flags(
            &chat_id,
            ChatFlagsUpdate {
                is_pinned: Some(true),
                ..ChatFlagsUpdate::default()
            },
        )
        .await
        .expect("pin");
    store
        .upsert_participant(&chat_id, "u1", Some("Tester".to_owned()), None, None, None)
        .await
        .expect("participant");
    store
        .set_read_marker(&chat_id, "u1", &message.message_id, 2_000)
        .await
        .expect("read marker");

    assert!(
        store.events_since(0, 100).await.expect("events").is_empty(),
        "no mutation may append to event_log"
    );
    assert_eq!(store.latest_event_seq().await.expect("latest seq"), 0);

    let seq = store
        .append_event(NewEvent {
            account_id,
            chat_id: Some(chat_id),
            kind: "explicit".to_owned(),
            payload: json!({ "note": "later" }),
        })
        .await
        .expect("append");
    assert_eq!(seq, 1);
    assert_eq!(store.latest_event_seq().await.expect("latest seq"), 1);
}

#[tokio::test]
async fn events_since_returns_newer_events_in_order() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;

    assert!(
        store
            .events_since(0, 100)
            .await
            .expect("initial events")
            .is_empty(),
        "mutations append nothing"
    );

    for (kind, payload) in [
        ("chat.flags", json!({ "is_pinned": true })),
        ("chat.flags", json!({ "note": "later" })),
    ] {
        store
            .append_event(NewEvent {
                account_id: account_id.clone(),
                chat_id: Some(chat_id.clone()),
                kind: kind.to_owned(),
                payload,
            })
            .await
            .expect("append");
    }

    let events = store.events_since(0, 100).await.expect("new events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].kind, "chat.flags");
    assert!(events[0].seq < events[1].seq);
    assert_eq!(events[1].payload["note"], "later");

    let newer = store
        .events_since(events[0].seq, 100)
        .await
        .expect("since the first");
    assert_eq!(newer.len(), 1);
    assert_eq!(newer[0].seq, events[1].seq);
}

#[tokio::test]
async fn full_text_search_tracks_body_edits() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;

    let mut message = text_message(&chat_id, 1_000);
    message.remote_msg_id = Some("remote-fts".to_owned());
    message.body = Some("banana bread recipe".to_owned());
    let stored = store.upsert_message(message).await.expect("insert");

    let found = store
        .search_messages("banana", Some(account_id), 10)
        .await
        .expect("search banana");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].message_id, stored.message_id);

    let mut edit = text_message(&chat_id, 1_000);
    edit.message_id = Some(stored.message_id.clone());
    edit.remote_msg_id = Some("remote-fts".to_owned());
    edit.body = Some("apple pie recipe".to_owned());
    edit.edited_at = Some(2_000);
    store.upsert_message(edit).await.expect("edit");

    assert!(
        store
            .search_messages("banana", None, 10)
            .await
            .expect("old token")
            .is_empty(),
        "the edited body must be removed from the index"
    );
    let found = store
        .search_messages("apple", None, 10)
        .await
        .expect("new token");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].body.as_deref(), Some("apple pie recipe"));
    assert_eq!(found[0].edited_at, Some(2_000));
}

#[tokio::test]
async fn vacuum_keeps_full_text_index_aligned() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("alloy.db");

    let store = Store::open(&path, KEY).expect("open");
    let (_account_id, chat_id) = account_and_chat(&store).await;

    let mut kept = text_message(&chat_id, 1_000);
    kept.remote_msg_id = Some("remote-kept".to_owned());
    kept.body = Some("alpha banana".to_owned());
    let kept = store.upsert_message(kept).await.expect("kept message");

    let mut removed = text_message(&chat_id, 2_000);
    removed.remote_msg_id = Some("remote-removed".to_owned());
    removed.body = Some("bravo bread".to_owned());
    let removed = store
        .upsert_message(removed)
        .await
        .expect("removed message");

    let mut survivor = text_message(&chat_id, 3_000);
    survivor.remote_msg_id = Some("remote-survivor".to_owned());
    survivor.body = Some("charlie banana".to_owned());
    let survivor = store
        .upsert_message(survivor)
        .await
        .expect("survivor message");

    let mut edit = text_message(&chat_id, 1_000);
    edit.message_id = Some(kept.message_id.clone());
    edit.remote_msg_id = Some("remote-kept".to_owned());
    edit.body = Some("delta apple".to_owned());
    edit.edited_at = Some(1_500);
    store.upsert_message(edit).await.expect("edit kept message");

    drop(store);

    // Drop the middle row so VACUUM has a rowid gap to compact before it rebuilds the table.
    // Without a stable INTEGER key on `messages` the surviving rows would be renumbered and the
    // external-content FTS index would point at the wrong rows.
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    conn.execute(
        "DELETE FROM messages WHERE message_id = ?1",
        [removed.message_id],
    )
    .expect("delete middle message");
    conn.execute_batch("VACUUM").expect("vacuum");
    drop(conn);

    let store = Store::open(&path, KEY).expect("reopen");

    let banana = store
        .search_messages("banana", None, 10)
        .await
        .expect("banana after vacuum");
    assert_eq!(banana.len(), 1, "the edited body must no longer match");
    assert_eq!(banana[0].message_id, survivor.message_id);
    assert_eq!(banana[0].body.as_deref(), Some("charlie banana"));

    let apple = store
        .search_messages("apple", None, 10)
        .await
        .expect("apple after vacuum");
    assert_eq!(apple.len(), 1);
    assert_eq!(apple[0].message_id, kept.message_id);
    assert_eq!(apple[0].body.as_deref(), Some("delta apple"));

    assert!(
        store
            .search_messages("bravo", None, 10)
            .await
            .expect("bravo after vacuum")
            .is_empty(),
        "a hard-deleted message must not resurface through the index"
    );
}

/// One more chat for the same account, with its own activity time.
async fn extra_chat(store: &Store, account_id: &str, remote: &str, activity: i64) -> String {
    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.to_owned(),
            remote_chat_id: remote.to_owned(),
            kind: ChatKind::Group,
            title: Some(remote.to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(activity),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("upsert chat")
}

fn pin(flag: bool) -> ChatFlagsUpdate {
    ChatFlagsUpdate {
        is_pinned: Some(flag),
        ..ChatFlagsUpdate::default()
    }
}

#[tokio::test]
async fn pinned_chats_keep_a_user_order_above_the_activity_order() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, first) = account_and_chat(&store).await;
    let second = extra_chat(&store, &account_id, "remote-chat-2", 3_000).await;
    let third = extra_chat(&store, &account_id, "remote-chat-3", 2_000).await;

    // Unpinned: newest activity first.
    let ids = |chats: Vec<alloy_store::ChatRecord>| -> Vec<String> {
        chats.into_iter().map(|chat| chat.chat_id).collect()
    };
    let listed = store.list_chats(None, false, 10).await.expect("list");
    assert_eq!(ids(listed), [second.clone(), third.clone(), first.clone()]);

    // Each new pin goes to the top; the earlier pins move down.
    store
        .update_chat_flags(&first, pin(true))
        .await
        .expect("pin");
    store
        .update_chat_flags(&third, pin(true))
        .await
        .expect("pin");
    let listed = store.list_chats(None, false, 10).await.expect("list");
    assert_eq!(
        ids(listed.clone()),
        [third.clone(), first.clone(), second.clone()]
    );
    assert_eq!(listed[0].pin_order, Some(0));
    assert_eq!(listed[1].pin_order, Some(1));
    assert_eq!(listed[2].pin_order, None);
    // Pinning a pinned chat again changes nothing.
    store
        .update_chat_flags(&third, pin(true))
        .await
        .expect("pin");
    assert_eq!(
        ids(store.list_chats(None, false, 10).await.expect("list")),
        [third.clone(), first.clone(), second.clone()]
    );

    // The user's own order wins over activity; the list must be complete.
    let pinned = store
        .set_pinned_chats(&account_id, vec![first.clone(), third.clone()])
        .await
        .expect("reorder");
    assert_eq!(ids(pinned), [first.clone(), third.clone()]);
    assert_eq!(
        ids(store.pinned_chats(&account_id).await.expect("pinned")),
        [first.clone(), third.clone()]
    );
    assert!(
        store
            .set_pinned_chats(&account_id, vec!["chat-does-not-exist".to_owned()])
            .await
            .is_err()
    );
    // ... and a refused list leaves the pins as they were.
    assert_eq!(
        ids(store.pinned_chats(&account_id).await.expect("pinned")),
        [first.clone(), third.clone()]
    );

    // The network reported a position for one chat: only that chat moves.
    store.set_pin_order(&third, 0).await.expect("set order");
    store.set_pin_order(&first, 1).await.expect("set order");
    assert_eq!(
        ids(store.pinned_chats(&account_id).await.expect("pinned")),
        [third.clone(), first.clone()]
    );
    assert!(store.set_pin_order(&second, 0).await.is_err());

    // Unpinning closes the gap it leaves and the chat falls back into the activity order.
    store
        .update_chat_flags(&third, pin(false))
        .await
        .expect("unpin");
    let listed = store.list_chats(None, false, 10).await.expect("list");
    assert_eq!(
        ids(listed.clone()),
        [first.clone(), second.clone(), third.clone()]
    );
    assert_eq!(listed[0].pin_order, Some(0));
    assert_eq!(listed[2].pin_order, None);
    assert!(!listed[2].is_pinned);
}

#[tokio::test]
async fn pinned_messages_are_listed_newest_first_without_deleted_ones() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (_account_id, chat_id) = account_and_chat(&store).await;
    let older = store
        .upsert_message(text_message(&chat_id, 1_000))
        .await
        .expect("insert");
    let newer = store
        .upsert_message(text_message(&chat_id, 2_000))
        .await
        .expect("insert");
    let other = store
        .upsert_message(text_message(&chat_id, 3_000))
        .await
        .expect("insert");
    assert!(!older.is_pinned);

    let pinned = store
        .set_message_pinned(&older.message_id, true)
        .await
        .expect("pin");
    assert!(pinned.is_pinned);
    store
        .set_message_pinned(&newer.message_id, true)
        .await
        .expect("pin");
    store
        .set_message_pinned(&other.message_id, true)
        .await
        .expect("pin");
    store
        .mark_deleted(&other.message_id, 4_000)
        .await
        .expect("delete");

    let listed = store.pinned_messages(&chat_id).await.expect("pinned");
    let ids: Vec<&str> = listed.iter().map(|m| m.message_id.as_str()).collect();
    assert_eq!(ids, [newer.message_id.as_str(), older.message_id.as_str()]);
    assert!(
        store
            .get_message(&older.message_id)
            .await
            .expect("get")
            .expect("exists")
            .is_pinned
    );

    store
        .set_message_pinned(&older.message_id, false)
        .await
        .expect("unpin");
    let listed = store.pinned_messages(&chat_id).await.expect("pinned");
    assert_eq!(listed.len(), 1);
    assert!(
        store
            .set_message_pinned("msg-does-not-exist", true)
            .await
            .is_err()
    );
}

fn topic(account_id: &str, remote: &str, parent: &str, activity: i64) -> ChatUpsert {
    ChatUpsert {
        stickers_as_photos: false,
        account_id: account_id.to_owned(),
        remote_chat_id: remote.to_owned(),
        kind: ChatKind::Group,
        title: Some(remote.to_owned()),
        avatar_media_id: None,
        last_message_id: None,
        last_activity_at: Some(activity),
        parent_remote_chat_id: Some(parent.to_owned()),
        is_forum: false,
    }
}

#[tokio::test]
async fn forum_topics_round_trip_list_newest_first_and_keep_their_parent() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, _) = account_and_chat(&store).await;

    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.clone(),
            remote_chat_id: "ch123".to_owned(),
            kind: ChatKind::Group,
            title: Some("Forum".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(1_000),
            parent_remote_chat_id: None,
            is_forum: true,
        })
        .await
        .expect("upsert forum");
    store
        .upsert_chat(topic(&account_id, "ch123/t45", "ch123", 2_000))
        .await
        .expect("upsert topic");
    store
        .upsert_chat(topic(&account_id, "ch123/t1", "ch123", 3_000))
        .await
        .expect("upsert general topic");

    let forum = store
        .find_chat(&account_id, "ch123")
        .await
        .expect("find forum")
        .expect("forum exists");
    assert!(forum.is_forum);
    assert_eq!(forum.parent_remote_chat_id, None);

    let topic45 = store
        .find_chat(&account_id, "ch123/t45")
        .await
        .expect("find topic")
        .expect("topic exists");
    assert_eq!(topic45.parent_remote_chat_id.as_deref(), Some("ch123"));
    assert!(!topic45.is_forum);
    assert_eq!(topic45.kind, ChatKind::Group);

    let topics = store
        .list_topics(&account_id, "ch123")
        .await
        .expect("list topics");
    let remotes: Vec<&str> = topics.iter().map(|c| c.remote_chat_id.as_str()).collect();
    assert_eq!(remotes, ["ch123/t1", "ch123/t45"]);

    // Sync re-upserts a topic without a parent: the stored parent is kept.
    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.clone(),
            remote_chat_id: "ch123/t45".to_owned(),
            kind: ChatKind::Group,
            title: Some("Renamed".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(2_500),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("re-upsert topic");
    let topic45 = store
        .find_chat(&account_id, "ch123/t45")
        .await
        .expect("find topic")
        .expect("topic exists");
    assert_eq!(topic45.parent_remote_chat_id.as_deref(), Some("ch123"));
    assert_eq!(topic45.title.as_deref(), Some("Renamed"));

    // A later sync that omits the forum flag does not clear it.
    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.clone(),
            remote_chat_id: "ch123".to_owned(),
            kind: ChatKind::Group,
            title: Some("Forum".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(1_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("re-upsert forum");
    let forum = store
        .find_chat(&account_id, "ch123")
        .await
        .expect("find forum")
        .expect("forum exists");
    assert!(forum.is_forum);

    // Topics are never pinned on their own, so the pinned list holds only the forum.
    let topic1 = store
        .find_chat(&account_id, "ch123/t1")
        .await
        .expect("find topic")
        .expect("topic exists");
    assert!(
        store
            .update_chat_flags(&topic1.chat_id, pin(true))
            .await
            .is_err()
    );
    store
        .update_chat_flags(&forum.chat_id, pin(true))
        .await
        .expect("pin forum");
    let pinned = store.pinned_chats(&account_id).await.expect("pinned");
    let pinned_remotes: Vec<&str> = pinned.iter().map(|c| c.remote_chat_id.as_str()).collect();
    assert_eq!(pinned_remotes, ["ch123"]);
}

#[tokio::test]
async fn a_topic_message_is_found_through_its_forum_only() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, _) = account_and_chat(&store).await;

    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.clone(),
            remote_chat_id: "ch123".to_owned(),
            kind: ChatKind::Group,
            title: Some("Forum".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(1_000),
            parent_remote_chat_id: None,
            is_forum: true,
        })
        .await
        .expect("upsert forum");
    let general = store
        .upsert_chat(topic(&account_id, "ch123/t1", "ch123", 2_000))
        .await
        .expect("upsert general");
    let release = store
        .upsert_chat(topic(&account_id, "ch123/t45", "ch123", 3_000))
        .await
        .expect("upsert release");

    let mut in_general = text_message(&general, 2_000);
    in_general.remote_msg_id = Some("msg-general".to_owned());
    store
        .upsert_message(in_general)
        .await
        .expect("general message");
    let mut in_release = text_message(&release, 3_000);
    in_release.remote_msg_id = Some("msg-release".to_owned());
    store
        .upsert_message(in_release)
        .await
        .expect("release message");

    let (topic_record, message) = store
        .find_topic_message(&account_id, "ch123", "msg-general")
        .await
        .expect("lookup")
        .expect("the general topic holds it");
    assert_eq!(topic_record.chat_id, general);
    assert_eq!(topic_record.remote_chat_id, "ch123/t1");
    assert_eq!(message.remote_msg_id.as_deref(), Some("msg-general"));

    let (topic_record, _) = store
        .find_topic_message(&account_id, "ch123", "msg-release")
        .await
        .expect("lookup")
        .expect("the release topic holds it");
    assert_eq!(topic_record.chat_id, release);

    assert!(
        store
            .find_topic_message(&account_id, "ch123", "msg-unknown")
            .await
            .expect("lookup")
            .is_none()
    );

    // A chat that is not a forum never yields topic messages, even one that names it as parent.
    extra_chat(&store, &account_id, "remote-chat-plain", 4_000).await;
    let orphan = store
        .upsert_chat(topic(
            &account_id,
            "remote-chat-plain/t1",
            "remote-chat-plain",
            4_500,
        ))
        .await
        .expect("upsert topic under plain chat");
    let mut plain_message = text_message(&orphan, 4_500);
    plain_message.remote_msg_id = Some("msg-plain".to_owned());
    store
        .upsert_message(plain_message)
        .await
        .expect("plain message");
    assert!(
        store
            .find_topic_message(&account_id, "remote-chat-plain", "msg-plain")
            .await
            .expect("lookup")
            .is_none()
    );
}

#[tokio::test]
async fn a_tag_write_stamps_the_set_and_only_tagged_chats_are_listed() {
    let store = Store::open_in_memory(KEY).expect("open store");
    let (_, tagged) = account_and_chat(&store).await;
    let plain = {
        let account = store
            .insert_account(NewAccount {
                account_id: None,
                network: Network::Telegram,
                remote_user_id: Some("remote-user-2".to_owned()),
                display_name: None,
                state: AccountState::Active,
            })
            .await
            .expect("insert account");
        store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: account.account_id.clone(),
                remote_chat_id: "remote-chat-2".to_owned(),
                kind: ChatKind::Group,
                title: Some("Untagged".to_owned()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: None,
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("upsert chat")
    };

    // A bundle import sets its own stamp; the tags land with it, not with the local clock.
    let stamped = store
        .update_chat_flags(
            &tagged,
            ChatFlagsUpdate {
                tags: Some(vec!["work".to_owned()]),
                tags_updated_at: Some(1_700_000_000_000),
                ..ChatFlagsUpdate::default()
            },
        )
        .await
        .expect("tag the chat");
    assert_eq!(stamped.tags_updated_at, 1_700_000_000_000);

    let listed = store.list_tagged_chats().await.expect("tagged chats");
    assert_eq!(
        listed
            .iter()
            .map(|chat| chat.chat_id.clone())
            .collect::<Vec<_>>(),
        vec![tagged.clone()],
        "an untagged chat is not in the export set"
    );
    assert!(
        !listed.iter().any(|chat| chat.chat_id == plain),
        "the untagged chat stays out of the set"
    );

    // Clearing the tags drops it out of the set again.
    store
        .update_chat_flags(
            &tagged,
            ChatFlagsUpdate {
                tags: Some(Vec::new()),
                ..ChatFlagsUpdate::default()
            },
        )
        .await
        .expect("clear the tags");
    assert!(
        store
            .list_tagged_chats()
            .await
            .expect("tagged chats")
            .is_empty()
    );
}

#[tokio::test]
async fn media_thumbnails_refresh_on_insert_and_clear_independently() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, _chat_id) = account_and_chat(&store).await;

    let media_id = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.clone(),
            remote_ref: "tg:photo-7".to_owned(),
            mime: Some("image/jpeg".to_owned()),
            size_bytes: None,
            width: Some(1_280),
            height: Some(720),
            duration_ms: None,
            file_name: None,
            thumbnail_ref: Some("tg:photo-7:small".to_owned()),
            thumbnail_mime: Some("image/jpeg".to_owned()),
        })
        .await
        .expect("insert photo");

    let row = store
        .get_media(&media_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.thumbnail_ref.as_deref(), Some("tg:photo-7:small"));
    assert_eq!(row.thumbnail_mime.as_deref(), Some("image/jpeg"));
    assert!(row.thumbnail_path.is_none(), "nothing cached yet");

    store
        .set_media_local_path(
            &media_id,
            Some("/cache/photo.jpg".to_owned()),
            Some("sha-photo".to_owned()),
            Some(5_000),
        )
        .await
        .expect("cache the full file");

    // A re-sync of the same network file refreshes the thumbnail reference without touching the
    // cache columns.
    let same = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.clone(),
            remote_ref: "tg:photo-7".to_owned(),
            mime: None,
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: Some("tg:photo-7:smaller".to_owned()),
            thumbnail_mime: Some("image/webp".to_owned()),
        })
        .await
        .expect("re-sync");
    assert_eq!(same, media_id, "identity stays (account_id, remote_ref)");

    let row = store
        .get_media(&media_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.thumbnail_ref.as_deref(), Some("tg:photo-7:smaller"));
    assert_eq!(row.thumbnail_mime.as_deref(), Some("image/webp"));
    assert_eq!(
        row.local_path.as_deref(),
        Some("/cache/photo.jpg"),
        "an insert never touches the cache columns"
    );

    // A row that has no network thumbnail keeps `None` through a re-sync that carries none.
    let doc = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.clone(),
            remote_ref: "tg:doc-1".to_owned(),
            mime: Some("application/pdf".to_owned()),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("insert document");
    let doc_row = store.get_media(&doc).await.expect("read").expect("row");
    assert!(doc_row.thumbnail_ref.is_none());
    assert!(doc_row.thumbnail_mime.is_none());

    let row = store
        .set_media_thumbnail_path(
            &media_id,
            Some("/cache/photo.t.jpg".to_owned()),
            Some("image/jpeg".to_owned()),
        )
        .await
        .expect("cache the thumbnail");
    assert_eq!(row.thumbnail_path.as_deref(), Some("/cache/photo.t.jpg"));
    assert_eq!(row.thumbnail_mime.as_deref(), Some("image/jpeg"));

    let row = store
        .set_media_thumbnail_path(&media_id, None, None)
        .await
        .expect("clear the thumbnail path");
    assert!(row.thumbnail_path.is_none());
    assert_eq!(
        row.local_path.as_deref(),
        Some("/cache/photo.jpg"),
        "clearing the thumbnail leaves the full-file columns alone"
    );
    assert_eq!(row.sha256.as_deref(), Some("sha-photo"));
    assert_eq!(row.fetched_at, Some(5_000));

    assert!(matches!(
        store.set_media_thumbnail_path("missing", None, None).await,
        Err(StoreError::NotFound("media"))
    ));
}

#[tokio::test]
async fn media_ids_for_account_returns_evicted_rows_too() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, _chat_id) = account_and_chat(&store).await;
    let other = store
        .insert_account(NewAccount {
            account_id: None,
            network: Network::Telegram,
            remote_user_id: Some("remote-user-2".to_owned()),
            display_name: Some("Other".to_owned()),
            state: AccountState::Active,
        })
        .await
        .expect("second account");

    let insert = |account_id: String, remote_ref: &'static str| {
        let store = &store;
        async move {
            store
                .insert_media(NewMedia {
                    catalogue_sticker_id: None,
                    account_id,
                    remote_ref: remote_ref.to_owned(),
                    mime: None,
                    size_bytes: None,
                    width: None,
                    height: None,
                    duration_ms: None,
                    file_name: None,
                    thumbnail_ref: None,
                    thumbnail_mime: None,
                })
                .await
                .expect("insert media")
        }
    };
    let cached = insert(account_id.clone(), "tg:cached").await;
    let evicted = insert(account_id.clone(), "tg:evicted").await;
    let unrelated = insert(other.account_id.clone(), "tg:other").await;
    // The archive purge needs the row whose cache file was evicted long ago.
    store
        .set_media_local_path(&evicted, Some("/cache/gone.bin".to_owned()), None, Some(1))
        .await
        .expect("cache then evict");
    store
        .clear_media_local_paths(None)
        .await
        .expect("clear every cache path");
    store
        .set_media_local_path(&cached, Some("/cache/live.bin".to_owned()), None, Some(2))
        .await
        .expect("cache one file");

    let ids = store
        .media_ids_for_account(&account_id)
        .await
        .expect("list the account's media");
    // Ids are UUIDs, so the order is the store's `media_id` sort, not insertion order.
    let mut expected = vec![cached, evicted];
    expected.sort();
    assert_eq!(ids, expected, "ordered, including the evicted row");
    assert!(
        !ids.contains(&unrelated),
        "another account's rows are not returned"
    );
}

#[tokio::test]
async fn cached_media_returns_only_rows_with_something_on_disk() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, _chat_id) = account_and_chat(&store).await;

    let insert = |remote_ref: &'static str| {
        let store = &store;
        let account_id = account_id.clone();
        async move {
            store
                .insert_media(NewMedia {
                    catalogue_sticker_id: None,
                    account_id,
                    remote_ref: remote_ref.to_owned(),
                    mime: None,
                    size_bytes: None,
                    width: None,
                    height: None,
                    duration_ms: None,
                    file_name: None,
                    thumbnail_ref: None,
                    thumbnail_mime: None,
                })
                .await
                .expect("insert media")
        }
    };
    let downloaded = insert("tg:downloaded").await;
    let thumbnailed = insert("tg:thumbnailed").await;
    let pending = insert("tg:pending").await;

    store
        .set_media_local_path(
            &downloaded,
            Some("/cache/file.bin".to_owned()),
            Some("sha".to_owned()),
            Some(1),
        )
        .await
        .expect("cache the full file");
    store
        .set_media_thumbnail_path(
            &thumbnailed,
            Some("/cache/file.t.jpg".to_owned()),
            Some("image/jpeg".to_owned()),
        )
        .await
        .expect("cache the thumbnail");

    let mut expected = vec![downloaded.clone(), thumbnailed.clone()];
    expected.sort();
    let cached = store.cached_media().await.expect("list cached media");
    let ids: Vec<String> = cached.into_iter().map(|row| row.media_id).collect();
    assert_eq!(ids, expected, "only rows with a path, ordered by media_id");
    assert!(
        !ids.contains(&pending),
        "a media row with nothing cached is not returned"
    );
}

#[tokio::test]
async fn purge_event_log_deletes_every_row_and_reports_the_count() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;
    for index in 0..3 {
        store
            .append_event(NewEvent {
                account_id: account_id.clone(),
                chat_id: Some(chat_id.clone()),
                kind: "planted".to_owned(),
                payload: json!({ "index": index }),
            })
            .await
            .expect("append");
    }
    assert_eq!(store.events_since(0, 100).await.expect("events").len(), 3);

    let deleted = store.purge_event_log().await.expect("purge");
    assert_eq!(deleted, 3);
    assert!(store.events_since(0, 100).await.expect("events").is_empty());
    assert_eq!(store.latest_event_seq().await.expect("seq"), 0);
    assert_eq!(store.purge_event_log().await.expect("second purge"), 0);
}

#[tokio::test]
async fn reclaim_space_compacts_a_file_database() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("alloy.db");
    let store = Store::open(&path, KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;

    // Grow the file, then delete the rows so SQLite holds free pages instead of returning them.
    for index in 0..400 {
        store
            .append_event(NewEvent {
                account_id: account_id.clone(),
                chat_id: Some(chat_id.clone()),
                kind: "ballast".to_owned(),
                payload: json!({ "padding": "x".repeat(4_096), "index": index }),
            })
            .await
            .expect("append");
    }
    drop(store);
    let before_size = std::fs::metadata(&path).expect("metadata").len();

    let store = Store::open(&path, KEY).expect("reopen");
    store.purge_event_log().await.expect("purge");

    // The real 256 MiB gate keeps a small test database out of the rewrite; a permissive
    // threshold exercises the same code path the gate lets through in production.
    let outcome = store
        .reclaim_space_with(0, u64::MAX)
        .await
        .expect("reclaim");
    assert!(
        matches!(outcome, ReclaimOutcome::Vacuumed { .. }),
        "a small test database reclaims with a permissive free-disk budget: {outcome:?}"
    );
    assert_eq!(
        store.freelist_byte_count().await.expect("freelist"),
        0,
        "VACUUM compacts every free page away"
    );

    let after_size = std::fs::metadata(&path).expect("metadata").len();
    assert!(
        after_size < before_size,
        "the file shrinks back to its live rows ({after_size} < {before_size})"
    );

    // A second call has nothing to reclaim and says so instead of rewriting again.
    let again = store
        .reclaim_space_with(1, u64::MAX)
        .await
        .expect("second reclaim");
    assert!(matches!(again, ReclaimOutcome::Skipped(_)));
}

#[tokio::test]
async fn pending_attachment_paths_lists_only_unfinished_sends() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, chat_id) = account_and_chat(&store).await;

    let queued = store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-photo".to_owned()),
            account_id: account_id.clone(),
            chat_id: chat_id.clone(),
            op: OutboxOp::Send,
            payload: json!({
                "body": null,
                "attachment": { "path": "/pick/cached/photo.jpg", "mime": "image/jpeg" },
            }),
            next_attempt_at: 1_000,
            created_at: 1_000,
        })
        .await
        .expect("queue a photo");
    let done = store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-sent".to_owned()),
            account_id: account_id.clone(),
            chat_id: chat_id.clone(),
            op: OutboxOp::Send,
            payload: json!({ "attachment": { "path": "/pick/cached/sent.pdf" } }),
            next_attempt_at: 1_000,
            created_at: 1_000,
        })
        .await
        .expect("queue a file");
    store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-text".to_owned()),
            account_id,
            chat_id,
            op: OutboxOp::Send,
            payload: json!({ "body": "no attachment here" }),
            next_attempt_at: 1_000,
            created_at: 1_000,
        })
        .await
        .expect("queue text");
    store.complete_outbox(&done).await.expect("complete");

    assert_eq!(
        store
            .pending_attachment_paths()
            .await
            .expect("pending attachments"),
        vec!["/pick/cached/photo.jpg".to_owned()],
        "only the unfinished send's attachment is still needed: {queued}"
    );
}

struct SeededMedia<'a> {
    remote_chat_id: &'a str,
    remote_msg_id: &'a str,
    sent_at: i64,
    activity: i64,
    remote_ref: &'a str,
    /// Places a file at the media row, the way the pre-fix archive stored the CDN's ciphertext.
    cached: Option<&'a str>,
}

/// Seeds one chat and one image message whose media carries `seed.remote_ref`, returning
/// `(chat_id, media_id)`.
async fn archived_media_message(
    store: &Store,
    account_id: &str,
    seed: SeededMedia<'_>,
) -> (String, String) {
    let chat_id = store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.to_owned(),
            remote_chat_id: seed.remote_chat_id.to_owned(),
            kind: ChatKind::Group,
            title: None,
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(seed.activity),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("seed chat");
    let media_id = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.to_owned(),
            remote_ref: seed.remote_ref.to_owned(),
            mime: Some("image/jpeg".to_owned()),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("seed media");
    if let Some(path) = seed.cached {
        store
            .set_media_local_path(
                &media_id,
                Some(path.to_owned()),
                Some("sha".to_owned()),
                Some(1),
            )
            .await
            .expect("cache the file");
    }
    store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: None,
            remote_msg_id: Some(seed.remote_msg_id.to_owned()),
            txn_id: None,
            sender_remote_id: "e2ee-sender".to_owned(),
            is_own: false,
            sent_at: seed.sent_at,
            edited_at: None,
            kind: MessageKind::Image,
            body: None,
            formatted: None,
            reply_to_message_id: None,
            media_id: Some(media_id.clone()),
            send_state: None,
            extra: None,
        })
        .await
        .expect("seed message");
    (chat_id, media_id)
}

#[tokio::test]
async fn chats_with_plain_e2ee_media_names_only_chats_the_repair_must_revisit() {
    let store = Store::open_in_memory(KEY).expect("open");
    let (account_id, _) = account_and_chat(&store).await;
    let other = store
        .insert_account(NewAccount {
            account_id: None,
            network: Network::Messenger,
            remote_user_id: Some("remote-user-2".to_owned()),
            display_name: Some("Other".to_owned()),
            state: AccountState::Active,
        })
        .await
        .expect("second account");

    // Two chats need repair; the older one also carries an `e2ee:` media row ahead of its plain
    // rows, which must not drag the anchor earlier than the oldest message still to repair.
    let (old_chat, _) = archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-old",
            remote_msg_id: "e2ee-old-1",
            sent_at: 1_500,
            activity: 9_000,
            remote_ref: "https://cdn.example/old-1.enc",
            cached: Some("/cache/old-1.enc"),
        },
    )
    .await;
    archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-old",
            remote_msg_id: "e2ee-old-2",
            sent_at: 500,
            activity: 9_000,
            remote_ref: "http://cdn.example/old-2.enc",
            cached: None,
        },
    )
    .await;
    archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-old",
            remote_msg_id: "e2ee-old-3",
            sent_at: 100,
            activity: 9_000,
            remote_ref: "e2ee:already-repaired",
            cached: None,
        },
    )
    .await;
    let (new_chat, _) = archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-new",
            remote_msg_id: "e2ee-new-1",
            sent_at: 7_000,
            activity: 9_500,
            remote_ref: "https://cdn.example/new-1.enc",
            cached: None,
        },
    )
    .await;

    // An e2ee chat whose only media is already encrypted is finished.
    archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-fine",
            remote_msg_id: "e2ee-fine-1",
            sent_at: 8_000,
            activity: 8_000,
            remote_ref: "e2ee:fine",
            cached: None,
        },
    )
    .await;

    // An avatar is named on the chat, not by a message, and is never in scope.
    let avatar_id = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.clone(),
            remote_ref: "https://cdn.example/avatar.jpg".to_owned(),
            mime: Some("image/jpeg".to_owned()),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("seed avatar");
    let (_avatar_chat, _) = archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-avatar",
            remote_msg_id: "e2ee-avatar-text",
            sent_at: 6_000,
            activity: 7_000,
            remote_ref: "e2ee:text",
            cached: None,
        },
    )
    .await;
    store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.clone(),
            remote_chat_id: "e2ee:archive-avatar".to_owned(),
            kind: ChatKind::Group,
            title: None,
            avatar_media_id: Some(avatar_id),
            last_message_id: None,
            last_activity_at: Some(7_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("name the avatar");

    // An unencrypted Messenger chat names its files with ordinary HTTPS URLs and is correct.
    archived_media_message(
        &store,
        &account_id,
        SeededMedia {
            remote_chat_id: "fbsess-plain",
            remote_msg_id: "plain-1",
            sent_at: 4_000,
            activity: 6_000,
            remote_ref: "https://cdn.example/plain.jpg",
            cached: None,
        },
    )
    .await;

    // Another account's e2ee chat never leaks into this account's scan.
    archived_media_message(
        &store,
        &other.account_id,
        SeededMedia {
            remote_chat_id: "e2ee:archive-other",
            remote_msg_id: "other-1",
            sent_at: 3_000,
            activity: 5_000,
            remote_ref: "https://cdn.example/other.enc",
            cached: None,
        },
    )
    .await;

    let chats = store
        .chats_with_plain_e2ee_media(&account_id)
        .await
        .expect("scan for plain archive media");
    assert_eq!(
        chats,
        vec![
            alloy_store::ArchiveMediaRepairChat {
                chat_id: new_chat,
                remote_chat_id: "e2ee:archive-new".to_owned(),
                oldest_sent_at: 7_000,
            },
            alloy_store::ArchiveMediaRepairChat {
                chat_id: old_chat,
                remote_chat_id: "e2ee:archive-old".to_owned(),
                oldest_sent_at: 500,
            },
        ],
        "newest activity first, exact oldest plain message, and nothing out of scope"
    );
}

#[tokio::test]
async fn plain_edit_drops_stale_formatting() {
    let store = Store::open_in_memory(KEY).unwrap();
    let (_, chat) = account_and_chat(&store).await;
    let mut message = text_message(&chat, 100);
    message.remote_msg_id = Some("edited".into());
    message.formatted = Some("<b>hello</b>".into());
    store.upsert_message(message.clone()).await.unwrap();
    message.edited_at = Some(101);
    message.body = Some("new".into());
    message.formatted = None;
    assert_eq!(store.upsert_message(message).await.unwrap().formatted, None);
}

#[tokio::test]
async fn sparse_echo_keeps_local_image_and_caption() {
    let store = Store::open_in_memory(KEY).unwrap();
    let (account, chat) = account_and_chat(&store).await;
    let mut message = text_message(&chat, 100);
    message.is_own = true;
    message.txn_id = Some("paste".into());
    message.kind = MessageKind::Image;
    message.media_id = Some(
        store
            .insert_media(NewMedia {
                account_id: account,
                remote_ref: "pending:paste".into(),
                mime: Some("image/png".into()),
                size_bytes: None,
                width: None,
                height: None,
                duration_ms: None,
                file_name: None,
                thumbnail_ref: None,
                thumbnail_mime: None,
                catalogue_sticker_id: None,
            })
            .await
            .unwrap(),
    );
    let local = store.upsert_message(message.clone()).await.unwrap();
    message.kind = MessageKind::Text;
    message.media_id = None;
    message.body = None;
    message.remote_msg_id = Some("echo".into());
    let echo = store.upsert_message(message).await.unwrap();
    assert_eq!(echo.kind, MessageKind::Image);
    assert_eq!(echo.media_id, local.media_id);
    assert_eq!(echo.body, local.body);
}
