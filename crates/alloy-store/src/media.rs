//! Attachment metadata and the on-disk cache columns.

use std::collections::HashMap;

use rusqlite::OptionalExtension;
use uuid::Uuid;

use crate::error::StoreError;
use crate::model::{ArchiveMediaRepairChat, MediaRecord, NewMedia};
use crate::rows;
use crate::{BATCH_CHUNK_SIZE, Store, dedupe_ids};

impl Store {
    /// Insert a network media reference, or refresh the metadata of the row that already carries
    /// it. Identity is `(account_id, remote_ref)`, so two messages that reference the same file
    /// share one row and one download; the cache columns are never touched by an insert.
    pub async fn insert_media(&self, media: NewMedia) -> Result<String, StoreError> {
        self.with_conn(move |conn| {
            let media_id: String = conn.query_row(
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
                     -- A re-sync that carries no thumbnail keeps the stored reference, so rows
                     -- created before 0007 pick one up on the next sync; the cache columns are
                     -- never touched by an insert.
                     thumbnail_ref = COALESCE(excluded.thumbnail_ref, media.thumbnail_ref),
                     thumbnail_mime = COALESCE(excluded.thumbnail_mime, media.thumbnail_mime)
                 RETURNING media_id",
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
                    media.thumbnail_mime
                ],
                |row| row.get(0),
            )?;
            Ok(media_id)
        })
        .await
    }

    pub async fn get_media(&self, media_id: &str) -> Result<Option<MediaRecord>, StoreError> {
        let media_id = media_id.to_owned();
        self.with_read_conn(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT * FROM media WHERE media_id = ?1",
                    [media_id],
                    rows::media,
                )
                .optional()?)
        })
        .await
    }

    /// The media rows carrying `media_ids`, keyed by `media_id`, in chunked `IN (...)` queries.
    ///
    /// Returns an empty map without acquiring the store connection when `media_ids` is empty.
    /// Duplicate IDs are deduplicated and queries are chunked at 500 IDs to stay below SQLite's
    /// parameter limit. Unknown IDs are simply absent from the map.
    pub async fn media_by_ids(
        &self,
        media_ids: &[String],
    ) -> Result<HashMap<String, MediaRecord>, StoreError> {
        if media_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let media_ids = dedupe_ids(media_ids);
        self.with_read_conn(move |conn| {
            let mut media = HashMap::with_capacity(media_ids.len());
            for chunk in media_ids.chunks(BATCH_CHUNK_SIZE) {
                let placeholders = (1..=chunk.len())
                    .map(|index| format!("?{index}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut stmt = conn.prepare(&format!(
                    "SELECT * FROM media WHERE media_id IN ({placeholders})"
                ))?;
                let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), rows::media)?;
                for row in rows {
                    let record = row?;
                    media.insert(record.media_id.clone(), record);
                }
            }
            Ok(media)
        })
        .await
    }

    /// Every row that has something on disk, ordered by `media_id`. A media row exists for every
    /// message that references a file, downloaded or not, so callers that walk the on-disk cache
    /// must bound the scan to rows whose full file or thumbnail path is set.
    pub async fn cached_media(&self) -> Result<Vec<MediaRecord>, StoreError> {
        self.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT * FROM media
                 WHERE local_path IS NOT NULL OR thumbnail_path IS NOT NULL
                 ORDER BY media_id ASC",
            )?;
            let rows = stmt.query_map([], rows::media)?;
            Ok(rows.collect::<rusqlite::Result<Vec<MediaRecord>>>()?)
        })
        .await
    }

    /// Every media row id of one account, whether or not anything is cached. Archive purge needs
    /// the archived-but-evicted rows that [`Self::cached_media`] cannot see.
    pub async fn media_ids_for_account(&self, account_id: &str) -> Result<Vec<String>, StoreError> {
        let account_id = account_id.to_owned();
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT media_id FROM media WHERE account_id = ?1 ORDER BY media_id ASC",
            )?;
            let rows = stmt.query_map([account_id], local_path)?;
            Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
        })
        .await
    }

    /// Chats of one account whose archived media is still stored behind a plain HTTP(S) reference.
    ///
    /// Rows written before the archive kept its `e2ee:` reference hold the archive CDN URL as
    /// `remote_ref`, so the cached file is the network's ciphertext rather than the attachment.
    /// The repair reads this list, re-applies the affected messages from the network (which
    /// inserts the `e2ee:` row and repoints `messages.media_id`) and never rewrites a row or a
    /// cached file, so this query is read-only.
    ///
    /// Only `e2ee:` chats are listed on purpose: an unencrypted Messenger chat names its
    /// attachments with ordinary HTTPS URLs and those are correct. Avatars never match because
    /// the scan runs through `messages.media_id`, not the avatar columns of any table.
    pub async fn chats_with_plain_e2ee_media(
        &self,
        account_id: &str,
    ) -> Result<Vec<ArchiveMediaRepairChat>, StoreError> {
        let account_id = account_id.to_owned();
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT c.chat_id, c.remote_chat_id, MIN(m.sent_at)
                 FROM chats c
                 JOIN messages m ON m.chat_id = c.chat_id
                 JOIN media md ON md.media_id = m.media_id
                 WHERE c.account_id = ?1
                   AND c.remote_chat_id LIKE 'e2ee:%'
                   AND (md.remote_ref LIKE 'https://%' OR md.remote_ref LIKE 'http://%')
                 GROUP BY c.chat_id, c.remote_chat_id
                 ORDER BY COALESCE(c.last_activity_at, 0) DESC, c.chat_id ASC",
            )?;
            let rows = stmt.query_map([account_id], |row| {
                Ok(ArchiveMediaRepairChat {
                    chat_id: row.get(0)?,
                    remote_chat_id: row.get(1)?,
                    oldest_sent_at: row.get(2)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Whether any account, chat or participant names `media_id` as its avatar.
    ///
    /// The archive writer decides scope here rather than from a set it scanned earlier: a first
    /// sync names avatars while the first-enable backfill is still running, so any snapshot can be
    /// older than the reference that makes an id an avatar. One three-table lookup per archived
    /// file is the price of that rule (there is no index on `avatar_media_id`, and adding one
    /// means a migration); nothing is archived that a profile picture points at.
    pub async fn is_avatar_media(&self, media_id: &str) -> Result<bool, StoreError> {
        let media_id = media_id.to_owned();
        self.with_read_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE avatar_media_id = ?1)
                     OR EXISTS(SELECT 1 FROM chats WHERE avatar_media_id = ?1)
                     OR EXISTS(SELECT 1 FROM participants WHERE avatar_media_id = ?1)",
                [media_id],
                |row| row.get(0),
            )?)
        })
        .await
    }

    /// Record where a fetched file lives. The three columns describe the cache entry together, so
    /// they are written together: `None` clears the field (a re-fetch sets all three again).
    pub async fn set_media_local_path(
        &self,
        media_id: &str,
        local_path: Option<String>,
        sha256: Option<String>,
        fetched_at: Option<i64>,
    ) -> Result<MediaRecord, StoreError> {
        let media_id = media_id.to_owned();
        self.with_conn(move |conn| {
            let updated = conn.execute(
                "UPDATE media
                 SET local_path = ?2, sha256 = ?3, fetched_at = ?4
                 WHERE media_id = ?1",
                rusqlite::params![&media_id, local_path, sha256, fetched_at],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound("media"));
            }
            Ok(conn.query_row(
                "SELECT * FROM media WHERE media_id = ?1",
                [&media_id],
                rows::media,
            )?)
        })
        .await
    }

    /// Record where a cached thumbnail lives. The thumbnail columns are independent of the full
    /// file's: `None` clears only `thumbnail_path`, and `sha256`/`local_path`/`fetched_at` are
    /// never touched.
    pub async fn set_media_thumbnail_path(
        &self,
        media_id: &str,
        thumbnail_path: Option<String>,
        thumbnail_mime: Option<String>,
    ) -> Result<MediaRecord, StoreError> {
        let media_id = media_id.to_owned();
        self.with_conn(move |conn| {
            let updated = conn.execute(
                "UPDATE media
                 SET thumbnail_path = ?2, thumbnail_mime = COALESCE(?3, thumbnail_mime)
                 WHERE media_id = ?1",
                rusqlite::params![&media_id, thumbnail_path, thumbnail_mime],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound("media"));
            }
            Ok(conn.query_row(
                "SELECT * FROM media WHERE media_id = ?1",
                [&media_id],
                rows::media,
            )?)
        })
        .await
    }

    /// Forget every cached file path (of one account, or all of them) and return the paths that
    /// were set so the caller can delete the files. `sha256` and `fetched_at` describe the file,
    /// so they are cleared with it.
    pub async fn clear_media_local_paths(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<String>, StoreError> {
        let account_id = account_id.map(str::to_owned);
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let paths = {
                let mut stmt = tx.prepare(
                    "SELECT local_path FROM media
                     WHERE local_path IS NOT NULL AND (?1 IS NULL OR account_id = ?1)
                     ORDER BY media_id ASC",
                )?;
                let rows = stmt.query_map(rusqlite::params![&account_id], local_path)?;
                rows.collect::<rusqlite::Result<Vec<String>>>()?
            };
            tx.execute(
                "UPDATE media
                 SET local_path = NULL, sha256 = NULL, fetched_at = NULL
                 WHERE local_path IS NOT NULL AND (?1 IS NULL OR account_id = ?1)",
                rusqlite::params![&account_id],
            )?;
            tx.commit()?;
            Ok(paths)
        })
        .await
    }
}

fn local_path(row: &rusqlite::Row<'_>) -> rusqlite::Result<String> {
    row.get(0)
}
