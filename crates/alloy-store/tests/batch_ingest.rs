//! Equivalence tests, bounded-chunk tests, and file-backed SQLite benchmarks for batch message
//! ingestion and batch message-mirror imports.

use std::collections::BTreeMap;
use std::time::Instant;

use alloy_store::{
    AccountState, BatchMessageIngest, BatchMessageItem, BatchSender, ChatKind, ChatUpsert,
    DEFAULT_MIRROR_IMPORT_CHUNK_SIZE, MessageKind, MirrorChatImport, MirrorImportBatch,
    MirrorMessageImport, MirrorReadMarkerImport, Network, NewAccount, NewMedia, NewMessage,
    SendState, Store,
};
use tempfile::tempdir;

const KEY: [u8; 32] = [42; 32];

async fn seed_account(store: &Store, account_id: &str) {
    store
        .insert_account(NewAccount {
            account_id: Some(account_id.to_owned()),
            network: Network::Telegram,
            remote_user_id: Some("self-1".to_owned()),
            display_name: Some("Self".to_owned()),
            state: AccountState::Active,
        })
        .await
        .expect("insert account");
}

fn sample_media(account_id: &str, remote_ref: &str) -> NewMedia {
    NewMedia {
        catalogue_sticker_id: None,
        account_id: account_id.to_owned(),
        remote_ref: remote_ref.to_owned(),
        mime: Some("image/jpeg".to_owned()),
        size_bytes: Some(2048),
        width: Some(640),
        height: Some(480),
        duration_ms: None,
        file_name: Some(format!("{remote_ref}.jpg")),
        thumbnail_ref: Some(format!("thumb:{remote_ref}")),
        thumbnail_mime: Some("image/webp".to_owned()),
    }
}

/// Replay `BatchMessageIngest` using the original single-row Store APIs so equivalence tests can
/// compare the resulting database state row for row.
async fn apply_sequential(store: &Store, batch: &BatchMessageIngest) -> usize {
    let mut store_calls = 0usize;
    for item in &batch.items {
        let chat = match store
            .find_chat(&batch.account_id, &item.remote_chat_id)
            .await
            .expect("find chat")
        {
            Some(chat) => {
                store_calls += 1;
                chat
            }
            None => {
                let chat_id = store
                    .upsert_chat(ChatUpsert {
                        stickers_as_photos: false,
                        account_id: batch.account_id.clone(),
                        remote_chat_id: item.remote_chat_id.clone(),
                        kind: ChatKind::Group,
                        title: None,
                        avatar_media_id: None,
                        last_message_id: None,
                        last_activity_at: None,
                        parent_remote_chat_id: None,
                        is_forum: false,
                    })
                    .await
                    .expect("upsert placeholder chat");
                store_calls += 3;
                store
                    .get_chat(&chat_id)
                    .await
                    .expect("get chat")
                    .expect("chat exists")
            }
        };

        let media_id = match &item.media {
            Some(media) => {
                store_calls += 1;
                Some(
                    store
                        .insert_media(media.clone())
                        .await
                        .expect("insert media"),
                )
            }
            None => None,
        };

        let reply_to_message_id = match &item.reply_to_remote_msg_id {
            Some(remote) => {
                store_calls += 1;
                store
                    .find_message_by_remote(&chat.chat_id, remote)
                    .await
                    .expect("find reply")
                    .map(|r| r.message_id)
            }
            None => None,
        };

        store_calls += 1;
        let existed = store
            .find_message_by_remote(&chat.chat_id, &item.remote_msg_id)
            .await
            .expect("check existed")
            .is_some();

        store_calls += 1;
        let record = store
            .upsert_message(NewMessage {
                chat_id: chat.chat_id.clone(),
                message_id: None,
                remote_msg_id: Some(item.remote_msg_id.clone()),
                txn_id: item.txn_id.clone(),
                sender_remote_id: item.sender_remote_id.clone(),
                is_own: item.is_own,
                sent_at: item.sent_at,
                edited_at: item.edited_at,
                kind: item.kind,
                body: item.body.clone(),
                formatted: item.formatted.clone(),
                reply_to_message_id,
                media_id,
                send_state: Some(SendState::Sent),
                extra: None,
            })
            .await
            .expect("upsert message");

        if let Some(sender) = &item.sender {
            let avatar = match &sender.avatar {
                Some(media) => {
                    store_calls += 1;
                    Some(
                        store
                            .insert_media(media.clone())
                            .await
                            .expect("insert avatar"),
                    )
                }
                None => None,
            };
            store_calls += 1;
            let known = store
                .get_participant(&chat.chat_id, &sender.remote_user_id)
                .await
                .expect("get participant");
            let unchanged = known.is_some_and(|known| {
                known.display_name.as_deref() == Some(sender.display_name.as_str())
                    && (sender.username.is_none() || known.username == sender.username)
                    && (avatar.is_none() || known.avatar_media_id == avatar)
            });
            if !unchanged {
                store_calls += 1;
                store
                    .upsert_participant(
                        &chat.chat_id,
                        &sender.remote_user_id,
                        Some(sender.display_name.clone()),
                        sender.username.clone(),
                        avatar,
                        None,
                    )
                    .await
                    .expect("upsert participant");
            }
        }

        if batch.network_pins {
            if item.pinned != record.is_pinned {
                store_calls += 1;
                store
                    .set_message_pinned(&record.message_id, item.pinned)
                    .await
                    .expect("set pin");
            }
        } else if item.pinned && !record.is_pinned {
            store_calls += 1;
            store
                .set_message_pinned(&record.message_id, true)
                .await
                .expect("set local pin");
        }

        let previous_preview = match &chat.last_message_id {
            Some(message_id) => {
                store_calls += 1;
                store.get_message(message_id).await.expect("get preview")
            }
            None => None,
        };
        if previous_preview.is_none_or(|previous| item.sent_at >= previous.sent_at) {
            store_calls += 1;
            store
                .update_chat_meta(
                    &chat.chat_id,
                    None,
                    None,
                    Some(record.message_id.clone()),
                    Some(item.sent_at),
                )
                .await
                .expect("update chat meta");
        }

        if !existed && batch.count_unread && !item.is_own {
            store_calls += 1;
            store
                .increment_unread(&chat.chat_id, false)
                .await
                .expect("increment unread");
        }
    }
    store_calls
}

