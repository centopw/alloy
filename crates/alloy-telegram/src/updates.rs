//! Live updates: one task that owns grammers’ update stream and turns it into contract events.
//!
//! grammers’ message box already resolves update gaps (it asks Telegram for the missing range), so
//! this task only has to map what it sees. It runs for as long as the client pool lives, independent
//! of whether the host is listening: with no sink the events are dropped, which is what “events are
//! never replayed” means — the host gets history from [`crate::mapping`]-backed backfill instead.
//!
//! On a transport error the task reports [`ConnectionState::Offline`] and retries with backoff;
//! grammers re-establishes the connection underneath. The report names the attempt it just failed
//! and the delay it will really sleep, so the host shows this connector's own schedule instead of
//! guessing one. On a dead session it reports [`ConnectionState::NeedsRelogin`] and stops, because
//! no retry can succeed.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Weak};
use std::time::Duration;

use alloy_connector::{ConnectionState, ConnectorEvent};
use grammers_client::client::{Client, UpdateStream};
use grammers_client::message::Message as GrammersMessage;
use grammers_client::update::Update;
use grammers_tl_types as tl;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep};
use tracing::{debug, warn};

use crate::connector::{Inner, Shared};
use crate::error;
use crate::mapping::{self, PeerKindTag};

/// First delay before retrying a failed update read.
const BACKOFF_START: Duration = Duration::from_secs(1);
/// Longest base delay between update-read retries, before jitter.
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// How often the ping watchdog verifies an idle connection.
pub(crate) const PING_INTERVAL: Duration = Duration::from_secs(30);
/// Maximum wait for a watchdog or recovery pong before treating the socket as dead.
pub(crate) const PONG_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the session checkpoint is checked and flushed when dirty.
pub(crate) const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(60);
/// Upper bound on immediately-ready updates drained before a single checkpoint or rebuild so a
/// continuous burst cannot starve `Flush` or `Rebuild`; hitting it skips syncing so undelivered
/// updates stay replayable.
const MAX_DRAIN_PER_SYNC: usize = 4096;

/// Control messages sent from [`crate::TelegramConnector`] to a running update pump.
pub(crate) enum PumpCommand {
    /// Flush the update-state checkpoint and emit `SessionUpdated`, then notify the caller.
    Flush(oneshot::Sender<()>),
    /// Re-verify liveness and emit `ConnectionState::Online` once verified (used when a fresh sink
    /// is attached to an already-running pump).
    VerifyLiveness,
    /// Treat the current pool as stalled and rebuild it on the normal retry schedule.
    ///
    /// Sent when a request timed out: the pump owns the stream and the schedule, so it is the one
    /// that must replace the pool instead of the caller tearing its stream down.
    Rebuild(String),
}

/// Outcome of a single lightweight liveness probe (`Ping`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    Ok,
    DeadSession,
    /// No pong within the timeout: the socket is dead, rebuild the pool.
    TimedOut,
    /// The pool is gone (`InvocationError::Dropped`), so a rebuild is the only way forward.
    PoolGone(String),
    /// Transport failure that leaves the pool usable: retry on the same one.
    Failed(String),
}

/// One event produced by reading the update stream.
pub(crate) enum StreamItem {
    Update(Box<Update>),
    DeadSession,
    /// Transport failure that leaves the pool usable: retry on the same one.
    Error(String),
    /// The pool is gone (`InvocationError::Dropped`): only a rebuilt pool can read again.
    PoolGone(String),
}

/// Timing knobs for the update pump, injectable for deterministic unit tests.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PumpTiming {
    pub backoff_start: Duration,
    pub backoff_max: Duration,
    pub ping_interval: Duration,
    pub pong_timeout: Duration,
    pub checkpoint_interval: Duration,
}

impl PumpTiming {
    pub(crate) const PRODUCTION: Self = Self {
        backoff_start: BACKOFF_START,
        backoff_max: BACKOFF_MAX,
        ping_interval: PING_INTERVAL,
        pong_timeout: PONG_TIMEOUT,
        checkpoint_interval: CHECKPOINT_INTERVAL,
    };
}

/// Lightweight transport liveness probe, cloneable so it runs alongside the update stream without
/// cancelling `stream.next()`.
pub(crate) trait LivenessProber: Clone + Send + Sync + 'static {
    fn probe(&self, timeout: Duration) -> impl Future<Output = ProbeOutcome> + Send;
}

/// Source of Telegram updates plus checkpoint sync and pool rebuild hooks.
pub(crate) trait UpdateSource: Send {
    type Prober: LivenessProber;

    fn next_update(&mut self) -> impl Future<Output = StreamItem> + Send;
    fn sync_checkpoint(&self) -> impl Future<Output = Result<(), String>> + Send;
    fn rebuild(&mut self) -> impl Future<Output = Result<Self::Prober, String>> + Send;
}

#[derive(Clone)]
struct LiveProber {
    client: Client,
}

impl LivenessProber for LiveProber {
    async fn probe(&self, timeout: Duration) -> ProbeOutcome {
        let request = tl::functions::Ping {
            ping_id: crate::connector::next_random_id(),
        };
        match tokio::time::timeout(timeout, self.client.invoke(&request)).await {
            Ok(Ok(_pong)) => ProbeOutcome::Ok,
            Ok(Err(error)) if error::is_dead_session(&error) => ProbeOutcome::DeadSession,
            Ok(Err(error)) if error::is_pool_gone(&error) => {
                ProbeOutcome::PoolGone(error.to_string())
            }
            Ok(Err(error)) => ProbeOutcome::Failed(error.to_string()),
            Err(_) => ProbeOutcome::TimedOut,
        }
    }
}

struct LiveUpdateSource {
    shared: Arc<Shared>,
    inner: Weak<Mutex<Inner>>,
    generation: u64,
    stream: UpdateStream,
}

impl UpdateSource for LiveUpdateSource {
    type Prober = LiveProber;

    async fn next_update(&mut self) -> StreamItem {
        match self.stream.next().await {
            Ok(update) => StreamItem::Update(Box::new(update)),
            Err(error) if error::is_dead_session(&error) => StreamItem::DeadSession,
            Err(error) if error::is_pool_gone(&error) => StreamItem::PoolGone(error.to_string()),
            Err(error) => StreamItem::Error(error.to_string()),
        }
    }

    async fn sync_checkpoint(&self) -> Result<(), String> {
        self.stream
            .sync_update_state()
            .await
            .map_err(|error| error.to_string())
    }

    async fn rebuild(&mut self) -> Result<Self::Prober, String> {
        let (client, stream, generation) =
            crate::connector::rebuild_pool_for_pump(&self.shared, &self.inner, self.generation)
                .await?;
        self.stream = stream;
        self.generation = generation;
        Ok(LiveProber { client })
    }
}

/// Runs the production update pump until the session dies, the connector stops, or the pool is
/// dropped.
///
/// `Connector::start` reports `Connecting`; this task verifies liveness (via a `Ping` probe or a
/// received update) before reporting `Online`, runs an active ping watchdog that rebuilds the pool
/// on pong timeout, probes liveness while recovering from disconnects, and flushes dirty session
/// checkpoints on a timer even when updates are quiet.
pub(crate) async fn run(
    shared: Arc<Shared>,
    client: Client,
    stream: UpdateStream,
    inner: Weak<Mutex<Inner>>,
    generation: u64,
    commands: mpsc::Receiver<PumpCommand>,
) {
    let source = LiveUpdateSource {
        shared: Arc::clone(&shared),
        inner,
        generation,
        stream,
    };
    let prober = LiveProber { client };
    run_with_driver(shared, source, prober, commands, PumpTiming::PRODUCTION).await;
}

