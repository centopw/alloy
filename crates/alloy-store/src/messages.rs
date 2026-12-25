//! Message projection, keyset pagination, reactions and full-text search.

use rusqlite::OptionalExtension;
use uuid::Uuid;

use crate::Store;
use crate::error::StoreError;
use crate::model::{
    ChatRecord, MessageRecord, NewMessage, ReactionRecord, RoomMediaQuery, SendState,
};
use crate::rows;

/// First page of a chat timeline: no cursor, so `idx_messages_chat_sent` supplies the order.
const PAGE_MESSAGES_FIRST_SQL: &str = "SELECT * FROM messages
     WHERE chat_id = ?1
     ORDER BY sent_at DESC, message_id DESC
     LIMIT ?2";

/// Page after a cursor. The bound is written as a range — `sent_at <= ?2 AND (...)` — because a
/// disjunctive `(?2 IS NULL OR ...)` predicate makes SQLite open the chat's index range and walk it
/// row by row from the newest message down to the cursor; the reviewed cost was linear in paging
/// depth (18 ms at 300k messages back, 0.07 ms once the range form seeks on `sent_at <?2`).
/// `idx_messages_chat_sent` is `(chat_id, sent_at DESC, message_id)`, so the tie-break on
/// `message_id` still only sorts the rows that share one `sent_at`.
const PAGE_MESSAGES_AFTER_SQL: &str = "SELECT * FROM messages
     WHERE chat_id = ?1
       AND sent_at <= ?2
       AND (sent_at < ?2 OR message_id < ?3)
     ORDER BY sent_at DESC, message_id DESC
     LIMIT ?4";

/// Newest messages across all chats for the sync mirror. `idx_messages_mirror_time` (migration
/// 0008) is the ordered access path: SQLite walks it and stops at the LIMIT instead of sorting the
/// whole table.
const MIRROR_MESSAGES_SQL: &str = "SELECT * FROM messages
     ORDER BY sent_at DESC, message_id DESC
     LIMIT ?1";

/// First page of a room's media/files/links list. `{filter}` is one of the `ROOM_MEDIA_*_FILTER`
/// predicates, never caller text.
const ROOM_MEDIA_FIRST_SQL: &str = "SELECT * FROM messages
     WHERE chat_id = ?1
       AND deleted_at IS NULL
       AND {filter}
     ORDER BY sent_at DESC, message_id DESC
     LIMIT ?2";

/// Cursor page of the same list. Range form for the same reason as `PAGE_MESSAGES_AFTER_SQL`.
const ROOM_MEDIA_AFTER_SQL: &str = "SELECT * FROM messages
     WHERE chat_id = ?1
       AND deleted_at IS NULL
       AND {filter}
       AND sent_at <= ?2
       AND (sent_at < ?2 OR message_id < ?3)
     ORDER BY sent_at DESC, message_id DESC
     LIMIT ?4";

const ROOM_MEDIA_MEDIA_FILTER: &str = "kind IN ('image', 'video')";
const ROOM_MEDIA_FILES_FILTER: &str = "kind IN ('file', 'audio', 'voice')";
const ROOM_MEDIA_LINKS_FILTER: &str = "(body LIKE '%http://%' OR body LIKE '%https://%')";

