//! Running accounts: one connector, one event actor and one outbox worker per connected account.

use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use alloy_connector::{
    BackfillAnchor, Capabilities, Connector, ConnectorError, ConnectorEvent, RemoteChat,
    SessionBlob,
};
use alloy_protocol::{
    Account as AccountDto, AccountId, ConnectionStatus as ConnectionStatusDto, EngineEvent,
    MediaSource, UserId,
};
use alloy_sidecar::StoredChat;
use alloy_store::{
    AccountRecord, AccountState as StoreAccountState, Network as StoreNetwork, StoreError,
};
use tokio::sync::{Mutex as AsyncMutex, Notify, OwnedMutexGuard, RwLock, mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};

use crate::context::EngineContext;
use crate::convert;
use crate::error::{EngineError, map_connector, map_store};

/// How many chat-list pages a startup sync follows before it gives up on a runaway cursor.
const MAX_SYNC_PAGES: u32 = 50;
/// Chat page size for the startup sync.
const SYNC_PAGE: usize = 100;
/// How many messages one archive-repair page reads.
const REPAIR_PAGE: usize = 30;
/// The `sync_state` scope that records the one-shot archive media repair as finished.
const ARCHIVE_MEDIA_REPAIR_SCOPE: &str = "archive_media_repair_v1";
/// The marker value that records a repair which finished.
const REPAIR_DONE: &str = "done";
/// The marker value that records a repair abandoned at [`ARCHIVE_MEDIA_REPAIR_MAX_ATTEMPTS`].
const REPAIR_ABANDONED: &str = "abandoned";
/// Prefix of a marker that records how many startup passes have paged the archive.
const REPAIR_ATTEMPTS_PREFIX: &str = "attempts:";
/// How many startup passes may page the archive before the repair is abandoned.
///
/// A chat whose backfill keeps failing leaves the pass unfinished, so without a bound every start
/// would page it again — up to [`MAX_REPAIR_PAGES`] each, on every reconnect. Three passes leave
/// room for a transient outage while capping that traffic.
const ARCHIVE_MEDIA_REPAIR_MAX_ATTEMPTS: u32 = 3;
/// How many backwards pages one chat may yield to the archive media repair per pass.
const MAX_REPAIR_PAGES: u32 = 20;

/// Timing and wall-clock source for per-account startup retries.
///
/// Production code uses [`RetryPolicy::default`]; tests can inject shorter backoffs and a
/// controllable wall clock to verify retry recovery and sleep/wake wall-clock jump detection
/// without real sleeps.
#[derive(Clone)]
pub struct RetryPolicy {
    /// Initial backoff delay before the first startup retry (jittered ±25%).
    pub initial_backoff: Duration,
    /// Upper bound on exponential backoff (jittered ±25%).
    pub max_backoff: Duration,
    /// How often the retry sleep checks for a wall-clock jump (sleep/wake).
    pub poll_interval: Duration,
    /// Minimum forward wall-clock drift over monotonic time that counts as a sleep/wake jump.
    pub wall_jump_threshold: Duration,
    /// Wall-clock source; defaults to [`SystemTime::now`].
    pub wall_clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            initial_backoff: Duration::from_secs(2),
            max_backoff: Duration::from_secs(300),
            poll_interval: Duration::from_secs(2),
            wall_jump_threshold: Duration::from_secs(5),
            wall_clock: Arc::new(SystemTime::now),
        }
    }
}

/// One connected account: its connector and the tasks driving it.
pub struct AccountRuntime {
    pub account_id: String,
    pub network: StoreNetwork,
    /// The network's id for the signed-in user; `None` when the connector did not report one.
    pub remote_user_id: Option<String>,
    pub connector: Arc<dyn Connector>,
    pub capabilities: Capabilities,
    /// The account's encrypted-archive state. Enrolment changes `enrolled` while the connector
    /// keeps running, so it is not folded into the immutable `capabilities`.
    pub history: std::sync::Mutex<alloy_connector::HistoryCapabilities>,
    /// The connector's event channel. Kept so a reconnect can restart the connector while the actor
    /// keeps draining the same receiver.
    events: mpsc::Sender<ConnectorEvent>,
    wake: Arc<Notify>,
    pub(crate) sticker_sync: Notify,
    /// Whether the connector's last reported state was `Offline`; see
    /// [`AccountRuntime::mark_connection_lost`].
    offline: AtomicBool,
    /// Latest connection status emitted for this account, replayed to late subscribers and after
    /// broadcast lag.
    status: Mutex<Option<ConnectionStatusDto>>,
    /// Set when one of the account's supervised tasks ended on its own. The connector's event
    /// channel is closed from then on, so the runtime must be replaced rather than reconnected.
    failed: AtomicBool,
    tasks: Mutex<Vec<TaskSlot>>,
    /// The startup chat sync, when it is still running; awaited by
    /// [`AccountRuntime::wait_initial_sync`] and by shutdown.
    sync: Mutex<Option<SyncTask>>,
}

/// Best-effort text of a caught panic payload, for the log line that names it.
fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// One supervised background task: the body's abort handle and the watcher that awaits it.
///
/// The watcher is what makes a panic visible: it logs the payload and reports the account as
/// disconnected instead of letting the task die silently while the account still says "connected".
struct TaskSlot {
    abort: AbortHandle,
    watcher: JoinHandle<()>,
}

/// The startup chat sync and the completion marker every waiter shares.
///
/// The abort handle and the completion marker used to share one `Option` slot, so whichever of
/// [`AccountRuntime::wait_initial_sync`] and [`AccountRuntime::stop_tasks`] took it first made the
/// other return without waiting. Both now observe the same marker instead of consuming it.
struct SyncTask {
    abort: AbortHandle,
    /// Joined by shutdown, so a stopped account really has no sync running.
    watcher: JoinHandle<()>,
    /// Goes to `true` when the sync and its watcher have ended; dropping the sender (a panic)
    /// releases every waiter too. Cloned out of the slot, never taken.
    finished: watch::Receiver<bool>,
}

/// Waits until the sync watcher ended, however it ended.
async fn wait_finished(mut finished: watch::Receiver<bool>) {
    // A closed channel means the watcher is gone as well: both outcomes mean "finished".
    let _ = finished.wait_for(|done| *done).await;
}

impl AccountRuntime {
    /// Whether one of the account's tasks has ended on its own, leaving the event channel closed.
    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// Reports that one of the runtime's tasks ended: the runtime is unusable in place, so it is
    /// marked and reported disconnected. A `NeedsRelogin` report already recorded stays.
    fn fail(&self, ctx: &EngineContext) {
        self.failed.store(true, Ordering::SeqCst);
        self.transition(ctx, ConnectionStatusDto::Disconnected, true);
    }

    /// Records and emits a connector status unless this runtime already owns a terminal one, or
    /// has failed. Returns whether the status was recorded.
    ///
    /// The check, the record and the emit happen under one lock, so a supervisor's failure and a
    /// late connector report cannot interleave and let the older one win.
    pub fn report_status(&self, ctx: &EngineContext, status: ConnectionStatusDto) -> bool {
        self.transition(ctx, status, false)
    }

    fn transition(
        &self,
        ctx: &EngineContext,
        status: ConnectionStatusDto,
        from_failure: bool,
    ) -> bool {
        let terminal = matches!(status, ConnectionStatusDto::Terminated);
        let mut current = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        // `NeedsRelogin` is final for this runtime: only a fresh login replaces it.
        if matches!(*current, Some(ConnectionStatusDto::Terminated)) && !terminal {
            return false;
        }
        // A failed runtime's channel is closed; its late reports must not overwrite the failure.
        if !from_failure && !terminal && self.has_failed() {
            return false;
        }
        if status == ConnectionStatusDto::Connected && current.as_ref() != Some(&status) {
            self.sticker_sync.notify_one();
        }
        *current = Some(status.clone());
        ctx.sink.emit(EngineEvent::ConnectionStatus {
            account_id: AccountId(self.account_id.clone()),
            status,
        });
        true
    }

    /// Records that the connector reported itself offline and returns `true` when this report
    /// starts an outage, i.e. nothing was offline since the connector last reported live.
    ///
    /// A connector retries on its own and repeats the offline report for every failed attempt, so
    /// the caller must notify the user only for the first one.
    pub fn mark_connection_lost(&self) -> bool {
        !self.offline.swap(true, Ordering::SeqCst)
    }

    /// Records that the connector is live again, so the next outage notifies once more.
    pub fn mark_connection_live(&self) {
        self.offline.store(false, Ordering::SeqCst);
    }