enum LoopAction {
    Stream(StreamItem),
    ProbeFailed(ProbeOutcome),
    /// The connector reported a stalled pool; rebuild it like any other transport failure.
    Rebuild(String),
    Checkpoint,
    Flush(oneshot::Sender<()>),
    Stopped,
}

/// Why the pump reports `Offline`, and whether the pool must be rebuilt before retrying.
///
/// `None` means the action is not a transport failure.
fn transport_failure(action: &LoopAction) -> Option<(String, bool)> {
    Some(match action {
        LoopAction::Stream(StreamItem::Error(reason)) => (reason.clone(), false),
        LoopAction::Stream(StreamItem::PoolGone(reason)) => (reason.clone(), true),
        LoopAction::ProbeFailed(ProbeOutcome::TimedOut) => {
            ("telegram ping timed out".to_string(), true)
        }
        LoopAction::ProbeFailed(ProbeOutcome::PoolGone(reason)) => (reason.clone(), true),
        LoopAction::ProbeFailed(ProbeOutcome::Failed(reason)) => (reason.clone(), false),
        LoopAction::Rebuild(reason) => (reason.clone(), true),
        _ => return None,
    })
}

/// Core update-pump state machine, shared by production and unit tests.
pub(crate) async fn run_with_driver<S: UpdateSource>(
    shared: Arc<Shared>,
    mut source: S,
    mut prober: S::Prober,
    mut commands: mpsc::Receiver<PumpCommand>,
    timing: PumpTiming,
) {
    // Consecutive failures of the update stream or liveness probe; `0` when healthy.
    let mut failures: u32 = 0;
    // Starts `false`: `Connector::start` only reports `Connecting`, and we wait until the
    // connection + pump are verified live before reporting `Online`.
    let mut online = false;
    let mut active_probe: Option<std::pin::Pin<Box<dyn Future<Output = ProbeOutcome> + Send>>> =
        None;
    let ping_sleep = sleep(timing.ping_interval);
    tokio::pin!(ping_sleep);
    let mut checkpoint_tick = interval_at(
        Instant::now() + timing.checkpoint_interval,
        timing.checkpoint_interval,
    );
    checkpoint_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut pending_item: Option<StreamItem> = None;

    loop {
        let action = if let Some(item) = pending_item.take() {
            LoopAction::Stream(item)
        } else {
            let mut next_fut = std::pin::pin!(source.next_update());
            loop {
                if !online && active_probe.is_none() {
                    let probe_client = prober.clone();
                    let timeout = timing.pong_timeout;
                    active_probe = Some(Box::pin(async move { probe_client.probe(timeout).await }));
                }

                tokio::select! {
                    item = &mut next_fut => {
                        break LoopAction::Stream(item);
                    }
                    outcome = async {
                        active_probe
                            .as_mut()
                            .expect("guarded by active_probe.is_some()")
                            .await
                    }, if active_probe.is_some() => {
                        active_probe = None;
                        match outcome {
                            ProbeOutcome::Ok => {
                                failures = 0;
                                if !online {
                                    online = true;
                                    shared
                                        .emit(ConnectorEvent::Connection {
                                            state: ConnectionState::Online,
                                        })
                                        .await;
                                }
                                ping_sleep
                                    .as_mut()
                                    .reset(Instant::now() + timing.ping_interval);
                            }
                            other => break LoopAction::ProbeFailed(other),
                        }
                    }
                    () = &mut ping_sleep, if online && active_probe.is_none() => {
                        let probe_client = prober.clone();
                        let timeout = timing.pong_timeout;
                        active_probe = Some(Box::pin(async move { probe_client.probe(timeout).await }));
                    }
                    _ = checkpoint_tick.tick() => {
                        if shared.is_dirty_or_dc_changed() {
                            break LoopAction::Checkpoint;
                        }
                    }
                    command = commands.recv() => {
                        match command {
                            Some(PumpCommand::Flush(reply)) => break LoopAction::Flush(reply),
                            Some(PumpCommand::VerifyLiveness) => {
                                online = false;
                                active_probe = None;
                            }
                            Some(PumpCommand::Rebuild(reason)) => {
                                break LoopAction::Rebuild(reason);
                            }
                            None => break LoopAction::Stopped,
                        }
                    }
                }
            }
        };

        match transport_failure(&action) {
            Some((reason, rebuild_pool)) => {
                warn!(error = %reason, rebuild_pool, "telegram connection failed; retrying");
                online = false;
                active_probe = None;
                failures = failures.saturating_add(1);
                let retry_in = retry_delay_in(failures, timing.backoff_start, timing.backoff_max);
                shared
                    .emit(ConnectorEvent::Connection {
                        state: ConnectionState::Offline {
                            reason,
                            attempt: Some(failures),
                            next_retry_millis: Some(retry_in.as_millis() as u64),
                        },
                    })
                    .await;
                // Serve the reported delay first: the host counts down this one, and the rebuild
                // happens after it, not inside it. A stalled-pool report that arrives meanwhile
                // forces the rebuild but never shortens the delay.
                let rebuild_pool =
                    match sleep_or_command(retry_in, &mut commands, &shared, &mut source).await {
                        SleepOutcome::Retry => rebuild_pool,
                        SleepOutcome::Rebuild => true,
                        SleepOutcome::DeadSession => {
                            debug!("telegram session is dead");
                            shared
                                .emit(ConnectorEvent::Connection {
                                    state: ConnectionState::NeedsRelogin,
                                })
                                .await;
                            return;
                        }
                        SleepOutcome::Stop => return,
                    };
                if rebuild_pool {
                    // Deliver any updates already buffered in the stream before persisting
                    // end-of-batch message-box state and dropping the old stream.
                    let drain = drain_ready_updates(&shared, &mut source, None).await;
                    if drain.complete {
                        // Best-effort snapshot of the update state before the stream goes away.
                        let _ = source.sync_checkpoint().await;
                    }
                    if matches!(drain.trailing, Some(StreamItem::DeadSession)) {
                        debug!("telegram session is dead");
                        shared
                            .emit(ConnectorEvent::Connection {
                                state: ConnectionState::NeedsRelogin,
                            })
                            .await;
                        return;
                    }
                    // Creating a stream is local (it loads the stored update state), so a rebuild
                    // fails only for internal reasons: the pool was stopped or already replaced
                    // under the pump. That is not a reason to stop either: the pump keeps the
                    // countdown it just reported, probes again after it, and a later rebuild
                    // succeeds once it is the one replacing the pool.
                    match source.rebuild().await {
                        Ok(new_prober) => prober = new_prober,
                        Err(error) => {
                            warn!(error = %error, "telegram pool rebuild failed; retrying");
                        }
                    }
                }
            }
            None => match action {
                LoopAction::Stream(StreamItem::Update(update)) => {
                    failures = 0;
                    if !online {
                        online = true;
                        active_probe = None;
                        shared
                            .emit(ConnectorEvent::Connection {
                                state: ConnectionState::Online,
                            })
                            .await;
                    }
                    ping_sleep
                        .as_mut()
                        .reset(Instant::now() + timing.ping_interval);
                    shared.mark_dirty();
                    handle(&shared, *update).await;
                    if shared.checkpoint_due() {
                        let drain = checkpoint(&shared, &mut source, Some(&mut online)).await;
                        if drain.drained > 0 {
                            ping_sleep
                                .as_mut()
                                .reset(Instant::now() + timing.ping_interval);
                        }
                        pending_item = drain.trailing;
                    }
                }
                LoopAction::Stream(StreamItem::DeadSession)
                | LoopAction::ProbeFailed(ProbeOutcome::DeadSession) => {
                    debug!("telegram session is dead");
                    shared
                        .emit(ConnectorEvent::Connection {
                            state: ConnectionState::NeedsRelogin,
                        })
                        .await;
                    return;
                }
                LoopAction::Checkpoint => {
                    let drain = checkpoint(&shared, &mut source, Some(&mut online)).await;
                    if drain.drained > 0 {
                        failures = 0;
                        active_probe = None;
                        ping_sleep
                            .as_mut()
                            .reset(Instant::now() + timing.ping_interval);
                    }
                    pending_item = drain.trailing;
                }
                LoopAction::Flush(reply) => {
                    let drain = checkpoint(&shared, &mut source, Some(&mut online)).await;
                    if drain.drained > 0 {
                        failures = 0;
                        active_probe = None;
                        ping_sleep
                            .as_mut()
                            .reset(Instant::now() + timing.ping_interval);
                    }
                    pending_item = drain.trailing;
                    let _ = reply.send(());
                }
                LoopAction::Stopped => return,
                _ => unreachable!("transport failures are handled before this match"),
            },
        }
    }
}

