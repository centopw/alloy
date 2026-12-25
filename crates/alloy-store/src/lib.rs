//! Local SQLite store for Alloy accounts, chats, messages and the outbound queue.
//!
//! The store owns all persistence and is backend-neutral in spirit: the schema keeps every column
//! to INTEGER/TEXT/BLOB so the same tables can later live on Postgres behind `alloy-gateway`.
//!
//! A single writer connection lives behind a `std::sync::Mutex`, paired with a bounded pool of
//! read-only WAL connections for file-backed databases so interactive reads do not wait on
//! background writes or incremental space reclaim. Async methods move the blocking SQL onto
//! `tokio::task::spawn_blocking`, so callers from the engine actor never block a runtime worker.
//! Connectors hand over opaque secret bytes - sealing happens here, and the connector never
//! touches the database.
//!
//! The store knows nothing about connector crates: `alloy-store` and `alloy-connector` are
//! independent, and the engine maps between them.

mod accounts;
mod batch;
mod chats;
mod crypto;
mod error;
mod events;
mod media;
mod messages;
mod migrate;
mod model;
mod outbox;
mod participants;
mod read_markers;
mod reclaim;
mod rows;
mod stickers;

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OpenFlags};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Maximum number of bound parameters per `IN (...)` batch query, staying safely below SQLite's
/// default parameter limit.
pub(crate) const BATCH_CHUNK_SIZE: usize = 500;

/// Deduplicate an ID slice while preserving first-seen order.
pub(crate) fn dedupe_ids(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut unique = Vec::with_capacity(ids.len());
    for id in ids {
        if seen.insert(id.as_str()) {
            unique.push(id.clone());
        }
    }
    unique
}

pub use batch::DEFAULT_MIRROR_IMPORT_CHUNK_SIZE;
pub use error::StoreError;
pub use migrate::{CURRENT_SCHEMA_VERSION, migrate};
pub use model::{
    AccountRecord, AccountState, ArchiveMediaRepairChat, BatchIngestOutcome, BatchMessageIngest,
    BatchMessageItem, BatchSender, ChatFlagsUpdate, ChatKind, ChatRecord, ChatUpsert, EventRecord,
    HistoryCapabilities, MediaRecord, MessageKind, MessageRecord, MirrorChatImport,
    MirrorImportBatch, MirrorImportOutcome, MirrorMessageImport, MirrorReadMarkerImport, Network,
    NewAccount, NewEvent, NewMedia, NewMessage, NewOutboxItem, NewPackSticker, NewSavedSticker,
    NewStickerPack, OutboxItem, OutboxOp, OutboxState, ParticipantRecord, ReactionRecord,
    ReadMarkerRecord, RoomMediaQuery, SendState, StickerFormat, StickerPackKind, StickerPackRecord,
    StickerRecord,
};
pub use reclaim::{RECLAIM_MIN_FREELIST_BYTES, ReclaimAction, ReclaimOutcome};

/// Number of pooled read-only WAL connections opened for file-backed stores.
const READ_POOL_SIZE: usize = 4;

#[derive(Clone)]
struct ReadPool {
    permits: Arc<Semaphore>,
    conns: Arc<Mutex<Vec<Connection>>>,
}

impl ReadPool {
    fn open(path: &Path, size: usize) -> Result<Self, StoreError> {
        let mut conns = Vec::with_capacity(size);
        for _ in 0..size {
            let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            migrate::configure_reader(&conn)?;
            conns.push(conn);
        }
        Ok(Self {
            permits: Arc::new(Semaphore::new(size)),
            conns: Arc::new(Mutex::new(conns)),
        })
    }
}

/// RAII guard that always returns a checked-out read connection to the pool before releasing its
/// semaphore permit, including on query error, panic unwinding, or caller cancellation.
struct PooledReadConn {
    conn: Option<Connection>,
    conns: Arc<Mutex<Vec<Connection>>>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for PooledReadConn {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            let mut pool = self
                .conns
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pool.push(conn);
        }
        // `_permit` drops after `Drop::drop`, so the connection is back in `conns` before another
        // reader can acquire the permit.
    }
}