    /// Stores the latest connection status reported for this account.
    pub fn set_connection_status(&self, status: ConnectionStatusDto) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Some(status);
    }

    /// The latest connection status reported for this account, if any.
    pub fn connection_status(&self) -> Option<ConnectionStatusDto> {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Restarts the connector after the user asked it to reconnect.
    ///
    /// A connector retries transient failures on its own, but a transport that has given up (a
    /// sidecar that exhausted its restarts, a socket that never came back) only reconnects when it
    /// is started again. The actor and the outbox keep running: they read the same channel, so the
    /// new session's events are applied without replaying anything.
    pub async fn reconnect(&self) -> Result<(), ConnectorError> {
        // A stop failure must not keep the start from running; the connector is being replaced.
        if let Err(err) = self.connector.stop().await {
            tracing::warn!(account = %self.account_id, error = %err, "stopping the connector before a reconnect failed");
        }
        self.mark_connection_live();
        self.connector.start(self.events.clone()).await
    }

    /// Wakes the outbox worker; the permit survives until the worker waits again.
    pub fn notify_outbox(&self) {
        self.wake.notify_one();
    }

    /// Waits until the outbox worker is woken; used to avoid polling the queue.
    pub async fn wait_outbox(&self) {
        self.wake.notified().await;
    }

    /// Aborts the account's tasks without waiting for them; teardown at the end of a test.
    ///
    /// `abort_tasks` returns immediately, so a caller that is about to delete the account's rows or
    /// its directory must use [`AccountRuntime::stop_tasks`] instead.
    pub fn abort_tasks(&self) {
        let slots: Vec<TaskSlot> = {
            let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            tasks.drain(..).collect()
        };
        if let Some(sync) = self
            .sync
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            // The watcher is left running: it releases `wait_initial_sync` when the aborted body
            // ends, and aborting it here would leave those waiters blocked for ever.
            sync.abort.abort();
        }
        for slot in slots {
            slot.abort.abort();
            slot.watcher.abort();
        }
    }

    /// Stops the account's tasks and waits until they have really ended, so nothing of the account
    /// is still running (or still writing to the store) when its rows and directory are deleted.
    ///
    /// The connector itself is stopped by the caller when it still matters (logout).
    pub async fn stop_tasks(&self) {
        let slots: Vec<TaskSlot> = {
            let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            tasks.drain(..).collect()
        };
        let sync = self
            .sync
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(sync) = sync {
            // Always abort and always wait: a concurrent `wait_initial_sync` (a login still
            // waiting for its first sync) must not be able to make shutdown skip this.
            sync.abort.abort();
            let _ = sync.watcher.await;
        }
        for slot in &slots {
            slot.abort.abort();
        }
        for slot in slots {
            // The task was aborted, so its watcher returns as soon as tokio has dropped the task.
            let _ = slot.watcher.await;
        }
    }

    /// Waits for the startup chat sync to finish, if it is still running.
    ///
    /// The slot is not consumed: shutdown still sees the sync and aborts it, and every waiter is
    /// released by the same completion marker.
    pub async fn wait_initial_sync(&self) {
        let sync = self
            .sync
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|sync| sync.finished.clone());
        if let Some(finished) = sync {
            wait_finished(finished).await;
        }
    }

    /// Spawns one of the account's long-running tasks under a supervisor.
    ///
    /// A panic in any of these tasks used to disappear: the handle was dropped, so nobody awaited
    /// it, and the account kept claiming to be connected while its actor, outbox or sync was dead.
    /// The watcher awaits the body, logs a panic (or an unexpected return) through `tracing`, and
    /// reports the account as disconnected so the UI stops pretending it is live.
    fn spawn_supervised(
        self: &Arc<Self>,
        ctx: &EngineContext,
        what: &'static str,
        future: impl Future<Output = ()> + Send + 'static,
    ) {
        let body = tokio::spawn(future);
        let abort = body.abort_handle();
        let account_id = self.account_id.clone();
        let watcher = {
            let ctx = ctx.clone();
            let runtime = Arc::clone(self);
            tokio::spawn(async move {
                match body.await {
                    // The outbox worker ends on purpose when its runtime is terminal: the session
                    // is gone until a fresh login replaces the runtime, so this is expected.
                    Ok(())
                        if runtime.connection_status() == Some(ConnectionStatusDto::Terminated) =>
                    {
                        return;
                    }
                    Ok(()) => tracing::warn!(
                        account = %account_id,
                        task = what,
                        "an account task ended on its own; the account is reported disconnected"
                    ),
                    Err(err) if err.is_panic() => tracing::error!(
                        account = %account_id,
                        task = what,
                        panic = %panic_message(err.into_panic()),
                        "an account task panicked; the account is reported disconnected"
                    ),
                    Err(err) if err.is_cancelled() => return,
                    Err(err) => tracing::error!(
                        account = %account_id,
                        task = what,
                        error = %err,
                        "an account task failed; the account is reported disconnected"
                    ),
                }
                // A task that ended on its own cannot be restarted in place: a dead actor closes
                // the event channel, and a dead outbox worker strands its queued sends.
                runtime.fail(&ctx);
            })
        };
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(TaskSlot { abort, watcher });
    }

    /// Test seam: runs `future` through the same supervisor as the account's own tasks.
    #[cfg(feature = "testing")]
    pub fn spawn_test_task(
        self: &Arc<Self>,
        ctx: &EngineContext,
        what: &'static str,
        future: impl Future<Output = ()> + Send + 'static,
    ) {
        self.spawn_supervised(ctx, what, future);
    }

    /// Runs the startup sync as a supervised task; its normal end is not a failure, only a panic.
    fn spawn_initial_sync(self: &Arc<Self>, ctx: &EngineContext) {
        let sync = {
            let ctx = ctx.clone();
            let runtime = Arc::clone(self);
            tokio::spawn(async move { initial_sync(&ctx, &runtime).await })
        };
        let sync_abort = sync.abort_handle();
        let (finished_tx, finished) = watch::channel(false);
        let account_id = self.account_id.clone();
        let ctx = ctx.clone();
        let runtime = Arc::clone(self);
        let watcher = tokio::spawn(async move {
            if let Err(err) = sync.await
                && err.is_panic()
            {
                tracing::error!(
                    account = %account_id,
                    task = "initial sync",
                    panic = %panic_message(err.into_panic()),
                    "the startup sync panicked; the account is reported disconnected"
                );
                // A plain reconnect never re-runs a sync, so the runtime is marked failed and a
                // reconnect replaces it (which starts the sync again).
                runtime.fail(&ctx);
            }
            // Release `wait_initial_sync` whatever the outcome, including a cancelled body, or a
            // login still waiting for its first sync would hang.
            let _ = finished_tx.send(true);
        });
        *self.sync.lock().unwrap_or_else(PoisonError::into_inner) = Some(SyncTask {
            abort: sync_abort,
            watcher,
            finished,
        });
    }
}

struct RetryHandle {
    generation: u64,
    task_id: tokio::task::Id,
    abort: AbortHandle,
}

/// The connected accounts of this engine process.
#[derive(Clone, Default)]
pub struct AccountManager {
    running: Arc<RwLock<HashMap<String, Arc<AccountRuntime>>>>,
    retries: Arc<RwLock<HashMap<String, RetryHandle>>>,
    retry_generation: Arc<AtomicU64>,
    pending_statuses: Arc<RwLock<HashMap<String, ConnectionStatusDto>>>,
    retry_policy: Arc<RwLock<RetryPolicy>>,
    /// Background task that watches for wall-clock jumps (system sleep/wake) and nudges offline
    /// live runtimes out of long reconnect backoffs.
    wake_watcher: Arc<RwLock<Option<AbortHandle>>>,
    /// One lifecycle lock per account id. Every operation that starts, relinks, reconnects, stops
    /// or removes an account holds it, so an account never runs two connectors, two actors or two
    /// outbox workers, and a login or logout cannot race a startup restore.
    lifecycle: Arc<RwLock<HashMap<String, Arc<AsyncMutex<()>>>>>,
    /// Engine-wide gate held by a full restore pass (`start`, `RefreshSync`) so two passes do not
    /// interleave their stop-all / start-each phases.
    restore_gate: Arc<AsyncMutex<()>>,
}