/// How a retry backoff ends: the delay elapsed, the connector reported a stalled pool, the
/// session died while draining for a flush, or the pool was stopped.
enum SleepOutcome {
    Retry,
    Rebuild,
    DeadSession,
    Stop,
}

/// Sleeps for `delay` during retry backoff while remaining responsive to `Flush` / shutdown.
///
/// Returns [`SleepOutcome::Stop`] if the command channel closed (meaning the pool was stopped). A
/// stalled-pool report does not cut the delay short: it is remembered and turns the outcome into
/// [`SleepOutcome::Rebuild`] once the delay has been served.
async fn sleep_or_command<S: UpdateSource>(
    delay: Duration,
    commands: &mut mpsc::Receiver<PumpCommand>,
    shared: &Shared,
    source: &mut S,
) -> SleepOutcome {
    let timer = sleep(delay);
    tokio::pin!(timer);
    let mut rebuild_requested = false;
    loop {
        tokio::select! {
            () = &mut timer => {
                return if rebuild_requested {
                    SleepOutcome::Rebuild
                } else {
                    SleepOutcome::Retry
                };
            }
            command = commands.recv() => match command {
                Some(PumpCommand::Flush(reply)) => {
                    let drain = checkpoint(shared, source, None).await;
                    let _ = reply.send(());
                    if matches!(drain.trailing, Some(StreamItem::DeadSession)) {
                        return SleepOutcome::DeadSession;
                    }
                }
                Some(PumpCommand::VerifyLiveness) => return SleepOutcome::Retry,
                Some(PumpCommand::Rebuild(_)) => rebuild_requested = true,
                None => return SleepOutcome::Stop,
            },
        }
    }
}

/// Base delay before the attempt after the `failures`th consecutive failure: `start` doubled
/// once per failure, capped at `max` — 1 s, 2 s, 4 s, ... 30 s.
fn base_retry_delay(failures: u32, start: Duration, max: Duration) -> Duration {
    let doublings = failures.saturating_sub(1).min(5);
    (start * (1_u32 << doublings)).min(max)
}

/// Applies deterministic ±25% jitter from `seed` to the capped exponential backoff.
fn retry_delay_with_seed(failures: u32, start: Duration, max: Duration, seed: u64) -> Duration {
    let base = base_retry_delay(failures, start, max);
    let base_ms = u64::try_from(base.as_millis()).unwrap_or(u64::MAX);
    let delta = base_ms / 4;
    if delta == 0 {
        return base;
    }
    let span = delta.saturating_mul(2).saturating_add(1);
    let offset = seed % span;
    Duration::from_millis(base_ms - delta + offset)
}

fn next_jitter_seed() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.finish()
}

fn retry_delay_in(failures: u32, start: Duration, max: Duration) -> Duration {
    retry_delay_with_seed(failures, start, max, next_jitter_seed())
}

/// Delay before the attempt after the `failures`th consecutive failure, with ±25% jitter.
#[cfg(test)]
fn retry_delay(failures: u32) -> Duration {
    retry_delay_in(failures, BACKOFF_START, BACKOFF_MAX)
}

/// Polls `fut` once with a no-op waker, returning `Some` only if it resolves immediately without
/// waiting on network I/O or timers.
fn poll_ready_once<F: Future>(fut: F) -> Option<F::Output> {
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match fut.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(output) => Some(output),
        std::task::Poll::Pending => None,
    }
}

/// Result of draining immediately-ready updates from an [`UpdateSource`].
struct DrainOutcome {
    /// True once no buffered ready update remains, so syncing update state will not advance past
    /// an undelivered item.
    complete: bool,
    /// Number of buffered updates delivered during this drain.
    drained: usize,
    /// Non-update stream item encountered once ready updates were exhausted.
    trailing: Option<StreamItem>,
}

/// Delivers every update already buffered inside `source` without awaiting new network batches and
/// without nested checkpoints.
///
/// grammers' `UpdateStream` buffers a batch whose `MessageBox` state has already advanced to the
/// end of the batch, so every ready item must be handled before `sync_checkpoint()` persists it.
async fn drain_ready_updates<S: UpdateSource>(
    shared: &Shared,
    source: &mut S,
    mut online: Option<&mut bool>,
) -> DrainOutcome {
    let mut drained = 0usize;
    for _ in 0..MAX_DRAIN_PER_SYNC {
        match poll_ready_once(source.next_update()) {
            Some(StreamItem::Update(update)) => {
                drained += 1;
                if let Some(is_online) = online.as_deref_mut()
                    && !*is_online
                {
                    *is_online = true;
                    shared
                        .emit(ConnectorEvent::Connection {
                            state: ConnectionState::Online,
                        })
                        .await;
                }
                shared.mark_dirty();
                handle(shared, *update).await;
            }
            Some(other) => {
                return DrainOutcome {
                    complete: true,
                    drained,
                    trailing: Some(other),
                };
            }
            None => {
                return DrainOutcome {
                    complete: true,
                    drained,
                    trailing: None,
                };
            }
        }
    }
    DrainOutcome {
        complete: false,
        drained,
        trailing: None,
    }
}

/// Persists the update-state checkpoint so a restart resumes near the same point.
async fn checkpoint<S: UpdateSource>(
    shared: &Shared,
    source: &mut S,
    online: Option<&mut bool>,
) -> DrainOutcome {
    let drain = drain_ready_updates(shared, source, online).await;
    if !drain.complete {
        warn!(
            limit = MAX_DRAIN_PER_SYNC,
            "skipping telegram update-state checkpoint while buffered updates remain"
        );
        return drain;
    }
    match source.sync_checkpoint().await {
        Ok(()) => {
            shared.mark_checkpoint();
            if let Err(error) = shared.emit_session().await {
                debug!(error = %error, "cannot emit the telegram session checkpoint");
            }
        }
        Err(error) => warn!(error = %error, "cannot persist the telegram update state"),
    }
    drain
}

