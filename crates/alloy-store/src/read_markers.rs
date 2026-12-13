//! Per-participant read positions.

use rusqlite::OptionalExtension;

use crate::Store;
use crate::error::StoreError;
use crate::model::ReadMarkerRecord;
use crate::rows;

impl Store {
    /// Advance one participant's read position in a chat. Markers only move forward in time: an
    /// out-of-order older update is ignored without an event instead of rewinding the position
    /// the timeline shows.
    pub async fn set_read_marker(
        &self,
        chat_id: &str,
        remote_user_id: &str,
        up_to_message_id: &str,
        read_at: i64,
    ) -> Result<ReadMarkerRecord, StoreError> {
        let chat_id = chat_id.to_owned();
        let remote_user_id = remote_user_id.to_owned();
        let up_to_message_id = up_to_message_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let advanced = tx
                .query_row(
                    "INSERT INTO read_markers
                         (chat_id, remote_user_id, up_to_message_id, read_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (chat_id, remote_user_id) DO UPDATE SET
                         up_to_message_id = excluded.up_to_message_id,
                         read_at = excluded.read_at
                     WHERE excluded.read_at >= read_markers.read_at
                     RETURNING chat_id, remote_user_id, up_to_message_id, read_at",
                    rusqlite::params![&chat_id, &remote_user_id, up_to_message_id, read_at],
                    rows::read_marker,
                )
                .optional()?;
            let record = match advanced {
                Some(record) => record,
                // The stored marker is already newer; report the stored position.
                None => tx.query_row(
                    "SELECT chat_id, remote_user_id, up_to_message_id, read_at
                     FROM read_markers WHERE chat_id = ?1 AND remote_user_id = ?2",
                    rusqlite::params![&chat_id, &remote_user_id],
                    rows::read_marker,
                )?,
            };
            tx.commit()?;
            Ok(record)
        })
        .await
    }

    pub async fn list_read_markers(
        &self,
        chat_id: &str,
    ) -> Result<Vec<ReadMarkerRecord>, StoreError> {
        let chat_id = chat_id.to_owned();
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT chat_id, remote_user_id, up_to_message_id, read_at
                 FROM read_markers
                 WHERE chat_id = ?1
                 ORDER BY read_at DESC, remote_user_id ASC",
            )?;
            let rows = stmt.query_map([chat_id], rows::read_marker)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Every participant's read position, for the opt-in message mirror.
    pub async fn list_all_read_markers(&self) -> Result<Vec<ReadMarkerRecord>, StoreError> {
        self.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT chat_id, remote_user_id, up_to_message_id, read_at
                 FROM read_markers
                 ORDER BY chat_id ASC, read_at DESC, remote_user_id ASC",
            )?;
            let rows = stmt.query_map([], rows::read_marker)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