impl AccountManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get(&self, account_id: &str) -> Option<Arc<AccountRuntime>> {
        self.running.read().await.get(account_id).cloned()
    }

    /// The account's lifecycle lock, held by every start/relink/reconnect/remove/stop of it.
    ///
    /// Entries are never removed: an account id is never reused, and a guard that outlived its map
    /// entry is exactly the race this exists to prevent.
    pub async fn lock_lifecycle(&self, account_id: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.lifecycle.write().await;
            locks
                .entry(account_id.to_string())
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        lock.lock_owned().await
    }

    /// The engine-wide restore gate, held by a whole `start`/`RefreshSync` pass.
    pub async fn lock_restore(&self) -> OwnedMutexGuard<()> {
        self.restore_gate.clone().lock_owned().await
    }

    /// Overrides the startup-retry timing/clock policy (used by tests).
    pub async fn set_retry_policy(&self, policy: RetryPolicy) {
        *self.retry_policy.write().await = policy;
    }

    /// Current startup-retry timing/clock policy.
    pub async fn retry_policy(&self) -> RetryPolicy {
        self.retry_policy.read().await.clone()
    }

    /// True while a background startup-retry task is active for `account_id`.
    pub async fn is_retrying(&self, account_id: &str) -> bool {
        self.retries.read().await.contains_key(account_id)
    }

    /// Records the latest connection status for an account that has no running runtime yet.
    pub async fn set_pending_status(&self, account_id: &str, status: ConnectionStatusDto) {
        self.pending_statuses
            .write()
            .await
            .insert(account_id.to_string(), status);
    }

    /// Latest known connection status for `account_id` (running runtime first, then pending).
    pub async fn connection_status(&self, account_id: &str) -> Option<ConnectionStatusDto> {
        if let Some(runtime) = self.running.read().await.get(account_id)
            && let Some(status) = runtime.connection_status()
        {
            return Some(status);
        }
        self.pending_statuses.read().await.get(account_id).cloned()
    }

    /// Snapshot of every account's latest [`EngineEvent::ConnectionStatus`], sorted by account id.
    ///
    /// Replayed to new `alloy_subscribe` subscribers and after `RecvError::Lagged` so early or
    /// dropped status transitions never leave the UI stale.
    pub async fn connection_status_events(&self) -> Vec<EngineEvent> {
        let mut by_account: HashMap<String, ConnectionStatusDto> =
            self.pending_statuses.read().await.clone();
        {
            let running = self.running.read().await;
            for (account_id, runtime) in running.iter() {
                if let Some(status) = runtime.connection_status() {
                    by_account.insert(account_id.clone(), status);
                }
            }
        }
        let mut entries: Vec<(String, ConnectionStatusDto)> = by_account.into_iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
            .into_iter()
            .map(|(account_id, status)| EngineEvent::ConnectionStatus {
                account_id: AccountId(account_id),
                status,
            })
            .collect()
    }

    fn next_retry_generation(&self) -> u64 {
        self.retry_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Cancels any background startup-retry task for `account_id`.
    ///
    /// When called from inside the retry task itself (e.g. after it succeeds and inserts a live
    /// runtime), the entry is removed without self-aborting so `AccountsChanged` and `initial_sync`
    /// finish cleanly.
    pub async fn cancel_retry(&self, account_id: &str) {
        let previous = self.retries.write().await.remove(account_id);
        if let Some(previous) = previous
            && tokio::task::try_id() != Some(previous.task_id)
        {
            previous.abort.abort();
        }
    }

    async fn install_retry(&self, account_id: String, generation: u64, abort: AbortHandle) {
        let entry = RetryHandle {
            generation,
            task_id: abort.id(),
            abort,
        };
        let previous = self.retries.write().await.insert(account_id, entry);
        if let Some(previous) = previous
            && tokio::task::try_id() != Some(previous.task_id)
        {
            previous.abort.abort();
        }
    }

    async fn clear_retry_if_generation(&self, account_id: &str, generation: u64) {
        let mut retries = self.retries.write().await;
        if retries
            .get(account_id)
            .is_some_and(|entry| entry.generation == generation)
        {
            retries.remove(account_id);
        }
    }

    /// Registers a runtime, stopping a previous one for the same account.
    ///
    /// The previous connector is stopped and its tasks are awaited before the new runtime takes
    /// over, so a Messenger account never has two sidecars on one `e2ee.db` and a Telegram account
    /// never has two session pools.
    pub async fn insert(&self, runtime: Arc<AccountRuntime>) {
        self.cancel_retry(&runtime.account_id).await;
        self.pending_statuses
            .write()
            .await
            .remove(&runtime.account_id);
        let previous = self
            .running
            .write()
            .await
            .insert(runtime.account_id.clone(), runtime);
        if let Some(previous) = previous {
            if let Err(err) = previous.connector.stop().await {
                tracing::warn!(
                    account = %previous.account_id,
                    error = %err,
                    "stopping the replaced connector failed"
                );
            }
            previous.stop_tasks().await;
        }
    }

    /// Removes the runtime for `account_id` and waits until its tasks have ended.
    pub async fn remove(&self, account_id: &str) -> Option<Arc<AccountRuntime>> {
        self.cancel_retry(account_id).await;
        self.pending_statuses.write().await.remove(account_id);
        let runtime = self.running.write().await.remove(account_id);
        if let Some(runtime) = &runtime {
            runtime.stop_tasks().await;
        }
        runtime
    }

    /// Stops every runtime and cancels all startup-retry tasks; used on teardown and before a sync
    /// refresh.
    ///
    /// Connectors are told to stop before their tasks are aborted, so a connector that owns
    /// sockets or a sidecar process releases them instead of being dropped mid-stream.
    pub async fn stop_all(&self) {
        let current = tokio::task::try_id();
        if let Some(watcher) = self.wake_watcher.write().await.take()
            && current != Some(watcher.id())
        {
            watcher.abort();
        }
        let retries: Vec<RetryHandle> = self
            .retries
            .write()
            .await
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in retries {
            if current != Some(handle.task_id) {
                handle.abort.abort();
            }
        }
        self.pending_statuses.write().await.clear();

        // Each account is stopped under its own lifecycle lock: a relink, reconnect or logout that
        // is already running finishes first, instead of racing this stop and inserting a runtime
        // this drain has already passed.
        let account_ids: Vec<String> = self.running.read().await.keys().cloned().collect();
        for account_id in account_ids {
            let _guard = self.lock_lifecycle(&account_id).await;
            self.cancel_retry(&account_id).await;
            let Some(runtime) = self.running.write().await.remove(&account_id) else {
                continue;
            };
            if let Err(err) = runtime.connector.stop().await {
                tracing::warn!(account = %runtime.account_id, error = %err, "connector did not stop");
            }
            // Wait for the account's tasks before returning: a caller that goes on to delete rows
            // (logout) or reopen the same file must not race a task that is still running.
            runtime.stop_tasks().await;
        }
    }
}

/// The protocol DTO of one stored account.
pub async fn account_dto(
    ctx: &EngineContext,
    record: &AccountRecord,
) -> Result<AccountDto, EngineError> {
    let capabilities = match ctx.accounts.get(&record.account_id).await {
        Some(runtime) => {
            let history = *runtime
                .history
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            convert::capabilities_dto(&runtime.capabilities, history)
        }
        None => convert::no_capabilities(),
    };
    Ok(AccountDto {
        id: AccountId(record.account_id.clone()),
        network: convert::network_store_to_protocol(record.network),
        remote_user_id: record.remote_user_id.clone().map(UserId),
        display_name: record.display_name.clone(),
        avatar: record
            .avatar_media_id
            .clone()
            .map(|media_id| MediaSource { media_id }),
        state: convert::account_state_store_to_protocol(record.state),
        capabilities,
    })
}

/// Every stored account, for `ListAccounts` and the `AccountsChanged` event.
pub async fn accounts_dto(ctx: &EngineContext) -> Result<Vec<AccountDto>, EngineError> {
    let records = ctx.store.list_accounts().await.map_err(map_store)?;
    let mut accounts = Vec::with_capacity(records.len());
    for record in &records {
        accounts.push(account_dto(ctx, record).await?);
    }
    Ok(accounts)
}

enum StartAttemptError {
    /// Permanent credential or secret error: mark `NeedsRelogin` and emit `Terminated`.
    NeedsRelogin(EngineError),
    /// Transient transport/rate-limit error: keep `Active`, emit `Reconnecting`, and retry.
    Retryable {
        error: EngineError,
        retry_after: Option<Duration>,
    },
    /// Non-retryable, non-auth failure (missing config/binary, protocol/store error): keep `Active`
    /// and emit `Disconnected` without trashing a valid session.
    Failed(EngineError),
}

fn classify_connector_error(err: ConnectorError) -> StartAttemptError {
    match err {
        ConnectorError::Unauthorized => StartAttemptError::NeedsRelogin(map_connector(err)),
        ConnectorError::RateLimited { retry_after_ms } => StartAttemptError::Retryable {
            error: map_connector(err),
            retry_after: Some(Duration::from_millis(retry_after_ms)),
        },
        ConnectorError::Network { .. } => StartAttemptError::Retryable {
            error: map_connector(err),
            retry_after: None,
        },
        other => StartAttemptError::Failed(map_connector(other)),
    }
}

