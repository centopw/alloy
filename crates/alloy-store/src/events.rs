//! Change feed. Mutations do not append to it (PERF-2: every write doubled as a JSON copy with
//! no production reader); the API and table stay so an explicit producer, such as a future
//! gateway, can still use them.

use rusqlite::Connection;

use crate::Store;
use crate::error::StoreError;
use crate::model::{EventRecord, NewEvent, now_ms};
use crate::rows;

impl Store {
    /// Append one event explicitly, on its own. The repository's mutating methods no longer append
    /// on their own.
    pub async fn append_event(&self, event: NewEvent) -> Result<i64, StoreError> {
        self.with_conn(move |conn| {
            append(
                conn,
                &event.account_id,
                event.chat_id.as_deref(),
                &event.kind,
                event.payload,
                now_ms(),
            )
        })
        .await
    }

    /// Events with `seq` strictly greater than `since`, oldest first.
    pub async fn events_since(
        &self,
        since: i64,
        limit: u32,
    ) -> Result<Vec<EventRecord>, StoreError> {
        self.with_read_conn(move |conn| {
            let mut stmt =
                conn.prepare("SELECT * FROM event_log WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2")?;
            let rows = stmt.query_map(rusqlite::params![since, limit], rows::event)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Delete every change-feed row and return how many were removed.
    ///
    /// Mutations no longer append (PERF-2), and nothing in production reads the feed, so an
    /// existing log is dead weight. This is a one-shot cleanup, irreversible by design: the
    /// space comes back through `reclaim_space`.
    pub async fn purge_event_log(&self) -> Result<u64, StoreError> {
        self.with_conn(|conn| {
            let deleted = conn.execute("DELETE FROM event_log", [])?;
            Ok(deleted as u64)
        })
        .await
    }

    /// Newest `seq` in the change feed, or 0 before the first event. The engine records it when a
    /// projection is built so it can replay only what happened afterwards.
    pub async fn latest_event_seq(&self) -> Result<i64, StoreError> {
        self.with_read_conn(|conn| {
            Ok(
                conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM event_log", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
    }
}

pub(crate) fn append(
    conn: &Connection,
    account_id: &str,
    chat_id: Option<&str>,
    kind: &str,
    payload: serde_json::Value,
    created_at: i64,
) -> Result<i64, StoreError> {
    let payload = serde_json::to_string(&payload)?;
    conn.execute(
        "INSERT INTO event_log (account_id, chat_id, kind, payload, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![account_id, chat_id, kind, payload, created_at],
    )?;
    Ok(conn.last_insert_rowid())
}