#[derive(Debug, PartialEq)]
struct NormalizedMessage {
    remote_msg_id: Option<String>,
    txn_id: Option<String>,
    sender_remote_id: String,
    is_own: bool,
    sent_at: i64,
    edited_at: Option<i64>,
    deleted_at: Option<i64>,
    kind: MessageKind,
    body: Option<String>,
    formatted: Option<String>,
    reply_to_remote_msg_id: Option<String>,
    media_remote_ref: Option<String>,
    send_state: Option<SendState>,
    is_pinned: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedParticipant {
    username: Option<String>,
    remote_user_id: String,
    display_name: Option<String>,
    avatar_remote_ref: Option<String>,
    role: Option<String>,
}

#[derive(Debug, PartialEq)]
struct NormalizedChatState {
    kind: ChatKind,
    title: Option<String>,
    last_message_remote_id: Option<String>,
    last_activity_at: Option<i64>,
    unread_count: i64,
    mention_count: i64,
    messages: Vec<NormalizedMessage>,
    participants: Vec<NormalizedParticipant>,
}

async fn snapshot_account(
    store: &Store,
    account_id: &str,
) -> BTreeMap<String, NormalizedChatState> {
    let chats = store
        .list_chats(Some(account_id.to_owned()), false, 100)
        .await
        .expect("list chats");
    let mut out = BTreeMap::new();
    for chat in chats {
        let messages = store
            .page_messages(&chat.chat_id, None, 200)
            .await
            .expect("page messages");
        let id_to_remote: BTreeMap<String, Option<String>> = messages
            .iter()
            .map(|m| (m.message_id.clone(), m.remote_msg_id.clone()))
            .collect();

        let last_message_remote_id = chat
            .last_message_id
            .as_ref()
            .and_then(|id| id_to_remote.get(id).cloned().flatten());

        let mut normalized_messages = Vec::with_capacity(messages.len());
        for m in &messages {
            let reply_to_remote_msg_id = m
                .reply_to_message_id
                .as_ref()
                .and_then(|id| id_to_remote.get(id).cloned().flatten());
            let media_remote_ref = match &m.media_id {
                Some(media_id) => store
                    .get_media(media_id)
                    .await
                    .expect("get media")
                    .map(|r| r.remote_ref),
                None => None,
            };
            normalized_messages.push(NormalizedMessage {
                remote_msg_id: m.remote_msg_id.clone(),
                txn_id: m.txn_id.clone(),
                sender_remote_id: m.sender_remote_id.clone(),
                is_own: m.is_own,
                sent_at: m.sent_at,
                edited_at: m.edited_at,
                deleted_at: m.deleted_at,
                kind: m.kind,
                body: m.body.clone(),
                formatted: m.formatted.clone(),
                reply_to_remote_msg_id,
                media_remote_ref,
                send_state: m.send_state,
                is_pinned: m.is_pinned,
            });
        }
        normalized_messages.sort_by(|a, b| {
            a.sent_at
                .cmp(&b.sent_at)
                .then_with(|| a.remote_msg_id.cmp(&b.remote_msg_id))
        });

        let participants_raw = store
            .list_participants(&chat.chat_id)
            .await
            .expect("list participants");
        let mut participants = Vec::with_capacity(participants_raw.len());
        for p in participants_raw {
            let avatar_remote_ref = match &p.avatar_media_id {
                Some(media_id) => store
                    .get_media(media_id)
                    .await
                    .expect("get avatar media")
                    .map(|r| r.remote_ref),
                None => None,
            };
            participants.push(NormalizedParticipant {
                remote_user_id: p.remote_user_id,
                display_name: p.display_name,
                username: p.username,
                avatar_remote_ref,
                role: p.role,
            });
        }

        out.insert(
            chat.remote_chat_id.clone(),
            NormalizedChatState {
                kind: chat.kind,
                title: chat.title,
                last_message_remote_id,
                last_activity_at: chat.last_activity_at,
                unread_count: chat.unread_count,
                mention_count: chat.mention_count,
                messages: normalized_messages,
                participants,
            },
        );
    }
    out
}

async fn seed_preexisting_state(store: &Store, account_id: &str) {
    seed_account(store, account_id).await;
    let chat_id = store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.to_owned(),
            remote_chat_id: "chat-existing".to_owned(),
            kind: ChatKind::Direct,
            title: Some("Alice".to_owned()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(5_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("upsert existing chat");

    // Pre-existing pinned message to test pin authority rules (both network_pins true and false).
    let pinned_msg = store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: None,
            remote_msg_id: Some("rm-pinned".to_owned()),
            txn_id: None,
            sender_remote_id: "u-alice".to_owned(),
            is_own: false,
            sent_at: 2_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("locally pinned".to_owned()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: Some(SendState::Sent),
            extra: None,
        })
        .await
        .expect("insert pinned msg");
    store
        .set_message_pinned(&pinned_msg.message_id, true)
        .await
        .expect("pin preexisting msg");
    store
        .update_chat_meta(
            &chat_id,
            None,
            None,
            Some(pinned_msg.message_id.clone()),
            Some(2_000),
        )
        .await
        .expect("set initial preview");

    // Queued local echo to test txn_id identity resolution.
    store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: None,
            remote_msg_id: None,
            txn_id: Some("txn-local-echo".to_owned()),
            sender_remote_id: "self-1".to_owned(),
            is_own: true,
            sent_at: 2_500,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("queued echo".to_owned()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: Some(SendState::Queued),
            extra: None,
        })
        .await
        .expect("insert queued echo");
}

fn build_complex_batch(
    account_id: &str,
    network_pins: bool,
    count_unread: bool,
) -> BatchMessageIngest {
    BatchMessageIngest {
        account_id: account_id.to_owned(),
        network_pins,
        count_unread,
        items: vec![
            // Updates the pre-existing pinned message with pinned = false.
            BatchMessageItem {
                remote_chat_id: "chat-existing".to_owned(),
                remote_msg_id: "rm-pinned".to_owned(),
                txn_id: None,
                sender_remote_id: "u-alice".to_owned(),
                sender: Some(BatchSender {
                    username: Some("alice_1".to_owned()),
                    remote_user_id: "u-alice".to_owned(),
                    display_name: "Alice".to_owned(),
                    avatar: Some(sample_media(account_id, "avatar-alice")),
                }),
                is_own: false,
                sent_at: 2_000,
                edited_at: Some(2_100),
                kind: MessageKind::Text,
                body: Some("updated pinned text".to_owned()),
                formatted: None,
                reply_to_remote_msg_id: None,
                media: None,
                pinned: false,
            },
            // Reconciles the queued local echo by txn_id.
            BatchMessageItem {
                remote_chat_id: "chat-existing".to_owned(),
                remote_msg_id: "rm-echo-confirmed".to_owned(),
                txn_id: Some("txn-local-echo".to_owned()),
                sender_remote_id: "self-1".to_owned(),
                sender: None,
                is_own: true,
                sent_at: 2_600,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("queued echo".to_owned()),
                formatted: None,
                reply_to_remote_msg_id: Some("rm-pinned".to_owned()),
                media: None,
                pinned: false,
            },
            // Newer message with media and reply to the reconciled echo.
            BatchMessageItem {
                remote_chat_id: "chat-existing".to_owned(),
                remote_msg_id: "rm-3".to_owned(),
                txn_id: None,
                sender_remote_id: "u-alice".to_owned(),
                sender: Some(BatchSender {
                    username: None,
                    remote_user_id: "u-alice".to_owned(),
                    display_name: "Alice Renamed".to_owned(),
                    avatar: None,
                }),
                is_own: false,
                sent_at: 3_000,
                edited_at: None,
                kind: MessageKind::Image,
                body: Some("photo caption".to_owned()),
                formatted: None,
                reply_to_remote_msg_id: Some("rm-echo-confirmed".to_owned()),
                media: Some(sample_media(account_id, "img-1")),
                pinned: true,
            },
            // Tie on sent_at == 3_000: `sent_at >= previous.sent_at` must advance preview to rm-4.
            BatchMessageItem {
                remote_chat_id: "chat-existing".to_owned(),
                remote_msg_id: "rm-4".to_owned(),
                txn_id: None,
                sender_remote_id: "u-bob".to_owned(),
                sender: Some(BatchSender {
                    username: None,
                    remote_user_id: "u-bob".to_owned(),
                    display_name: "Bob".to_owned(),
                    avatar: None,
                }),
                is_own: false,
                sent_at: 3_000,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("tie winner".to_owned()),
                formatted: None,
                reply_to_remote_msg_id: Some("rm-3".to_owned()),
                media: None,
                pinned: false,
            },
            // Older backfill message: must NOT overwrite preview (3_000 > 1_000).
            BatchMessageItem {
                remote_chat_id: "chat-existing".to_owned(),
                remote_msg_id: "rm-old".to_owned(),
                txn_id: None,
                sender_remote_id: "u-bob".to_owned(),
                sender: Some(BatchSender {
                    username: None,
                    remote_user_id: "u-bob".to_owned(),
                    display_name: "Bob".to_owned(),
                    avatar: None,
                }),
                is_own: false,
                sent_at: 1_000,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("older history".to_owned()),
                formatted: None,
                reply_to_remote_msg_id: None,
                media: None,
                pinned: false,
            },
            // Placeholder chat created on the fly.
            BatchMessageItem {
                remote_chat_id: "chat-new".to_owned(),
                remote_msg_id: "nm-1".to_owned(),
                txn_id: None,
                sender_remote_id: "u-carol".to_owned(),
                sender: Some(BatchSender {
                    username: None,
                    remote_user_id: "u-carol".to_owned(),
                    display_name: "Carol".to_owned(),
                    avatar: Some(sample_media(account_id, "avatar-carol")),
                }),
                is_own: false,
                sent_at: 4_000,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("hello new chat".to_owned()),
                formatted: None,
                reply_to_remote_msg_id: None,
                media: None,
                pinned: true,
            },
        ],
    }
}

#[tokio::test]
async fn batch_ingest_matches_sequential_writes_across_pin_and_unread_modes() {
    for (network_pins, count_unread) in [(true, false), (false, false), (true, true), (false, true)]
    {
        let seq_store = Store::open_in_memory(KEY).expect("open sequential store");
        let batch_store = Store::open_in_memory(KEY).expect("open batch store");
        seed_preexisting_state(&seq_store, "acct-1").await;
        seed_preexisting_state(&batch_store, "acct-1").await;

        let batch = build_complex_batch("acct-1", network_pins, count_unread);
        apply_sequential(&seq_store, &batch).await;
        let outcome = batch_store
            .ingest_messages_batch(batch)
            .await
            .expect("batch ingest");

        assert_eq!(outcome.affected_chat_ids.len(), 2);
        assert_eq!(outcome.messages_processed, 6);

        let seq_snap = snapshot_account(&seq_store, "acct-1").await;
        let batch_snap = snapshot_account(&batch_store, "acct-1").await;
        assert_eq!(
            batch_snap, seq_snap,
            "mismatch for network_pins={network_pins}, count_unread={count_unread}"
        );

        // Sanity-check pin authority behavior explicitly.
        let existing_chat = &batch_snap["chat-existing"];
        let pinned_row = existing_chat
            .messages
            .iter()
            .find(|m| m.remote_msg_id.as_deref() == Some("rm-pinned"))
            .expect("rm-pinned exists");
        assert_eq!(
            pinned_row.is_pinned, !network_pins,
            "network_pins={network_pins} must control whether unpinned arrival clears local pin"
        );
        assert_eq!(
            existing_chat.last_message_remote_id.as_deref(),
            Some("rm-4"),
            "preview must follow sent_at >= previous.sent_at"
        );
        // Existing chat started with last_activity_at = 5_000, which is newer than 3_000.
        assert_eq!(existing_chat.last_activity_at, Some(5_000));
        // Only new non-own messages count when count_unread is true: rm-3, rm-4, rm-old = 3.
        assert_eq!(existing_chat.unread_count, if count_unread { 3 } else { 0 });
    }
}

async fn apply_mirror_sequential(store: &Store, batch: &MirrorImportBatch) -> usize {
    let mut tx_count = 0usize;
    let mut local_chats = BTreeMap::new();
    for chat in &batch.chats {
        let chat_id = match store
            .find_chat(&chat.account_id, &chat.remote_chat_id)
            .await
            .expect("find chat")
        {
            Some(existing) => existing.chat_id,
            None => {
                tx_count += 1;
                store
                    .upsert_chat(ChatUpsert {
                        stickers_as_photos: false,
                        account_id: chat.account_id.clone(),
                        remote_chat_id: chat.remote_chat_id.clone(),
                        kind: chat.kind,
                        title: chat.title.clone(),
                        avatar_media_id: None,
                        last_message_id: None,
                        last_activity_at: chat.last_activity_at,
                        parent_remote_chat_id: None,
                        is_forum: false,
                    })
                    .await
                    .expect("upsert mirror chat")
            }
        };
        let stored = store
            .get_chat(&chat_id)
            .await
            .expect("get chat")
            .expect("chat exists");
        if stored.unread_count != chat.unread_count || stored.mention_count != chat.mention_count {
            tx_count += 1;
            store
                .set_unread(&chat_id, chat.unread_count, chat.mention_count)
                .await
                .expect("set unread");
        }
        local_chats.insert(chat.remote_chat_id.clone(), chat_id);
    }

    for message in &batch.messages {
        let Some(chat_id) = local_chats.get(&message.chat_remote_id) else {
            continue;
        };
        tx_count += 1;
        let record = store
            .upsert_message(NewMessage {
                chat_id: chat_id.clone(),
                message_id: Some(message.message_id.clone()),
                remote_msg_id: message.remote_msg_id.clone(),
                txn_id: None,
                sender_remote_id: message.sender_remote_id.clone(),
                is_own: message.is_own,
                sent_at: message.sent_at,
                edited_at: message.edited_at,
                kind: message.kind,
                body: message.body.clone(),
                formatted: message.formatted.clone(),
                reply_to_message_id: message.reply_to_message_id.clone(),
                media_id: None,
                send_state: None,
                extra: None,
            })
            .await
            .expect("upsert mirror msg");
        if let Some(deleted_at) = message.deleted_at
            && record.deleted_at.is_none()
        {
            tx_count += 1;
            store
                .mark_deleted(&record.message_id, deleted_at)
                .await
                .expect("mark deleted");
        }
    }

    for chat in &batch.chats {
        let Some(chat_id) = local_chats.get(&chat.remote_chat_id) else {
            continue;
        };
        for marker in &chat.read_markers {
            tx_count += 1;
            store
                .set_read_marker(
                    chat_id,
                    &marker.remote_user_id,
                    &marker.up_to_message_id,
                    marker.read_at,
                )
                .await
                .expect("set read marker");
        }
    }
    tx_count
}

#[tokio::test]
async fn mirror_import_batch_matches_sequential_and_respects_chunk_cap() {
    let seq_store = Store::open_in_memory(KEY).expect("open seq store");
    let batch_store = Store::open_in_memory(KEY).expect("open batch store");
    let chunked_store = Store::open_in_memory(KEY).expect("open chunked store");

    for store in [&seq_store, &batch_store, &chunked_store] {
        seed_account(store, "acct-1").await;
        // Pre-existing chat whose title must stay untouched while unread_count updates.
        let existing_chat_id = store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: "acct-1".to_owned(),
                remote_chat_id: "r-existing".to_owned(),
                kind: ChatKind::Direct,
                title: Some("Original Local Title".to_owned()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(1_000),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("upsert existing chat");
        // Pre-existing newer read marker that must not be rewound by an older mirrored marker.
        store
            .set_read_marker(&existing_chat_id, "u-1", "msg-new", 9_000)
            .await
            .expect("set newer read marker");
        // Pre-existing tombstoned message whose deleted_at must be preserved.
        store
            .upsert_message(NewMessage {
                chat_id: existing_chat_id.clone(),
                message_id: Some("m-already-deleted".to_owned()),
                remote_msg_id: Some("rm-del".to_owned()),
                txn_id: None,
                sender_remote_id: "u-1".to_owned(),
                is_own: false,
                sent_at: 100,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("gone".to_owned()),
                formatted: None,
                reply_to_message_id: None,
                media_id: None,
                send_state: None,
                extra: None,
            })
            .await
            .expect("insert msg");
        store
            .mark_deleted("m-already-deleted", 500)
            .await
            .expect("mark already deleted");
    }

    let mut messages = vec![
        MirrorMessageImport {
            chat_remote_id: "r-existing".to_owned(),
            message_id: "m-already-deleted".to_owned(),
            remote_msg_id: Some("rm-del".to_owned()),
            sender_remote_id: "u-1".to_owned(),
            is_own: false,
            sent_at: 100,
            edited_at: None,
            deleted_at: Some(999),
            kind: MessageKind::Text,
            body: Some("should stay tombstoned with 500".to_owned()),
            formatted: None,
            reply_to_message_id: None,
        },
        MirrorMessageImport {
            chat_remote_id: "r-unknown".to_owned(),
            message_id: "m-skipped".to_owned(),
            remote_msg_id: Some("rm-skip".to_owned()),
            sender_remote_id: "u-x".to_owned(),
            is_own: false,
            sent_at: 200,
            edited_at: None,
            deleted_at: None,
            kind: MessageKind::Text,
            body: Some("ignored".to_owned()),
            formatted: None,
            reply_to_message_id: None,
        },
    ];
    for i in 0..24 {
        messages.push(MirrorMessageImport {
            chat_remote_id: if i % 2 == 0 {
                "r-existing".to_owned()
            } else {
                "r-new".to_owned()
            },
            message_id: format!("m-{i}"),
            remote_msg_id: Some(format!("rm-{i}")),
            sender_remote_id: "u-1".to_owned(),
            is_own: i % 3 == 0,
            sent_at: 1_000 + i * 10,
            edited_at: None,
            deleted_at: if i == 5 { Some(2_000) } else { None },
            kind: MessageKind::Text,
            body: Some(format!("mirror body {i}")),
            formatted: None,
            reply_to_message_id: None,
        });
    }

    let batch = MirrorImportBatch {
        chats: vec![
            MirrorChatImport {
                account_id: "acct-1".to_owned(),
                remote_chat_id: "r-existing".to_owned(),
                kind: ChatKind::Group,
                title: Some("Mirror Title Ignored".to_owned()),
                last_activity_at: Some(5_000),
                unread_count: 4,
                mention_count: 1,
                read_markers: vec![
                    // Older than stored 9_000: must not rewind.
                    MirrorReadMarkerImport {
                        remote_user_id: "u-1".to_owned(),
                        up_to_message_id: "m-0".to_owned(),
                        read_at: 2_000,
                    },
                    MirrorReadMarkerImport {
                        remote_user_id: "u-2".to_owned(),
                        up_to_message_id: "m-2".to_owned(),
                        read_at: 3_000,
                    },
                ],
            },
            MirrorChatImport {
                account_id: "acct-1".to_owned(),
                remote_chat_id: "r-new".to_owned(),
                kind: ChatKind::Group,
                title: Some("New Mirrored Group".to_owned()),
                last_activity_at: Some(6_000),
                unread_count: 2,
                mention_count: 0,
                read_markers: vec![MirrorReadMarkerImport {
                    remote_user_id: "u-1".to_owned(),
                    up_to_message_id: "m-1".to_owned(),
                    read_at: 4_000,
                }],
            },
        ],
        messages,
    };

    apply_mirror_sequential(&seq_store, &batch).await;
    let single_outcome = batch_store
        .import_mirror_batch(batch.clone())
        .await
        .expect("single-tx mirror import");
    assert_eq!(single_outcome.transactions, 1);
    assert_eq!(single_outcome.affected_chat_ids.len(), 2);

    let chunked_outcome = chunked_store
        .import_mirror_batch_with_chunk_size(batch, 10)
        .await
        .expect("chunked mirror import");
    assert!(
        chunked_outcome.transactions > 1,
        "chunk size 10 over 31 rows must split across multiple bounded transactions"
    );

    let seq_snap = snapshot_account(&seq_store, "acct-1").await;
    let batch_snap = snapshot_account(&batch_store, "acct-1").await;
    let chunked_snap = snapshot_account(&chunked_store, "acct-1").await;
    assert_eq!(batch_snap, seq_snap);
    assert_eq!(chunked_snap, seq_snap);

    // Verify read markers match per (remote_chat_id, remote_user_id), independent of generated UUIDs.
    let markers_snapshot = |store: Store| async move {
        let chats = store
            .list_chats(Some("acct-1".to_owned()), false, 100)
            .await
            .expect("list chats");
        let id_to_remote: BTreeMap<String, String> = chats
            .into_iter()
            .map(|c| (c.chat_id, c.remote_chat_id))
            .collect();
        let mut map = BTreeMap::new();
        for m in store.list_all_read_markers().await.expect("list markers") {
            let remote_chat = id_to_remote[&m.chat_id].clone();
            map.insert(
                (remote_chat, m.remote_user_id),
                (m.up_to_message_id, m.read_at),
            );
        }
        map
    };
    let seq_markers = markers_snapshot(seq_store).await;
    let batch_markers = markers_snapshot(batch_store).await;
    let chunked_markers = markers_snapshot(chunked_store).await;
    assert_eq!(batch_markers, seq_markers);
    assert_eq!(chunked_markers, seq_markers);
}

#[tokio::test]
async fn benchmark_backfill_600_and_mirror_500() {
    let dir = tempdir().expect("tempdir");

    // --- Benchmark 1: 600 backfilled messages (20 chats x 30 messages) ---
    let seq_db = Store::open(dir.path().join("backfill_seq.db"), KEY).expect("open seq db");
    let batch_db = Store::open(dir.path().join("backfill_batch.db"), KEY).expect("open batch db");
    seed_account(&seq_db, "acct-bench").await;
    seed_account(&batch_db, "acct-bench").await;

    let mut pages = Vec::with_capacity(20);
    for chat_idx in 0..20 {
        let remote_chat_id = format!("chat-{chat_idx:02}");
        for store in [&seq_db, &batch_db] {
            store
                .upsert_chat(ChatUpsert {
                    stickers_as_photos: false,
                    account_id: "acct-bench".to_owned(),
                    remote_chat_id: remote_chat_id.clone(),
                    kind: ChatKind::Group,
                    title: Some(format!("Chat {chat_idx}")),
                    avatar_media_id: None,
                    last_message_id: None,
                    last_activity_at: Some(1_000),
                    parent_remote_chat_id: None,
                    is_forum: false,
                })
                .await
                .expect("seed chat");
        }
        let mut items = Vec::with_capacity(30);
        for msg_idx in 0..30 {
            items.push(BatchMessageItem {
                remote_chat_id: remote_chat_id.clone(),
                remote_msg_id: format!("m-{chat_idx}-{msg_idx}"),
                txn_id: None,
                sender_remote_id: format!("u-{}", msg_idx % 5),
                sender: Some(BatchSender {
                    username: None,
                    remote_user_id: format!("u-{}", msg_idx % 5),
                    display_name: format!("User {}", msg_idx % 5),
                    avatar: None,
                }),
                is_own: msg_idx % 4 == 0,
                sent_at: 10_000 + (msg_idx as i64) * 100,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some(format!("Message {msg_idx} in chat {chat_idx}")),
                formatted: None,
                reply_to_remote_msg_id: if msg_idx > 0 && msg_idx % 5 == 0 {
                    Some(format!("m-{chat_idx}-{}", msg_idx - 1))
                } else {
                    None
                },
                media: if msg_idx % 6 == 0 {
                    Some(sample_media(
                        "acct-bench",
                        &format!("ref-{chat_idx}-{msg_idx}"),
                    ))
                } else {
                    None
                },
                pinned: msg_idx == 29,
            });
        }
        pages.push(BatchMessageIngest {
            account_id: "acct-bench".to_owned(),
            network_pins: true,
            count_unread: false,
            items,
        });
    }

    let seq_start = Instant::now();
    let mut seq_calls = 0usize;
    for page in &pages {
        seq_calls += apply_sequential(&seq_db, page).await;
    }
    let seq_elapsed = seq_start.elapsed();

    let batch_start = Instant::now();
    for page in pages {
        batch_db
            .ingest_messages_batch(page)
            .await
            .expect("batch ingest page");
    }
    let batch_elapsed = batch_start.elapsed();

    let backfill_speedup = seq_elapsed.as_secs_f64() / batch_elapsed.as_secs_f64().max(1e-9);
    eprintln!(
        "[bench backfill 600 msgs (20x30)] sequential={seq_elapsed:?} ({seq_calls} store calls) | batch={batch_elapsed:?} (20 transactions) | speedup={backfill_speedup:.2}x"
    );
    assert!(
        batch_elapsed < seq_elapsed,
        "batch backfill ({batch_elapsed:?}) should be faster than sequential ({seq_elapsed:?})"
    );

    // --- Benchmark 2: 500-message mirror import ---
    let mirror_seq_db =
        Store::open(dir.path().join("mirror_seq.db"), KEY).expect("open mirror seq db");
    let mirror_batch_db =
        Store::open(dir.path().join("mirror_batch.db"), KEY).expect("open mirror batch db");
    seed_account(&mirror_seq_db, "acct-mirror").await;
    seed_account(&mirror_batch_db, "acct-mirror").await;

    let mut mirror_chats = Vec::with_capacity(10);
    for c in 0..10 {
        mirror_chats.push(MirrorChatImport {
            account_id: "acct-mirror".to_owned(),
            remote_chat_id: format!("mc-{c}"),
            kind: ChatKind::Group,
            title: Some(format!("Mirrored {c}")),
            last_activity_at: Some(50_000 + c as i64),
            unread_count: c as i64,
            mention_count: 0,
            read_markers: vec![MirrorReadMarkerImport {
                remote_user_id: "u-0".to_owned(),
                up_to_message_id: format!("mm-{c}-49"),
                read_at: 60_000,
            }],
        });
    }
    let mut mirror_messages = Vec::with_capacity(500);
    for i in 0..500 {
        let c = i / 50;
        let idx = i % 50;
        mirror_messages.push(MirrorMessageImport {
            chat_remote_id: format!("mc-{c}"),
            message_id: format!("mm-{c}-{idx}"),
            remote_msg_id: Some(format!("mrm-{c}-{idx}")),
            sender_remote_id: format!("u-{}", idx % 4),
            is_own: idx % 3 == 0,
            sent_at: 20_000 + (i as i64) * 10,
            edited_at: None,
            deleted_at: if idx == 10 { Some(30_000) } else { None },
            kind: MessageKind::Text,
            body: Some(format!("Mirrored text {i}")),
            formatted: None,
            reply_to_message_id: None,
        });
    }
    let mirror_batch = MirrorImportBatch {
        chats: mirror_chats,
        messages: mirror_messages,
    };

    let m_seq_start = Instant::now();
    let m_seq_txs = apply_mirror_sequential(&mirror_seq_db, &mirror_batch).await;
    let m_seq_elapsed = m_seq_start.elapsed();

    let m_batch_start = Instant::now();
    let m_outcome = mirror_batch_db
        .import_mirror_batch(mirror_batch)
        .await
        .expect("import mirror batch");
    let m_batch_elapsed = m_batch_start.elapsed();

    let mirror_speedup = m_seq_elapsed.as_secs_f64() / m_batch_elapsed.as_secs_f64().max(1e-9);
    eprintln!(
        "[bench mirror 500 msgs] sequential={m_seq_elapsed:?} ({m_seq_txs} transactions) | batch={m_batch_elapsed:?} ({} transactions, chunk_cap={DEFAULT_MIRROR_IMPORT_CHUNK_SIZE}) | speedup={mirror_speedup:.2}x",
        m_outcome.transactions
    );
    assert!(m_outcome.transactions <= 3);
    assert!(
        m_batch_elapsed < m_seq_elapsed,
        "batch mirror import ({m_batch_elapsed:?}) should be faster than sequential ({m_seq_elapsed:?})"
    );
}