pub(crate) async fn stop_failed_connector(
    account_id: &str,
    connector: &Arc<dyn Connector>,
    phase: &str,
) {
    if let Err(stop_err) = connector.stop().await {
        tracing::warn!(
            account = %account_id,
            phase,
            error = %stop_err,
            "stopping connector after failed startup attempt failed"
        );
    }
}

async fn record_pending_status(ctx: &EngineContext, account_id: &str, status: ConnectionStatusDto) {
    ctx.accounts
        .set_pending_status(account_id, status.clone())
        .await;
    ctx.sink.emit(EngineEvent::ConnectionStatus {
        account_id: AccountId(account_id.to_string()),
        status,
    });
}

fn duration_to_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

async fn stored_chat_rows(
    ctx: &EngineContext,
    account_id: &str,
    archived: bool,
) -> Vec<alloy_store::ChatRecord> {
    ctx.store
        .list_chats(Some(account_id.to_string()), archived, u32::MAX)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(account = %account_id, error = %err, "chat projection unreadable");
            Vec::new()
        })
}

// Messenger's initial inbox may omit encrypted-only threads after a restart.
async fn load_placeholder_e2ee_chats(ctx: &EngineContext, account_id: &str) -> Vec<StoredChat> {
    let mut placeholders = Vec::new();
    for archived in [false, true] {
        for chat in stored_chat_rows(ctx, account_id, archived).await {
            if chat.kind == alloy_store::ChatKind::Direct
                && chat.remote_chat_id.starts_with("e2ee:")
                && let Some(title) = chat.title
                && title.trim().eq_ignore_ascii_case("username")
            {
                placeholders.push(StoredChat {
                    remote_chat_id: chat.remote_chat_id,
                    kind: alloy_connector::ChatKind::Direct,
                    title,
                    last_activity_at: chat.last_activity_at.unwrap_or(0),
                    unread_count: u32::try_from(chat.unread_count.max(0)).unwrap_or(u32::MAX),
                    is_pinned: chat.is_pinned,
                    pin_order: chat.pin_order.and_then(|order| u32::try_from(order).ok()),
                    is_archived: chat.is_archived,
                    is_muted: chat.is_muted,
                });
            }
        }
    }
    placeholders
}

async fn attempt_start_stored_account(
    ctx: &EngineContext,
    record: &AccountRecord,
) -> Result<Arc<AccountRuntime>, StartAttemptError> {
    let session = match ctx.store.get_secret(&record.account_id).await {
        Ok(Some(session)) => session,
        Ok(None) => {
            return Err(StartAttemptError::NeedsRelogin(EngineError::auth_failed(
                "the account has no stored session",
            )));
        }
        Err(err @ StoreError::Decrypt { .. }) => {
            return Err(StartAttemptError::NeedsRelogin(map_store(err)));
        }
        Err(err) => return Err(StartAttemptError::Failed(map_store(err))),
    };

    let account_dir = ctx.accounts_dir().join(&record.account_id);
    std::fs::create_dir_all(&account_dir).map_err(|err| {
        StartAttemptError::Failed(EngineError::internal_error(format!(
            "cannot create the account directory {}: {err}",
            account_dir.display()
        )))
    })?;

    let network = convert::network_store_to_protocol(record.network);
    let stored_chats = if record.network == StoreNetwork::Messenger {
        load_placeholder_e2ee_chats(ctx, &record.account_id).await
    } else {
        Vec::new()
    };
    let connector = if stored_chats.is_empty() {
        ctx.factory.create(network, account_dir)
    } else {
        ctx.factory
            .create_with_stored_chats(network, account_dir, stored_chats)
    }
    .await
    .map_err(classify_connector_error)?;

    let user = match connector.restore(SessionBlob::new(session)).await {
        Ok(user) => user,
        Err(err) => {
            stop_failed_connector(&record.account_id, &connector, "restore").await;
            return Err(classify_connector_error(err));
        }
    };

    // `restore` cannot report the archive capability, so the flags the login step recorded are
    // the only source here. The device itself stays in the connector's sealed session blob.
    let history = match ctx.store.get_history_capabilities(&record.account_id).await {
        Ok(history) => history,
        Err(err) => {
            stop_failed_connector(&record.account_id, &connector, "history").await;
            return Err(StartAttemptError::Failed(map_store(err)));
        }
    };

    start_with_connector_raw(
        ctx,
        record.clone(),
        connector,
        Some(user.remote_user_id),
        convert::history_store_to_connector(history),
    )
    .await
    .map_err(classify_connector_error)
}

async fn apply_start_failure(
    ctx: &EngineContext,
    record: AccountRecord,
    failure: StartAttemptError,
) -> EngineError {
    match failure {
        StartAttemptError::NeedsRelogin(err) => {
            record_pending_status(ctx, &record.account_id, ConnectionStatusDto::Terminated).await;
            mark_needs_relogin(ctx, &record.account_id).await;
            err
        }
        StartAttemptError::Retryable { error, retry_after } => {
            schedule_startup_retry(ctx, record, retry_after).await;
            error
        }
        StartAttemptError::Failed(err) => {
            record_pending_status(ctx, &record.account_id, ConnectionStatusDto::Disconnected).await;
            err
        }
    }
}

/// Handles a connector failure from `start_with_connector_raw` (used by `complete_login` so login
/// start failures follow the same classification and retry policy as startup restore).
pub(crate) async fn handle_connector_start_error(
    ctx: &EngineContext,
    record: AccountRecord,
    err: ConnectorError,
) -> EngineError {
    apply_start_failure(ctx, record, classify_connector_error(err)).await
}

async fn schedule_startup_retry(
    ctx: &EngineContext,
    record: AccountRecord,
    retry_after: Option<Duration>,
) {
    let policy = ctx.accounts.retry_policy().await;
    let delay = startup_retry_delay(&policy, 1, retry_after);
    record_pending_status(
        ctx,
        &record.account_id,
        ConnectionStatusDto::Reconnecting {
            attempt: 1,
            next_retry_millis: duration_to_millis(delay),
        },
    )
    .await;

    let generation = ctx.accounts.next_retry_generation();
    let account_id = record.account_id.clone();
    let task_ctx = ctx.clone();
    let handle = tokio::spawn(run_startup_retry(task_ctx, record, delay, 1, generation));
    ctx.accounts
        .install_retry(account_id, generation, handle.abort_handle())
        .await;
}

async fn run_startup_retry(
    ctx: EngineContext,
    record: AccountRecord,
    mut delay: Duration,
    mut attempt: u32,
    generation: u64,
) {
    let account_id = record.account_id.clone();
    loop {
        let policy = ctx.accounts.retry_policy().await;
        match sleep_or_wall_jump(delay, &policy).await {
            WakeReason::Elapsed => {}
            WakeReason::WallClockJump => {
                tracing::info!(
                    account = %account_id,
                    "wall-clock jump detected during startup retry; retrying immediately"
                );
            }
        }

        if ctx.accounts.get(&account_id).await.is_some() {
            break;
        }
        let latest = match ctx.store.get_account(&account_id).await {
            Ok(Some(latest)) if latest.state == StoreAccountState::Active => latest,
            Ok(_) => break,
            Err(err) => {
                tracing::warn!(
                    account = %account_id,
                    error = %err,
                    "cannot reload account during startup retry"
                );
                attempt = attempt.saturating_add(1);
                delay = startup_retry_delay(&policy, attempt, None);
                record_pending_status(
                    &ctx,
                    &account_id,
                    ConnectionStatusDto::Reconnecting {
                        attempt,
                        next_retry_millis: duration_to_millis(delay),
                    },
                )
                .await;
                continue;
            }
        };

        record_pending_status(&ctx, &account_id, ConnectionStatusDto::Connecting).await;

        // The attempt inserts the runtime when it succeeds, so it must hold the account's
        // lifecycle lock and re-check that nothing else started the account meanwhile.
        let started = {
            let _guard = ctx.accounts.lock_lifecycle(&account_id).await;
            if ctx.accounts.get(&account_id).await.is_some() {
                None
            } else {
                Some(attempt_start_stored_account(&ctx, &latest).await)
            }
        };
        let Some(started) = started else {
            break;
        };
        match started {
            Ok(_runtime) => {
                tracing::info!(account = %account_id, attempt, "account connected on startup retry");
                break;
            }
            Err(StartAttemptError::NeedsRelogin(err)) => {
                tracing::warn!(
                    account = %account_id,
                    error = %err.message,
                    "startup retry found expired credentials"
                );
                record_pending_status(&ctx, &account_id, ConnectionStatusDto::Terminated).await;
                mark_needs_relogin(&ctx, &account_id).await;
                break;
            }
            Err(StartAttemptError::Retryable { error, retry_after }) => {
                attempt = attempt.saturating_add(1);
                delay = startup_retry_delay(&policy, attempt, retry_after);
                tracing::debug!(
                    account = %account_id,
                    attempt,
                    delay_ms = delay.as_millis(),
                    error = %error.message,
                    "startup retry failed; scheduling next attempt"
                );
                record_pending_status(
                    &ctx,
                    &account_id,
                    ConnectionStatusDto::Reconnecting {
                        attempt,
                        next_retry_millis: duration_to_millis(delay),
                    },
                )
                .await;
            }
            Err(StartAttemptError::Failed(err)) => {
                tracing::warn!(
                    account = %account_id,
                    error = %err.message,
                    "startup retry stopped on non-retryable error"
                );
                record_pending_status(&ctx, &account_id, ConnectionStatusDto::Disconnected).await;
                break;
            }
        }
    }
    ctx.accounts
        .clear_retry_if_generation(&account_id, generation)
        .await;
}

