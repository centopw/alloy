//! Transactional batch ingestion for backfill pages, archive repair, and message mirror imports.
//!
//! Each bulk operation groups its SQLite writes into a single `with_conn` call and a single
//! transaction (or bounded chunks for very large mirrors) using cached prepared statements so
//! startup sync, history scrollback, and device mirror imports avoid per-row WAL commits and
//! writer-mutex churn.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;

use crate::Store;
use crate::error::StoreError;
use crate::messages::{find_existing, insert_message, update_message};
use crate::model::{
    BatchIngestOutcome, BatchMessageIngest, BatchSender, ChatKind, MirrorChatImport,
    MirrorImportBatch, MirrorImportOutcome, MirrorMessageImport, MirrorReadMarkerImport, NewMedia,
    NewMessage, SendState,
};

/// Maximum number of mirrored rows (chats, messages, read markers) committed per SQLite
/// transaction during [`Store::import_mirror_batch`], keeping writer-lock hold time bounded.
pub const DEFAULT_MIRROR_IMPORT_CHUNK_SIZE: usize = 500;

struct ChatBatchState {
    chat_id: String,
    last_message_id: Option<String>,
    last_message_sent_at: Option<i64>,
    pending_preview: Option<(String, i64)>,
    unread_delta: i64,
}

type ParticipantKey = (String, String);
type ParticipantState = (Option<String>, Option<String>, Option<String>);