async fn handle(shared: &Shared, update: Update) {
    match update {
        Update::NewMessage(message) => {
            let message: &GrammersMessage = &message;
            remember(shared, message).await;
            let Some(chat_id) =
                mapping::message_chat_in(&message.raw, is_forum_message(shared, &message.raw))
            else {
                debug!(id = message.id(), "telegram message without a peer");
                return;
            };
            let txn_id = shared.txn_of(message.id());
            let Some(mut mapped) =
                mapping::message_from_raw(&message.raw, &chat_id, shared.self_bare_id(), txn_id)
            else {
                return;
            };
            mapped.sender = mapping::sender_profile(
                message.sender().and_then(mapping::entry_from_peer),
                &mapped,
            );
            shared
                .emit(ConnectorEvent::Message { message: mapped })
                .await;
        }
        Update::MessageEdited(message) => {
            let message: &GrammersMessage = &message;
            remember(shared, message).await;
            let Some(chat_id) =
                mapping::message_chat_in(&message.raw, is_forum_message(shared, &message.raw))
            else {
                return;
            };
            let (body, formatted) = match &message.raw {
                tl::enums::Message::Message(raw) => {
                    mapping::text_and_formatted(&raw.message, raw.entities.as_deref())
                }
                _ => (None, None),
            };
            let edited_at = mapping::raw_date(&message.raw)
                .map(mapping::seconds_to_ms)
                .unwrap_or_else(mapping::now_ms);
            shared
                .emit(ConnectorEvent::MessageEdited {
                    remote_chat_id: chat_id,
                    remote_msg_id: mapping::message_id(&message.raw).to_string(),
                    body,
                    formatted,
                    edited_at,
                })
                .await;
        }
        Update::MessageDeleted(deletion) => {
            let channel_chat = deletion
                .channel_id()
                .map(|id| mapping::encode_peer(PeerKindTag::Channel, id));
            for id in deletion.into_messages() {
                let chat_id = channel_chat.clone().or_else(|| shared.chat_of_message(id));
                match chat_id {
                    Some(remote_chat_id) => {
                        shared.forget_message(id);
                        shared
                            .emit(ConnectorEvent::MessageDeleted {
                                remote_chat_id,
                                remote_msg_id: id.to_string(),
                            })
                            .await;
                    }
                    None => debug!(msg_id = id, "cannot attribute a deleted telegram message"),
                }
            }
        }
        Update::Raw(raw) => handle_raw(shared, &raw.raw).await,
        // Bot-only updates (callbacks, inline queries) have no meaning for a personal account.
        _ => {}
    }
}

async fn handle_raw(shared: &Shared, update: &tl::enums::Update) {
    match update {
        tl::enums::Update::UserTyping(typing) => {
            let chat = mapping::encode_peer(PeerKindTag::User, typing.user_id);
            shared
                .emit(ConnectorEvent::Typing {
                    remote_user_id: chat.clone(),
                    remote_chat_id: chat,
                    typing: is_typing(&typing.action),
                })
                .await;
        }
        tl::enums::Update::ChatUserTyping(typing) => {
            let Some(user) = mapping::tl_peer(&typing.from_id) else {
                return;
            };
            shared
                .emit(ConnectorEvent::Typing {
                    remote_chat_id: mapping::encode_peer(PeerKindTag::Chat, typing.chat_id),
                    remote_user_id: mapping::encode_peer(user.0, user.1),
                    typing: is_typing(&typing.action),
                })
                .await;
        }
        tl::enums::Update::ChannelUserTyping(typing) => {
            let Some(user) = mapping::tl_peer(&typing.from_id) else {
                return;
            };
            shared
                .emit(ConnectorEvent::Typing {
                    remote_chat_id: {
                        let forum = mapping::encode_peer(PeerKindTag::Channel, typing.channel_id);
                        let top = typing.top_msg_id.filter(|_| shared.is_forum(&forum));
                        mapping::topic_chat_id(&forum, top)
                    },
                    remote_user_id: mapping::encode_peer(user.0, user.1),
                    typing: is_typing(&typing.action),
                })
                .await;
        }
        tl::enums::Update::ReadHistoryInbox(read) => {
            // Only direct chats say who read: the peer is the only other participant there.
            let Some((kind, bare_id)) = mapping::tl_peer(&read.peer) else {
                return;
            };
            if kind != PeerKindTag::User {
                debug!("telegram read receipt without a reader identity");
                return;
            }
            let chat = mapping::encode_peer(kind, bare_id);
            shared
                .emit(ConnectorEvent::ReadMarker {
                    remote_chat_id: chat.clone(),
                    remote_user_id: chat,
                    up_to_remote_msg_id: read.max_id.to_string(),
                })
                .await;
        }
        tl::enums::Update::ReadHistoryOutbox(read) => {
            // This account read the chat on another device.
            let Some((kind, bare_id)) = mapping::tl_peer(&read.peer) else {
                return;
            };
            let Some(myself) = shared.self_profile() else {
                return;
            };
            shared
                .emit(ConnectorEvent::ReadMarker {
                    remote_chat_id: mapping::encode_peer(kind, bare_id),
                    remote_user_id: myself.remote_user_id,
                    up_to_remote_msg_id: read.max_id.to_string(),
                })
                .await;
        }
        tl::enums::Update::MessageReactions(changed) => {
            let Some((kind, bare_id)) = mapping::tl_peer(&changed.peer) else {
                return;
            };
            let forum = mapping::encode_peer(kind, bare_id);
            let chat = mapping::topic_chat_id(
                &forum,
                changed.top_msg_id.filter(|_| shared.is_forum(&forum)),
            );
            // Single-constructor boxed types convert infallibly, so no variant has to be named.
            let reactions: tl::types::MessageReactions = changed.reactions.clone().into();
            let Some(recent) = reactions.recent_reactions else {
                return;
            };
            for entry in recent {
                let entry: tl::types::MessagePeerReaction = entry.into();
                let tl::enums::Reaction::Emoji(reaction) = &entry.reaction else {
                    continue;
                };
                let Some((kind, bare_id)) = mapping::tl_peer(&entry.peer_id) else {
                    continue;
                };
                shared
                    .emit(ConnectorEvent::Reaction {
                        remote_chat_id: chat.clone(),
                        remote_msg_id: changed.msg_id.to_string(),
                        sender_remote_id: mapping::encode_peer(kind, bare_id),
                        emoji: reaction.emoticon.clone(),
                        added: true,
                    })
                    .await;
            }
        }
        tl::enums::Update::DialogPinned(change) => {
            // The archive keeps a pinned list of its own that the host does not show.
            if change.folder_id == Some(1) {
                return;
            }
            let Some(remote_chat_id) = dialog_peer_id(&change.peer) else {
                return;
            };
            shared
                .emit(ConnectorEvent::ChatPinned {
                    remote_chat_id,
                    pinned: change.pinned,
                })
                .await;
        }
        tl::enums::Update::PinnedDialogs(change) => {
            if change.folder_id == Some(1) {
                return;
            }
            // Without `order` Telegram only says the list changed; the next dialog listing
            // carries the actual order, so there is nothing to report yet.
            let Some(order) = &change.order else {
                return;
            };
            let remote_chat_ids: Vec<String> = order.iter().filter_map(dialog_peer_id).collect();
            shared
                .emit(ConnectorEvent::PinnedChatsReordered { remote_chat_ids })
                .await;
        }
        tl::enums::Update::PinnedMessages(change) => {
            let Some((kind, bare_id)) = mapping::tl_peer(&change.peer) else {
                return;
            };
            let chat = mapping::encode_peer(kind, bare_id);
            emit_message_pins(shared, &chat, &change.messages, change.pinned).await;
        }
        tl::enums::Update::PinnedChannelMessages(change) => {
            let chat = mapping::encode_peer(PeerKindTag::Channel, change.channel_id);
            emit_message_pins(shared, &chat, &change.messages, change.pinned).await;
        }
        tl::enums::Update::StickerSets(_)
        | tl::enums::Update::NewStickerSet(_)
        | tl::enums::Update::StickerSetsOrder(_)
        | tl::enums::Update::RecentStickers
        | tl::enums::Update::FavedStickers => {
            shared.emit(ConnectorEvent::StickersChanged).await;
        }
        // The outstanding QR token changed because another client asked for one. The host refreshes
        // by submitting `QrRefresh`, which always re-exports, so nothing is forwarded here.
        tl::enums::Update::LoginToken => debug!("telegram login token changed"),
        _ => {}
    }
}