/// Starts an account whose session is already stored, restoring it through a fresh connector.
///
/// Only `ConnectorError::Unauthorized`, `StoreError::Decrypt`, or a missing stored session marks
/// the account `NeedsRelogin`. Retryable network/rate-limit errors keep the account `Active`, emit
/// `ConnectionStatus::Reconnecting`, and spawn a cancellable per-account retry task with
/// exponential backoff, jitter, and sleep/wake wall-clock jump detection.
pub async fn start_stored_account(
    ctx: &EngineContext,
    record: AccountRecord,
) -> Result<Arc<AccountRuntime>, EngineError> {
    let _guard = ctx.accounts.lock_lifecycle(&record.account_id).await;
    start_stored_account_locked(ctx, record).await
}

/// [`start_stored_account`] for a caller that already holds the account's lifecycle lock.
///
/// Relinking and reconnecting hold the lock across their own work (stopping the old connector,
/// replacing the secret), so they call this instead of re-taking a lock they own.
pub(crate) async fn start_stored_account_locked(
    ctx: &EngineContext,
    record: AccountRecord,
) -> Result<Arc<AccountRuntime>, EngineError> {
    ctx.accounts.cancel_retry(&record.account_id).await;
    // The caller's row may predate a logout or a relink that ran while this start was queued. Act
    // on the store's current row, and refuse to start a runtime for a row that is gone: that is
    // what used to resurrect a deleted account as a zombie the UI could not see or delete.
    let current = match ctx.store.get_account(&record.account_id).await {
        Ok(Some(current)) => current,
        Ok(None) => {
            return Err(EngineError::not_found(format!(
                "account '{}'",
                record.account_id
            )));
        }
        Err(err) => return Err(map_store(err)),
    };
    if current.state != StoreAccountState::Active {
        return Err(EngineError::auth_failed(format!(
            "account '{}' is not active",
            current.account_id
        )));
    }
    // Already running: starting again would create a second connector (and, for Messenger, a
    // second sidecar on the same `e2ee.db`) only to replace the first a moment later. A failed
    // runtime is not running anything — its task ended and the event channel is closed — so it is
    // stopped and removed here, under the lifecycle guard the caller holds, before the
    // replacement connector and workers are built.
    if let Some(running) = ctx.accounts.get(&current.account_id).await {
        if !running.has_failed() {
            return Ok(running);
        }
        if let Err(err) = running.connector.stop().await {
            tracing::warn!(
                account = %running.account_id,
                error = %err,
                "stopping a failed runtime's connector before replacing it failed"
            );
        }
        ctx.accounts.remove(&current.account_id).await;
    }
    match attempt_start_stored_account(ctx, &current).await {
        Ok(runtime) => Ok(runtime),
        Err(failure) => Err(apply_start_failure(ctx, current, failure).await),
    }
}

/// Restarts one account's connector in place, or starts an `Active` account waiting in startup
/// retry (or whose previous runtime failed).
///
/// Shared by `EngineCommand::ReconnectAccount` and the sleep/wake watcher so every reconnect path
/// serialises on the account's lifecycle lock and routes `start` failures through the same
/// startup-retry / `NeedsRelogin` classification.
pub(crate) async fn reconnect_account(
    ctx: &EngineContext,
    account_id: &str,
) -> Result<(), EngineError> {
    // Serialised with a relink, a logout or a startup restore of the same account: two restarts of
    // one connector would leave two sessions fighting over the same directory.
    let _guard = ctx.accounts.lock_lifecycle(account_id).await;
    // The store row is authoritative for both branches: a runtime for an account that was
    // terminated meanwhile must not come back to life.
    let record = ctx
        .store
        .get_account(account_id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found(format!("account '{account_id}'")))?;
    if record.state != StoreAccountState::Active {
        return Err(EngineError::auth_failed(format!(
            "account '{account_id}' requires a fresh login before reconnecting"
        )));
    }
    // A live runtime restarts its connector in place. A failed one (its task ended, the event
    // channel is closed) is replaced by `start_stored_account_locked`.
    let runtime = ctx.accounts.get(account_id).await;
    reconnect_active_runtime_locked(ctx, record, runtime).await
}

/// Reconnects an active account while the caller already holds its lifecycle lock.
///
/// Shared by `EngineCommand::ReconnectAccount` (UI) and `wake_reconnect_runtime` (sleep/wake): a
/// live, non-failed runtime restarts its connector in place (removing the runtime and routing the
/// error through `handle_connector_start_error` on failure); a failed or absent runtime starts
/// fresh through `start_stored_account_locked`.
async fn reconnect_active_runtime_locked(
    ctx: &EngineContext,
    record: AccountRecord,
    runtime: Option<Arc<AccountRuntime>>,
) -> Result<(), EngineError> {
    let account_id = record.account_id.as_str();
    if let Some(runtime) = runtime
        && !runtime.has_failed()
    {
        if let Err(err) = runtime.reconnect().await {
            // The connector is between sessions; drop it and let the failure follow the same
            // classification as a startup attempt (retry, or NeedsRelogin).
            stop_failed_connector(account_id, &runtime.connector, "reconnect").await;
            ctx.accounts.remove(account_id).await;
            return Err(handle_connector_start_error(ctx, record, err).await);
        }
        return Ok(());
    }
    start_stored_account_locked(ctx, record).await?;
    Ok(())
}

/// Ensures the engine-wide sleep/wake watcher is running.
///
/// Startup retry detects wall-clock jumps for accounts with no running runtime yet; this task
/// covers live runtimes that dropped into a connector's own reconnect backoff (or `Disconnected`)
/// before sleep so waking a laptop does not leave them waiting for a multi-minute backoff even
/// when the webview never fires `online` or a 30 s `visibilitychange`.
///
/// Keeps an already-active watcher alive so a repeated `AppEngine::start()` does not abort an
/// in-flight wake reconnect midway through `stop() + start()`.
pub(crate) async fn start_wake_watcher(ctx: &EngineContext) {
    let mut slot = ctx.accounts.wake_watcher.write().await;
    if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
        return;
    }
    let task_ctx = ctx.clone();
    let handle = tokio::spawn(run_wake_watcher(task_ctx));
    *slot = Some(handle.abort_handle());
}

/// How long one `sleep_or_wall_jump` cycle waits in the engine-wide wake watcher before resetting
/// its monotonic/wall baseline.
const WAKE_WATCHER_WINDOW: Duration = Duration::from_secs(3600);

async fn run_wake_watcher(ctx: EngineContext) {
    loop {
        let policy = ctx.accounts.retry_policy().await;
        if sleep_or_wall_jump(WAKE_WATCHER_WINDOW, &policy).await == WakeReason::WallClockJump {
            tracing::info!("wall-clock jump detected; reconnecting offline running accounts");
            reconnect_offline_running_accounts(&ctx).await;
        }
    }
}

fn is_wake_eligible(runtime: &AccountRuntime) -> bool {
    runtime.has_failed()
        || matches!(
            runtime.connection_status(),
            Some(ConnectionStatusDto::Reconnecting { .. } | ConnectionStatusDto::Disconnected)
        )
}

/// Reconnects every live runtime currently in an offline state (`Reconnecting`, `Disconnected`, or
/// failed), leaving healthy (`Connected` / `Syncing` / `Connecting`) and `Terminated` runtimes
/// untouched.
///
/// Uses a `JoinSet` so aborting the wake watcher (`stop_all`) cancels every in-flight reconnect
/// task rather than detaching background work.
async fn reconnect_offline_running_accounts(ctx: &EngineContext) {
    let targets: Vec<Arc<AccountRuntime>> = {
        let running = ctx.accounts.running.read().await;
        running
            .values()
            .filter(|runtime| is_wake_eligible(runtime))
            .cloned()
            .collect()
    };
    let mut tasks = JoinSet::new();
    for target in targets {
        let ctx = ctx.clone();
        tasks.spawn(async move {
            wake_reconnect_runtime(&ctx, target).await;
        });
    }
    while tasks.join_next().await.is_some() {}
}