impl Store {
    /// Newest messages across every chat, newest first, for the opt-in message mirror.
    ///
    /// The mirror keeps a bounded newest-first window, so it asks for a bounded slice rather
    /// than paging every chat. `limit` is the caller's bound; the store never sizes the result
    /// from a remote value.
    pub async fn list_mirror_messages(&self, limit: u32) -> Result<Vec<MessageRecord>, StoreError> {
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(MIRROR_MESSAGES_SQL)?;
            let rows = stmt.query_map([limit], rows::message)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Insert a message, or update the row it resolves to.
    ///
    /// Identity order: an explicit `message_id`, then `txn_id` (a remote echo carries the same
    /// `txn_id` as the queued local row and therefore updates it in place), then
    /// `(chat_id, remote_msg_id)`.
    pub async fn upsert_message(&self, message: NewMessage) -> Result<MessageRecord, StoreError> {
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let message_id = match find_existing(&tx, &message)? {
                Some(message_id) => {
                    update_message(&tx, &message_id, &message)?;
                    message_id
                }
                None => {
                    let message_id = message
                        .message_id
                        .clone()
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    insert_message(&tx, &message_id, &message)?;
                    message_id
                }
            };
            let record = rows::message_by_id(&tx, &message_id)?;
            tx.commit()?;
            Ok(record)
        })
        .await
    }

    /// Newest-first keyset pagination. `before` is the `(sent_at, message_id)` of the oldest row
    /// already shown; ties on `sent_at` are broken by `message_id` so pages never overlap or skip.
    pub async fn page_messages(
        &self,
        chat_id: &str,
        before: Option<(i64, String)>,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, StoreError> {
        let chat_id = chat_id.to_owned();
        self.with_read_conn(move |conn| match before {
            None => {
                let mut stmt = conn.prepare(PAGE_MESSAGES_FIRST_SQL)?;
                let rows = stmt.query_map(rusqlite::params![chat_id, limit], rows::message)?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            }
            Some((sent_at, message_id)) => {
                let mut stmt = conn.prepare(PAGE_MESSAGES_AFTER_SQL)?;
                let rows = stmt.query_map(
                    rusqlite::params![chat_id, sent_at, message_id, limit],
                    rows::message,
                )?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            }
        })
        .await
    }

    /// Tombstone a message: mark it deleted and drop its searchable content.
    pub async fn mark_deleted(&self, message_id: &str, deleted_at: i64) -> Result<(), StoreError> {
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM messages WHERE message_id = ?1)",
                [&message_id],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::NotFound("message"));
            }

            tx.execute(
                "UPDATE messages
                 SET deleted_at = ?2, body = NULL, formatted = NULL, media_id = NULL
                 WHERE message_id = ?1",
                rusqlite::params![message_id, deleted_at],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// A late receipt can only lower the counters. Count and clamp under the same writer lock.
    pub async fn mark_read_through(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<(), StoreError> {
        let chat_id = chat_id.to_owned();
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let sent_at: i64 = tx.query_row(
                "SELECT sent_at FROM messages WHERE chat_id = ?1 AND message_id = ?2",
                rusqlite::params![chat_id, message_id],
                |row| row.get(0),
            )?;
            let remaining: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages
                 WHERE chat_id = ?1 AND is_own = 0 AND deleted_at IS NULL
                   AND (sent_at, message_id) > (?2, ?3)",
                rusqlite::params![chat_id, sent_at, message_id],
                |row| row.get(0),
            )?;
            tx.execute(
                "UPDATE chats SET unread_count = MIN(unread_count, ?2),
                    mention_count = MIN(mention_count, ?2),
                    is_marked_unread = CASE WHEN ?2 = 0 THEN 0 ELSE is_marked_unread END
                 WHERE chat_id = ?1",
                rusqlite::params![chat_id, remaining],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn set_reaction(
        &self,
        message_id: &str,
        sender_remote_id: &str,
        emoji: &str,
        reacted_at: i64,
    ) -> Result<(), StoreError> {
        let message_id = message_id.to_owned();
        let sender_remote_id = sender_remote_id.to_owned();
        let emoji = emoji.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            message_chat(&tx, &message_id)?;
            tx.execute(
                "INSERT INTO reactions (message_id, sender_remote_id, emoji, reacted_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (message_id, sender_remote_id, emoji) DO UPDATE SET
                     reacted_at = excluded.reacted_at",
                rusqlite::params![message_id, sender_remote_id, emoji, reacted_at],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Removing a reaction that is not stored is a no-op; no event is emitted.
    pub async fn remove_reaction(
        &self,
        message_id: &str,
        sender_remote_id: &str,
        emoji: &str,
    ) -> Result<(), StoreError> {
        let message_id = message_id.to_owned();
        let sender_remote_id = sender_remote_id.to_owned();
        let emoji = emoji.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM reactions
                 WHERE message_id = ?1 AND sender_remote_id = ?2 AND emoji = ?3",
                rusqlite::params![message_id, sender_remote_id, emoji],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// FTS5 `MATCH` over message bodies, optionally limited to one account.
    pub async fn search_messages(
        &self,
        query: &str,
        account_id: Option<String>,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, StoreError> {
        let Some(match_query) = fts_query(query) else {
            return Ok(Vec::new());
        };
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT m.*
                 FROM messages_fts
                 JOIN messages m ON m.seq = messages_fts.rowid
                 JOIN chats c ON c.chat_id = m.chat_id
                 WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR c.account_id = ?2)
                 ORDER BY m.sent_at DESC, m.message_id DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                rusqlite::params![match_query, account_id, limit],
                rows::message,
            )?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// FTS5 `MATCH` limited to one chat. Same safe query construction as [`Self::search_messages`].
    pub async fn search_messages_in_chat(
        &self,
        chat_id: &str,
        query: &str,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, StoreError> {
        let Some(match_query) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let chat_id = chat_id.to_owned();
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT m.*
                 FROM messages_fts
                 JOIN messages m ON m.seq = messages_fts.rowid
                 WHERE messages_fts MATCH ?1 AND m.chat_id = ?2
                 ORDER BY m.sent_at DESC, m.message_id DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                rusqlite::params![match_query, chat_id, limit],
                rows::message,
            )?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    pub async fn get_message(&self, message_id: &str) -> Result<Option<MessageRecord>, StoreError> {
        let message_id = message_id.to_owned();
        self.with_read_conn(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT * FROM messages WHERE message_id = ?1",
                    [message_id],
                    rows::message,
                )
                .optional()?)
        })
        .await
    }

    pub async fn find_message_by_remote(
        &self,
        chat_id: &str,
        remote_msg_id: &str,
    ) -> Result<Option<MessageRecord>, StoreError> {
        let chat_id = chat_id.to_owned();
        let remote_msg_id = remote_msg_id.to_owned();
        self.with_read_conn(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT * FROM messages WHERE chat_id = ?1 AND remote_msg_id = ?2",
                    rusqlite::params![chat_id, remote_msg_id],
                    rows::message,
                )
                .optional()?)
        })
        .await
    }

    /// The message carrying `remote_msg_id` in a topic of a forum, with the topic that holds it.
    ///
    /// Telegram names a forum's deletes, pins and read markers by the forum id alone, while the
    /// message lives in one of the forum's topics. Channel message ids are unique per channel, so
    /// at most one topic holds it. Returns `None` when `forum_remote_chat_id` has no topics or no
    /// topic holds the message yet.
    pub async fn find_topic_message(
        &self,
        account_id: &str,
        forum_remote_chat_id: &str,
        remote_msg_id: &str,
    ) -> Result<Option<(ChatRecord, MessageRecord)>, StoreError> {
        let account_id = account_id.to_owned();
        let forum_remote_chat_id = forum_remote_chat_id.to_owned();
        let remote_msg_id = remote_msg_id.to_owned();
        self.with_read_conn(move |conn| {
            let found = conn
                .query_row(
                    "SELECT m.* FROM messages m
                     JOIN chats c ON c.chat_id = m.chat_id
                     JOIN chats forum ON forum.account_id = c.account_id
                       AND forum.remote_chat_id = c.parent_remote_chat_id
                     WHERE c.account_id = ?1
                       AND c.parent_remote_chat_id = ?2
                       AND forum.is_forum = 1
                       AND m.remote_msg_id = ?3",
                    rusqlite::params![account_id, forum_remote_chat_id, remote_msg_id],
                    rows::message,
                )
                .optional()?;
            match found {
                Some(message) => {
                    let topic = rows::chat_by_id(conn, &message.chat_id)?;
                    Ok(Some((topic, message)))
                }
                None => Ok(None),
            }
        })
        .await
    }

    pub async fn find_message_by_txn(
        &self,
        txn_id: &str,
    ) -> Result<Option<MessageRecord>, StoreError> {
        let txn_id = txn_id.to_owned();
        self.with_read_conn(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT * FROM messages WHERE txn_id = ?1",
                    [txn_id],
                    rows::message,
                )
                .optional()?)
        })
        .await
    }

    /// Move a message along the send pipeline, optionally attaching the remote id and the
    /// network's timestamp from the send ack. Absent values keep the stored ones.
    pub async fn set_send_state(
        &self,
        message_id: &str,
        state: SendState,
        remote_msg_id: Option<String>,
        sent_at: Option<i64>,
    ) -> Result<(), StoreError> {
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            // The network can echo a sent message before the send ack is applied, storing the same
            // message under its remote id. Attaching that id to the queued row would then break the
            // `(chat_id, remote_msg_id)` uniqueness and mark a delivered message failed. Fold the
            // echoed row into the queued one instead: the queued row keeps the identity the UI and
            // queued replies already refer to, and takes over the network's id and any detail only
            // the echo carried.
            let mut merged = false;
            if let Some(remote) = remote_msg_id.as_deref() {
                let echoed = tx
                    .query_row(
                        "SELECT message_id FROM messages
                          WHERE chat_id = (SELECT chat_id FROM messages WHERE message_id = ?1)
                            AND remote_msg_id = ?2
                            AND message_id <> ?1",
                        rusqlite::params![&message_id, remote],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?;
                if let Some(echoed) = echoed {
                    // The echoed row's own details are read first and the row dropped, because the
                    // remote id must be free before the queued row can take it.
                    let (echoed_sent_at, echoed_body, echoed_formatted, echoed_media): (
                        Option<i64>,
                        Option<String>,
                        Option<String>,
                        Option<String>,
                    ) = tx.query_row(
                        "SELECT sent_at, body, formatted, media_id FROM messages WHERE message_id = ?1",
                        rusqlite::params![&echoed],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )?;
                    tx.execute(
                        "DELETE FROM messages WHERE message_id = ?1",
                        rusqlite::params![&echoed],
                    )?;
                    tx.execute(
                        "UPDATE messages SET
                             send_state = ?2,
                             remote_msg_id = ?3,
                             sent_at = COALESCE(?4, sent_at, ?5),
                             body = COALESCE(NULLIF(body, ''), ?6),
                             formatted = COALESCE(formatted, ?7),
                             media_id = COALESCE(?8, media_id)
                         WHERE message_id = ?1",
                        rusqlite::params![
                            &message_id,
                            state,
                            remote,
                            sent_at,
                            echoed_sent_at,
                            echoed_body,
                            echoed_formatted,
                            echoed_media
                        ],
                    )?;
                    merged = true;
                }
            }
            let updated = if merged {
                // The remote id (and any detail merged from the echo) is already applied above.
                tx.execute(
                    "UPDATE messages SET send_state = ?2 WHERE message_id = ?1",
                    rusqlite::params![&message_id, state],
                )?
            } else {
                tx.execute(
                    "UPDATE messages SET
                         send_state = ?2,
                         remote_msg_id = COALESCE(?3, remote_msg_id),
                         sent_at = COALESCE(?4, sent_at)
                     WHERE message_id = ?1",
                    rusqlite::params![&message_id, state, remote_msg_id, sent_at],
                )?
            };
            if updated == 0 {
                return Err(StoreError::NotFound("message"));
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Take ownership of one send attempt and report whether the message may be sent.
    ///
    /// The state is corrected in the same statement: a row that already carries a remote id has
    /// been accepted by the network (`RetrySend` and the failure path keep that id), so it is set
    /// to `sent` instead of being sent again, and a genuinely unconfirmed row is moved to
    /// `sending`. One statement, so an echo that lands after the caller read the record cannot be
    /// downgraded back to `sending`.
    pub async fn begin_sending_message(&self, message_id: &str) -> Result<bool, StoreError> {
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            conn.query_row(
                "UPDATE messages
                 SET send_state = CASE WHEN remote_msg_id IS NULL THEN 'sending' ELSE 'sent' END
                 WHERE message_id = ?1
                   AND (send_state IS NULL OR send_state NOT IN ('sent', 'delivered', 'read'))
                 RETURNING remote_msg_id",
                [message_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map(|remote| matches!(remote, Some(None)))
            .map_err(StoreError::from)
        })
        .await
    }

    /// Record a send failure on a message the network has not confirmed.
    ///
    /// One statement does the check, the metadata merge and the write, so an echo that confirmed
    /// the message first can never be overwritten with `failed`: a confirmed row changes nothing.
    /// The stored `extra` keeps every key it already had; malformed JSON is an error, not a
    /// rewrite. Returns the chat whose timeline changed, or `None` when nothing was marked.
    pub async fn fail_unconfirmed_message(
        &self,
        message_id: &str,
        error: &str,
    ) -> Result<Option<String>, StoreError> {
        let message_id = message_id.to_owned();
        let error = error.to_owned();
        self.with_conn(move |conn| {
            conn.query_row(
                "UPDATE messages
                 SET send_state = 'failed',
                     extra = json_set(
                         COALESCE(extra, '{}'),
                         '$.send_error', ?2,
                         '$.can_retry', json('true')
                     )
                WHERE message_id = ?1
                   AND remote_msg_id IS NULL
                   AND (send_state IS NULL OR send_state NOT IN ('sent', 'delivered', 'read'))
                 RETURNING chat_id",
                rusqlite::params![message_id, error],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(StoreError::from)
        })
        .await
    }

    /// Replace the editable body of a message. `None` clears the text of a message that lost it
    /// (for example an edited media-only message); the FTS index follows through its trigger.
    pub async fn edit_message_body(
        &self,
        message_id: &str,
        body: Option<String>,
        formatted: Option<String>,
        edited_at: i64,
    ) -> Result<(), StoreError> {
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let updated = tx.execute(
                "UPDATE messages SET body = ?2, formatted = ?3, edited_at = ?4
                 WHERE message_id = ?1",
                rusqlite::params![&message_id, body, formatted, edited_at],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound("message"));
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Pins or unpins a message in its chat. Idempotent; a no-op write still returns the row.
    pub async fn set_message_pinned(
        &self,
        message_id: &str,
        pinned: bool,
    ) -> Result<MessageRecord, StoreError> {
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let updated = tx.execute(
                "UPDATE messages SET is_pinned = ?2 WHERE message_id = ?1",
                rusqlite::params![&message_id, pinned],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound("message"));
            }
            let record = rows::message_by_id(&tx, &message_id)?;
            tx.commit()?;
            Ok(record)
        })
        .await
    }

    /// The pinned messages of one chat, newest first. Deleted messages are not listed.
    pub async fn pinned_messages(&self, chat_id: &str) -> Result<Vec<MessageRecord>, StoreError> {
        let chat_id = chat_id.to_owned();
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT * FROM messages
                 WHERE chat_id = ?1 AND is_pinned = 1 AND deleted_at IS NULL
                 ORDER BY sent_at DESC, message_id DESC",
            )?;
            let rows = stmt.query_map([&chat_id], rows::message)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Hard delete a message that never reached the network (CancelSend). Reactions go with it
    /// through the foreign key; the row is gone rather than tombstoned, so nothing can resolve it
    /// by `message_id`, `txn_id` or `remote_msg_id` afterwards.
    pub async fn delete_local_message(&self, message_id: &str) -> Result<(), StoreError> {
        let message_id = message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            rows::message_by_id(&tx, &message_id)?;
            tx.execute(
                "DELETE FROM messages WHERE message_id = ?1",
                rusqlite::params![&message_id],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Every reaction on the given messages, oldest first. The engine asks for a page's worth of
    /// ids at once instead of one query per message.
    pub async fn list_reactions(
        &self,
        message_ids: &[String],
    ) -> Result<Vec<ReactionRecord>, StoreError> {
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        let message_ids = message_ids.to_vec();
        self.with_read_conn(move |conn| {
            let placeholders = vec!["?"; message_ids.len()].join(", ");
            let mut stmt = conn.prepare(&format!(
                "SELECT message_id, sender_remote_id, emoji, reacted_at
                 FROM reactions
                 WHERE message_id IN ({placeholders})
                 ORDER BY reacted_at ASC, sender_remote_id ASC, emoji ASC"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(message_ids), rows::reaction)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// One page of media, files or links from a chat, newest first. `before` is the
    /// `(sent_at, message_id)` cursor of the last row of the previous page, exactly as
    /// [`Self::page_messages`]; deleted messages never appear.
    pub async fn room_media(
        &self,
        chat_id: &str,
        kind: RoomMediaQuery,
        before: Option<(i64, String)>,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, StoreError> {
        let chat_id = chat_id.to_owned();
        let filter = match kind {
            RoomMediaQuery::Media => ROOM_MEDIA_MEDIA_FILTER,
            RoomMediaQuery::Files => ROOM_MEDIA_FILES_FILTER,
            RoomMediaQuery::Links => ROOM_MEDIA_LINKS_FILTER,
        };
        self.with_read_conn(move |conn| {
            let rows = match before {
                None => {
                    let mut stmt = conn.prepare(&room_media_sql(ROOM_MEDIA_FIRST_SQL, filter))?;
                    let rows = stmt.query_map(rusqlite::params![chat_id, limit], rows::message)?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                }
                Some((sent_at, message_id)) => {
                    let mut stmt = conn.prepare(&room_media_sql(ROOM_MEDIA_AFTER_SQL, filter))?;
                    let rows = stmt.query_map(
                        rusqlite::params![chat_id, sent_at, message_id, limit],
                        rows::message,
                    )?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                }
            };
            Ok(rows)
        })
        .await
    }
}

/// `ROOM_MEDIA_*_SQL` with its kind predicate substituted. `filter` is one of the three
/// `ROOM_MEDIA_*_FILTER` constants, so this never interpolates caller text into SQL.
fn room_media_sql(template: &str, filter: &str) -> String {
    template.replace("{filter}", filter)
}

pub(crate) fn find_existing(
    conn: &rusqlite::Connection,
    message: &NewMessage,
) -> Result<Option<String>, StoreError> {
    if let Some(message_id) = &message.message_id {
        let mut stmt =
            conn.prepare_cached("SELECT message_id FROM messages WHERE message_id = ?1")?;
        let found = stmt.query_row([message_id], |row| row.get(0)).optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }

    if let Some(txn_id) = &message.txn_id {
        let mut stmt = conn.prepare_cached("SELECT message_id FROM messages WHERE txn_id = ?1")?;
        let found = stmt.query_row([txn_id], |row| row.get(0)).optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }

    if let Some(remote_msg_id) = &message.remote_msg_id {
        let mut stmt = conn.prepare_cached(
            "SELECT message_id FROM messages WHERE chat_id = ?1 AND remote_msg_id = ?2",
        )?;
        return Ok(stmt
            .query_row(rusqlite::params![message.chat_id, remote_msg_id], |row| {
                row.get(0)
            })
            .optional()?);
    }

    Ok(None)
}

pub(crate) fn insert_message(
    conn: &rusqlite::Connection,
    message_id: &str,
    message: &NewMessage,
) -> Result<(), StoreError> {
    let extra = extra_text(message.extra.as_ref())?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO messages
             (message_id, chat_id, remote_msg_id, txn_id, sender_remote_id, is_own, sent_at,
              edited_at, kind, body, formatted, reply_to_message_id, media_id, send_state, extra)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?;
    stmt.execute(rusqlite::params![
        message_id,
        message.chat_id,
        message.remote_msg_id,
        message.txn_id,
        message.sender_remote_id,
        message.is_own,
        message.sent_at,
        message.edited_at,
        message.kind,
        message.body,
        message.formatted,
        message.reply_to_message_id,
        message.media_id,
        message.send_state,
        extra,
    ])?;
    Ok(())
}

pub(crate) fn update_message(
    conn: &rusqlite::Connection,
    message_id: &str,
    message: &NewMessage,
) -> Result<(), StoreError> {
    let extra = extra_text(message.extra.as_ref())?;
    let mut stmt = conn.prepare_cached(
        "UPDATE messages SET
             remote_msg_id = COALESCE(?2, remote_msg_id),
             txn_id = COALESCE(?3, txn_id),
             sender_remote_id = ?4,
             is_own = ?5,
             sent_at = ?6,
             edited_at = COALESCE(?7, edited_at),
             kind = CASE WHEN is_own AND media_id IS NOT NULL AND ?12 IS NULL THEN kind ELSE ?8 END,
             body = CASE WHEN is_own AND media_id IS NOT NULL AND ?9 IS NULL
                         THEN COALESCE(NULLIF(?9, ''), body) ELSE ?9 END,
             formatted = ?10,
             reply_to_message_id = COALESCE(?11, reply_to_message_id),
             media_id = CASE WHEN is_own THEN COALESCE(?12, media_id) ELSE ?12 END,
             send_state = COALESCE(?13, send_state),
             extra = COALESCE(?14, extra)
         WHERE message_id = ?1",
    )?;
    stmt.execute(rusqlite::params![
        message_id,
        message.remote_msg_id,
        message.txn_id,
        message.sender_remote_id,
        message.is_own,
        message.sent_at,
        message.edited_at,
        message.kind,
        message.body,
        message.formatted,
        message.reply_to_message_id,
        message.media_id,
        message.send_state,
        extra,
    ])?;
    Ok(())
}

fn extra_text(extra: Option<&serde_json::Value>) -> Result<Option<String>, StoreError> {
    extra
        .map(serde_json::to_string)
        .transpose()
        .map_err(StoreError::from)
}

fn message_chat(conn: &rusqlite::Connection, message_id: &str) -> Result<String, StoreError> {
    conn.query_row(
        "SELECT chat_id FROM messages WHERE message_id = ?1",
        [message_id],
        |row| row.get(0),
    )
    .optional()?
    .ok_or(StoreError::NotFound("message"))
}

/// Turn free text into an FTS5 query that cannot be a syntax error.
///
/// Every whitespace-separated term is wrapped in double quotes with embedded quotes doubled, so
/// `"`, `*`, `(`, `-`, `OR`, `NEAR` and friends only ever match literally instead of being parsed
/// as FTS5 operators. Terms are ANDed by FTS5 itself. An all-whitespace query yields `None`
/// because it has no term to match.
fn fts_query(raw: &str) -> Option<String> {
    let terms = raw
        .split_whitespace()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>();
    if terms.is_empty() {
        return None;
    }
    Some(terms.join(" "))
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;
    use rusqlite::types::ToSql;

    use super::{
        MIRROR_MESSAGES_SQL, PAGE_MESSAGES_AFTER_SQL, PAGE_MESSAGES_FIRST_SQL,
        ROOM_MEDIA_AFTER_SQL, ROOM_MEDIA_FILES_FILTER, ROOM_MEDIA_FIRST_SQL,
        ROOM_MEDIA_LINKS_FILTER, ROOM_MEDIA_MEDIA_FILTER, room_media_sql,
    };
    use crate::migrate::migrate;

    /// The `detail` column of every plan row for `sql`, joined for readable assertion messages.
    fn plan(conn: &Connection, sql: &str, params: &[&dyn ToSql]) -> String {
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("prepare plan");
        let rows = stmt
            .query_map(params, |row| row.get::<_, String>(3))
            .expect("run plan");
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .expect("plan rows")
            .join(" | ")
    }

    fn migrated() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open");
        migrate(&mut conn).expect("migrate");
        conn
    }

    #[test]
    fn paged_timeline_seeks_the_chat_index_at_the_cursor() {
        let conn = migrated();
        let cursor: i64 = 1_000;
        let detail = plan(
            &conn,
            PAGE_MESSAGES_AFTER_SQL,
            &[&"chat", &cursor, &"message", &50u32],
        );
        assert!(
            detail.contains("SEARCH messages USING INDEX idx_messages_chat_sent"),
            "the cursor page must seek the chat+time index, not scan the table: {detail}"
        );
        assert!(
            detail.contains("sent_at<"),
            "the cursor must bound sent_at so the index is entered at the cursor instead of \
             walked from the newest row: {detail}"
        );

        // The predicate this replaced: the `?N IS NULL OR ...` arm leaves SQLite no bound it can
        // seek on, which is why the page cost grew with paging depth. Asserting it here keeps the
        // two forms distinguishable, so the test above cannot pass by accident.
        let legacy = plan(
            &conn,
            "SELECT * FROM messages
             WHERE chat_id = ?1
               AND (?2 IS NULL OR sent_at < ?2 OR (sent_at = ?2 AND message_id < ?3))
             ORDER BY sent_at DESC, message_id DESC
             LIMIT ?4",
            &[&"chat", &cursor, &"message", &50u32],
        );
        assert!(
            !legacy.contains("sent_at<"),
            "the disjunctive cursor must stay unseekable, or this test proves nothing: {legacy}"
        );
    }

    /// Every kind filter keeps the cursor seek. The media list had the same disjunctive cursor as
    /// the timeline, and its result test cannot tell the two predicates apart, so the plan is
    /// pinned here for each filter.
    #[test]
    fn room_media_cursor_seeks_the_chat_index_for_every_kind() {
        let conn = migrated();
        let cursor: i64 = 1_000;
        for filter in [
            ROOM_MEDIA_MEDIA_FILTER,
            ROOM_MEDIA_FILES_FILTER,
            ROOM_MEDIA_LINKS_FILTER,
        ] {
            let detail = plan(
                &conn,
                &room_media_sql(ROOM_MEDIA_AFTER_SQL, filter),
                &[&"chat", &cursor, &"message", &50u32],
            );
            assert!(
                detail.contains("SEARCH messages USING INDEX idx_messages_chat_sent"),
                "{filter}: must seek the chat+time index, not scan the table: {detail}"
            );
            assert!(
                detail.contains("sent_at<"),
                "{filter}: the cursor must bound sent_at: {detail}"
            );
        }

        // The replaced form, per filter, must stay unseekable — otherwise the asserts above prove
        // nothing.
        for filter in [
            ROOM_MEDIA_MEDIA_FILTER,
            ROOM_MEDIA_FILES_FILTER,
            ROOM_MEDIA_LINKS_FILTER,
        ] {
            let legacy = room_media_sql(
                "SELECT * FROM messages
                 WHERE chat_id = ?1
                   AND deleted_at IS NULL
                   AND {filter}
                   AND (?2 IS NULL OR sent_at < ?2 OR (sent_at = ?2 AND message_id < ?3))
                 ORDER BY sent_at DESC, message_id DESC
                 LIMIT ?4",
                filter,
            );
            let detail = plan(&conn, &legacy, &[&"chat", &cursor, &"message", &50u32]);
            assert!(
                !detail.contains("sent_at<"),
                "{filter}: the disjunctive cursor must stay unseekable, or this test proves \
                 nothing: {detail}"
            );
        }
    }

    #[test]
    fn room_media_first_page_reads_the_chat_index_in_order() {
        let conn = migrated();
        for filter in [
            ROOM_MEDIA_MEDIA_FILTER,
            ROOM_MEDIA_FILES_FILTER,
            ROOM_MEDIA_LINKS_FILTER,
        ] {
            let detail = plan(
                &conn,
                &room_media_sql(ROOM_MEDIA_FIRST_SQL, filter),
                &[&"chat", &50u32],
            );
            assert!(
                detail.contains("USING INDEX idx_messages_chat_sent"),
                "{filter}: the first page must come from the chat+time index: {detail}"
            );
        }
    }

    #[test]
    fn first_timeline_page_reads_the_chat_index_in_order() {
        let conn = migrated();
        let detail = plan(&conn, PAGE_MESSAGES_FIRST_SQL, &[&"chat", &50u32]);
        assert!(
            detail.contains("USING INDEX idx_messages_chat_sent"),
            "the first page must come from the chat+time index: {detail}"
        );
    }

    /// PERF-5: the mirror asks for a global newest-first slice, which had no ordered access path
    /// until 0008. The index walk is the whole fix, so it is asserted on the plan — and the
    /// assertion is proven load-bearing by dropping the index and watching the sort come back.
    #[test]
    fn mirror_listing_walks_the_time_index_without_a_sort() {
        let conn = migrated();
        let detail = plan(&conn, MIRROR_MESSAGES_SQL, &[&50_000u32]);
        assert!(
            detail.contains("USING INDEX idx_messages_mirror_time"),
            "the mirror must take its order from the time index: {detail}"
        );
        assert!(
            !detail.contains("TEMP B-TREE"),
            "the mirror must not sort the whole table per call: {detail}"
        );

        conn.execute_batch("DROP INDEX idx_messages_mirror_time")
            .expect("drop the index for the contrast");
        let without = plan(&conn, MIRROR_MESSAGES_SQL, &[&50_000u32]);
        assert!(
            without.contains("TEMP B-TREE FOR ORDER BY"),
            "without the index the planner must fall back to a sort, or this test proves \
             nothing: {without}"
        );
    }
}