/// The connector id of a dialog peer, or `None` for the archive folder and community pseudo-peers.
fn dialog_peer_id(peer: &tl::enums::DialogPeer) -> Option<String> {
    match peer {
        tl::enums::DialogPeer::Peer(dialog) => {
            let (kind, bare_id) = mapping::tl_peer(&dialog.peer)?;
            Some(mapping::encode_peer(kind, bare_id))
        }
        tl::enums::DialogPeer::Folder(_) | tl::enums::DialogPeer::Community(_) => None,
    }
}

/// Reports one `MessagePinned` per message id of a pin update.
async fn emit_message_pins(shared: &Shared, chat: &str, messages: &[i32], pinned: bool) {
    for id in messages {
        shared
            .emit(ConnectorEvent::MessagePinned {
                remote_chat_id: chat.to_string(),
                remote_msg_id: id.to_string(),
                pinned,
            })
            .await;
    }
}

/// Whether a message belongs to a channel the connector knows to be a forum.
///
/// Only a forum’s messages carry topic routing, so this is the gate `message_chat_in` needs.
fn is_forum_message(shared: &Shared, raw: &tl::enums::Message) -> bool {
    mapping::message_chat(raw).is_some_and(|chat| shared.is_forum(&chat))
}

/// `sendMessageCancelAction` stops an indicator; every other action shows one.
fn is_typing(action: &tl::enums::SendMessageAction) -> bool {
    !matches!(
        action,
        tl::enums::SendMessageAction::SendMessageCancelAction
    )
}

/// Adds the message’s chat and sender peers to the resolvable cache.
async fn remember(shared: &Shared, message: &GrammersMessage) {
    if let Some(peer) = message.peer()
        && let Ok(Some(reference)) = peer.to_ref().await
    {
        shared.remember_peer(reference);
        if let Some(entry) = mapping::entry_from_peer(peer)
            && entry.is_forum
        {
            shared.remember_forum(&entry.id);
        }
    }
    if let Some(sender) = message.sender()
        && let Ok(Some(reference)) = sender.to_ref().await
    {
        shared.remember_peer(reference);
    }
}

/// Bounded message-id → chat/txn map, so a delete without a chat id and the echo of a local send
/// can still be attributed.
///
/// Telegram’s non-channel deletes carry only message ids, and message ids are per-account there, so
/// a single id → chat entry is unambiguous for that account.
pub(crate) struct MessageIndex {
    entries: HashMap<i32, IndexEntry>,
    order: VecDeque<i32>,
    capacity: usize,
}

struct IndexEntry {
    chat: String,
    txn_id: Option<String>,
}