/// Reconnects `target` after a wall-clock jump only if the exact same runtime is still registered
/// and still eligible once the account's lifecycle lock is acquired.
///
/// Never falls back to `start_stored_account_locked` when the runtime was removed (`stop_all` /
/// logout), and never restarts a runtime that already recovered (or was replaced by a UI
/// reconnect) while this task waited on the lifecycle lock.
async fn wake_reconnect_runtime(ctx: &EngineContext, target: Arc<AccountRuntime>) {
    let account_id = target.account_id.as_str();
    let _guard = ctx.accounts.lock_lifecycle(account_id).await;
    let Some(current) = ctx.accounts.get(account_id).await else {
        return;
    };
    if !Arc::ptr_eq(&current, &target) || !is_wake_eligible(&current) {
        return;
    }
    let record = match ctx.store.get_account(account_id).await {
        Ok(Some(record)) if record.state == StoreAccountState::Active => record,
        _ => return,
    };
    if let Err(err) = reconnect_active_runtime_locked(ctx, record, Some(current)).await {
        tracing::warn!(
            account = %account_id,
            error = %err.message,
            "reconnecting offline account after sleep/wake failed"
        );
    }
}

/// Starts the actor and outbox worker for an account whose connector is already usable, returning
/// the raw [`ConnectorError`] if `connector.start` fails (after stopping the connector).
pub(crate) async fn start_with_connector_raw(
    ctx: &EngineContext,
    record: AccountRecord,
    connector: Arc<dyn Connector>,
    remote_user_id: Option<String>,
    history: alloy_connector::HistoryCapabilities,
) -> Result<Arc<AccountRuntime>, ConnectorError> {
    let (sender, mut receiver) = mpsc::channel::<ConnectorEvent>(512);
    let runtime = Arc::new(AccountRuntime {
        account_id: record.account_id.clone(),
        network: record.network,
        remote_user_id: remote_user_id.or_else(|| record.remote_user_id.clone()),
        capabilities: connector.capabilities(),
        history: std::sync::Mutex::new(history),
        connector: connector.clone(),
        events: sender.clone(),
        wake: Arc::new(Notify::new()),
        sticker_sync: Notify::new(),
        offline: AtomicBool::new(false),
        status: Mutex::new(None),
        failed: AtomicBool::new(false),
        tasks: Mutex::new(Vec::new()),
        sync: Mutex::new(None),
    });

    // Drain `receiver` while `connector.start` runs: connectors such as Messenger emit their
    // initial table (potentially >512 events) before answering `start`, and a full channel would
    // block the sidecar's sole response reader until `start` timed out. Buffering them locally
    // keeps startup clean on error (discarded with no store mutations or stray tasks) and hands
    // them to the actor in exact order once `start` succeeds.
    let mut startup_events = Vec::new();
    let start_result = {
        let start_fut = connector.start(sender);
        tokio::pin!(start_fut);
        loop {
            tokio::select! {
                biased;
                result = &mut start_fut => break result,
                Some(event) = receiver.recv() => {
                    startup_events.push(event);
                }
            }
        }
    };

    if let Err(err) = start_result {
        drop(startup_events);
        drop(receiver);
        stop_failed_connector(&record.account_id, &connector, "start").await;
        return Err(err);
    }

    runtime.spawn_supervised(
        ctx,
        "actor",
        crate::actor::run_with_initial(ctx.clone(), runtime.clone(), startup_events, receiver),
    );
    runtime.spawn_supervised(
        ctx,
        "outbox",
        crate::outbox::run(ctx.clone(), runtime.clone()),
    );

    runtime.spawn_supervised(
        ctx,
        "sticker sync",
        crate::stickers::run(ctx.clone(), runtime.clone()),
    );
    ctx.accounts.insert(runtime.clone()).await;
    if let Ok(accounts) = accounts_dto(ctx).await {
        ctx.sink.emit(EngineEvent::AccountsChanged { accounts });
    }
    // The first sync of an account re-lists its chats page by page and must not delay any other
    // account, so it runs as its own supervised task. Callers that need the chats present (login,
    // and the tests that pin that promise) await [`AccountRuntime::wait_initial_sync`].
    runtime.spawn_initial_sync(ctx);
    Ok(runtime)
}

/// Starts the actor and outbox worker for an account whose connector is already usable.
///
/// Returns once the initial chat sync has been applied, so a caller that immediately subscribes
/// sees the account's chats instead of racing the first sync.
pub async fn start_with_connector(
    ctx: &EngineContext,
    record: AccountRecord,
    connector: Arc<dyn Connector>,
    remote_user_id: Option<String>,
    history: alloy_connector::HistoryCapabilities,
) -> Result<Arc<AccountRuntime>, EngineError> {
    let runtime = start_with_connector_raw(ctx, record, connector, remote_user_id, history)
        .await
        .map_err(map_connector)?;
    runtime.wait_initial_sync().await;
    Ok(runtime)
}

/// Fetches the account's chat list, stopping once the pages repeat what the store already holds.
///
/// The chat list is all a start asks the network for. A chat's messages are not pulled here: an
/// empty chat gets its newest page when the user opens it, through the timeline's own
/// [`paginate_backwards`](crate::projection::paginate_backwards) (which pages a chat the store has
/// never held with no anchor). That is what keeps a reconnect from replaying the whole backfill
/// queue and getting a Messenger account rate-limited.
///
/// The crawl stops following the cursor once a page is entirely covered by the store: every chat
/// on it is already stored at the same or a newer activity. The connector contract orders chats
/// newest-activity-first, so every later page is older still and cannot hold a chat that moved.
/// A chat created or updated while the app was idle ranks ahead of the store's newest activity and
/// is therefore read (and applied) before the crawl can stop. Pinned chats are not part of the
/// order (pinning does not move activity), so they are covered by the same rule.
///
/// The first start of an account, when the store holds no chats, has no such page: it honours the
/// cursor to the end (up to [`MAX_SYNC_PAGES`]), as does any account whose store lost its chats.
pub async fn initial_sync(ctx: &EngineContext, runtime: &AccountRuntime) {
    let account_id = runtime.account_id.as_str();
    let stored = StoredChats::load(ctx, account_id).await;
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let page = match runtime
            .connector
            .list_chats(cursor.clone(), SYNC_PAGE)
            .await
        {
            Ok(page) => page,
            Err(err) => {
                tracing::warn!(account = %account_id, error = %err, "chat list sync failed");
                break;
            }
        };
        let repeats_store = page.items.iter().all(|chat| stored.covers(chat));
        for chat in &page.items {
            if let Err(err) = crate::actor::apply_chat(ctx, account_id, chat.clone()).await {
                tracing::warn!(account = %account_id, error = %err.message, "failed to store a chat");
            }
            // A forum whose container did not move cannot have gained a topic we would not also see
            // as its own chat-list row, so only forums that did move have their topics re-read.
            if chat.is_forum
                && runtime.capabilities.topics
                && !stored.covers(chat)
                && let Err(err) =
                    crate::actor::apply_topics(ctx, runtime, &chat.remote_chat_id).await
            {
                tracing::warn!(account = %account_id, chat = %chat.remote_chat_id, error = %err.message, "topic sync failed");
            }
        }
        pages += 1;
        match page.next_cursor {
            Some(next) if pages < MAX_SYNC_PAGES && !repeats_store => cursor = Some(next),
            _ => break,
        }
    }

    ctx.bus.chats();
    repair_archive_media(ctx, runtime).await;
}

/// The account's stored chats, as the startup sync reads them to decide what a page repeats.
///
/// One local read of the account's chat rows (live and archived, every topic included): the sync
/// needs the full set to know which chats are new and which forums moved, and it never reads a
/// message here.
struct StoredChats {
    /// Remote chat id -> stored activity, `None` when the row carries no activity timestamp.
    activity: HashMap<String, Option<i64>>,
}

impl StoredChats {
    async fn load(ctx: &EngineContext, account_id: &str) -> Self {
        let mut activity = HashMap::new();
        for archived in [false, true] {
            // Missing rows make the crawl follow more pages, which is the safe direction.
            for chat in stored_chat_rows(ctx, account_id, archived).await {
                activity.insert(chat.remote_chat_id, chat.last_activity_at);
            }
        }
        Self { activity }
    }