/// Shared handle to the local database.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    read_pool: Option<ReadPool>,
    secret_key: [u8; 32],
    query_count: Arc<AtomicU64>,
}

impl Store {
    /// Open (or create) the database at `path`, run the connection PRAGMAs and apply pending
    /// migrations. `secret_key` seals connector session material at rest; a wrong key only fails
    /// on the first `get_secret`, never on open.
    pub fn open(path: impl AsRef<Path>, secret_key: [u8; 32]) -> Result<Self, StoreError> {
        let path = path.as_ref();
        let mut conn = Connection::open(path)?;
        migrate(&mut conn)?;
        let read_pool = ReadPool::open(path, READ_POOL_SIZE)?;
        Ok(Self::from_parts(conn, Some(read_pool), secret_key))
    }

    /// Ephemeral database for tests and the fake connector.
    pub fn open_in_memory(secret_key: [u8; 32]) -> Result<Self, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        migrate(&mut conn)?;
        Ok(Self::from_parts(conn, None, secret_key))
    }

    fn from_parts(conn: Connection, read_pool: Option<ReadPool>, secret_key: [u8; 32]) -> Self {
        Self {
            conn: Arc::new(Mutex::new(conn)),
            read_pool,
            secret_key,
            query_count: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Number of store operations dispatched through the SQLite connection.
    pub fn query_count(&self) -> u64 {
        self.query_count.load(Ordering::Relaxed)
    }

    /// Newest applied schema version.
    pub async fn schema_version(&self) -> Result<u32, StoreError> {
        self.with_read_conn(migrate::current_version).await
    }

    async fn with_conn<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        self.query_count.fetch_add(1, Ordering::Relaxed);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            f(&mut guard)
        })
        .await
        .map_err(|err| StoreError::Blocking(err.to_string()))?
    }

    async fn with_read_conn<T, F>(&self, f: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        self.query_count.fetch_add(1, Ordering::Relaxed);
        let Some(pool) = &self.read_pool else {
            let conn = Arc::clone(&self.conn);
            return tokio::task::spawn_blocking(move || {
                let guard = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                f(&guard)
            })
            .await
            .map_err(|err| StoreError::Blocking(err.to_string()))?;
        };

        let permit = Arc::clone(&pool.permits)
            .acquire_owned()
            .await
            .map_err(|err| StoreError::Blocking(err.to_string()))?;
        let conns = Arc::clone(&pool.conns);
        tokio::task::spawn_blocking(move || {
            let conn = {
                let mut pool = conns
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                pool.pop()
            }
            .ok_or_else(|| StoreError::Blocking("read connection pool exhausted".to_owned()))?;
            let guard = PooledReadConn {
                conn: Some(conn),
                conns,
                _permit: permit,
            };
            f(guard.conn.as_ref().expect("pooled read connection present"))
        })
        .await
        .map_err(|err| StoreError::Blocking(err.to_string()))?
    }
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use tempfile::TempDir;
    use tokio::sync::oneshot;

    use super::{
        AccountState, ChatKind, ChatUpsert, MessageKind, Network, NewAccount, NewMedia, NewMessage,
        READ_POOL_SIZE, Store, StoreError,
    };

    const KEY: [u8; 32] = [7; 32];

    async fn seed_store(store: &Store) -> (String, String, String, String) {
        let account = store
            .insert_account(NewAccount {
                account_id: None,
                network: Network::Telegram,
                remote_user_id: Some("u-self".to_owned()),
                display_name: Some("Self".to_owned()),
                state: AccountState::Active,
            })
            .await
            .expect("insert account");
        let chat_id = store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: account.account_id.clone(),
                remote_chat_id: "chat-1".to_owned(),
                kind: ChatKind::Direct,
                title: Some("General".to_owned()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(1_000),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("upsert chat");
        let media_id = store
            .insert_media(NewMedia {
                catalogue_sticker_id: None,
                account_id: account.account_id.clone(),
                remote_ref: "media-1".to_owned(),
                mime: Some("image/png".to_owned()),
                size_bytes: Some(128),
                width: Some(64),
                height: Some(64),
                duration_ms: None,
                file_name: Some("pic.png".to_owned()),
                thumbnail_ref: None,
                thumbnail_mime: None,
            })
            .await
            .expect("insert media");
        store
            .set_media_local_path(
                &media_id,
                Some("/tmp/pic.png".to_owned()),
                Some("deadbeef".to_owned()),
                Some(1_000),
            )
            .await
            .expect("cache media");
        store
            .upsert_participant(
                &chat_id,
                "u-peer",
                Some("Alice".to_owned()),
                None,
                None,
                Some("member".to_owned()),
            )
            .await
            .expect("upsert participant");
        let message = store
            .upsert_message(NewMessage {
                chat_id: chat_id.clone(),
                message_id: Some("msg-1".to_owned()),
                remote_msg_id: Some("r-1".to_owned()),
                txn_id: None,
                sender_remote_id: "u-peer".to_owned(),
                is_own: false,
                sent_at: 1_000,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("searchable hello world".to_owned()),
                formatted: None,
                reply_to_message_id: None,
                media_id: Some(media_id.clone()),
                send_state: None,
                extra: None,
            })
            .await
            .expect("upsert message");
        (account.account_id, chat_id, message.message_id, media_id)
    }

    #[tokio::test]
    async fn read_pool_configures_read_only_pragmas_and_rejects_writes() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("alloy.db");
        let store = Store::open(&path, KEY).expect("open file store");

        let pool = store
            .read_pool
            .as_ref()
            .expect("file-backed store has a read pool");
        assert_eq!(pool.permits.available_permits(), READ_POOL_SIZE);
        assert_eq!(pool.conns.lock().expect("lock pool").len(), READ_POOL_SIZE);

        let (query_only, busy_timeout): (bool, i64) = store
            .with_read_conn(|conn| {
                let query_only: bool = conn.pragma_query_value(None, "query_only", |r| r.get(0))?;
                let busy_timeout: i64 =
                    conn.pragma_query_value(None, "busy_timeout", |r| r.get(0))?;
                Ok((query_only, busy_timeout))
            })
            .await
            .expect("read pragmas");
        assert!(query_only, "pooled readers must set PRAGMA query_only = ON");
        assert_eq!(
            busy_timeout, 5000,
            "pooled readers must set PRAGMA busy_timeout = 5000"
        );

        let write_attempt = store
            .with_read_conn(|conn| {
                conn.execute(
                    "INSERT INTO accounts (account_id, network, state, created_at, updated_at)
                     VALUES ('a-ro', 'telegram', 'active', 1, 1)",
                    [],
                )?;
                Ok(())
            })
            .await;
        assert!(
            matches!(write_attempt, Err(StoreError::Sqlite(_))),
            "pooled reader must reject writes: {write_attempt:?}"
        );

        let mem = Store::open_in_memory(KEY).expect("open in-memory store");
        assert!(
            mem.read_pool.is_none(),
            "in-memory store routes reads through the single writer connection"
        );
    }

    #[tokio::test]
    async fn reads_complete_without_blocking_while_writer_holds_write_transaction() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("alloy.db");
        let store = Store::open(&path, KEY).expect("open");
        let (_account_id, chat_id, message_id, media_id) = seed_store(&store).await;

        let (tx_started_tx, tx_started_rx) = oneshot::channel::<()>();
        let (tx_release_tx, tx_release_rx) = oneshot::channel::<()>();

        let writer_store = store.clone();
        let writer_chat_id = chat_id.clone();
        let writer = tokio::spawn(async move {
            writer_store
                .with_conn(move |conn| {
                    conn.execute_batch("BEGIN IMMEDIATE")?;
                    conn.execute(
                        "INSERT INTO messages
                             (message_id, chat_id, sender_remote_id, is_own, sent_at, kind, body)
                         VALUES ('msg-uncommitted', ?1, 'u-peer', 0, 2000, 'text', 'in flight')",
                        [&writer_chat_id],
                    )?;
                    let _ = tx_started_tx.send(());
                    let _ = tx_release_rx.blocking_recv();
                    conn.execute_batch("COMMIT")?;
                    Ok(())
                })
                .await
        });

        tx_started_rx.await.expect("writer acquired write lock");

        // While the writer holds both the writer mutex and SQLite's write transaction open,
        // interactive read queries must complete immediately via the read-only pool.
        let timeout = Duration::from_secs(2);
        let (chats, messages, fetched, searched, participants, cached) =
            tokio::time::timeout(timeout, async {
                tokio::try_join!(
                    store.list_room_list_chats(50),
                    store.page_messages(&chat_id, None, 50),
                    store.get_message(&message_id),
                    store.search_messages("searchable", None, 20),
                    store.list_participants(&chat_id),
                    store.cached_media(),
                )
            })
            .await
            .expect("reads must not block on an open write transaction")
            .expect("reads succeed");

        assert_eq!(chats.len(), 1);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].message_id, message_id);
        assert_eq!(fetched.expect("message exists").message_id, message_id);
        assert_eq!(searched.len(), 1);
        assert_eq!(participants.len(), 1);
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].media_id, media_id);

        // Release the writer and verify the committed row becomes visible to subsequent reads.
        tx_release_tx.send(()).expect("release writer");
        writer
            .await
            .expect("writer join")
            .expect("writer commit succeeded");

        let after_commit = store
            .page_messages(&chat_id, None, 50)
            .await
            .expect("page after commit");
        assert_eq!(after_commit.len(), 2);
        assert_eq!(after_commit[0].message_id, "msg-uncommitted");
    }

    #[tokio::test]
    async fn read_connections_are_returned_after_errors_and_bounded_concurrency() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("alloy.db");
        let store = Store::open(&path, KEY).expect("open");
        let (_account_id, chat_id, _message_id, _media_id) = seed_store(&store).await;

        // Trigger far more errors than pool slots; every borrowed connection must be returned.
        for _ in 0..(READ_POOL_SIZE * 4) {
            let err = store
                .with_read_conn(|conn| {
                    let _: i64 =
                        conn.query_row("SELECT * FROM table_that_does_not_exist", [], |r| {
                            r.get(0)
                        })?;
                    Ok(())
                })
                .await;
            assert!(matches!(err, Err(StoreError::Sqlite(_))));
        }

        let pool = store.read_pool.as_ref().expect("read pool");
        assert_eq!(pool.permits.available_permits(), READ_POOL_SIZE);
        assert_eq!(pool.conns.lock().expect("lock pool").len(), READ_POOL_SIZE);

        // Fan out more concurrent reads than pool slots; semaphore bounds checkout cleanly.
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..(READ_POOL_SIZE * 4) {
            let store = store.clone();
            let chat_id = chat_id.clone();
            tasks.spawn(async move {
                let page = store.page_messages(&chat_id, None, 10).await?;
                Ok::<usize, StoreError>(page.len())
            });
        }
        while let Some(res) = tasks.join_next().await {
            assert_eq!(res.expect("task join").expect("read ok"), 1);
        }

        assert_eq!(pool.permits.available_permits(), READ_POOL_SIZE);
        assert_eq!(pool.conns.lock().expect("lock pool").len(), READ_POOL_SIZE);
    }

    #[tokio::test]
    async fn benchmark_read_latency_during_active_background_writes() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("bench.db");
        let store = Store::open(&path, KEY).expect("open");
        let (_account_id, chat_id, _message_id, _media_id) = seed_store(&store).await;

        // Seed enough messages to make timeline and room-list queries realistic.
        for idx in 0..100 {
            store
                .upsert_message(NewMessage {
                    chat_id: chat_id.clone(),
                    message_id: Some(format!("seed-{idx}")),
                    remote_msg_id: Some(format!("r-seed-{idx}")),
                    txn_id: None,
                    sender_remote_id: "u-peer".to_owned(),
                    is_own: false,
                    sent_at: 2_000 + idx,
                    edited_at: None,
                    kind: MessageKind::Text,
                    body: Some(format!("message body {idx}")),
                    formatted: None,
                    reply_to_message_id: None,
                    media_id: None,
                    send_state: None,
                    extra: None,
                })
                .await
                .expect("seed message");
        }

        const ITERATIONS: usize = 8;
        const WRITE_HOLD: Duration = Duration::from_millis(25);

        // Baseline ("before"): reads serialized behind the writer mutex (`with_conn`).
        let mut baseline_latencies = Vec::with_capacity(ITERATIONS);
        for idx in 0..ITERATIONS {
            let (started_tx, started_rx) = oneshot::channel::<()>();
            let writer_store = store.clone();
            let writer_chat = chat_id.clone();
            let writer = tokio::spawn(async move {
                writer_store
                    .with_conn(move |conn| {
                        conn.execute_batch("BEGIN IMMEDIATE")?;
                        conn.execute(
                            "INSERT INTO messages
                                 (message_id, chat_id, sender_remote_id, is_own, sent_at, kind, body)
                             VALUES (?1, ?2, 'u-peer', 0, ?3, 'text', 'bg write')",
                            rusqlite::params![
                                format!("bg-before-{idx}"),
                                &writer_chat,
                                10_000 + idx as i64
                            ],
                        )?;
                        let _ = started_tx.send(());
                        std::thread::sleep(WRITE_HOLD);
                        conn.execute_batch("COMMIT")?;
                        Ok(())
                    })
                    .await
            });
            started_rx.await.expect("writer started");

            let start = Instant::now();
            let read_chat = chat_id.clone();
            let count: usize = store
                .with_conn(move |conn| {
                    let mut stmt = conn.prepare(
                        "SELECT message_id FROM messages
                         WHERE chat_id = ?1
                         ORDER BY sent_at DESC, message_id DESC
                         LIMIT 50",
                    )?;
                    let rows = stmt.query_map([read_chat], |r| r.get::<_, String>(0))?;
                    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.len())
                })
                .await
                .expect("baseline read");
            baseline_latencies.push(start.elapsed());
            assert_eq!(count, 50);
            writer.await.expect("writer join").expect("writer ok");
        }

        // After: reads routed through the bounded read-only pool (`page_messages` + `list_room_list_chats`).
        let mut pooled_latencies = Vec::with_capacity(ITERATIONS);
        for idx in 0..ITERATIONS {
            let (started_tx, started_rx) = oneshot::channel::<()>();
            let writer_store = store.clone();
            let writer_chat = chat_id.clone();
            let writer = tokio::spawn(async move {
                writer_store
                    .with_conn(move |conn| {
                        conn.execute_batch("BEGIN IMMEDIATE")?;
                        conn.execute(
                            "INSERT INTO messages
                                 (message_id, chat_id, sender_remote_id, is_own, sent_at, kind, body)
                             VALUES (?1, ?2, 'u-peer', 0, ?3, 'text', 'bg write')",
                            rusqlite::params![
                                format!("bg-after-{idx}"),
                                &writer_chat,
                                20_000 + idx as i64
                            ],
                        )?;
                        let _ = started_tx.send(());
                        std::thread::sleep(WRITE_HOLD);
                        conn.execute_batch("COMMIT")?;
                        Ok(())
                    })
                    .await
            });
            started_rx.await.expect("writer started");

            let start = Instant::now();
            let (page, chats) = tokio::try_join!(
                store.page_messages(&chat_id, None, 50),
                store.list_room_list_chats(50),
            )
            .expect("pooled reads");
            pooled_latencies.push(start.elapsed());
            assert_eq!(page.len(), 50);
            assert_eq!(chats.len(), 1);
            writer.await.expect("writer join").expect("writer ok");
        }

        let baseline_avg =
            baseline_latencies.iter().sum::<Duration>() / baseline_latencies.len() as u32;
        let pooled_avg = pooled_latencies.iter().sum::<Duration>() / pooled_latencies.len() as u32;
        let speedup = baseline_avg.as_secs_f64() / pooled_avg.as_secs_f64().max(1e-9);
        eprintln!(
            "read-pool benchmark ({ITERATIONS} iters, {WRITE_HOLD:?} write tx): \
             single-mutex avg={baseline_avg:?}, pooled avg={pooled_avg:?}, speedup={speedup:.1}x"
        );
        assert!(
            pooled_avg < baseline_avg / 2,
            "pooled reads ({pooled_avg:?}) should be substantially faster than single-mutex reads ({baseline_avg:?})"
        );
    }
}
