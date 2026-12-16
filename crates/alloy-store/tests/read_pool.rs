//! Integration tests for the bounded read-only connection pool, incremental vacuum concurrency,
//! and in-memory store regression coverage.

use alloy_store::{
    AccountState, BatchMessageIngest, BatchMessageItem, CURRENT_SCHEMA_VERSION, ChatFlagsUpdate,
    ChatKind, ChatUpsert, HistoryCapabilities, MessageKind, Network, NewAccount, NewEvent,
    NewMedia, NewMessage, NewOutboxItem, OutboxOp, ReclaimOutcome, RoomMediaQuery, Store,
};
use serde_json::json;
use tempfile::TempDir;

const KEY: [u8; 32] = [11; 32];

async fn seed_chat(store: &Store) -> (String, String) {
    let account = store
        .insert_account(NewAccount {
            account_id: None,
            network: Network::Telegram,
            remote_user_id: Some("self-1".to_owned()),
            display_name: Some("Self".to_owned()),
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
            title: Some("Primary".to_owned()),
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

#[tokio::test]
async fn incremental_vacuum_runs_concurrently_with_chat_list_and_timeline_reads() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("reclaim-concurrent.db");
    let store = Store::open(&path, KEY).expect("open");
    let (account_id, chat_id) = seed_chat(&store).await;

    store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: Some("live-msg".to_owned()),
            remote_msg_id: Some("r-live".to_owned()),
            txn_id: None,
            sender_remote_id: "peer-1".to_owned(),
            is_own: false,
            sent_at: 1_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("stays visible during incremental vacuum".to_owned()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("seed live message");

    // Step 1: Grow and purge once, then run initial reclaim to switch to `auto_vacuum = INCREMENTAL`.
    for idx in 0..100 {
        store
            .append_event(NewEvent {
                account_id: account_id.clone(),
                chat_id: Some(chat_id.clone()),
                kind: "ballast".to_owned(),
                payload: json!({ "pad": "x".repeat(4_096), "idx": idx }),
            })
            .await
            .expect("append ballast");
    }
    store.purge_event_log().await.expect("purge 1");
    let first = store
        .reclaim_space_with(1, u64::MAX)
        .await
        .expect("initial reclaim");
    assert!(matches!(first, ReclaimOutcome::Vacuumed { .. }));

    // Step 2: Create fresh freelist pages so the next reclaim executes `PRAGMA incremental_vacuum`.
    for idx in 0..300 {
        store
            .append_event(NewEvent {
                account_id: account_id.clone(),
                chat_id: Some(chat_id.clone()),
                kind: "ballast".to_owned(),
                payload: json!({ "pad": "y".repeat(4_096), "idx": idx }),
            })
            .await
            .expect("append ballast 2");
    }
    store.purge_event_log().await.expect("purge 2");
    assert!(
        store.freelist_byte_count().await.expect("freelist") > 0,
        "purging events must populate the freelist"
    );

    // Step 3: Run incremental vacuum concurrently with interactive reads.
    let reclaim_store = store.clone();
    let reclaim_task =
        tokio::spawn(async move { reclaim_store.reclaim_space_with(1, u64::MAX).await });

    let reader_store = store.clone();
    let reader_chat = chat_id.clone();
    let reader_task = tokio::spawn(async move {
        for _ in 0..25 {
            let (chats, page) = tokio::try_join!(
                reader_store.list_room_list_chats(50),
                reader_store.page_messages(&reader_chat, None, 50),
            )?;
            assert_eq!(chats.len(), 1);
            assert_eq!(page.len(), 1);
            assert_eq!(page[0].message_id, "live-msg");
        }
        Ok::<(), alloy_store::StoreError>(())
    });

    let (reclaim_res, reader_res) = tokio::join!(reclaim_task, reader_task);
    let outcome = reclaim_res
        .expect("reclaim join")
        .expect("incremental vacuum succeeded");
    assert!(
        matches!(outcome, ReclaimOutcome::Vacuumed { .. }),
        "expected incremental vacuum outcome, got {outcome:?}"
    );
    reader_res
        .expect("reader join")
        .expect("concurrent reads succeeded");
}

#[tokio::test]
async fn concurrent_reads_succeed_during_batch_ingest_writes() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("batch-concurrent.db");
    let store = Store::open(&path, KEY).expect("open");
    let (account_id, chat_id) = seed_chat(&store).await;

    let writer_store = store.clone();
    let writer_account = account_id.clone();
    let writer = tokio::spawn(async move {
        for batch_idx in 0..6 {
            let items = (0..50)
                .map(|i| BatchMessageItem {
                    remote_chat_id: "remote-chat-1".to_owned(),
                    remote_msg_id: format!("b{batch_idx}-m{i}"),
                    txn_id: None,
                    sender_remote_id: "peer-1".to_owned(),
                    is_own: false,
                    sent_at: (batch_idx * 100 + i) as i64,
                    edited_at: None,
                    kind: MessageKind::Text,
                    body: Some(format!("concurrent payload batch {batch_idx} item {i}")),
                    formatted: None,
                    reply_to_remote_msg_id: None,
                    media: None,
                    sender: None,
                    pinned: false,
                })
                .collect();
            writer_store
                .ingest_messages_batch(BatchMessageIngest {
                    account_id: writer_account.clone(),
                    items,
                    count_unread: true,
                    network_pins: false,
                })
                .await
                .expect("ingest batch");
        }
    });

    let mut readers = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let store = store.clone();
        let chat_id = chat_id.clone();
        readers.spawn(async move {
            for _ in 0..10 {
                let chats = store.list_room_list_chats(50).await?;
                assert_eq!(chats.len(), 1);
                let _page = store.page_messages(&chat_id, None, 25).await?;
                let _hits = store.search_messages("concurrent", None, 20).await?;
            }
            Ok::<(), alloy_store::StoreError>(())
        });
    }

    writer.await.expect("writer join");
    while let Some(res) = readers.join_next().await {
        res.expect("reader join").expect("reader ok");
    }

    let final_page = store
        .page_messages(&chat_id, None, 500)
        .await
        .expect("final");
    assert_eq!(final_page.len(), 300);
}

#[tokio::test]
async fn in_memory_store_supports_all_read_and_write_workflows() {
    let store = Store::open_in_memory(KEY).expect("open in-memory");
    assert_eq!(
        store.schema_version().await.expect("schema version"),
        CURRENT_SCHEMA_VERSION
    );

    let (account_id, chat_id) = seed_chat(&store).await;
    assert_eq!(
        store
            .get_account(&account_id)
            .await
            .expect("get account")
            .expect("exists")
            .account_id,
        account_id
    );
    assert_eq!(store.list_accounts().await.expect("list accounts").len(), 1);
    assert!(
        store
            .find_account_by_remote(Network::Telegram, "self-1")
            .await
            .expect("find account")
            .is_some()
    );

    store
        .put_secret(&account_id, b"top-secret")
        .await
        .expect("put secret");
    assert_eq!(
        store.get_secret(&account_id).await.expect("get secret"),
        Some(b"top-secret".to_vec())
    );

    store
        .put_history_capabilities(
            &account_id,
            HistoryCapabilities {
                pin_backup: true,
                enrolled: true,
            },
        )
        .await
        .expect("put history caps");
    assert_eq!(
        store
            .get_history_capabilities(&account_id)
            .await
            .expect("get history caps"),
        HistoryCapabilities {
            pin_backup: true,
            enrolled: true,
        }
    );

    store
        .set_sync_cursor(&account_id, "dialogs", "cur-1")
        .await
        .expect("set cursor");
    assert_eq!(
        store
            .get_sync_cursor(&account_id, "dialogs")
            .await
            .expect("get cursor")
            .as_deref(),
        Some("cur-1")
    );

    store
        .update_chat_flags(
            &chat_id,
            ChatFlagsUpdate {
                is_pinned: Some(true),
                tags: Some(vec!["work".to_owned()]),
                ..ChatFlagsUpdate::default()
            },
        )
        .await
        .expect("update flags");
    assert_eq!(
        store.pinned_chats(&account_id).await.expect("pinned").len(),
        1
    );
    assert_eq!(store.list_tagged_chats().await.expect("tagged").len(), 1);
    assert_eq!(
        store.list_mirror_chats().await.expect("mirror chats").len(),
        1
    );
    assert_eq!(
        store
            .list_room_list_chats(20)
            .await
            .expect("room list")
            .len(),
        1
    );
    assert!(
        store
            .find_chat(&account_id, "remote-chat-1")
            .await
            .expect("find chat")
            .is_some()
    );

    let media_id = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.clone(),
            remote_ref: "m-ref".to_owned(),
            mime: Some("image/jpeg".to_owned()),
            size_bytes: Some(512),
            width: Some(100),
            height: Some(100),
            duration_ms: None,
            file_name: Some("photo.jpg".to_owned()),
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("insert media");
    store
        .set_media_local_path(
            &media_id,
            Some("/cache/photo.jpg".to_owned()),
            Some("abc".to_owned()),
            Some(1_000),
        )
        .await
        .expect("set local path");
    assert!(
        store
            .get_media(&media_id)
            .await
            .expect("get media")
            .is_some()
    );
    assert_eq!(store.cached_media().await.expect("cached media").len(), 1);
    assert_eq!(
        store
            .media_ids_for_account(&account_id)
            .await
            .expect("media ids")
            .len(),
        1
    );
    assert!(!store.is_avatar_media(&media_id).await.expect("is avatar"));

    let msg = store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: None,
            remote_msg_id: Some("rm-1".to_owned()),
            txn_id: Some("txn-1".to_owned()),
            sender_remote_id: "peer-1".to_owned(),
            is_own: false,
            sent_at: 2_000,
            edited_at: None,
            kind: MessageKind::Image,
            body: Some("in-memory needle".to_owned()),
            formatted: None,
            reply_to_message_id: None,
            media_id: Some(media_id),
            send_state: None,
            extra: None,
        })
        .await
        .expect("upsert message");
    store
        .set_message_pinned(&msg.message_id, true)
        .await
        .expect("pin message");
    store
        .set_reaction(&msg.message_id, "peer-1", "+", 2_100)
        .await
        .expect("set reaction");

    assert!(
        store
            .get_message(&msg.message_id)
            .await
            .expect("get message")
            .is_some()
    );
    assert!(
        store
            .find_message_by_remote(&chat_id, "rm-1")
            .await
            .expect("find remote")
            .is_some()
    );
    assert!(
        store
            .find_message_by_txn("txn-1")
            .await
            .expect("find txn")
            .is_some()
    );
    assert_eq!(
        store
            .messages_by_ids(std::slice::from_ref(&msg.message_id))
            .await
            .expect("messages by ids")
            .len(),
        1
    );
    assert_eq!(
        store
            .page_messages(&chat_id, None, 10)
            .await
            .expect("page")
            .len(),
        1
    );
    assert_eq!(
        store
            .search_messages("needle", None, 10)
            .await
            .expect("search")
            .len(),
        1
    );
    assert_eq!(
        store
            .search_messages_in_chat(&chat_id, "needle", 10)
            .await
            .expect("search in chat")
            .len(),
        1
    );
    assert_eq!(
        store
            .pinned_messages(&chat_id)
            .await
            .expect("pinned messages")
            .len(),
        1
    );
    assert_eq!(
        store
            .list_reactions(std::slice::from_ref(&msg.message_id))
            .await
            .expect("reactions")
            .len(),
        1
    );
    assert_eq!(
        store
            .room_media(&chat_id, RoomMediaQuery::Media, None, 10)
            .await
            .expect("room media")
            .len(),
        1
    );
    assert_eq!(
        store
            .list_mirror_messages(10)
            .await
            .expect("mirror messages")
            .len(),
        1
    );

    store
        .upsert_participant(&chat_id, "peer-1", Some("Bob".to_owned()), None, None, None)
        .await
        .expect("upsert participant");
    assert_eq!(
        store
            .list_participants(&chat_id)
            .await
            .expect("list participants")
            .len(),
        1
    );
    assert!(
        store
            .get_participant(&chat_id, "peer-1")
            .await
            .expect("get participant")
            .is_some()
    );

    store
        .set_read_marker(&chat_id, "peer-1", &msg.message_id, 2_200)
        .await
        .expect("set read marker");
    assert_eq!(
        store
            .list_read_markers(&chat_id)
            .await
            .expect("list read markers")
            .len(),
        1
    );
    assert_eq!(
        store
            .list_all_read_markers()
            .await
            .expect("list all read markers")
            .len(),
        1
    );

    store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("outbox-1".to_owned()),
            account_id: account_id.clone(),
            chat_id: chat_id.clone(),
            op: OutboxOp::Send,
            payload: json!({ "attachment": { "path": "/tmp/a.bin" } }),
            next_attempt_at: 1_000,
            created_at: 1_000,
        })
        .await
        .expect("enqueue outbox");
    assert_eq!(
        store
            .pending_outbox_for_chat(&chat_id)
            .await
            .expect("pending outbox")
            .len(),
        1
    );
    assert_eq!(
        store
            .pending_attachment_paths()
            .await
            .expect("pending attachments"),
        vec!["/tmp/a.bin".to_owned()]
    );

    let seq = store
        .append_event(NewEvent {
            account_id,
            chat_id: Some(chat_id),
            kind: "test.event".to_owned(),
            payload: json!({ "ok": true }),
        })
        .await
        .expect("append event");
    assert_eq!(store.latest_event_seq().await.expect("latest seq"), seq);
    assert_eq!(
        store.events_since(0, 10).await.expect("events since").len(),
        1
    );
    let _ = store.freelist_byte_count().await.expect("freelist");
}