    /// Whether the store already holds this chat at this activity or newer. A covered page
    /// ends the crawl, but every fetched row still applies so titles can change at the same activity.
    fn covers(&self, chat: &RemoteChat) -> bool {
        matches!(
            self.activity.get(&chat.remote_chat_id),
            Some(Some(stored)) if *stored >= chat.last_activity_at
        )
    }
}

/// Re-applies archived messages whose media was stored before the archive kept its `e2ee:` reference.
///
/// A Messenger archive attachment restored before 29b8d86 stored the archive CDN URL as the media
/// `remote_ref`, so the cached file is the network's ciphertext and never decodes. Nothing the
/// account does fetches history again, so those rows would otherwise stay broken. This
/// pass re-runs the network's own backfill for the affected chats: every message that returns now
/// carries the `e2ee:` reference, `apply_message` inserts a new media row and repoints
/// `messages.media_id` at it, and the old row and its cached file are left untouched (cache reclaim
/// removes them later). Nothing is rewritten in place.
///
/// The pass is one-shot per account, recorded in `sync_state`, and only marked finished when every
/// affected chat was handled. An unenrolled device, a PIN/auth failure or a transient network error
/// leaves the pass unfinished, so a later launch (or the enrolment handler) runs it again — which
/// is why the marker also counts the passes that paged: a chat that keeps failing would otherwise
/// have every reconnect page the archive again, the reconnect traffic that rate-limits an account.
/// Once [`ARCHIVE_MEDIA_REPAIR_MAX_ATTEMPTS`] passes have paged without finishing, the repair is
/// abandoned; a successful enrolment clears the marker and gives it a fresh set of attempts.
pub(crate) async fn repair_archive_media(ctx: &EngineContext, runtime: &AccountRuntime) {
    if runtime.network != StoreNetwork::Messenger {
        return;
    }
    let account_id = runtime.account_id.as_str();
    let attempts = match ctx
        .store
        .get_sync_cursor(account_id, ARCHIVE_MEDIA_REPAIR_SCOPE)
        .await
    {
        Ok(Some(cursor)) if cursor == REPAIR_DONE || cursor == REPAIR_ABANDONED => return,
        Ok(Some(cursor)) => cursor
            .strip_prefix(REPAIR_ATTEMPTS_PREFIX)
            .and_then(|count| count.parse().ok())
            .unwrap_or(0),
        Ok(None) => 0,
        Err(err) => {
            tracing::warn!(account = %account_id, error = %err, "cannot read the archive media repair marker");
            return;
        }
    };
    let chats = match ctx.store.chats_with_plain_e2ee_media(account_id).await {
        Ok(chats) => chats,
        Err(err) => {
            tracing::warn!(account = %account_id, error = %err, "cannot list chats with plain archive media");
            return;
        }
    };
    if chats.is_empty() {
        mark_archive_media_repair_done(ctx, account_id).await;
        return;
    }
    let enrolled = runtime
        .history
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .enrolled;
    if !enrolled {
        // The archive cannot be read until the user enters the PIN; `EnrolHistory` runs this pass
        // right after it succeeds, so nothing is lost by leaving the marker unset here (and an
        // unenrolled start spends no attempt).
        return;
    }
    if attempts >= ARCHIVE_MEDIA_REPAIR_MAX_ATTEMPTS {
        tracing::warn!(
            account = %account_id,
            attempts,
            "archive media repair abandoned: it has failed on every start and would keep paging the archive"
        );
        mark_archive_media_repair_abandoned(ctx, account_id).await;
        return;
    }
    // Count the pass before it pages: a run the user kills halfway has already cost the network
    // the pages it read, so it has to count against the bound.
    if let Err(err) = ctx
        .store
        .set_sync_cursor(
            account_id,
            ARCHIVE_MEDIA_REPAIR_SCOPE,
            &format!("{REPAIR_ATTEMPTS_PREFIX}{}", attempts + 1),
        )
        .await
    {
        tracing::warn!(account = %account_id, error = %err, "cannot record an archive media repair attempt");
        return;
    }

    let mut all_completed = true;
    'chats: for chat in chats {
        let mut cursor = None;
        let mut pages = 0;
        loop {
            let page = match runtime
                .connector
                .backfill(&chat.remote_chat_id, cursor.clone(), REPAIR_PAGE)
                .await
            {
                Ok(page) => page,
                // A network that has no history API for this chat (Messenger's encrypted groups)
                // answers NotSupported while enrolled too. That is a capability, not a failure.
                Err(ConnectorError::NotSupported { .. }) => {
                    tracing::debug!(chat = %chat.chat_id, "this chat has no archive to repair");
                    break;
                }
                Err(err) => {
                    all_completed = false;
                    log_repair_failure(&chat.chat_id, &err);
                    // A PIN, auth or account-wide failure repeats for every chat: stop the pass
                    // instead of reporting the same problem once per chat. A transient error is
                    // per call, so the remaining chats still get their attempt.
                    if is_account_wide_repair_failure(&err) {
                        break 'chats;
                    }
                    break;
                }
            };
            if page.items.is_empty() {
                break;
            }
            let oldest_sent_at = page
                .items
                .iter()
                .map(|message| message.sent_at)
                .min()
                .unwrap_or(chat.oldest_sent_at);
            let next_cursor = page.next_cursor.map(|remote_msg_id| BackfillAnchor {
                sent_at: page
                    .items
                    .iter()
                    .find(|m| m.remote_msg_id == remote_msg_id)
                    .map(|m| m.sent_at),
                remote_msg_id,
            });
            // `apply_messages_batch` emits the room list and timeline change once for the page,
            // so repaired messages become visible as soon as the page lands.
            if let Err(err) =
                crate::actor::apply_messages_batch(ctx, account_id, page.items, false, true).await
            {
                all_completed = false;
                tracing::warn!(
                    chat = %chat.chat_id,
                    error = %err.message,
                    "failed to apply repaired archive messages"
                );
            }
            pages += 1;
            if oldest_sent_at <= chat.oldest_sent_at || next_cursor.is_none() {
                break;
            }
            if pages >= MAX_REPAIR_PAGES {
                tracing::debug!(chat = %chat.chat_id, "archive media repair reached its page cap");
                break;
            }
            cursor = next_cursor;
        }
    }
    if all_completed {
        mark_archive_media_repair_done(ctx, account_id).await;
    }
}

/// Whether one repair failure would repeat for every chat of the account. Those stop the pass; a
/// transient error only costs the chat it happened on.
fn is_account_wide_repair_failure(err: &ConnectorError) -> bool {
    matches!(
        err,
        ConnectorError::Unauthorized
            | ConnectorError::PinBackupUnavailable
            | ConnectorError::PinRejected { .. }
            | ConnectorError::PinLockedOut
    )
}

fn log_repair_failure(chat_id: &str, err: &ConnectorError) {
    match err {
        // The same "this account has no backup" outcome the enrolment handler treats as a
        // capability rather than a warning.
        ConnectorError::PinBackupUnavailable => {
            tracing::debug!(chat = %chat_id, error = %err, "the account has no archive to repair")
        }
        ConnectorError::PinRejected { .. } | ConnectorError::PinLockedOut => {
            tracing::warn!(chat = %chat_id, error = %err, "the archive refused the repair")
        }
        _ => tracing::warn!(chat = %chat_id, error = %err, "archive media repair backfill failed"),
    }
}

async fn mark_archive_media_repair_done(ctx: &EngineContext, account_id: &str) {
    if let Err(err) = ctx
        .store
        .set_sync_cursor(account_id, ARCHIVE_MEDIA_REPAIR_SCOPE, REPAIR_DONE)
        .await
    {
        tracing::warn!(account = %account_id, error = %err, "cannot record the archive media repair as finished");
    }
}

async fn mark_archive_media_repair_abandoned(ctx: &EngineContext, account_id: &str) {
    if let Err(err) = ctx
        .store
        .set_sync_cursor(account_id, ARCHIVE_MEDIA_REPAIR_SCOPE, REPAIR_ABANDONED)
        .await
    {
        tracing::warn!(account = %account_id, error = %err, "cannot record the archive media repair as abandoned");
    }
}

/// Forgets the repair's marker, so a fresh enrolment starts the pass with its attempts again.
///
/// The PIN is the one thing the user can change about a failing archive: an account that spent its
/// attempts on `PinRejected` gets a real retry once the PIN is accepted, instead of staying
/// abandoned for good.
pub(crate) async fn clear_archive_media_repair_marker(ctx: &EngineContext, account_id: &str) {
    if let Err(err) = ctx
        .store
        .set_sync_cursor(account_id, ARCHIVE_MEDIA_REPAIR_SCOPE, "")
        .await
    {
        tracing::warn!(account = %account_id, error = %err, "cannot reset the archive media repair marker");
    }
}

