//! Durable outbound queue. Rows move pending -> in_flight -> done (or back to pending with a
//! later `next_attempt_at` and one more attempt recorded).

use uuid::Uuid;

use crate::Store;
use crate::error::StoreError;
use crate::model::{NewOutboxItem, OutboxItem, OutboxState};
use crate::rows;

impl Store {
    /// Queue an operation. Returns the `txn_id` shared with the local message placeholder.
    pub async fn enqueue_outbox(&self, item: NewOutboxItem) -> Result<String, StoreError> {
        let txn_id = item.txn_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        self.with_conn(move |conn| {
            let payload = serde_json::to_string(&item.payload)?;
            conn.execute(
                "INSERT INTO outbox
                     (txn_id, account_id, chat_id, op, payload, state, attempts, next_attempt_at,
                      last_error, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, NULL, ?8)",
                rusqlite::params![
                    txn_id,
                    item.account_id,
                    item.chat_id,
                    item.op,
                    payload,
                    OutboxState::Pending,
                    item.next_attempt_at,
                    item.created_at
                ],
            )?;
            Ok(txn_id)
        })
        .await
    }

    /// Atomically claim up to `limit` rows of ONE account that are due at `now`, moving them to
    /// `in_flight`. A claimed row is not returned again until it is failed (which returns it to
    /// `pending`).
    ///
    /// The claim is scoped to `account_id` because each account has its own worker: a worker that
    /// claims a sibling's rows would strand them in `in_flight` whenever this account is stopped
    /// mid-batch, and the sibling would wait for a process restart before sending them.
    pub async fn claim_due_outbox(
        &self,
        account_id: &str,
        now: i64,
        limit: u32,
    ) -> Result<Vec<OutboxItem>, StoreError> {
        let account_id = account_id.to_owned();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            let claimed = {
                let mut stmt = tx.prepare(
                    "UPDATE outbox SET state = 'in_flight'
                     WHERE txn_id IN (
                         SELECT txn_id FROM outbox
                         WHERE account_id = ?1 AND state = 'pending' AND next_attempt_at <= ?2
                         ORDER BY next_attempt_at ASC, created_at ASC
                         LIMIT ?3
                     )
                     RETURNING txn_id, account_id, chat_id, op, payload, state, attempts,
                               next_attempt_at, last_error, created_at",
                )?;
                let mut rows = stmt.query(rusqlite::params![account_id, now, limit])?;
                let mut items = Vec::new();
                while let Some(row) = rows.next()? {
                    items.push(rows::outbox(row)?);
                }
                items
            };
            tx.commit()?;
            Ok(claimed)
        })
        .await
    }

    pub async fn complete_outbox(&self, txn_id: &str) -> Result<(), StoreError> {
        let txn_id = txn_id.to_owned();
        self.with_conn(move |conn| {
            let updated = conn.execute(
                "UPDATE outbox SET state = ?2, last_error = NULL WHERE txn_id = ?1",
                rusqlite::params![txn_id, OutboxState::Done],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound("outbox item"));
            }
            Ok(())
        })
        .await
    }

    /// Record a failed attempt and schedule the retry. `attempts` is incremented by the database.
    pub async fn fail_outbox(
        &self,
        txn_id: &str,
        error: &str,
        next_attempt_at: i64,
    ) -> Result<(), StoreError> {
        let txn_id = txn_id.to_owned();
        let error = error.to_owned();
        self.with_conn(move |conn| {
            let updated = conn.execute(
                "UPDATE outbox
                 SET state = ?2,
                     attempts = attempts + 1,
                     last_error = ?3,
                     next_attempt_at = ?4
                 WHERE txn_id = ?1",
                rusqlite::params![txn_id, OutboxState::Pending, error, next_attempt_at],
            )?;
            if updated == 0 {
                return Err(StoreError::NotFound("outbox item"));
            }
            Ok(())
        })
        .await
    }

    /// The earliest time any pending row of one account is due, if one is waiting.
    ///
    /// Fatal rows are parked at `i64::MAX` and never due, so they do not count.
    pub async fn next_pending_outbox_at(
        &self,
        account_id: &str,
    ) -> Result<Option<i64>, StoreError> {
        let account_id = account_id.to_owned();
        self.with_read_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT MIN(next_attempt_at) FROM outbox
                 WHERE account_id = ?1 AND state = 'pending' AND next_attempt_at < ?2",
                rusqlite::params![account_id, i64::MAX],
                |row| row.get::<_, Option<i64>>(0),
            )?)
        })
        .await
    }

    /// Every unfinished row of one chat, oldest first: what the UI shows next to the messages it
    /// has not managed to send yet. Completed rows are excluded.
    pub async fn pending_outbox_for_chat(
        &self,
        chat_id: &str,
    ) -> Result<Vec<OutboxItem>, StoreError> {
        let chat_id = chat_id.to_owned();
        self.with_read_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT * FROM outbox
                 WHERE chat_id = ?1 AND state <> 'done'
                 ORDER BY created_at ASC, txn_id ASC",
            )?;
            let rows = stmt.query_map([chat_id], rows::outbox)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Attachment paths still referenced by unfinished (`state <> 'done'`) outbox rows.
    ///
    /// The pick cache prunes files no pending send points at; a queued send still holds the path
    /// it will upload, so pruning it early breaks the send. A payload without an attachment, or
    /// one whose attachment has no `path`, contributes nothing.
    pub async fn pending_attachment_paths(&self) -> Result<Vec<String>, StoreError> {
        self.with_read_conn(|conn| {
            let mut stmt = conn.prepare("SELECT payload FROM outbox WHERE state <> 'done'")?;
            let payloads = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut paths = Vec::new();
            for payload in payloads {
                let payload: serde_json::Value = serde_json::from_str(&payload)?;
                if let Some(path) = payload
                    .get("attachment")
                    .and_then(|attachment| attachment.get("path"))
                    .and_then(|path| path.as_str())
                {
                    paths.push(path.to_owned());
                }
            }
            paths.sort();
            paths.dedup();
            Ok(paths)
        })
        .await
    }

    /// Drop a queued operation, used when CancelSend withdraws a message before it was sent. A
    /// row that is already gone is a success: the caller wanted it removed.
    pub async fn delete_outbox(&self, txn_id: &str) -> Result<(), StoreError> {
        let txn_id = txn_id.to_owned();
        self.with_conn(move |conn| {
            conn.execute("DELETE FROM outbox WHERE txn_id = ?1", [txn_id])?;
            Ok(())
        })
        .await
    }

    /// Return rows a previous run claimed but never finished to `pending`, so the outbox worker
    /// retries them after a crash. Returns how many rows moved.
    ///
    /// A requeued send that the network already confirmed is closed by the worker instead of being
    /// sent twice (see `alloy_engine::outbox`), so this stays a plain reset.
    pub async fn reset_in_flight_outbox(&self) -> Result<usize, StoreError> {
        self.requeue_in_flight(None).await
    }

    /// The same recovery for one account alone.
    ///
    /// A worker that (re)starts for one account recovers only that account's rows: a sibling's
    /// worker may be mid-send, and a process-wide pass would hand its in-progress row to a second
    /// sender.
    pub async fn recover_account_in_flight_outbox(
        &self,
        account_id: &str,
    ) -> Result<usize, StoreError> {
        self.requeue_in_flight(Some(account_id)).await
    }

    /// Return the claimed rows in scope to `pending`. `None` covers every account, which is only
    /// safe while no worker is running (engine start, and a refresh that stopped them all).
    async fn requeue_in_flight(&self, account_id: Option<&str>) -> Result<usize, StoreError> {
        let account_id = account_id.map(str::to_owned);
        self.with_conn(move |conn| {
            let reset = conn.execute(
                "UPDATE outbox SET state = ?1
                 WHERE state = ?2 AND (?3 IS NULL OR account_id = ?3)",
                rusqlite::params![
                    OutboxState::Pending,
                    OutboxState::InFlight,
                    account_id.as_deref()
                ],
            )?;
            Ok(reset)
        })
        .await
    }
}