impl MessageIndex {
    /// Creates an index that forgets the oldest entry once `capacity` ids are remembered.
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// Remembers where a message was sent and, for a local send, which transaction it answers.
    pub(crate) fn insert(&mut self, id: i32, chat: String, txn_id: Option<String>) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.chat = chat;
            if txn_id.is_some() {
                entry.txn_id = txn_id;
            }
            return;
        }
        while self.order.len() >= self.capacity {
            match self.order.pop_front() {
                Some(oldest) => {
                    self.entries.remove(&oldest);
                }
                None => break,
            }
        }
        self.order.push_back(id);
        self.entries.insert(id, IndexEntry { chat, txn_id });
    }

    /// The chat a remembered message belongs to.
    pub(crate) fn chat(&self, id: i32) -> Option<String> {
        self.entries.get(&id).map(|entry| entry.chat.clone())
    }

    /// The transaction id of a locally sent message, while it is remembered.
    pub(crate) fn txn_id(&self, id: i32) -> Option<String> {
        self.entries.get(&id).and_then(|entry| entry.txn_id.clone())
    }

    /// Forgets a message that was deleted or consumed.
    pub(crate) fn remove(&mut self, id: i32) {
        if self.entries.remove(&id).is_some() {
            self.order.retain(|remembered| *remembered != id);
        }
    }

    /// How many ids are remembered.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> MessageIndex {
        MessageIndex::new(3)
    }

    #[test]
    fn the_index_remembers_chats_and_transactions() {
        let mut index = index();
        index.insert(10, "u1".to_string(), None);
        index.insert(11, "u1".to_string(), Some("txn-a".to_string()));

        assert_eq!(index.chat(10).as_deref(), Some("u1"));
        assert_eq!(index.txn_id(10), None);
        assert_eq!(index.txn_id(11).as_deref(), Some("txn-a"));
        assert_eq!(index.chat(12), None);
    }

    #[test]
    fn the_index_forgets_the_oldest_ids_first() {
        let mut index = index();
        index.insert(1, "u1".to_string(), None);
        index.insert(2, "u1".to_string(), None);
        index.insert(3, "u1".to_string(), None);
        index.insert(4, "u1".to_string(), None);

        assert_eq!(index.len(), 3);
        assert_eq!(index.chat(1), None);
        assert_eq!(index.chat(4).as_deref(), Some("u1"));
    }

    #[test]
    fn reinserting_an_id_does_not_grow_the_index() {
        let mut index = index();
        index.insert(7, "u1".to_string(), None);
        index.insert(7, "u1".to_string(), Some("txn-b".to_string()));

        assert_eq!(index.len(), 1);
        assert_eq!(index.txn_id(7).as_deref(), Some("txn-b"));
    }

    #[test]
    fn removing_an_id_frees_it() {
        let mut index = index();
        index.insert(5, "u1".to_string(), None);
        index.remove(5);

        assert_eq!(index.len(), 0);
        assert_eq!(index.chat(5), None);

        index.insert(6, "u2".to_string(), None);
        assert_eq!(index.chat(6).as_deref(), Some("u2"));
    }

    #[test]
    fn only_the_cancel_action_stops_a_typing_indicator() {
        assert!(!is_typing(&tl::types::SendMessageCancelAction {}.into()));
        assert!(is_typing(&tl::types::SendMessageTypingAction {}.into()));
        assert!(is_typing(
            &tl::types::SendMessageUploadDocumentAction { progress: 40 }.into()
        ));
    }

    #[test]
    fn retry_delay_doubles_with_jitter_within_bounds() {
        // Base schedule doubles 1 s -> 2 s -> 4 s -> 8 s -> 16 s -> 30 s cap; 0 stays at 1 s.
        assert_eq!(
            base_retry_delay(0, BACKOFF_START, BACKOFF_MAX),
            Duration::from_secs(1)
        );
        assert_eq!(
            base_retry_delay(1, BACKOFF_START, BACKOFF_MAX),
            Duration::from_secs(1)
        );
        assert_eq!(
            base_retry_delay(2, BACKOFF_START, BACKOFF_MAX),
            Duration::from_secs(2)
        );
        assert_eq!(
            base_retry_delay(3, BACKOFF_START, BACKOFF_MAX),
            Duration::from_secs(4)
        );
        assert_eq!(
            base_retry_delay(4, BACKOFF_START, BACKOFF_MAX),
            Duration::from_secs(8)
        );
        assert_eq!(
            base_retry_delay(5, BACKOFF_START, BACKOFF_MAX),
            Duration::from_secs(16)
        );
        assert_eq!(base_retry_delay(6, BACKOFF_START, BACKOFF_MAX), BACKOFF_MAX);
        assert_eq!(
            base_retry_delay(30, BACKOFF_START, BACKOFF_MAX),
            BACKOFF_MAX
        );

        // Deterministic seed extremes cover exact ±25% bounds.
        assert_eq!(
            retry_delay_with_seed(1, BACKOFF_START, BACKOFF_MAX, 0),
            Duration::from_millis(750)
        );
        assert_eq!(
            retry_delay_with_seed(1, BACKOFF_START, BACKOFF_MAX, 500),
            Duration::from_millis(1_250)
        );
        assert_eq!(
            retry_delay_with_seed(6, BACKOFF_START, BACKOFF_MAX, 0),
            Duration::from_millis(22_500)
        );
        assert_eq!(
            retry_delay_with_seed(6, BACKOFF_START, BACKOFF_MAX, 15_000),
            Duration::from_millis(37_500)
        );

        // Live `retry_delay` stays inside ±25% and is actually jittered (not constant).
        for failures in [0, 1, 2, 3, 4, 5, 6, 30] {
            let base_ms = base_retry_delay(failures, BACKOFF_START, BACKOFF_MAX).as_millis() as u64;
            let lo = Duration::from_millis(base_ms - base_ms / 4);
            let hi = Duration::from_millis(base_ms + base_ms / 4);
            let mut distinct = std::collections::BTreeSet::new();
            for _ in 0..64 {
                let sample = retry_delay(failures);
                assert!(
                    (lo..=hi).contains(&sample),
                    "failures={failures}: {sample:?} outside [{lo:?}, {hi:?}]"
                );
                distinct.insert(sample);
            }
            assert!(
                distinct.len() > 1,
                "failures={failures}: expected jittered delays, got constant {distinct:?}"
            );
        }
    }

    #[derive(Clone)]
    struct ScriptedProber {
        outcomes: Arc<std::sync::Mutex<VecDeque<ProbeOutcome>>>,
        default_outcome: ProbeOutcome,
    }

    impl ScriptedProber {
        fn new(outcomes: impl IntoIterator<Item = ProbeOutcome>, default: ProbeOutcome) -> Self {
            Self {
                outcomes: Arc::new(std::sync::Mutex::new(outcomes.into_iter().collect())),
                default_outcome: default,
            }
        }
    }

    impl LivenessProber for ScriptedProber {
        async fn probe(&self, _timeout: Duration) -> ProbeOutcome {
            self.outcomes
                .lock()
                .expect("lock scripted prober")
                .pop_front()
                .unwrap_or_else(|| self.default_outcome.clone())
        }
    }

    struct ScriptedSource {
        stream_rx: mpsc::Receiver<StreamItem>,
        prober: ScriptedProber,
        sync_calls: Arc<std::sync::atomic::AtomicUsize>,
        rebuild_calls: Arc<std::sync::atomic::AtomicUsize>,
        /// How many upcoming `rebuild` calls fail, as one does while another caller is replacing
        /// the pool under the pump (`"pool already replaced"`).
        rebuild_failures: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ScriptedSource {
        fn new(stream_rx: mpsc::Receiver<StreamItem>, prober: ScriptedProber) -> Self {
            Self {
                stream_rx,
                prober,
                sync_calls: Arc::default(),
                rebuild_calls: Arc::default(),
                rebuild_failures: Arc::default(),
            }
        }
    }

    impl UpdateSource for ScriptedSource {
        type Prober = ScriptedProber;

        async fn next_update(&mut self) -> StreamItem {
            match self.stream_rx.recv().await {
                Some(item) => item,
                None => std::future::pending().await,
            }
        }

        async fn sync_checkpoint(&self) -> Result<(), String> {
            self.sync_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        async fn rebuild(&mut self) -> Result<Self::Prober, String> {
            self.rebuild_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let failing = self
                .rebuild_failures
                .try_update(
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                    |remaining| remaining.checked_sub(1),
                )
                .is_ok();
            if failing {
                return Err("pool already replaced".to_string());
            }
            Ok(self.prober.clone())
        }
    }

    fn test_shared() -> (Arc<Shared>, mpsc::Receiver<ConnectorEvent>) {
        let connector =
            crate::TelegramConnector::new(crate::TelegramConfig::new(1, "0".repeat(32)));
        let shared = Arc::clone(connector.shared());
        let (tx, rx) = mpsc::channel(64);
        shared.set_sink(Some(tx));
        (shared, rx)
    }

    #[tokio::test]
    async fn recovering_pump_probes_liveness_and_reports_online_without_updates() {
        let (shared, mut events) = test_shared();
        let (stream_tx, stream_rx) = mpsc::channel(8);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let prober = ScriptedProber::new([ProbeOutcome::Ok, ProbeOutcome::Ok], ProbeOutcome::Ok);
        let source = ScriptedSource::new(stream_rx, prober.clone());
        let timing = PumpTiming {
            backoff_start: Duration::from_millis(10),
            backoff_max: Duration::from_millis(40),
            ping_interval: Duration::from_secs(60),
            pong_timeout: Duration::from_millis(50),
            checkpoint_interval: Duration::from_secs(60),
        };

        let task = tokio::spawn(run_with_driver(shared, source, prober, cmd_rx, timing));

        // 1. Initial probe verifies liveness -> Online.
        let first = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("initial online")
            .expect("open");
        assert_eq!(
            first,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );

        // 2. Simulate ConnectionClosed; afterwards stream stays quiet (DifferenceEmpty).
        stream_tx
            .send(StreamItem::Error("connection closed".to_string()))
            .await
            .expect("send error");

        let offline = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("offline event")
            .expect("open");
        assert!(matches!(
            offline,
            ConnectorEvent::Connection {
                state: ConnectionState::Offline {
                    attempt: Some(1),
                    next_retry_millis: Some(_),
                    ..
                }
            }
        ));

        // 3. Recovery probe succeeds even though ZERO incoming updates ever arrive -> Online!
        let recovered = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("recovered online without updates")
            .expect("open");
        assert_eq!(
            recovered,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );

        drop(cmd_tx);
        let _ = task.await;
    }

    #[tokio::test]
    async fn initial_pump_waits_for_liveness_before_reporting_online() {
        let (shared, mut events) = test_shared();
        let (_stream_tx, stream_rx) = mpsc::channel(8);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let prober = ScriptedProber::new(
            [
                ProbeOutcome::Failed("network unreachable".to_string()),
                ProbeOutcome::Ok,
            ],
            ProbeOutcome::Ok,
        );
        let source = ScriptedSource::new(stream_rx, prober.clone());
        let timing = PumpTiming {
            backoff_start: Duration::from_millis(10),
            backoff_max: Duration::from_millis(40),
            ping_interval: Duration::from_secs(60),
            pong_timeout: Duration::from_millis(50),
            checkpoint_interval: Duration::from_secs(60),
        };

        let task = tokio::spawn(run_with_driver(shared, source, prober, cmd_rx, timing));

        // First probe fails -> must emit Offline, NOT Online.
        let first = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("first event")
            .expect("open");
        assert!(matches!(
            first,
            ConnectorEvent::Connection {
                state: ConnectionState::Offline {
                    attempt: Some(1),
                    ..
                }
            }
        ));

        // Second probe succeeds -> now emits Online.
        let second = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("second event")
            .expect("open");
        assert_eq!(
            second,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );

        drop(cmd_tx);
        let _ = task.await;
    }

    #[tokio::test]
    async fn ping_watchdog_rebuilds_pool_on_pong_timeout() {
        let (shared, mut events) = test_shared();
        let (_stream_tx, stream_rx) = mpsc::channel(8);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let rebuild_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // Initial probe succeeds, watchdog ping times out, rebuilt pool probe succeeds.
        let prober = ScriptedProber::new(
            [ProbeOutcome::Ok, ProbeOutcome::TimedOut, ProbeOutcome::Ok],
            ProbeOutcome::Ok,
        );
        let mut source = ScriptedSource::new(stream_rx, prober.clone());
        source.rebuild_calls = Arc::clone(&rebuild_calls);
        let timing = PumpTiming {
            backoff_start: Duration::from_millis(10),
            backoff_max: Duration::from_millis(40),
            ping_interval: Duration::from_millis(20),
            pong_timeout: Duration::from_millis(15),
            checkpoint_interval: Duration::from_secs(60),
        };

        let task = tokio::spawn(run_with_driver(shared, source, prober, cmd_rx, timing));

        let ev1 = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("online")
            .expect("open");
        assert_eq!(
            ev1,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );

        let ev2 = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("offline after pong timeout")
            .expect("open");
        assert!(matches!(
            ev2,
            ConnectorEvent::Connection {
                state: ConnectionState::Offline {
                    reason,
                    attempt: Some(1),
                    ..
                }
            } if reason.contains("timed out")
        ));

        let ev3 = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("online after pool rebuild")
            .expect("open");
        assert_eq!(
            ev3,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );
        assert!(
            rebuild_calls.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "ping watchdog must rebuild the pool on pong timeout"
        );

        drop(cmd_tx);
        let _ = task.await;
    }

    /// A pong timeout rebuilds the pool, and that rebuild can fail because another caller replaced
    /// the pool first. The pump must survive the failed rebuild, report the countdown it really
    /// honours, and return to `Online` by itself once a probe succeeds again.
    #[tokio::test]
    async fn failed_pool_rebuild_keeps_the_pump_retrying_until_recovery() {
        let (shared, mut events) = test_shared();
        let (_stream_tx, stream_rx) = mpsc::channel(8);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let rebuild_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prober =
            ScriptedProber::new([ProbeOutcome::TimedOut, ProbeOutcome::Ok], ProbeOutcome::Ok);
        let mut source = ScriptedSource::new(stream_rx, prober.clone());
        source.rebuild_calls = Arc::clone(&rebuild_calls);
        // The rebuild that follows the pong timeout fails once, as a replaced pool does.
        source.rebuild_failures = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let timing = PumpTiming {
            backoff_start: Duration::from_millis(10),
            backoff_max: Duration::from_millis(20),
            ping_interval: Duration::from_secs(60),
            pong_timeout: Duration::from_millis(15),
            checkpoint_interval: Duration::from_secs(60),
        };

        let task = tokio::spawn(run_with_driver(shared, source, prober, cmd_rx, timing));

        let offline = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("offline event")
            .expect("open");
        assert!(
            matches!(
                offline,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline {
                        attempt: Some(1),
                        next_retry_millis: Some(retry_millis),
                        ..
                    }
                } if retry_millis > 0
            ),
            "expected Offline with a retry delay the pump serves, got {offline:?}"
        );

        let online = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("the pump must keep retrying after a failed pool rebuild")
            .expect("open");
        assert_eq!(
            online,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );
        assert_eq!(
            rebuild_calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the retry after the failed rebuild must not rebuild again on its own"
        );

        drop(cmd_tx);
        let _ = task.await;
    }

    #[tokio::test]
    async fn dirty_check_timer_flushes_session_when_updates_are_quiet() {
        let (shared, mut events) = test_shared();
        let (_stream_tx, stream_rx) = mpsc::channel(8);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let sync_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let prober = ScriptedProber::new([ProbeOutcome::Ok], ProbeOutcome::Ok);
        let mut source = ScriptedSource::new(stream_rx, prober.clone());
        source.sync_calls = Arc::clone(&sync_calls);
        let timing = PumpTiming {
            backoff_start: Duration::from_millis(10),
            backoff_max: Duration::from_millis(40),
            ping_interval: Duration::from_secs(60),
            pong_timeout: Duration::from_millis(50),
            checkpoint_interval: Duration::from_millis(25),
        };

        // Mark initial state clean so we specifically prove a quiet-time mutation triggers flush.
        let _ = shared.emit_session().await;
        let _ = events.recv().await;

        let task = tokio::spawn(run_with_driver(
            Arc::clone(&shared),
            source,
            prober,
            cmd_rx,
            timing,
        ));

        let online = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("online")
            .expect("open");
        assert_eq!(
            online,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );

        // Mutate peer cache while updates are completely quiet (zero stream items delivered).
        shared.insert_peer(PeerKindTag::Channel, 999, 77_777);

        let flushed = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("dirty-check timer must emit SessionUpdated during quiet period")
            .expect("open");
        let ConnectorEvent::SessionUpdated { session } = flushed else {
            panic!("expected SessionUpdated from dirty-check timer, got {flushed:?}");
        };
        assert!(
            sync_calls.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "dirty-check timer must sync update state before emitting SessionUpdated"
        );
        let decoded = crate::session::decode(session.as_bytes()).expect("valid session blob");
        assert!(decoded.peers.contains_key("ch999"));

        // Once clean, another quiet interval must not emit redundant SessionUpdated events.
        assert!(
            tokio::time::timeout(Duration::from_millis(60), events.recv())
                .await
                .is_err(),
            "clean session must not spam SessionUpdated on quiet ticks"
        );

        drop(cmd_tx);
        let _ = task.await;
    }

    fn read_marker_update(user_id: i64, max_id: i32) -> StreamItem {
        let raw = tl::enums::Update::ReadHistoryInbox(tl::types::UpdateReadHistoryInbox {
            folder_id: None,
            peer: tl::enums::Peer::User(tl::types::PeerUser { user_id }),
            top_msg_id: None,
            max_id,
            still_unread_count: 0,
            pts: max_id,
            pts_count: 1,
        });
        let state = grammers_session::updates::State {
            date: 0,
            seq: 0,
            message_box: None,
        };
        StreamItem::Update(Box::new(Update::Raw(grammers_client::update::Raw {
            raw,
            state,
        })))
    }

    /// Models grammers' `UpdateStream`: a single fetch populates an in-memory batch while the
    /// underlying message box has already advanced to the end of the batch, and `rebuild()`
    /// replaces the stream (discarding any undelivered buffered items).
    struct BufferedBatchSource {
        buffered: Arc<std::sync::Mutex<VecDeque<StreamItem>>>,
        notify: Arc<tokio::sync::Notify>,
        prober: ScriptedProber,
        sync_while_buffered: Arc<std::sync::atomic::AtomicUsize>,
        rebuild_calls: Arc<std::sync::atomic::AtomicUsize>,
        drop_buffer_on_rebuild: bool,
    }

    impl UpdateSource for BufferedBatchSource {
        type Prober = ScriptedProber;

        async fn next_update(&mut self) -> StreamItem {
            loop {
                if let Some(item) = self.buffered.lock().expect("lock buffer").pop_front() {
                    return item;
                }
                self.notify.notified().await;
            }
        }

        async fn sync_checkpoint(&self) -> Result<(), String> {
            let remaining = self.buffered.lock().expect("lock buffer").len();
            if remaining > 0 {
                self.sync_while_buffered
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        }

        async fn rebuild(&mut self) -> Result<Self::Prober, String> {
            self.rebuild_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.drop_buffer_on_rebuild {
                self.buffered.lock().expect("lock buffer").clear();
            }
            Ok(self.prober.clone())
        }
    }

    #[tokio::test]
    async fn due_checkpoint_drains_buffered_updates_before_syncing() {
        let (shared, mut events) = test_shared();
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let prober = ScriptedProber::new([ProbeOutcome::Ok], ProbeOutcome::Ok);
        let buffered = Arc::new(std::sync::Mutex::new(VecDeque::new()));
        let notify = Arc::new(tokio::sync::Notify::new());
        let sync_while_buffered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = BufferedBatchSource {
            buffered: Arc::clone(&buffered),
            notify: Arc::clone(&notify),
            prober: prober.clone(),
            sync_while_buffered: Arc::clone(&sync_while_buffered),
            rebuild_calls: Arc::default(),
            drop_buffer_on_rebuild: true,
        };
        let timing = PumpTiming {
            backoff_start: Duration::from_millis(10),
            backoff_max: Duration::from_millis(40),
            ping_interval: Duration::from_secs(60),
            pong_timeout: Duration::from_millis(50),
            checkpoint_interval: Duration::from_secs(60),
        };

        let task = tokio::spawn(run_with_driver(shared, source, prober, cmd_rx, timing));

        let online = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("online")
            .expect("open");
        assert_eq!(
            online,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            }
        );

        // Two updates arrive in the same buffered batch while `checkpoint_due()` is true.
        {
            let mut guard = buffered.lock().expect("lock buffer");
            guard.push_back(read_marker_update(42, 101));
            guard.push_back(read_marker_update(42, 102));
        }
        notify.notify_one();

        let ev1 = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("first update")
            .expect("open");
        let ev2 = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("second update before checkpoint")
            .expect("open");
        let ev3 = tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .expect("session checkpoint")
            .expect("open");

        assert!(
            matches!(ev1, ConnectorEvent::ReadMarker { ref up_to_remote_msg_id, .. } if up_to_remote_msg_id == "101"),
            "expected first buffered update, got {ev1:?}"
        );
        assert!(
            matches!(ev2, ConnectorEvent::ReadMarker { ref up_to_remote_msg_id, .. } if up_to_remote_msg_id == "102"),
            "second buffered update must be delivered before checkpoint persists end-of-batch state, got {ev2:?}"
        );
        assert!(
            matches!(ev3, ConnectorEvent::SessionUpdated { .. }),
            "expected SessionUpdated after both buffered updates, got {ev3:?}"
        );
        assert_eq!(
            sync_while_buffered.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "sync_checkpoint must not run while buffered updates remain undelivered"
        );

        drop(cmd_tx);
        let _ = task.await;
    }

    #[tokio::test]
    async fn rebuild_and_flush_commands_drain_buffered_updates_before_sync() {
        // Test both Flush and Rebuild arriving immediately after the first of two buffered
        // updates. Use a capacity-1 sink so we can deterministically queue the command while the
        // pump is blocked emitting the first update and the second is still buffered.
        for is_rebuild in [false, true] {
            for round in 0..8 {
                let connector =
                    crate::TelegramConnector::new(crate::TelegramConfig::new(1, "0".repeat(32)));
                let shared = Arc::clone(connector.shared());
                shared.mark_checkpoint();
                let (sink_tx, mut events) = mpsc::channel(1);
                shared.set_sink(Some(sink_tx));

                let (cmd_tx, cmd_rx) = mpsc::channel(8);
                let prober =
                    ScriptedProber::new([ProbeOutcome::Ok, ProbeOutcome::Ok], ProbeOutcome::Ok);
                let buffered = Arc::new(std::sync::Mutex::new(VecDeque::new()));
                let notify = Arc::new(tokio::sync::Notify::new());
                let sync_while_buffered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let rebuild_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let source = BufferedBatchSource {
                    buffered: Arc::clone(&buffered),
                    notify: Arc::clone(&notify),
                    prober: prober.clone(),
                    sync_while_buffered: Arc::clone(&sync_while_buffered),
                    rebuild_calls: Arc::clone(&rebuild_calls),
                    drop_buffer_on_rebuild: true,
                };
                let timing = PumpTiming {
                    backoff_start: Duration::from_millis(5),
                    backoff_max: Duration::from_millis(10),
                    ping_interval: Duration::from_secs(60),
                    pong_timeout: Duration::from_millis(50),
                    checkpoint_interval: Duration::from_secs(60),
                };

                let task = tokio::spawn(run_with_driver(shared, source, prober, cmd_rx, timing));

                // Wait for initial probe to fill the capacity-1 channel with `Online`, then push
                // two buffered updates and wake the pump so update 1 blocks in `shared.emit`.
                tokio::time::sleep(Duration::from_millis(5)).await;
                {
                    let mut guard = buffered.lock().expect("lock buffer");
                    guard.push_back(read_marker_update(42, 201));
                    guard.push_back(read_marker_update(42, 202));
                }
                notify.notify_one();
                tokio::time::sleep(Duration::from_millis(5)).await;

                // Queue the command while update 1 is blocked emitting and update 2 is buffered.
                let flush_rx = if is_rebuild {
                    cmd_tx
                        .send(PumpCommand::Rebuild("stalled".to_string()))
                        .await
                        .expect("send rebuild");
                    None
                } else {
                    let (reply_tx, reply_rx) = oneshot::channel();
                    cmd_tx
                        .send(PumpCommand::Flush(reply_tx))
                        .await
                        .expect("send flush");
                    Some(reply_rx)
                };

                let mut seen = Vec::new();
                if let Some(reply_rx) = flush_rx {
                    let mut reply_rx = Some(reply_rx);
                    let deadline = Instant::now() + Duration::from_secs(2);
                    loop {
                        if reply_rx.is_none()
                            && seen.iter().any(|id| id == "201")
                            && seen.iter().any(|id| id == "202")
                        {
                            break;
                        }
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        assert!(
                            !remaining.is_zero(),
                            "flush round {round}: timed out waiting for both updates; seen={seen:?}"
                        );
                        tokio::select! {
                            ev = tokio::time::timeout(remaining, events.recv()) => {
                                if let Ok(Some(ConnectorEvent::ReadMarker { up_to_remote_msg_id, .. })) = ev {
                                    seen.push(up_to_remote_msg_id);
                                }
                            }
                            _ = async { reply_rx.as_mut().unwrap().await }, if reply_rx.is_some() => {
                                reply_rx = None;
                            }
                        }
                    }
                } else {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while rebuild_calls.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        assert!(
                            !remaining.is_zero(),
                            "rebuild round {round}: timed out waiting for rebuild; seen={seen:?}"
                        );
                        if let Ok(Some(ConnectorEvent::ReadMarker {
                            up_to_remote_msg_id,
                            ..
                        })) =
                            tokio::time::timeout(Duration::from_millis(20), events.recv()).await
                        {
                            seen.push(up_to_remote_msg_id);
                        }
                    }
                    // Drain any already-emitted events from the channel.
                    while let Ok(ev) = events.try_recv() {
                        if let ConnectorEvent::ReadMarker {
                            up_to_remote_msg_id,
                            ..
                        } = ev
                        {
                            seen.push(up_to_remote_msg_id);
                        }
                    }
                }

                assert_eq!(
                    seen,
                    vec!["201".to_string(), "202".to_string()],
                    "is_rebuild={is_rebuild} round={round}: second buffered update was dropped"
                );
                assert_eq!(
                    sync_while_buffered.load(std::sync::atomic::Ordering::SeqCst),
                    0,
                    "is_rebuild={is_rebuild} round={round}: sync_checkpoint ran with buffered updates still undelivered"
                );

                drop(cmd_tx);
                let _ = task.await;
            }
        }
    }

    #[tokio::test]
    async fn sticker_updates_emit_stickers_changed() {
        let connector =
            crate::TelegramConnector::new(crate::TelegramConfig::new(1, "0".repeat(32)));
        let shared = Arc::clone(connector.shared());
        let (tx, mut rx) = mpsc::channel(16);
        shared.set_sink(Some(tx));

        let set = tl::enums::messages::StickerSet::NotModified;
        let raw_updates = vec![
            tl::enums::Update::StickerSets(tl::types::UpdateStickerSets {
                masks: false,
                emojis: false,
            }),
            tl::enums::Update::NewStickerSet(tl::types::UpdateNewStickerSet { stickerset: set }),
            tl::enums::Update::StickerSetsOrder(tl::types::UpdateStickerSetsOrder {
                masks: false,
                emojis: false,
                order: vec![1, 2],
            }),
            tl::enums::Update::RecentStickers,
            tl::enums::Update::FavedStickers,
        ];

        for update in &raw_updates {
            handle_raw(&shared, update).await;
        }

        let mut received = Vec::new();
        while let Ok(event) = rx.try_recv() {
            received.push(event);
        }
        assert_eq!(
            received,
            vec![ConnectorEvent::StickersChanged; raw_updates.len()]
        );
    }
}