/// Records that an account can only be used again after a fresh login, and tells the UI.
pub async fn mark_needs_relogin(ctx: &EngineContext, account_id: &str) {
    ctx.accounts.cancel_retry(account_id).await;
    if let Some(runtime) = ctx.accounts.get(account_id).await {
        runtime.set_connection_status(ConnectionStatusDto::Terminated);
    } else {
        ctx.accounts
            .set_pending_status(account_id, ConnectionStatusDto::Terminated)
            .await;
    }
    if let Err(err) = ctx
        .store
        .update_account_state(account_id, StoreAccountState::NeedsRelogin)
        .await
    {
        tracing::warn!(account = %account_id, error = %err, "cannot mark the account for re-login");
        return;
    }
    if let Ok(accounts) = accounts_dto(ctx).await {
        ctx.sink.emit(EngineEvent::AccountsChanged { accounts });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WakeReason {
    Elapsed,
    WallClockJump,
}

/// Sleeps for `delay`, waking early if the wall clock jumps forward relative to monotonic time
/// (such as when the host wakes from system sleep).
pub(crate) async fn sleep_or_wall_jump(delay: Duration, policy: &RetryPolicy) -> WakeReason {
    if delay.is_zero() {
        return WakeReason::Elapsed;
    }
    let mono_start = tokio::time::Instant::now();
    let wall_start = (policy.wall_clock)();
    let poll = policy.poll_interval.max(Duration::from_millis(1));
    loop {
        let mono_elapsed = mono_start.elapsed();
        if mono_elapsed >= delay {
            return WakeReason::Elapsed;
        }
        let remaining = delay.saturating_sub(mono_elapsed);
        tokio::time::sleep(remaining.min(poll)).await;

        let mono_after = mono_start.elapsed();
        let wall_after = (policy.wall_clock)();
        if let Ok(wall_elapsed) = wall_after.duration_since(wall_start)
            && wall_elapsed.saturating_sub(mono_after) >= policy.wall_jump_threshold
        {
            return WakeReason::WallClockJump;
        }
    }
}

fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        return u64::from_le_bytes(bytes);
    }
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// Applies ±25% uniform jitter to `base` using `sample` as the random source.
///
/// The result stays in `[base * 3/4, base * 5/4]` (at least 1 ms when `base` is non-zero).
pub(crate) fn jitter_duration_from(base: Duration, sample: u64) -> Duration {
    let base_ms = u64::try_from(base.as_millis()).unwrap_or(u64::MAX);
    if base_ms == 0 {
        return Duration::ZERO;
    }
    let spread = base_ms / 4;
    if spread == 0 {
        return base;
    }
    let span = spread.saturating_mul(2).saturating_add(1);
    let offset = sample % span;
    let jittered = base_ms.saturating_sub(spread).saturating_add(offset);
    Duration::from_millis(jittered.max(1))
}

fn jitter_duration(base: Duration) -> Duration {
    jitter_duration_from(base, random_u64())
}

fn startup_retry_delay(
    policy: &RetryPolicy,
    attempt: u32,
    retry_after: Option<Duration>,
) -> Duration {
    let shift = attempt.saturating_sub(1).min(16);
    let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
    let base = policy
        .initial_backoff
        .saturating_mul(factor)
        .min(policy.max_backoff);
    let jittered = jitter_duration(base);
    match retry_after {
        Some(min_wait) if min_wait > jittered => min_wait,
        _ => jittered,
    }
}

/// Base (un-jittered) exponential retry delay for `attempts`: `min(2^attempts s, 300 s)`.
fn base_retry_delay(attempts: i64) -> Duration {
    let exponent = u32::try_from(attempts.clamp(0, 9)).unwrap_or(9);
    Duration::from_secs(2u64.saturating_pow(exponent).min(300))
}

/// Retry delay of the account's outbox after a retryable connector failure (exponential backoff
/// capped at 300 s with ±25% jitter).
pub fn retry_delay(attempts: i64) -> Duration {
    jitter_duration(base_retry_delay(attempts))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[tokio::test]
    async fn messenger_restore_only_seeds_direct_encrypted_placeholders() {
        use alloy_connector::ChatKind::{Direct, Group};
        use alloy_storage::InMemorySecretStore;
        use alloy_store::{NewAccount, Store};
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(InMemorySecretStore::new());
        let ctx = EngineContext::with_store(
            Store::open_in_memory([7; 32]).unwrap(),
            dir.path().to_path_buf(),
            secrets.clone(),
            Arc::new(crate::factory::DefaultConnectorFactory::new(
                secrets,
                None,
                dir.path(),
            )),
        );
        let account = ctx
            .store
            .insert_account(NewAccount {
                account_id: None,
                network: StoreNetwork::Messenger,
                remote_user_id: Some("self".into()),
                display_name: None,
                state: StoreAccountState::Active,
            })
            .await
            .unwrap();
        for (id, kind, title, archived) in [
            ("e2ee:1@msgr", Direct, "username", false),
            ("e2ee:2@msgr", Direct, " UserName ", true),
            ("e2ee:3@msgr", Group, "username", false),
            ("e2ee:4@msgr", Direct, "Ada", true),
            ("5", Direct, "username", false),
        ] {
            crate::actor::apply_chat(
                &ctx,
                &account.account_id,
                RemoteChat {
                    stickers_as_photos: false,
                    remote_chat_id: id.into(),
                    kind,
                    title: title.into(),
                    avatar: None,
                    last_activity_at: 123,
                    unread_count: 7,
                    is_pinned: !archived,
                    pin_order: (!archived).then_some(2),
                    is_archived: archived,
                    is_muted: true,
                    parent_remote_chat_id: None,
                    is_forum: false,
                },
            )
            .await
            .unwrap();
        }
        let chats = load_placeholder_e2ee_chats(&ctx, &account.account_id).await;
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].remote_chat_id, "e2ee:1@msgr");
        assert!(chats[0].is_pinned);
        assert_eq!(chats[0].pin_order, Some(2));
        assert_eq!(chats[1].remote_chat_id, "e2ee:2@msgr");
        assert!(chats[1].is_archived && chats[1].is_muted);
        assert_eq!(chats[1].unread_count, 7);
        assert_eq!(chats[1].last_activity_at, 123);
    }

    #[test]
    fn retry_delay_grows_caps_and_jitters_within_bounds() {
        for (attempts, expected_secs) in [(0, 1u64), (1, 2), (4, 16), (20, 300)] {
            let base_ms = expected_secs * 1000;
            let min = Duration::from_millis(base_ms - base_ms / 4);
            let max = Duration::from_millis(base_ms + base_ms / 4);
            let mut seen = HashSet::new();
            for _ in 0..64 {
                let d = retry_delay(attempts);
                assert!(
                    d >= min && d <= max,
                    "attempts={attempts}: delay {d:?} outside [{min:?}, {max:?}]"
                );
                seen.insert(d);
            }
            assert!(
                seen.len() > 1,
                "attempts={attempts}: retry_delay must apply jitter, not a constant {seen:?}"
            );
        }
    }

    #[test]
    fn jitter_duration_from_hits_exact_bounds() {
        let base = Duration::from_secs(4);
        assert_eq!(jitter_duration_from(base, 0), Duration::from_millis(3000));
        assert_eq!(
            jitter_duration_from(base, 1000),
            Duration::from_millis(4000)
        );
        assert_eq!(
            jitter_duration_from(base, 2000),
            Duration::from_millis(5000)
        );
    }

    #[tokio::test]
    async fn sleep_or_wall_jump_wakes_immediately_on_clock_jump() {
        let wall_ms = Arc::new(AtomicU64::new(1_700_000_000_000));
        let clock_ref = wall_ms.clone();
        let policy = RetryPolicy {
            initial_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(300),
            poll_interval: Duration::from_millis(10),
            wall_jump_threshold: Duration::from_secs(5),
            wall_clock: Arc::new(move || {
                SystemTime::UNIX_EPOCH + Duration::from_millis(clock_ref.load(Ordering::SeqCst))
            }),
        };

        let waiter =
            tokio::spawn(async move { sleep_or_wall_jump(Duration::from_secs(60), &policy).await });
        tokio::time::sleep(Duration::from_millis(25)).await;
        // Simulate system sleep/wake advancing wall clock by 120 seconds.
        wall_ms.fetch_add(120_000, Ordering::SeqCst);

        let reason = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("must wake promptly on wall-clock jump")
            .expect("waiter task succeeded");
        assert_eq!(reason, WakeReason::WallClockJump);
    }
}