impl Store {
    /// Ingest a batch of messages in a single `with_conn` call and a single SQLite transaction.
    ///
    /// Preserves exact single-message semantics: placeholder chat creation, media ref upserts,
    /// reply resolution, three-step identity resolution (`message_id`, then `txn_id`, then
    /// `(chat_id, remote_msg_id)`), sender participant upserts, pin authority rules, chat preview
    /// selection (`sent_at >= previous.sent_at`), and unread counter increments.
    pub async fn ingest_messages_batch(
        &self,
        batch: BatchMessageIngest,
    ) -> Result<BatchIngestOutcome, StoreError> {
        if batch.items.is_empty() {
            return Ok(BatchIngestOutcome::default());
        }
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let mut chats: HashMap<String, ChatBatchState> = HashMap::new();
            let mut affected_chat_ids: Vec<String> = Vec::new();
            let mut participants: HashMap<ParticipantKey, Option<ParticipantState>> =
                HashMap::new();

            let messages_processed = batch.items.len();

            for item in batch.items {
                // 1. Ensure chat exists (cached per remote_chat_id within this transaction).
                let chat_id = if let Some(state) = chats.get(&item.remote_chat_id) {
                    state.chat_id.clone()
                } else {
                    let state = ensure_chat_for_batch(
                        &tx,
                        &batch.account_id,
                        &item.remote_chat_id,
                        ChatKind::Group,
                    )?;
                    let id = state.chat_id.clone();
                    affected_chat_ids.push(id.clone());
                    chats.insert(item.remote_chat_id.clone(), state);
                    id
                };

                // 2. Upsert message attachment media ref if present.
                let media_id = match &item.media {
                    Some(media) => Some(upsert_media_cached(&tx, media)?),
                    None => None,
                };

                // 3. Resolve reply target by (chat_id, remote_msg_id).
                let reply_to_message_id = match &item.reply_to_remote_msg_id {
                    Some(remote) => find_message_id_by_remote_cached(&tx, &chat_id, remote)?,
                    None => None,
                };

                // 4. Check existence prior to upsert when unread counting applies.
                let existed = if batch.count_unread && !item.is_own {
                    find_message_id_by_remote_cached(&tx, &chat_id, &item.remote_msg_id)?.is_some()
                } else {
                    false
                };

                // 5. Upsert message preserving exact 3-step identity resolution.
                let new_message = NewMessage {
                    chat_id: chat_id.clone(),
                    message_id: None,
                    remote_msg_id: Some(item.remote_msg_id),
                    txn_id: item.txn_id,
                    sender_remote_id: item.sender_remote_id,
                    is_own: item.is_own,
                    sent_at: item.sent_at,
                    edited_at: item.edited_at,
                    kind: item.kind,
                    body: item.body,
                    formatted: item.formatted,
                    reply_to_message_id,
                    media_id,
                    send_state: Some(SendState::Sent),
                    extra: None,
                };
                let (message_id, was_inserted) = match find_existing(&tx, &new_message)? {
                    Some(existing_id) => {
                        update_message(&tx, &existing_id, &new_message)?;
                        (existing_id, false)
                    }
                    None => {
                        let new_id = Uuid::new_v4().to_string();
                        insert_message(&tx, &new_id, &new_message)?;
                        (new_id, true)
                    }
                };

                // 6. Remember sender (participant + optional avatar media).
                if let Some(sender) = &item.sender {
                    remember_sender_cached(&tx, &chat_id, sender, &mut participants)?;
                }

                // 7. Apply pin authority rules.
                apply_pin_state_cached(
                    &tx,
                    &message_id,
                    item.pinned,
                    batch.network_pins,
                    was_inserted,
                )?;

                // 8. Update in-memory chat preview and unread delta.
                let chat_state = chats
                    .get_mut(&item.remote_chat_id)
                    .expect("chat state inserted above");
                if chat_state.last_message_id.as_deref() == Some(message_id.as_str()) {
                    chat_state.last_message_sent_at = Some(item.sent_at);
                }
                let newest = chat_state
                    .last_message_sent_at
                    .is_none_or(|previous| item.sent_at >= previous);
                if newest {
                    chat_state.last_message_id = Some(message_id.clone());
                    chat_state.last_message_sent_at = Some(item.sent_at);
                    let next_activity = match chat_state.pending_preview {
                        Some((_, prev_activity)) => prev_activity.max(item.sent_at),
                        None => item.sent_at,
                    };
                    chat_state.pending_preview = Some((message_id, next_activity));
                }
                if !existed && batch.count_unread && !item.is_own {
                    chat_state.unread_delta += 1;
                }
            }

            // Flush chat preview metadata and unread increments once per affected chat.
            for state in chats.values() {
                if let Some((ref last_msg_id, last_activity_at)) = state.pending_preview {
                    update_chat_preview_cached(&tx, &state.chat_id, last_msg_id, last_activity_at)?;
                }
                if state.unread_delta > 0 {
                    add_chat_unread_cached(&tx, &state.chat_id, state.unread_delta)?;
                }
            }

            tx.commit()?;
            Ok(BatchIngestOutcome {
                affected_chat_ids,
                messages_processed,
            })
        })
        .await
    }

    /// Import a verified message mirror using bounded batch transactions (default chunk size:
    /// [`DEFAULT_MIRROR_IMPORT_CHUNK_SIZE`]).
    ///
    /// Mirrors whose total row count fits in one chunk commit in a single `with_conn` call and a
    /// single SQLite transaction. Larger mirrors commit in bounded chunks so the writer lock is
    /// never held indefinitely.
    pub async fn import_mirror_batch(
        &self,
        batch: MirrorImportBatch,
    ) -> Result<MirrorImportOutcome, StoreError> {
        self.import_mirror_batch_with_chunk_size(batch, DEFAULT_MIRROR_IMPORT_CHUNK_SIZE)
            .await
    }

    /// Same as [`Self::import_mirror_batch`], with an explicit per-transaction row cap.
    pub async fn import_mirror_batch_with_chunk_size(
        &self,
        batch: MirrorImportBatch,
        chunk_size: usize,
    ) -> Result<MirrorImportOutcome, StoreError> {
        let chunk_size = chunk_size.max(1);
        let marker_count: usize = batch.chats.iter().map(|chat| chat.read_markers.len()).sum();
        let total_rows = batch.chats.len() + batch.messages.len() + marker_count;
        if total_rows == 0 {
            return Ok(MirrorImportOutcome::default());
        }

        // Fast path: everything fits in one transaction and one `with_conn` call.
        if total_rows <= chunk_size {
            return self
                .with_conn(move |conn| {
                    let tx = conn.transaction()?;
                    let mut local_chats: HashMap<String, String> =
                        HashMap::with_capacity(batch.chats.len());
                    let mut affected_chat_ids = Vec::with_capacity(batch.chats.len());
                    let mut seen_chats: HashSet<String> = HashSet::with_capacity(batch.chats.len());

                    for chat in &batch.chats {
                        let chat_id = upsert_mirror_chat_cached(&tx, chat)?;
                        if seen_chats.insert(chat_id.clone()) {
                            affected_chat_ids.push(chat_id.clone());
                        }
                        local_chats.insert(chat.remote_chat_id.clone(), chat_id);
                    }

                    for message in &batch.messages {
                        let Some(chat_id) = local_chats.get(&message.chat_remote_id) else {
                            continue;
                        };
                        upsert_mirror_message_cached(&tx, chat_id, message)?;
                    }

                    for chat in &batch.chats {
                        let Some(chat_id) = local_chats.get(&chat.remote_chat_id) else {
                            continue;
                        };
                        for marker in &chat.read_markers {
                            upsert_read_marker_cached(&tx, chat_id, marker)?;
                        }
                    }

                    tx.commit()?;
                    Ok(MirrorImportOutcome {
                        affected_chat_ids,
                        transactions: 1,
                    })
                })
                .await;
        }

        // Bounded chunked path for large mirrors: release the writer lock between chunks.
        let mut local_chats: HashMap<String, String> = HashMap::with_capacity(batch.chats.len());
        let mut affected_chat_ids: Vec<String> = Vec::with_capacity(batch.chats.len());
        let mut seen_chats: HashSet<String> = HashSet::with_capacity(batch.chats.len());
        let mut transactions = 0usize;

        let mut pending_markers: Vec<(String, MirrorReadMarkerImport)> =
            Vec::with_capacity(marker_count);

        // 1. Commit chats in chunks of `chunk_size`.
        let mut chats_iter = batch.chats.into_iter().peekable();
        while chats_iter.peek().is_some() {
            let chunk: Vec<MirrorChatImport> = chats_iter.by_ref().take(chunk_size).collect();
            let resolved = self
                .with_conn(move |conn| {
                    let tx = conn.transaction()?;
                    let mut out = Vec::with_capacity(chunk.len());
                    for chat in chunk {
                        let chat_id = upsert_mirror_chat_cached(&tx, &chat)?;
                        out.push((chat.remote_chat_id, chat_id, chat.read_markers));
                    }
                    tx.commit()?;
                    Ok(out)
                })
                .await?;
            transactions += 1;
            for (remote_chat_id, chat_id, markers) in resolved {
                if seen_chats.insert(chat_id.clone()) {
                    affected_chat_ids.push(chat_id.clone());
                }
                local_chats.insert(remote_chat_id, chat_id.clone());
                for marker in markers {
                    pending_markers.push((chat_id.clone(), marker));
                }
            }
        }

        // 2. Commit messages in chunks of `chunk_size`.
        let local_chats = Arc::new(local_chats);
        let mut messages_iter = batch.messages.into_iter().peekable();
        while messages_iter.peek().is_some() {
            let chunk: Vec<MirrorMessageImport> = messages_iter.by_ref().take(chunk_size).collect();
            let chat_map = Arc::clone(&local_chats);
            self.with_conn(move |conn| {
                let tx = conn.transaction()?;
                for message in &chunk {
                    let Some(chat_id) = chat_map.get(&message.chat_remote_id) else {
                        continue;
                    };
                    upsert_mirror_message_cached(&tx, chat_id, message)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            transactions += 1;
        }

        // 3. Commit read markers in chunks of `chunk_size`.
        let mut markers_iter = pending_markers.into_iter().peekable();
        while markers_iter.peek().is_some() {
            let chunk: Vec<(String, MirrorReadMarkerImport)> =
                markers_iter.by_ref().take(chunk_size).collect();
            self.with_conn(move |conn| {
                let tx = conn.transaction()?;
                for (chat_id, marker) in &chunk {
                    upsert_read_marker_cached(&tx, chat_id, marker)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            transactions += 1;
        }

        Ok(MirrorImportOutcome {
            affected_chat_ids,
            transactions,
        })
    }
}

fn ensure_chat_for_batch(
    conn: &Connection,
    account_id: &str,
    remote_chat_id: &str,
    kind: ChatKind,
) -> Result<ChatBatchState, StoreError> {
    let mut find_stmt = conn.prepare_cached(
        "SELECT chat_id, last_message_id FROM chats WHERE account_id = ?1 AND remote_chat_id = ?2",
    )?;
    if let Some((chat_id, last_message_id)) = find_stmt
        .query_row(rusqlite::params![account_id, remote_chat_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .optional()?
    {
        let last_message_sent_at = match &last_message_id {
            Some(msg_id) => {
                let mut sent_stmt =
                    conn.prepare_cached("SELECT sent_at FROM messages WHERE message_id = ?1")?;
                sent_stmt
                    .query_row([msg_id], |row| row.get::<_, i64>(0))
                    .optional()?
            }
            None => None,
        };
        return Ok(ChatBatchState {
            chat_id,
            last_message_id,
            last_message_sent_at,
            pending_preview: None,
            unread_delta: 0,
        });
    }

    let chat_id = Uuid::new_v4().to_string();
    let mut insert_stmt = conn.prepare_cached(
        "INSERT INTO chats
             (chat_id, account_id, remote_chat_id, kind, title, avatar_media_id,
              last_message_id, last_activity_at, parent_remote_chat_id, is_forum)
         VALUES (?1, ?2, ?3, ?4, NULL, NULL, NULL, NULL, NULL, 0)
         ON CONFLICT (account_id, remote_chat_id) DO UPDATE SET
             kind = excluded.kind
         RETURNING chat_id",
    )?;
    let chat_id: String = insert_stmt.query_row(
        rusqlite::params![chat_id, account_id, remote_chat_id, kind],
        |row| row.get(0),
    )?;
    Ok(ChatBatchState {
        chat_id,
        last_message_id: None,
        last_message_sent_at: None,
        pending_preview: None,
        unread_delta: 0,
    })
}

fn upsert_media_cached(conn: &Connection, media: &NewMedia) -> Result<String, StoreError> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO media
             (media_id, account_id, remote_ref, mime, size_bytes, width, height,
              duration_ms, file_name, thumbnail_ref, thumbnail_mime)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (account_id, remote_ref) DO UPDATE SET
             mime = COALESCE(excluded.mime, media.mime),
             size_bytes = COALESCE(excluded.size_bytes, media.size_bytes),
             width = COALESCE(excluded.width, media.width),
             height = COALESCE(excluded.height, media.height),
             duration_ms = COALESCE(excluded.duration_ms, media.duration_ms),
             file_name = COALESCE(excluded.file_name, media.file_name),
             thumbnail_ref = COALESCE(excluded.thumbnail_ref, media.thumbnail_ref),
             thumbnail_mime = COALESCE(excluded.thumbnail_mime, media.thumbnail_mime)
         RETURNING media_id",
    )?;
    let media_id: String = stmt.query_row(
        rusqlite::params![
            Uuid::new_v4().to_string(),
            media.account_id,
            media.remote_ref,
            media.mime,
            media.size_bytes,
            media.width,
            media.height,
            media.duration_ms,
            media.file_name,
            media.thumbnail_ref,
            media.thumbnail_mime,
        ],
        |row| row.get(0),
    )?;
    Ok(media_id)
}

fn find_message_id_by_remote_cached(
    conn: &Connection,
    chat_id: &str,
    remote_msg_id: &str,
) -> Result<Option<String>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT message_id FROM messages WHERE chat_id = ?1 AND remote_msg_id = ?2",
    )?;
    Ok(stmt
        .query_row(rusqlite::params![chat_id, remote_msg_id], |row| row.get(0))
        .optional()?)
}

fn remember_sender_cached(
    conn: &Connection,
    chat_id: &str,
    sender: &BatchSender,
    cache: &mut HashMap<ParticipantKey, Option<ParticipantState>>,
) -> Result<(), StoreError> {
    let avatar = match &sender.avatar {
        Some(media) => Some(upsert_media_cached(conn, media)?),
        None => None,
    };

    let key = (chat_id.to_owned(), sender.remote_user_id.clone());
    let known = match cache.get(&key) {
        Some(cached) => cached.clone(),
        None => {
            let mut stmt = conn.prepare_cached(
                "SELECT display_name, avatar_media_id, username
                 FROM participants
                 WHERE chat_id = ?1 AND remote_user_id = ?2",
            )?;
            let loaded = stmt
                .query_row(rusqlite::params![chat_id, sender.remote_user_id], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .optional()?;
            cache.insert(key.clone(), loaded.clone());
            loaded
        }
    };

    if let Some((ref known_name, ref known_avatar, ref known_username)) = known
        && known_name.as_deref() == Some(sender.display_name.as_str())
        && (sender.username.is_none() || known_username == &sender.username)
        && (avatar.is_none() || known_avatar == &avatar)
    {
        return Ok(());
    }

    let mut upsert_stmt = conn.prepare_cached(
        "INSERT INTO participants
             (chat_id, remote_user_id, display_name, avatar_media_id, username)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (chat_id, remote_user_id) DO UPDATE SET
             display_name = COALESCE(excluded.display_name, participants.display_name),
             avatar_media_id =
                 COALESCE(excluded.avatar_media_id, participants.avatar_media_id),
             username = COALESCE(excluded.username, participants.username)",
    )?;
    upsert_stmt.execute(rusqlite::params![
        chat_id,
        sender.remote_user_id,
        sender.display_name,
        avatar,
        sender.username,
    ])?;

    let (_, prev_avatar, prev_username) = known.unwrap_or_default();
    let merged_avatar = avatar.or(prev_avatar);
    let merged_username = sender.username.clone().or(prev_username);
    cache.insert(
        key,
        Some((
            Some(sender.display_name.clone()),
            merged_avatar,
            merged_username,
        )),
    );
    Ok(())
}

fn apply_pin_state_cached(
    conn: &Connection,
    message_id: &str,
    pinned: bool,
    network_pins: bool,
    was_inserted: bool,
) -> Result<(), StoreError> {
    if was_inserted {
        // Newly inserted rows start with `is_pinned = 0`.
        if pinned {
            let mut stmt = conn.prepare_cached(
                "UPDATE messages SET is_pinned = 1 WHERE message_id = ?1 AND is_pinned = 0",
            )?;
            stmt.execute([message_id])?;
        }
        return Ok(());
    }

    if network_pins {
        let mut stmt = conn.prepare_cached(
            "UPDATE messages SET is_pinned = ?2 WHERE message_id = ?1 AND is_pinned != ?2",
        )?;
        stmt.execute(rusqlite::params![message_id, pinned])?;
    } else if pinned {
        let mut stmt = conn.prepare_cached(
            "UPDATE messages SET is_pinned = 1 WHERE message_id = ?1 AND is_pinned = 0",
        )?;
        stmt.execute([message_id])?;
    }
    Ok(())
}

fn update_chat_preview_cached(
    conn: &Connection,
    chat_id: &str,
    last_message_id: &str,
    last_activity_at: i64,
) -> Result<(), StoreError> {
    let mut stmt = conn.prepare_cached(
        "UPDATE chats SET
             last_message_id = ?2,
             last_activity_at = CASE
                 WHEN last_activity_at IS NULL OR ?3 > last_activity_at THEN ?3
                 ELSE last_activity_at
             END
         WHERE chat_id = ?1",
    )?;
    stmt.execute(rusqlite::params![
        chat_id,
        last_message_id,
        last_activity_at
    ])?;
    Ok(())
}

fn add_chat_unread_cached(
    conn: &Connection,
    chat_id: &str,
    unread_delta: i64,
) -> Result<(), StoreError> {
    let mut stmt = conn
        .prepare_cached("UPDATE chats SET unread_count = unread_count + ?2 WHERE chat_id = ?1")?;
    stmt.execute(rusqlite::params![chat_id, unread_delta])?;
    Ok(())
}

fn upsert_mirror_chat_cached(
    conn: &Connection,
    chat: &MirrorChatImport,
) -> Result<String, StoreError> {
    let mut find_stmt = conn.prepare_cached(
        "SELECT chat_id, unread_count, mention_count
         FROM chats
         WHERE account_id = ?1 AND remote_chat_id = ?2",
    )?;
    if let Some((chat_id, unread_count, mention_count)) = find_stmt
        .query_row(
            rusqlite::params![chat.account_id, chat.remote_chat_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
    {
        if unread_count != chat.unread_count || mention_count != chat.mention_count {
            let mut update_stmt = conn.prepare_cached(
                "UPDATE chats SET unread_count = ?2, mention_count = ?3 WHERE chat_id = ?1",
            )?;
            update_stmt.execute(rusqlite::params![
                &chat_id,
                chat.unread_count,
                chat.mention_count
            ])?;
        }
        return Ok(chat_id);
    }

    let chat_id = Uuid::new_v4().to_string();
    let mut insert_stmt = conn.prepare_cached(
        "INSERT INTO chats
             (chat_id, account_id, remote_chat_id, kind, title, avatar_media_id,
              last_message_id, last_activity_at, unread_count, mention_count,
              parent_remote_chat_id, is_forum)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6, ?7, ?8, NULL, 0)",
    )?;
    insert_stmt.execute(rusqlite::params![
        &chat_id,
        chat.account_id,
        chat.remote_chat_id,
        chat.kind,
        chat.title,
        chat.last_activity_at,
        chat.unread_count,
        chat.mention_count,
    ])?;
    Ok(chat_id)
}

fn upsert_mirror_message_cached(
    conn: &Connection,
    chat_id: &str,
    message: &MirrorMessageImport,
) -> Result<(), StoreError> {
    let new_message = NewMessage {
        chat_id: chat_id.to_owned(),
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
    };

    let message_id = match find_existing(conn, &new_message)? {
        Some(existing_id) => {
            update_message(conn, &existing_id, &new_message)?;
            existing_id
        }
        None => {
            insert_message(conn, &message.message_id, &new_message)?;
            message.message_id.clone()
        }
    };

    if let Some(deleted_at) = message.deleted_at {
        let mut stmt = conn.prepare_cached(
            "UPDATE messages
             SET deleted_at = ?2, body = NULL, formatted = NULL, media_id = NULL
             WHERE message_id = ?1 AND deleted_at IS NULL",
        )?;
        stmt.execute(rusqlite::params![message_id, deleted_at])?;
    }
    Ok(())
}

fn upsert_read_marker_cached(
    conn: &Connection,
    chat_id: &str,
    marker: &MirrorReadMarkerImport,
) -> Result<(), StoreError> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO read_markers
             (chat_id, remote_user_id, up_to_message_id, read_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (chat_id, remote_user_id) DO UPDATE SET
             up_to_message_id = excluded.up_to_message_id,
             read_at = excluded.read_at
         WHERE excluded.read_at >= read_markers.read_at",
    )?;
    stmt.execute(rusqlite::params![
        chat_id,
        marker.remote_user_id,
        marker.up_to_message_id,
        marker.read_at,
    ])?;
    Ok(())
}
