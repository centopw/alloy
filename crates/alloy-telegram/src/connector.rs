//! The connector: pool lifecycle, the [`Connector`] implementation, and shared state.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Debug;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, RwLock, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use alloy_connector::{
    BackfillAnchor, Capabilities, ConnectionState, Connector, ConnectorError, ConnectorEvent,
    LocalAttachment, LoginFailure, LoginInput, LoginStep, MediaRef, Network, OutgoingMessage, Page,
    RemoteChat, RemoteMember, RemoteMessage, RemoteUser, SendAck, SessionBlob, StickerLibrary,
};
use async_trait::async_trait;
use grammers_client::client::{Client, PasswordToken, UpdateStream};
use grammers_client::media::{Attribute, Uploaded};
use grammers_client::message::{InputMessage, InputReactions};
use grammers_client::peer::Role;
use grammers_mtsender::{
    ConnectionParams, InvocationError, NoRetries, SenderPool, SenderPoolFatHandle,
    UpdatesConfiguration,
};
use grammers_session::Session;
use grammers_session::storages::MemorySession;
use grammers_session::types::{PeerAuth, PeerInfo, PeerKind, PeerRef, UpdateState, UpdatesState};
use grammers_tl_types as tl;
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio::sync::{Mutex, Notify, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::config::TelegramConfig;
use crate::error;
use crate::login::{self, LoginFlow};
use crate::mapping::{self, MediaLocation, MediaPointer, PeerEntry, PeerKindTag, PointerKind};
use crate::session::{self, Envelope, PeerCache, SelfProfile};
use crate::stickers::{
    self, StickerCache, StickerLibraryCache, StickerLibraryRpc, StickerRpcError, StickerSendRpc,
    StickerUpload,
};
use crate::updates::{CHECKPOINT_INTERVAL, MessageIndex, PumpCommand};

/// Largest page `messages.getDialogs` accepts.
const MAX_DIALOG_PAGE: usize = 100;
/// Most members listed for one chat: one page of `channels.getParticipants`.
const MAX_MEMBERS: usize = 200;
/// How many message ids the delete/echo index remembers.
const MESSAGE_INDEX_CAPACITY: usize = 4_096;
/// Download attempts: the first with the stored reference, one more after refreshing it.
const MAX_MEDIA_ATTEMPTS: usize = 2;
/// Most topics asked for per `messages.getForumTopics` call.
const MAX_TOPIC_PAGE: i32 = 100;
/// Most `getForumTopics` pages read for one forum, so a broken paging cursor cannot loop forever.
const MAX_TOPIC_PAGES: usize = 100;
/// Maximum wait for a single Telegram RPC before treating the socket as stalled.
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum idle wait between chunks during media downloads or uploads (never a whole-transfer cap).
const MEDIA_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Best-effort wait for the update pump to flush its checkpoint during `stop()`.
const STOP_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);
/// Best-effort wait for `auth.logOut` during `logout()` before wiping locally.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);

/// A Telegram personal-account connector.
///
/// The host holds exactly one per account: the connector owns one connection pool and one update
/// stream. The internal mutex only guards pool lifecycle and login state transitions — never
/// network I/O — so concurrent RPCs multiplex freely on the cloned grammers `Client`.
pub struct TelegramConnector {
    shared: Arc<Shared>,
    inner: Arc<Mutex<Inner>>,
}

/// State every part of the connector can reach without ordering between API calls.
pub(crate) struct Shared {
    config: TelegramConfig,
    pub(crate) session: Arc<MemorySession>,
    peers: RwLock<PeerCache>,
    index: StdMutex<MessageIndex>,
    sink: StdMutex<Option<Sender<ConnectorEvent>>>,
    myself: RwLock<Option<SelfProfile>>,
    dc_ids: StdMutex<BTreeSet<i32>>,
    checkpoint: StdMutex<Option<Instant>>,
    /// Set whenever peers, profile, DCs, or update state mutate since the last emitted snapshot.
    dirty: AtomicBool,
    /// Last DC auth keys included in an emitted `SessionUpdated`, so DC key creation by grammers
    /// is detected by the quiet-period dirty-check timer.
    last_dc_keys: StdMutex<Vec<(i32, Option<[u8; 256]>)>>,
    logged_in: AtomicBool,
    /// Remote ids of the forums seen so far: their messages are filed under their topics.
    forums: RwLock<BTreeSet<String>>,
    /// In-memory cache of the Telegram sticker library hashes and mapped packs.
    sticker_cache: StdMutex<StickerCache>,
}

/// Pool lifecycle and in-flight login state.
///
/// Locked only briefly to clone `Client`, swap/drop the pool, or advance the login state machine —
/// never held across network I/O.
pub(crate) struct Inner {
    generation: u64,
    client: Option<Client>,
    pool: Option<PoolRuntime>,
    login: Option<LoginFlow>,
}

impl Inner {
    fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
}

/// A cloned `Client` tagged with the pool generation it was created from.
///
/// Pairing the generation lets a timed-out call reset a dead pool without tearing down a fresher
/// pool that another task already rebuilt.
#[derive(Clone)]
struct ClientHandle {
    client: Client,
    generation: u64,
}

/// Failure from [`TelegramConnector::run_rpc_with_timeout`].
enum RpcTimeoutError<E> {
    Inner(E),
    TimedOut,
}

/// The network side: the sender pool, its runner task and, once started, the update pump.
struct PoolRuntime {
    generation: u64,
    handle: SenderPoolFatHandle,
    runner: JoinHandle<()>,
    /// Updates as grammers receives them, until the pump takes the receiver.
    updates: Option<Receiver<grammers_session::updates::UpdatesLike>>,
    pump: Option<JoinHandle<()>>,
    /// Control channel to the running update pump (checkpoint flush and liveness re-verify).
    commands: Option<Sender<PumpCommand>>,
    /// Generation whose stalled request the pump has already been told about, so duplicate
    /// timeouts on the same pool signal once instead of queueing a rebuild each.
    rebuild_signalled_for: Option<u64>,
}

impl Drop for PoolRuntime {
    fn drop(&mut self) {
        // `quit` asks the runner to close its connections; aborting guarantees neither task
        // outlives the session a later pool will share.
        self.handle.quit();
        self.runner.abort();
        if let Some(pump) = &self.pump {
            pump.abort();
        }
    }
}

/// One page of the dialog list plus where to resume inside the same folder.
struct DialogPage {
    chats: Vec<RemoteChat>,
    resume: Option<mapping::ChatCursor>,
}

/// Why a download attempt failed, before it is mapped to the contract.
enum DownloadFailure {
    Rpc(InvocationError),
    Io(std::io::Error),
    Timeout,
}

/// Takes a shared lock, recovering from a poisoned mutex.
///
/// These tables are tiny and a panic elsewhere cannot leave them half-updated in a way that would
/// corrupt a later call, so recovering beats poisoning every subsequent request.
pub(crate) fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl TelegramConnector {
    /// Creates a connector with no session and no open connection.
    ///
    /// No network activity happens here; the first `begin_login`, `restore` or `start` opens the
    /// pool.
    pub fn new(config: TelegramConfig) -> Self {
        let mut dc_ids = BTreeSet::new();
        for id in 1..=5 {
            dc_ids.insert(id);
        }
        Self {
            shared: Arc::new(Shared {
                config,
                session: Arc::new(MemorySession::default()),
                peers: RwLock::new(PeerCache::new()),
                index: StdMutex::new(MessageIndex::new(MESSAGE_INDEX_CAPACITY)),
                sink: StdMutex::new(None),
                myself: RwLock::new(None),
                dc_ids: StdMutex::new(dc_ids),
                checkpoint: StdMutex::new(None),
                dirty: AtomicBool::new(false),
                last_dc_keys: StdMutex::new(Vec::new()),
                logged_in: AtomicBool::new(false),
                forums: RwLock::new(BTreeSet::new()),
                sticker_cache: StdMutex::new(StickerCache::default()),
            }),
            inner: Arc::new(Mutex::new(Inner {
                generation: 0,
                client: None,
                pool: None,
                login: None,
            })),
        }
    }

    /// Locks `inner` only long enough to ensure a live pool exists and clone its `Client`,
    /// releasing the mutex before any network I/O.
    ///
    /// A dead runner is not replaced while its pump is still alive: the pump owns recovery for its
    /// pool (it sees `Dropped` and rebuilds), and replacing the pool here would tear its stream down
    /// under it. The request itself fails as a retryable network error instead.
    async fn client(&self) -> Result<ClientHandle, ConnectorError> {
        let mut inner = self.inner.lock().await;
        if let Some(pool) = inner.pool.as_ref()
            && pool.runner.is_finished()
            && pool.pump.as_ref().is_some_and(|pump| !pump.is_finished())
        {
            return Err(ConnectorError::Network {
                message: "the telegram connection is restarting".to_string(),
            });
        }
        Ok(self.ensure_pool(&mut inner))
    }

    /// Opens the pool if it is not open yet or if its runner task exited.
    ///
    /// No stream is created here: the update pump starts with [`Connector::start`], so a login that
    /// happens before it is not missed and no events are produced while nobody listens.
    fn ensure_pool(&self, inner: &mut Inner) -> ClientHandle {
        if let (Some(client), Some(pool)) = (&inner.client, &inner.pool)
            && !pool.runner.is_finished()
        {
            return ClientHandle {
                client: client.clone(),
                generation: pool.generation,
            };
        }
        self.spawn_pool(inner)
    }

    /// Replaces any existing pool in `inner` with a fresh `SenderPool` and runner task.
    fn spawn_pool(&self, inner: &mut Inner) -> ClientHandle {
        drop_pool(inner);
        let pool = SenderPool::with_configuration(
            Arc::clone(&self.shared.session),
            self.shared.config.api_id,
            connection_params(&self.shared.config),
        );
        let SenderPool {
            runner,
            handle,
            updates,
        } = pool;
        let client = Client::new(handle.clone());
        let runner_task = tokio::spawn(runner.run());

        if let Ok(home) = self.shared.session.home_dc_id() {
            self.shared.note_dc(home);
        }
        let generation = inner.next_generation();
        inner.client = Some(client.clone());
        inner.pool = Some(PoolRuntime {
            generation,
            handle,
            runner: runner_task,
            updates: Some(updates),
            pump: None,
            commands: None,
            rebuild_signalled_for: None,
        });
        ClientHandle { client, generation }
    }

    /// Starts the update pump if needed, rebuilding the pool when its runner exited, its pump
    /// exited, or its updates receiver was already consumed without a live pump.
    ///
    /// Locks `self.inner` only around state inspection and updates — never while awaiting
    /// `stream_updates` — and bounds catch-up with [`RPC_TIMEOUT`].
    ///
    /// Returns `Ok(true)` if a new pump was spawned, or `Ok(false)` if an existing live pump was
    /// reused or the pool was stopped/replaced while catch-up was in flight. If creating the
    /// stream fails or times out, the matching pool generation is dropped so it is never left
    /// pump-less.
    async fn ensure_pump(&self) -> Result<bool, ConnectorError> {
        self.ensure_pump_with(RPC_TIMEOUT, |client, updates| async move {
            client
                .stream_updates(updates, UpdatesConfiguration { catch_up: true })
                .await
                .map_err(|error| ConnectorError::Network {
                    message: error.to_string(),
                })
        })
        .await
    }

    async fn ensure_pump_with<F, Fut>(
        &self,
        timeout: Duration,
        make_stream: F,
    ) -> Result<bool, ConnectorError>
    where
        F: FnOnce(Client, Receiver<grammers_session::updates::UpdatesLike>) -> Fut,
        Fut: Future<Output = Result<UpdateStream, ConnectorError>>,
    {
        let (client, generation, updates) = {
            let mut inner = self.inner.lock().await;
            if let Some(runtime) = inner.pool.as_ref()
                && !runtime.runner.is_finished()
                && runtime
                    .pump
                    .as_ref()
                    .is_some_and(|pump| !pump.is_finished())
            {
                return Ok(false);
            }

            let needs_rebuild = match (&inner.client, &inner.pool) {
                (Some(_), Some(runtime)) => {
                    runtime.runner.is_finished()
                        || runtime.pump.is_some()
                        || runtime.updates.is_none()
                }
                _ => true,
            };
            if needs_rebuild {
                self.spawn_pool(&mut inner);
            }

            let client = inner
                .client
                .clone()
                .expect("spawn_pool always populates inner.client");
            let runtime = inner
                .pool
                .as_mut()
                .expect("spawn_pool always populates inner.pool");
            let updates = runtime
                .updates
                .take()
                .expect("fresh pool always carries an updates receiver");
            (client, runtime.generation, updates)
        };

        let stream_result =
            match tokio::time::timeout(timeout, make_stream(client.clone(), updates)).await {
                Ok(result) => result,
                Err(_) => Err(ConnectorError::Network {
                    message: "telegram update stream catch-up timed out".to_string(),
                }),
            };

        let stream = match stream_result {
            Ok(stream) => stream,
            Err(error) => {
                // Never leave a live pool whose updates receiver was taken and has no pump,
                // while leaving any newer generation intact if another caller replaced the pool.
                let mut inner = self.inner.lock().await;
                if inner
                    .pool
                    .as_ref()
                    .is_some_and(|runtime| runtime.generation == generation)
                {
                    drop_pool(&mut inner);
                }
                return Err(error);
            }
        };

        let mut inner = self.inner.lock().await;
        let Some(runtime) = inner.pool.as_mut() else {
            return Ok(false);
        };
        if runtime.generation != generation {
            return Ok(false);
        }

        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let pump = tokio::spawn(crate::updates::run(
            Arc::clone(&self.shared),
            client,
            stream,
            Arc::downgrade(&self.inner),
            generation,
            cmd_rx,
        ));
        runtime.pump = Some(pump);
        runtime.commands = Some(cmd_tx);
        Ok(true)
    }

    /// Runs a Telegram RPC future under `timeout`, resetting the pool if it stalls.
    async fn run_rpc_with_timeout<T, E, F>(
        &self,
        generation: u64,
        timeout: Duration,
        fut: F,
    ) -> Result<T, RpcTimeoutError<E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        match tokio::time::timeout(timeout, fut).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(RpcTimeoutError::Inner(error)),
            Err(_) => {
                warn!(
                    generation,
                    timeout_ms = timeout.as_millis() as u64,
                    "telegram RPC timed out; resetting pool"
                );
                self.reset_pool_if_generation(generation, "telegram request timed out")
                    .await;
                Err(RpcTimeoutError::TimedOut)
            }
        }
    }

    /// Invokes a raw TL request under [`RPC_TIMEOUT`], preserving [`InvocationError`] so callers
    /// can inspect specific RPC error names before mapping to [`ConnectorError`].
    async fn invoke_raw<R: tl::RemoteCall>(
        &self,
        handle: &ClientHandle,
        request: &R,
    ) -> Result<R::Return, StickerRpcError> {
        match self
            .run_rpc_with_timeout(
                handle.generation,
                RPC_TIMEOUT,
                handle.client.invoke(request),
            )
            .await
        {
            Ok(value) => Ok(value),
            Err(RpcTimeoutError::Inner(err)) => Err(StickerRpcError::Invocation(err)),
            Err(RpcTimeoutError::TimedOut) => {
                Err(StickerRpcError::Connector(ConnectorError::Network {
                    message: "telegram request timed out".to_string(),
                }))
            }
        }
    }

    /// Invokes a raw TL request under [`RPC_TIMEOUT`].
    async fn invoke<R: tl::RemoteCall>(
        &self,
        handle: &ClientHandle,
        request: &R,
    ) -> Result<R::Return, ConnectorError> {
        self.run_rpc_with_timeout(
            handle.generation,
            RPC_TIMEOUT,
            handle.client.invoke(request),
        )
        .await
        .map_err(map_rpc_timeout)
    }

    /// Runs a high-level `grammers_client` RPC future under [`RPC_TIMEOUT`].
    async fn call_with_timeout<T, F>(
        &self,
        handle: &ClientHandle,
        fut: F,
    ) -> Result<T, ConnectorError>
    where
        F: Future<Output = Result<T, InvocationError>>,
    {
        self.run_rpc_with_timeout(handle.generation, RPC_TIMEOUT, fut)
            .await
            .map_err(map_rpc_timeout)
    }

    /// Reacts to a request that timed out on `generation`.
    ///
    /// A live pump owns the stream and the retry schedule, so it is told to rebuild the pool itself
    /// instead of having its stream torn down under it (the reason the pump never exits on its own
    /// here). Without a live pump the pool is dropped and the pump restarted once; when that restart
    /// fails nothing else retries, so the sink is told `Disconnected` rather than being left on
    /// `Connecting` forever.
    async fn reset_pool_if_generation(&self, generation: u64, reason: &str) {
        self.reset_pool_if_generation_with(generation, reason, || self.ensure_pump())
            .await;
    }

    async fn reset_pool_if_generation_with<F, Fut>(&self, generation: u64, reason: &str, restart: F)
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<bool, ConnectorError>>,
    {
        let live = {
            let mut inner = self.inner.lock().await;
            let Some(runtime) = inner.pool.as_mut() else {
                return;
            };
            if runtime.generation != generation {
                return;
            }
            let live_pump = runtime
                .pump
                .as_ref()
                .is_some_and(|pump| !pump.is_finished());
            if live_pump && runtime.rebuild_signalled_for != Some(generation) {
                runtime.rebuild_signalled_for = Some(generation);
                if let Some(commands) = runtime.commands.as_ref() {
                    // A full queue needs no retry: the pump is busy, and its own watchdog still
                    // covers a stalled socket.
                    let _ = commands.try_send(PumpCommand::Rebuild(reason.to_string()));
                }
            }
            live_pump
        };
        if live {
            return;
        }

        let had_pump = {
            let mut inner = self.inner.lock().await;
            let Some(runtime) = inner.pool.as_ref() else {
                return;
            };
            if runtime.generation != generation {
                return;
            }
            let had_pump = runtime.pump.is_some();
            drop_pool(&mut inner);
            had_pump
        };
        if !had_pump || !self.shared.has_sink() {
            return;
        }
        self.shared
            .emit(ConnectorEvent::Connection {
                state: ConnectionState::Offline {
                    reason: reason.to_string(),
                    attempt: Some(1),
                    next_retry_millis: None,
                },
            })
            .await;
        if !self.shared.has_sink() {
            return;
        }
        if let Err(error) = restart().await {
            warn!(error = %error, "cannot restart telegram update pump after pool reset");
            self.shared
                .emit(ConnectorEvent::Connection {
                    state: ConnectionState::Disconnected {
                        reason: format!("cannot restart the telegram connection: {error}"),
                    },
                })
                .await;
        }
    }

    fn require_login(&self) -> Result<(), ConnectorError> {
        if self.shared.logged_in() {
            Ok(())
        } else {
            Err(ConnectorError::Unauthorized)
        }
    }

    /// Resolves a remote chat id to something Telegram accepts.
    ///
    /// A forum topic's id is its forum's plus a `/t<N>` suffix, and a topic names no peer of its
    /// own: the suffix is stripped here so every caller reaches the forum instead of failing.
    async fn resolve_peer(&self, remote_chat_id: &str) -> Result<PeerRef, ConnectorError> {
        let (peer_chat_id, _topic) =
            mapping::split_topic(remote_chat_id).ok_or_else(|| ConnectorError::InvalidInput {
                message: format!("invalid chat id: {remote_chat_id}"),
            })?;
        if let Some(reference) = self.shared.peer_ref(peer_chat_id) {
            return Ok(reference);
        }
        let (kind, bare_id) =
            mapping::decode_peer(peer_chat_id).ok_or_else(|| ConnectorError::InvalidInput {
                message: format!("invalid chat id: {remote_chat_id}"),
            })?;
        let id = mapping::peer_id(kind, bare_id).ok_or_else(|| ConnectorError::InvalidInput {
            message: format!("invalid chat id: {remote_chat_id}"),
        })?;
        if let Some(info) = self
            .shared
            .session
            .peer(id)
            .await
            .map_err(session::session_error)?
            && let Some(auth) = info.auth()
        {
            let reference = PeerRef { id, auth };
            self.shared.insert_peer(kind, bare_id, auth.hash());
            return Ok(reference);
        }
        Err(ConnectorError::InvalidInput {
            message: format!("unknown chat: {remote_chat_id}"),
        })
    }

    /// Resolves a remote chat id that may name a forum topic to the forum's peer.
    ///
    /// Message ids of a topic are ids in its forum, so the forum peer is what every message call
    /// needs; the topic id is returned for the calls that name it.
    async fn resolve_forum_peer(
        &self,
        remote_chat_id: &str,
    ) -> Result<(PeerRef, Option<i32>), ConnectorError> {
        let (peer_id, topic) =
            mapping::split_topic(remote_chat_id).ok_or_else(|| ConnectorError::InvalidInput {
                message: format!("invalid chat id: {remote_chat_id}"),
            })?;
        Ok((self.resolve_peer(peer_id).await?, topic))
    }

    /// Moves the session to another datacenter, as Telegram asks during login.
    async fn migrate(&self, dc_id: i32) -> Result<(), ConnectorError> {
        let old = self
            .shared
            .session
            .home_dc_id()
            .map_err(session::session_error)?;
        {
            let inner = self.inner.lock().await;
            if let Some(pool) = &inner.pool {
                pool.handle.disconnect_from_dc(old);
            }
        }
        self.shared
            .session
            .set_home_dc_id(dc_id)
            .await
            .map_err(session::session_error)?;
        self.shared.note_dc(dc_id);
        Ok(())
    }

    /// Caches the account the session belongs to and seeds its update state only when no saved
    /// checkpoint exists yet.
    async fn establish(
        &self,
        handle: &ClientHandle,
        user: &tl::enums::User,
    ) -> Result<SelfProfile, ConnectorError> {
        self.establish_with(user, || async {
            match self
                .invoke(handle, &tl::functions::updates::GetState {})
                .await
            {
                Ok(tl::enums::updates::State::State(state)) => Some(UpdatesState {
                    pts: state.pts,
                    qts: state.qts,
                    date: state.date,
                    seq: state.seq,
                    channels: Vec::new(),
                }),
                Err(_) => None,
            }
        })
        .await
    }

    /// Shared body of [`Self::establish`], parameterized by the state fetcher so tests can verify
    /// that saved checkpoints are preserved without contacting Telegram.
    async fn establish_with<F, Fut>(
        &self,
        user: &tl::enums::User,
        fetch_state: F,
    ) -> Result<SelfProfile, ConnectorError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Option<UpdatesState>>,
    {
        let entry = mapping::entry_from_user(user).ok_or_else(|| ConnectorError::Protocol {
            message: "telegram returned an empty user for this account".to_string(),
        })?;
        let is_bot = matches!(user, tl::enums::User::User(user) if user.bot);

        self.shared
            .session
            .cache_peer(PeerInfo::User {
                id: entry.bare_id,
                auth: (entry.auth != 0).then(|| PeerAuth::from_hash(entry.auth)),
                bot: Some(is_bot),
                is_self: Some(true),
            })
            .await
            .map_err(session::session_error)?;

        // Seed the update state only on a fresh login with no saved checkpoint. Overwriting an
        // imported checkpoint on restore would jump `pts`/`qts`/`seq` to now and wipe `channels`,
        // defeating `catch_up: true` and dropping missed messages across restarts.
        let existing = self
            .shared
            .session
            .updates_state()
            .await
            .map_err(session::session_error)?;
        if !has_saved_updates_state(&existing)
            && let Some(updates_state) = fetch_state().await
        {
            self.shared
                .session
                .set_update_state(UpdateState::All(updates_state))
                .await
                .map_err(session::session_error)?;
        }

        self.shared.remember_entry(&entry);
        let profile = SelfProfile {
            remote_user_id: entry.id,
            bare_id: entry.bare_id,
            display_name: entry.title,
            avatar: entry.avatar,
        };
        self.shared.set_self(profile.clone());
        self.shared.mark_dirty();
        Ok(profile)
    }

    /// Finishes a login that already produced an authorization.
    async fn finish_login(
        &self,
        handle: &ClientHandle,
        authorization: &tl::types::auth::Authorization,
    ) -> LoginStep {
        self.complete_login(handle, &authorization.user).await
    }

    /// Caches the account, emits the fresh session blob and returns the terminal step.
    async fn complete_login(&self, handle: &ClientHandle, user: &tl::enums::User) -> LoginStep {
        let profile = match self.establish(handle, user).await {
            Ok(profile) => profile,
            Err(failure) => {
                return LoginStep::Failed {
                    reason: login_failure(&failure),
                };
            }
        };
        let session = match self.shared.blob().await {
            Ok(session) => session,
            Err(failure) => {
                return LoginStep::Failed {
                    reason: login_failure(&failure),
                };
            }
        };
        {
            let mut inner = self.inner.lock().await;
            inner.login = None;
        }
        self.shared.set_logged_in(true);
        if let Err(failure) = self.shared.emit_session().await {
            debug!(error = %failure, "cannot emit the telegram session after login");
        }
        LoginStep::Done {
            remote_user_id: profile.remote_user_id,
            display_name: profile.display_name,
            session,
            // Telegram has no encrypted history archive.
            history: Default::default(),
        }
    }

    /// Answers a QR refresh: exports a token, follows a datacenter migration, or finishes the login.
    async fn qr_step(&self, handle: &ClientHandle) -> LoginStep {
        let request = tl::functions::auth::ExportLoginToken {
            api_id: self.shared.config.api_id,
            api_hash: self.shared.config.api_hash.clone(),
            except_ids: Vec::new(),
        };
        let mut exported = match self
            .run_rpc_with_timeout(
                handle.generation,
                RPC_TIMEOUT,
                handle.client.invoke(&request),
            )
            .await
        {
            Ok(token) => token,
            Err(failure) => {
                return LoginStep::Failed {
                    reason: map_login_timeout(failure, "qr"),
                };
            }
        };

        for _ in 0..login::MAX_QR_MIGRATIONS {
            match exported {
                tl::enums::auth::LoginToken::Token(token) => {
                    let expires_at = mapping::now_ms() + i64::from(token.expires) * 1_000;
                    self.inner.lock().await.login = Some(LoginFlow::Qr);
                    return LoginStep::Qr {
                        payload: login::qr_payload(&token.token),
                        expires_at,
                    };
                }
                tl::enums::auth::LoginToken::MigrateTo(migrate) => {
                    if let Err(failure) = self.migrate(migrate.dc_id).await {
                        return LoginStep::Failed {
                            reason: login_failure(&failure),
                        };
                    }
                    let request = tl::functions::auth::ImportLoginToken {
                        token: migrate.token.clone(),
                    };
                    exported = match self
                        .run_rpc_with_timeout(
                            handle.generation,
                            RPC_TIMEOUT,
                            handle.client.invoke_in_dc(migrate.dc_id, &request),
                        )
                        .await
                    {
                        Ok(token) => token,
                        Err(failure) => {
                            return LoginStep::Failed {
                                reason: map_login_timeout(failure, "qr"),
                            };
                        }
                    };
                }
                tl::enums::auth::LoginToken::Success(success) => {
                    return match success.authorization {
                        tl::enums::auth::Authorization::Authorization(authorization) => {
                            self.finish_login(handle, &authorization).await
                        }
                        // A QR token cannot create an account.
                        _ => LoginStep::Failed {
                            reason: LoginFailure::NotSupported,
                        },
                    };
                }
            }
        }

        LoginStep::Failed {
            reason: LoginFailure::Expired,
        }
    }

    /// Requests the login code for a phone number.
    async fn request_code(&self, handle: &ClientHandle, phone: String) -> LoginStep {
        // Telegram answers a number that belongs to another datacenter with a 303 migration; one
        // retry after moving is enough because it cannot migrate twice.
        for attempt in 0..2 {
            let settings = tl::types::CodeSettings {
                allow_flashcall: false,
                current_number: false,
                allow_app_hash: false,
                allow_missed_call: false,
                allow_firebase: false,
                logout_tokens: None,
                token: None,
                app_sandbox: None,
                unknown_number: false,
            };
            let request = tl::functions::auth::SendCode {
                phone_number: phone.clone(),
                api_id: self.shared.config.api_id,
                api_hash: self.shared.config.api_hash.clone(),
                settings: settings.into(),
            };
            match self
                .run_rpc_with_timeout(
                    handle.generation,
                    RPC_TIMEOUT,
                    handle.client.invoke(&request),
                )
                .await
            {
                Ok(tl::enums::auth::SentCode::Code(code)) => {
                    let (via, length) = mapping::code_channel(&code.r#type);
                    self.inner.lock().await.login = Some(LoginFlow::Code {
                        phone,
                        phone_code_hash: code.phone_code_hash,
                    });
                    return LoginStep::Code { via, length };
                }
                Ok(_) => {
                    // `sentCodeSuccess` means the account is already authorized, and
                    // `sentCodePaymentRequired` is a premium-code flow this connector does not run.
                    return LoginStep::Failed {
                        reason: LoginFailure::NotSupported,
                    };
                }
                Err(RpcTimeoutError::Inner(failure)) => match migration_dc(&failure) {
                    Some(dc_id) if attempt == 0 => {
                        if let Err(failure) = self.migrate(dc_id).await {
                            return LoginStep::Failed {
                                reason: login_failure(&failure),
                            };
                        }
                    }
                    _ => {
                        return LoginStep::Failed {
                            reason: error::map_login(failure, "phone"),
                        };
                    }
                },
                Err(RpcTimeoutError::TimedOut) => {
                    return LoginStep::Failed {
                        reason: LoginFailure::Network {
                            message: "telegram request timed out".to_string(),
                        },
                    };
                }
            }
        }

        LoginStep::Failed {
            reason: error::invalid_input("phone", "Telegram kept asking for another datacenter"),
        }
    }

    /// Submits the login code, moving to the password step when the account uses 2FA.
    async fn submit_code(
        &self,
        handle: &ClientHandle,
        phone: String,
        phone_code_hash: String,
        code: String,
    ) -> LoginStep {
        let request = tl::functions::auth::SignIn {
            phone_number: phone,
            phone_code_hash,
            phone_code: Some(code),
            email_verification: None,
        };
        match self
            .run_rpc_with_timeout(
                handle.generation,
                RPC_TIMEOUT,
                handle.client.invoke(&request),
            )
            .await
        {
            Ok(tl::enums::auth::Authorization::Authorization(authorization)) => {
                self.finish_login(handle, &authorization).await
            }
            Ok(_) => LoginStep::Failed {
                reason: error::invalid_input(
                    "phone",
                    "this number has no Telegram account; create one in an official app first",
                ),
            },
            Err(RpcTimeoutError::Inner(failure)) if failure.is("SESSION_PASSWORD_NEEDED") => {
                match self.password_token(handle).await {
                    Ok((token, hint)) => {
                        self.inner.lock().await.login = Some(LoginFlow::Password { token });
                        LoginStep::Password { hint }
                    }
                    Err(failure) => LoginStep::Failed {
                        reason: login_failure(&failure),
                    },
                }
            }
            Err(failure) => LoginStep::Failed {
                reason: map_login_timeout(failure, "code"),
            },
        }
    }

    /// Reads the SRP parameters needed to check a two-step verification password.
    async fn password_token(
        &self,
        handle: &ClientHandle,
    ) -> Result<(PasswordToken, Option<String>), ConnectorError> {
        let password: tl::types::account::Password = self
            .invoke(handle, &tl::functions::account::GetPassword {})
            .await?
            .into();
        let token = PasswordToken::new(password);
        let hint = token.hint().map(str::to_string);
        Ok((token, hint))
    }

    /// Checks the two-step verification password.
    async fn submit_password(
        &self,
        handle: &ClientHandle,
        token: PasswordToken,
        password: String,
    ) -> LoginStep {
        match self
            .run_rpc_with_timeout(
                handle.generation,
                RPC_TIMEOUT,
                handle.client.check_password(token, password),
            )
            .await
        {
            Ok(user) => self.complete_login(handle, &user.raw).await,
            Err(RpcTimeoutError::TimedOut) => LoginStep::Failed {
                reason: LoginFailure::Network {
                    message: "telegram request timed out".to_string(),
                },
            },
            Err(RpcTimeoutError::Inner(grammers_client::SignInError::InvalidPassword(_))) => {
                LoginStep::Failed {
                    reason: error::invalid_input(
                        "password",
                        "Telegram rejected the two-step verification password",
                    ),
                }
            }
            Err(RpcTimeoutError::Inner(grammers_client::SignInError::PasswordRequired(token))) => {
                let hint = token.hint().map(str::to_string);
                self.inner.lock().await.login = Some(LoginFlow::Password { token });
                LoginStep::Password { hint }
            }
            Err(RpcTimeoutError::Inner(grammers_client::SignInError::Other(failure))) => {
                LoginStep::Failed {
                    reason: error::map_login(failure, "password"),
                }
            }
            Err(RpcTimeoutError::Inner(failure)) => LoginStep::Failed {
                reason: error::invalid_input("password", failure.to_string()),
            },
        }
    }

    /// One page of dialogs from one folder, with a resume position when more remain.
    async fn dialog_page(
        &self,
        handle: &ClientHandle,
        folder: i32,
        position: Option<&mapping::ChatCursor>,
        want: usize,
    ) -> Result<DialogPage, ConnectorError> {
        let want = want.min(MAX_DIALOG_PAGE);
        let limit = i32::try_from(want).map_err(|_| ConnectorError::InvalidInput {
            message: "limit is too large".to_string(),
        })?;
        let offset_peer = match position.and_then(|cursor| cursor.peer.as_deref()) {
            Some(id) => tl::enums::InputPeer::from(self.resolve_peer(id).await?),
            None => tl::enums::InputPeer::Empty,
        };
        let request = tl::functions::messages::GetDialogs {
            exclude_pinned: position.is_some(),
            folder_id: if folder == 1 { Some(1) } else { None },
            offset_date: position.map_or(0, |cursor| cursor.date),
            offset_id: position.map_or(0, |cursor| cursor.id),
            offset_peer,
            limit,
            hash: 0,
        };
        let response = self.invoke(handle, &request).await?;
        let (dialogs, messages, users, chats) = match response {
            tl::enums::messages::Dialogs::Dialogs(page) => {
                (page.dialogs, page.messages, page.users, page.chats)
            }
            tl::enums::messages::Dialogs::Slice(page) => {
                (page.dialogs, page.messages, page.users, page.chats)
            }
            // `hash` is always zero, so Telegram never answers with the not-modified form.
            tl::enums::messages::Dialogs::NotModified(_) => {
                return Ok(DialogPage {
                    chats: Vec::new(),
                    resume: None,
                });
            }
        };

        let mut entries: HashMap<(PeerKindTag, i64), PeerEntry> =
            HashMap::with_capacity(users.len() + chats.len());
        let mut infos: Vec<PeerInfo> = Vec::with_capacity(users.len() + chats.len());
        for user in &users {
            if let Some(entry) = mapping::entry_from_user(user) {
                self.shared.remember_entry(&entry);
                infos.push(PeerInfo::from(user));
                entries.insert((entry.kind, entry.bare_id), entry);
            }
        }
        for chat in &chats {
            if let Some(entry) = mapping::entry_from_chat(chat) {
                self.shared.remember_entry(&entry);
                infos.push(PeerInfo::from(chat));
                entries.insert((entry.kind, entry.bare_id), entry);
            }
        }
        // grammers needs the same peers cached to resolve update gaps later.
        if !infos.is_empty() {
            self.shared
                .session
                .cache_peers(infos)
                .await
                .map_err(session::session_error)?;
        }

        let mut dates: HashMap<(String, i32), i32> = HashMap::with_capacity(messages.len());
        for raw in &messages {
            if let Some(chat) = mapping::message_chat(raw)
                && let Some(date) = mapping::raw_date(raw)
            {
                dates.insert((chat, mapping::message_id(raw)), date);
            }
        }

        let now_seconds = mapping::now_ms() / 1_000;
        let returned = dialogs.len();
        let mut mapped = Vec::with_capacity(returned);
        let mut resume = None;
        // Pinned dialogs come first in pin order, but only the first page of the main folder starts
        // at the top of that list; a resumed page excludes them, so their index is unknowable there.
        // The archive has its own pin flags and no pinned block in the host, so it gets no order.
        let first_page = position.is_none() && folder == 0;
        let mut pinned_seen: u32 = 0;
        for dialog in &dialogs {
            let Some((kind, bare_id)) = mapping::dialog_peer(dialog) else {
                continue;
            };
            let Some(entry) = entries.get(&(kind, bare_id)) else {
                continue;
            };
            let activity = mapping::dialog_activity(dialog, &dates);
            let pin_order = if first_page && mapping::dialog_pinned(dialog) {
                let order = pinned_seen;
                pinned_seen += 1;
                Some(order)
            } else {
                None
            };
            if let Some(chat) =
                mapping::chat_from_dialog(dialog, entry, activity, now_seconds, pin_order)
            {
                // The cursor follows a peer we can resolve again, never the archive pseudo-entry.
                resume = Some(mapping::ChatCursor {
                    folder,
                    date: i32::try_from(activity / 1_000).unwrap_or_default(),
                    id: mapping::dialog_top_message(dialog),
                    peer: Some(entry.id.clone()),
                });
                mapped.push(chat);
            }
        }

        Ok(DialogPage {
            chats: mapped,
            resume: if returned >= want { resume } else { None },
        })
    }

    /// Writes `location` into `dest`, returning the number of bytes written.
    ///
    /// Enforces a per-chunk idle timeout ([`MEDIA_IDLE_TIMEOUT`]) rather than a whole-transfer cap
    /// so large files stream as long as chunks keep arriving, while stalled sockets recover.
    async fn download_once(
        &self,
        handle: &ClientHandle,
        location: &MediaLocation,
        dest: &Path,
    ) -> Result<u64, DownloadFailure> {
        use tokio::io::AsyncWriteExt as _;

        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(DownloadFailure::Io)?;
        let mut download = handle.client.iter_download(location);
        let mut written = 0u64;
        loop {
            let chunk = match tokio::time::timeout(MEDIA_IDLE_TIMEOUT, download.next()).await {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) => break,
                Ok(Err(error)) => return Err(DownloadFailure::Rpc(error)),
                Err(_) => {
                    warn!(
                        generation = handle.generation,
                        timeout_secs = MEDIA_IDLE_TIMEOUT.as_secs(),
                        "telegram media download stalled; resetting pool"
                    );
                    self.reset_pool_if_generation(
                        handle.generation,
                        "telegram media download timed out",
                    )
                    .await;
                    return Err(DownloadFailure::Timeout);
                }
            };
            file.write_all(&chunk).await.map_err(DownloadFailure::Io)?;
            written += chunk.len() as u64;
        }
        file.flush().await.map_err(DownloadFailure::Io)?;
        Ok(written)
    }

    /// Re-reads the sticker set a pack sticker came from and returns its current location.
    async fn refreshed_sticker_location(
        &self,
        handle: &ClientHandle,
        pointer: &MediaPointer,
    ) -> Result<Option<MediaLocation>, ConnectorError> {
        let Some(set) = pointer.set else {
            return Ok(None);
        };
        let response = self
            .invoke(
                handle,
                &tl::functions::messages::GetStickerSet {
                    stickerset: tl::enums::InputStickerSet::Id(tl::types::InputStickerSetId {
                        id: set.id,
                        access_hash: set.access_hash,
                    }),
                    hash: 0,
                },
            )
            .await?;
        mapping::refreshed_sticker_pointer(&response, pointer)
            .map(|fresh| mapping::pointer_location(&fresh, None))
            .transpose()
    }

    /// Re-reads the message a media pointer came from and returns its current location.
    async fn refreshed_location(
        &self,
        handle: &ClientHandle,
        pointer: &MediaPointer,
        peer: PeerRef,
    ) -> Result<Option<MediaLocation>, ConnectorError> {
        let mut messages = self
            .call_with_timeout(
                handle,
                handle.client.get_messages_by_id(peer, &[pointer.msg]),
            )
            .await?;
        let Some(message) = messages.pop().flatten() else {
            return Err(ConnectorError::InvalidInput {
                message: "the message with this media is gone".to_string(),
            });
        };
        let media = match &message.raw {
            tl::enums::Message::Message(message) => message.media.as_ref(),
            _ => None,
        };
        media
            .and_then(|media| mapping::refreshed_pointer(media, pointer))
            .map(|fresh| mapping::pointer_location(&fresh, Some(peer)))
            .transpose()
    }

    /// Reads a local attachment and uploads it under a per-chunk idle timeout, deciding its mime
    /// type and how the message presents it.
    async fn upload_attachment(
        &self,
        handle: &ClientHandle,
        attachment: &LocalAttachment,
        txn_id: &str,
    ) -> Result<UploadedAttachment, ConnectorError> {
        let mut prepared = prepare_upload(attachment).await;
        let size = prepared.size().await?;
        let total = u64::try_from(size).unwrap_or(u64::MAX);
        let sent = Arc::new(AtomicU64::new(0));
        let idle = Arc::new(Notify::new());
        let mut reader = ProgressReader {
            inner: prepared.open().await?,
            idle: Arc::clone(&idle),
            sent: Arc::clone(&sent),
        };
        let sink = lock(&self.shared.sink).clone();
        let uploading = run_with_idle_timeout(
            MEDIA_IDLE_TIMEOUT,
            idle,
            handle
                .client
                .upload_stream(&mut reader, size, prepared.name.clone()),
        );
        let upload_result = drive_with_progress(uploading, sent, total, txn_id, sink).await;
        let uploaded = match upload_result {
            Ok(Ok(uploaded)) => uploaded,
            Ok(Err(error)) => return Err(map_upload_error(&attachment.path, error)),
            Err(()) => {
                warn!(
                    generation = handle.generation,
                    timeout_secs = MEDIA_IDLE_TIMEOUT.as_secs(),
                    "telegram media upload stalled; resetting pool"
                );
                self.reset_pool_if_generation(handle.generation, "telegram media upload timed out")
                    .await;
                return Err(ConnectorError::Network {
                    message: format!("uploading {} timed out", attachment.path),
                });
            }
        };
        Ok(UploadedAttachment {
            uploaded,
            name: prepared.name,
            mime: prepared.mime,
            audio: prepared.audio,
        })
    }

    /// Uploads an attachment and attaches it to the message being sent.
    async fn attach(
        &self,
        handle: &ClientHandle,
        mut input: InputMessage,
        attachment: &LocalAttachment,
        txn_id: &str,
    ) -> Result<InputMessage, ConnectorError> {
        let upload = self.upload_attachment(handle, attachment, txn_id).await?;
        input = input.mime_type(&upload.mime);
        if mapping::is_photo_mime(&upload.mime) {
            return Ok(input.photo(upload.uploaded));
        }
        input = input.document(upload.uploaded);
        input = match upload.audio {
            // A voice note keeps its own attribute: `Attribute::Audio` would send a music track.
            Some(mapping::AudioTag::Voice(duration)) => input.attribute(Attribute::Voice {
                duration,
                waveform: None,
            }),
            Some(mapping::AudioTag::Track(duration)) => input.attribute(Attribute::Audio {
                duration,
                title: None,
                performer: None,
            }),
            None => input,
        };
        Ok(input)
    }
}

/// What one attachment upload consists of, after any container fix.
struct PreparedUpload {
    /// The bytes to upload: the file itself, or remuxed voice bytes that never touch the user's file.
    bytes: UploadBytes,
    name: String,
    mime: String,
    /// How the message presents the uploaded audio, when it carries any.
    audio: Option<mapping::AudioTag>,
}

enum UploadBytes {
    File(PathBuf),
    Memory(Vec<u8>),
}

impl PreparedUpload {
    async fn size(&self) -> Result<usize, ConnectorError> {
        let length = match &self.bytes {
            UploadBytes::File(path) => tokio::fs::metadata(path)
                .await
                .map_err(|error| ConnectorError::InvalidInput {
                    message: format!("cannot read {}: {error}", path.display()),
                })?
                .len(),
            UploadBytes::Memory(bytes) => bytes.len() as u64,
        };
        usize::try_from(length).map_err(|_| ConnectorError::InvalidInput {
            message: format!("{} is too large to upload", self.name),
        })
    }

    /// Opens the bytes as a reader, moving the in-memory buffer rather than copying the clip.
    async fn open(
        &mut self,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>, ConnectorError> {
        let bytes = std::mem::replace(&mut self.bytes, UploadBytes::Memory(Vec::new()));
        let reader: Box<dyn tokio::io::AsyncRead + Unpin + Send> = match bytes {
            UploadBytes::File(path) => {
                Box::new(tokio::fs::File::open(&path).await.map_err(|error| {
                    ConnectorError::InvalidInput {
                        message: format!("cannot read {}: {error}", path.display()),
                    }
                })?)
            }
            UploadBytes::Memory(bytes) => Box::new(std::io::Cursor::new(bytes)),
        };
        Ok(reader)
    }
}

/// Decides the bytes, MIME type and audio attribute of one attachment before its upload.
///
/// A voice attachment has to be Ogg/Opus, MP3 or M4A on Telegram: the WebM/Opus the recorder
/// produces on Chromium is remuxed in memory (the user's file is never rewritten), and anything
/// else goes out as an ordinary file. A failed remux is logged and never fails the send.
async fn prepare_upload(attachment: &LocalAttachment) -> PreparedUpload {
    let path = PathBuf::from(&attachment.path);
    let name = attachment
        .file_name
        .clone()
        .or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| attachment.path.clone());
    let mime = attachment
        .mime
        .clone()
        .unwrap_or_else(|| mapping::mime_from_name(&name));
    let base = base_mime(&mime);
    let recorded = attachment
        .duration_ms
        .filter(|ms| *ms > 0)
        .map(|ms| Duration::from_millis(u64::from(ms)));

    if !attachment.voice {
        let audio = if base == "audio/ogg" {
            ogg_duration(&path).await
        } else {
            None
        };
        return PreparedUpload {
            bytes: UploadBytes::File(path),
            name,
            mime,
            audio: audio.map(mapping::AudioTag::Track),
        };
    }

    match base.as_str() {
        "audio/webm" | "video/webm" => match remux_voice(&path).await {
            Ok(ogg) => {
                let duration = recorded
                    .or_else(|| mapping::ogg_duration(&ogg))
                    .unwrap_or_default();
                PreparedUpload {
                    bytes: UploadBytes::Memory(ogg),
                    name: ogg_name(&name),
                    mime: "audio/ogg".to_string(),
                    audio: Some(mapping::AudioTag::Voice(whole_seconds(duration))),
                }
            }
            Err(error) => {
                warn!(
                    path = %attachment.path,
                    error = %error,
                    "the voice note cannot be rewrapped as Ogg/Opus; sending it as an audio file"
                );
                plain_audio(path, name, mime, recorded)
            }
        },
        "audio/ogg" | "audio/opus" | "audio/oga" => {
            let duration = match recorded {
                Some(duration) => Some(duration),
                None => ogg_duration(&path).await,
            };
            PreparedUpload {
                bytes: UploadBytes::File(path),
                name,
                mime: "audio/ogg".to_string(),
                audio: Some(mapping::AudioTag::Voice(whole_seconds(
                    duration.unwrap_or_default(),
                ))),
            }
        }
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" | "audio/mpeg" | "audio/mp3" => PreparedUpload {
            bytes: UploadBytes::File(path),
            name,
            mime: if base == "audio/x-m4a" {
                "audio/mp4".to_string()
            } else {
                base
            },
            audio: Some(mapping::AudioTag::Voice(whole_seconds(
                recorded.unwrap_or_default(),
            ))),
        },
        _ => {
            warn!(
                path = %attachment.path,
                mime = %mime,
                "telegram has no voice note for this type; sending the clip as an audio file"
            );
            plain_audio(path, name, mime, recorded)
        }
    }
}

/// The bytes to send when a clip cannot be a voice note: the file itself, with the audio attribute
/// an ordinary track carries when its length is known.
fn plain_audio(
    path: PathBuf,
    name: String,
    mime: String,
    recorded: Option<Duration>,
) -> PreparedUpload {
    // An ordinary audio file: Telegram shows a music player, never a voice bubble.
    let audio = base_mime(&mime)
        .starts_with("audio/")
        .then_some(recorded)
        .flatten()
        .map(mapping::AudioTag::Track);
    PreparedUpload {
        bytes: UploadBytes::File(path),
        name,
        mime,
        audio,
    }
}

/// Rewraps a WebM/Opus clip as Ogg/Opus in memory, off the async runtime.
async fn remux_voice(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|error| format!("cannot read the clip: {error}"))?;
    tokio::task::spawn_blocking(move || crate::voice::webm_opus_to_ogg(&bytes))
        .await
        .map_err(|error| format!("the remux task failed: {error}"))?
        .map_err(|error| error.to_string())
}

/// The MIME type without its parameters, lowercase: `audio/webm;codecs=opus` → `audio/webm`.
fn base_mime(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// A remuxed voice note is Ogg now, so its name must say so: `clip.webm` → `clip.ogg`.
fn ogg_name(name: &str) -> String {
    match Path::new(name).file_stem().and_then(|stem| stem.to_str()) {
        Some(stem) => format!("{stem}.ogg"),
        None => name.to_string(),
    }
}

/// Telegram's audio attribute counts whole seconds; a 900 ms clip must not read `0:00`.
fn whole_seconds(duration: Duration) -> Duration {
    let millis = duration.as_millis();
    let seconds = millis.saturating_add(500) / 1_000;
    Duration::from_secs(u64::try_from(seconds.max(1)).unwrap_or(u64::MAX))
}

#[async_trait]
impl Connector for TelegramConnector {
    fn network(&self) -> Network {
        Network::Telegram
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            edit: true,
            // Telegram accepts edits for 48 hours in most chats.
            edit_window_secs: Some(172_800),
            delete_for_everyone: true,
            reactions: true,
            // Only premium accounts may keep more than one reaction per message.
            max_reactions_per_user: Some(1),
            replies: true,
            threads: false,
            typing: true,
            read_receipts: true,
            delivered_receipts: false,
            voice: true,
            polls: false,
            location: false,
            max_upload_bytes: Some(2_097_152_000),
            formatted_text: true,
            pin_chats: true,
            pin_messages: true,
            topics: true,
        }
    }

    async fn begin_login(&self) -> LoginStep {
        let mut inner = self.inner.lock().await;
        inner.login = None;
        self.ensure_pool(&mut inner);
        inner.login = Some(LoginFlow::Phone);
        LoginStep::PhoneNumber
    }

    async fn submit_login(&self, input: LoginInput) -> LoginStep {
        let (flow, handle) = {
            let mut inner = self.inner.lock().await;
            let Some(flow) = inner.login.take() else {
                return LoginStep::Failed {
                    reason: error::invalid_input(
                        "login",
                        "no login attempt is in progress; call begin_login first",
                    ),
                };
            };
            let handle = self.ensure_pool(&mut inner);
            (flow, handle)
        };
        match (flow, input) {
            (LoginFlow::Phone | LoginFlow::Qr, LoginInput::QrRefresh) => {
                self.qr_step(&handle).await
            }
            (LoginFlow::Phone, LoginInput::PhoneNumber { phone }) => {
                self.request_code(&handle, phone).await
            }
            (
                LoginFlow::Code {
                    phone,
                    phone_code_hash,
                },
                LoginInput::Code { code },
            ) => {
                self.submit_code(&handle, phone, phone_code_hash, code)
                    .await
            }
            (LoginFlow::Password { token, .. }, LoginInput::Password { password }) => {
                self.submit_password(&handle, token, password).await
            }
            (_, input) => LoginStep::Failed {
                reason: error::invalid_input(
                    login::field_of(&input),
                    "this answer does not match the current login step",
                ),
            },
        }
    }

    async fn restore(&self, session_blob: SessionBlob) -> Result<RemoteUser, ConnectorError> {
        let envelope = session::decode(session_blob.as_bytes())?;
        let handle = {
            let mut inner = self.inner.lock().await;
            drop_pool(&mut inner);
            inner.login = None;
            session::import(&self.shared.session, &envelope).await?;
            self.shared.load(&envelope);
            self.ensure_pool(&mut inner)
        };
        if !self
            .call_with_timeout(&handle, handle.client.is_authorized())
            .await?
        {
            return Err(ConnectorError::Unauthorized);
        }
        let users = self
            .invoke(
                &handle,
                &tl::functions::users::GetUsers {
                    id: vec![tl::enums::InputUser::UserSelf],
                },
            )
            .await?;
        let myself = users
            .into_iter()
            .next()
            .ok_or(ConnectorError::Unauthorized)?;
        let profile = self.establish(&handle, &myself).await?;
        self.shared.set_logged_in(true);
        if let Err(failure) = self.shared.emit_session().await {
            debug!(error = %failure, "cannot emit the telegram session after restore");
        }
        Ok(RemoteUser {
            remote_user_id: profile.remote_user_id,
            display_name: profile.display_name,
            username: match &myself {
                tl::enums::User::User(user) => mapping::user_handle(user).map(str::to_owned),
                _ => None,
            },
            avatar: profile.avatar,
        })
    }

    async fn start(&self, events: Sender<ConnectorEvent>) -> Result<(), ConnectorError> {
        self.require_login()?;
        *lock(&self.shared.sink) = Some(events);
        self.shared
            .emit(ConnectorEvent::Connection {
                state: ConnectionState::Connecting,
            })
            .await;
        // Persist whatever state accumulated before a sink was attached (post-login, post-restore,
        // or peer/DC updates).
        if let Err(error) = self.shared.emit_session().await {
            debug!(error = %error, "cannot emit the telegram session on start");
        }
        let started_new = self.ensure_pump().await?;
        let verify_existing = if !started_new {
            let inner = self.inner.lock().await;
            inner.pool.as_ref().and_then(|pool| pool.commands.clone())
        } else {
            None
        };
        // When reusing an already-running pump for a fresh sink, ask it to re-verify liveness so
        // `Online` is only reported once the connection and pump are proven live. A full queue is
        // harmless: the queued verifies run in order and re-probe.
        if let Some(commands) = verify_existing {
            let _ = commands.try_send(PumpCommand::VerifyLiveness);
        }
        Ok(())
    }

    async fn stop(&self) -> Result<(), ConnectorError> {
        let commands = {
            let inner = self.inner.lock().await;
            inner.pool.as_ref().and_then(|pool| pool.commands.clone())
        };
        let mut flushed = false;
        if let Some(commands) = commands {
            let (done_tx, done_rx) = oneshot::channel();
            if commands.send(PumpCommand::Flush(done_tx)).await.is_ok()
                && tokio::time::timeout(STOP_FLUSH_TIMEOUT, done_rx)
                    .await
                    .is_ok()
            {
                flushed = true;
            }
        }
        if !flushed && let Err(error) = self.shared.emit_session().await {
            debug!(error = %error, "cannot emit the telegram session on stop");
        }
        {
            let mut inner = self.inner.lock().await;
            drop_pool(&mut inner);
        }
        *lock(&self.shared.sink) = None;
        Ok(())
    }

    async fn list_chats(
        &self,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<Page<RemoteChat>, ConnectorError> {
        if limit == 0 {
            return Err(ConnectorError::InvalidInput {
                message: "limit must be greater than zero".to_string(),
            });
        }
        let mut position = cursor
            .map(|value| mapping::decode_cursor(&value))
            .transpose()?;
        self.require_login()?;
        let handle = self.client().await?;

        // Telegram keeps the archive in its own folder, so the list is the main folder followed by
        // the archive; each part is newest-first and the cursor says which part to resume in.
        let mut folder = position.as_ref().map_or(0, |cursor| cursor.folder);
        let mut remaining = limit;
        let mut items: Vec<RemoteChat> = Vec::with_capacity(limit.min(MAX_DIALOG_PAGE));
        let next_cursor = loop {
            let page = self
                .dialog_page(&handle, folder, position.as_ref(), remaining)
                .await?;
            remaining = remaining.saturating_sub(page.chats.len());
            items.extend(page.chats);
            if let Some(resume) = page.resume {
                break Some(mapping::encode_cursor(&resume));
            }
            if folder != 0 {
                break None;
            }
            if remaining == 0 {
                break Some(mapping::encode_cursor(&mapping::ChatCursor {
                    folder: 1,
                    ..mapping::ChatCursor::default()
                }));
            }
            folder = 1;
            position = None;
        };
        if let Err(error) = self
            .shared
            .flush_session_after_list_chats_page(next_cursor.is_none())
            .await
        {
            debug!(error = %error, "cannot emit the telegram session after listing chats");
        }
        Ok(Page { items, next_cursor })
    }

    async fn list_topics(&self, remote_chat_id: &str) -> Result<Vec<RemoteChat>, ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let forum = match mapping::split_topic(remote_chat_id) {
            Some((forum, None)) => forum,
            _ => {
                return Err(ConnectorError::InvalidInput {
                    message: format!("{remote_chat_id} is not a forum"),
                });
            }
        };
        let peer = self.resolve_peer(forum).await?;

        let mut topics: Vec<RemoteChat> = Vec::new();
        let mut offset_date = 0;
        let mut offset_id = 0;
        let mut offset_topic = 0;
        // Telegram pages topics by the position of the last one; a short page is the last page.
        for _ in 0..MAX_TOPIC_PAGES {
            let response = self
                .invoke(
                    &handle,
                    &tl::functions::messages::GetForumTopics {
                        peer: peer.into(),
                        q: None,
                        offset_date,
                        offset_id,
                        offset_topic,
                        limit: MAX_TOPIC_PAGE,
                    },
                )
                .await?;
            let tl::enums::messages::ForumTopics::Topics(page) = response;
            let returned = page.topics.len();

            let dates: HashMap<(String, i32), i32> = page
                .messages
                .iter()
                .filter_map(|raw| {
                    let chat = mapping::message_chat(raw)?;
                    Some(((chat, mapping::message_id(raw)), mapping::raw_date(raw)?))
                })
                .collect();
            let mut last = None;
            for raw in &page.topics {
                let tl::enums::ForumTopic::Topic(topic) = raw else {
                    continue;
                };
                let activity = dates
                    .get(&(forum.to_string(), topic.top_message))
                    .map_or(0, |seconds| mapping::seconds_to_ms(*seconds));
                topics.push(mapping::chat_from_topic(topic, forum, activity));
                last = Some(topic.clone());
            }
            if returned < MAX_TOPIC_PAGE as usize {
                break;
            }
            let Some(last) = last else {
                break;
            };
            offset_date = dates
                .get(&(forum.to_string(), last.top_message))
                .copied()
                .unwrap_or_default();
            offset_id = last.top_message;
            offset_topic = last.id;
        }
        Ok(topics)
    }

    async fn list_members(
        &self,
        remote_chat_id: &str,
    ) -> Result<Vec<RemoteMember>, ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let peer = self.resolve_peer(remote_chat_id).await?;

        // A basic group answers with everyone at once; a supergroup or channel pages through its
        // recent members, and a direct chat yields nothing.
        let mut iterator = handle.client.iter_participants(peer);
        let mut members = Vec::new();
        while members.len() < MAX_MEMBERS {
            let Some(participant) = self.call_with_timeout(&handle, iterator.next()).await? else {
                break;
            };
            let role = match participant.role {
                Role::Creator(_) => Some("owner".to_string()),
                Role::Admin(_) => Some("admin".to_string()),
                Role::User(_) => None,
                // Banned, left, or a role this connector does not know: not a member to list.
                _ => continue,
            };
            let Some(entry) = mapping::entry_from_user(&participant.user.raw) else {
                continue;
            };
            // The member's picture is fetched through the member's own peer.
            self.shared.remember_entry(&entry);
            members.push(RemoteMember {
                user: entry.into(),
                role,
            });
        }
        Ok(members)
    }

    async fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<BackfillAnchor>,
        limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        if limit == 0 {
            return Err(ConnectorError::InvalidInput {
                message: "limit must be greater than zero".to_string(),
            });
        }
        let before = before
            .map(|anchor| mapping::parse_msg_id(&anchor.remote_msg_id))
            .transpose()?;
        self.require_login()?;
        let handle = self.client().await?;
        let (peer_id, topic) =
            mapping::split_topic(remote_chat_id).ok_or_else(|| ConnectorError::InvalidInput {
                message: format!("invalid chat id: {remote_chat_id}"),
            })?;
        let peer = self.resolve_peer(peer_id).await?;

        // A topic's messages are the replies under its root, which Telegram only lists through
        // `messages.getReplies`; the forum's own plain id has no messages of its own.
        if let Some(topic_id) = topic {
            let response = self
                .invoke(
                    &handle,
                    &tl::functions::messages::GetReplies {
                        peer: peer.into(),
                        msg_id: topic_id,
                        offset_id: before.unwrap_or(0),
                        offset_date: 0,
                        add_offset: 0,
                        limit: i32::try_from(limit).unwrap_or(i32::MAX),
                        max_id: 0,
                        min_id: 0,
                        hash: 0,
                    },
                )
                .await?;
            let raw_messages = match response {
                tl::enums::messages::Messages::Messages(page) => page.messages,
                tl::enums::messages::Messages::Slice(page) => page.messages,
                tl::enums::messages::Messages::ChannelMessages(page) => page.messages,
                tl::enums::messages::Messages::NotModified(_) => Vec::new(),
            };
            let mut items = Vec::with_capacity(raw_messages.len().min(limit));
            for raw in raw_messages.iter().take(limit) {
                let txn_id = self.shared.txn_of(mapping::message_id(raw));
                if let Some(mapped) = mapping::message_from_raw(
                    raw,
                    remote_chat_id,
                    self.shared.self_bare_id(),
                    txn_id,
                ) {
                    items.push(mapped);
                }
            }
            let next_cursor = items.last().map(|message| message.remote_msg_id.clone());
            return Ok(Page { items, next_cursor });
        }

        let mut iterator = handle.client.iter_messages(peer).limit(limit);
        if let Some(id) = before {
            iterator = iterator.offset_id(id);
        }
        let mut items = Vec::with_capacity(limit.min(MAX_DIALOG_PAGE));
        while items.len() < limit {
            let Some(message) = self.call_with_timeout(&handle, iterator.next()).await? else {
                break;
            };
            let txn_id = self.shared.txn_of(mapping::message_id(&message.raw));
            if let Some(mut mapped) = mapping::message_from_raw(
                &message.raw,
                remote_chat_id,
                self.shared.self_bare_id(),
                txn_id,
            ) {
                // Telegram returns the senders with the page, so this costs no request.
                mapped.sender = mapping::sender_profile(
                    message.sender().and_then(mapping::entry_from_peer),
                    &mapped,
                );
                items.push(mapped);
            }
        }
        let next_cursor = items.last().map(|message| message.remote_msg_id.clone());
        Ok(Page { items, next_cursor })
    }

    async fn sticker_library(&self) -> Result<StickerLibrary, ConnectorError> {
        let (generation, cached) = self.shared.begin_sticker_sync()?;
        let handle = self.client().await?;
        let rpc = LiveStickerLibraryRpc {
            connector: self,
            handle: &handle,
        };
        let (library, next_cache) = stickers::sync_sticker_library(&rpc, &cached).await?;
        self.shared.finish_sticker_sync(generation, next_cache)?;
        Ok(library)
    }

    async fn send(&self, message: OutgoingMessage) -> Result<SendAck, ConnectorError> {
        let OutgoingMessage {
            txn_id,
            remote_chat_id,
            body,
            formatted,
            reply_to,
            attachment,
            sticker,
        } = message;
        self.require_login()?;
        let handle = self.client().await?;
        let (peer_id, topic) =
            mapping::split_topic(&remote_chat_id).ok_or_else(|| ConnectorError::InvalidInput {
                message: format!("invalid chat id: {remote_chat_id}"),
            })?;
        let peer = self.resolve_peer(peer_id).await?;
        if body.is_none() && attachment.is_none() && sticker.is_none() {
            return Err(ConnectorError::InvalidInput {
                message: "a message needs a body, an attachment, or a sticker".to_string(),
            });
        }
        let reply_to = reply_to
            .map(|value| mapping::parse_msg_id(&value))
            .transpose()?;

        let (id, sent_at) = if let Some(sticker) = sticker {
            let plan =
                stickers::choose_send(&sticker).ok_or_else(|| ConnectorError::InvalidInput {
                    message: "sticker has no sendable form".to_string(),
                })?;
            let reply = reply_to_input(topic, reply_to);
            let rpc = LiveStickerSendRpc {
                connector: self,
                handle: &handle,
                peer,
                reply,
                txn_id: &txn_id,
            };
            stickers::send_sticker_media(&rpc, plan).await?
        } else {
            match topic {
                // Telegram files a message under a forum topic only when the request names the topic's
                // top message. grammers' input message cannot carry that, so topic sends, with or
                // without an attachment, are raw requests.
                Some(topic_id) => {
                    let (text, entities) = topic_text(body, formatted);
                    let reply = reply_to_input(Some(topic_id), reply_to);
                    let updates = match attachment {
                        None => {
                            self.invoke(
                                &handle,
                                &tl::functions::messages::SendMessage {
                                    no_webpage: false,
                                    silent: false,
                                    background: false,
                                    clear_draft: false,
                                    peer: peer.into(),
                                    reply_to: reply,
                                    message: text,
                                    random_id: next_random_id(),
                                    reply_markup: None,
                                    entities,
                                    schedule_date: None,
                                    schedule_repeat_period: None,
                                    send_as: None,
                                    noforwards: false,
                                    update_stickersets_order: false,
                                    invert_media: false,
                                    quick_reply_shortcut: None,
                                    effect: None,
                                    allow_paid_floodskip: false,
                                    allow_paid_stars: None,
                                    suggested_post: None,
                                    rich_message: None,
                                },
                            )
                            .await?
                        }
                        Some(attachment) => {
                            let upload = self
                                .upload_attachment(&handle, &attachment, &txn_id)
                                .await?;
                            let media = mapping::input_media(
                                upload.uploaded.raw,
                                &upload.name,
                                &upload.mime,
                                upload.audio,
                            );
                            self.invoke(
                                &handle,
                                &tl::functions::messages::SendMedia {
                                    silent: false,
                                    background: false,
                                    clear_draft: false,
                                    noforwards: false,
                                    update_stickersets_order: false,
                                    invert_media: false,
                                    allow_paid_floodskip: false,
                                    peer: peer.into(),
                                    reply_to: reply,
                                    media,
                                    message: text,
                                    random_id: next_random_id(),
                                    reply_markup: None,
                                    entities,
                                    schedule_date: None,
                                    schedule_repeat_period: None,
                                    send_as: None,
                                    quick_reply_shortcut: None,
                                    effect: None,
                                    allow_paid_stars: None,
                                    suggested_post: None,
                                },
                            )
                            .await?
                        }
                    };
                    sent_from_updates(&updates)?
                }
                None => {
                    // Plain chats keep grammers' send.
                    let mut input = InputMessage::new()
                        .text(body.unwrap_or_default())
                        .reply_to(reply_to);
                    if let Some(html) = formatted {
                        let (_, entities) = grammers_client::parsers::parse_html_message(&html);
                        if !entities.is_empty() {
                            input = input.fmt_entities(entities);
                        }
                    }
                    if let Some(attachment) = &attachment {
                        input = self.attach(&handle, input, attachment, &txn_id).await?;
                    }
                    let sent = self
                        .call_with_timeout(&handle, handle.client.send_message(peer, input))
                        .await?;
                    let sent_at = mapping::raw_date(&sent.raw)
                        .map(mapping::seconds_to_ms)
                        .ok_or_else(|| ConnectorError::Protocol {
                            message: "telegram accepted the message without a date".to_string(),
                        })?;
                    (sent.id(), sent_at)
                }
            }
        };
        if id <= 0 {
            return Err(ConnectorError::Protocol {
                message: "telegram accepted the message without returning its id".to_string(),
            });
        }
        self.shared
            .remember_message(id, remote_chat_id, Some(txn_id.clone()));
        Ok(SendAck {
            txn_id,
            remote_msg_id: id.to_string(),
            sent_at,
        })
    }

    async fn edit(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        body: String,
        formatted: Option<String>,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let (peer, _) = self.resolve_forum_peer(remote_chat_id).await?;
        let id = mapping::parse_msg_id(remote_msg_id)?;

        let mut input = InputMessage::new().text(body);
        if let Some(html) = formatted {
            let (_, entities) = grammers_client::parsers::parse_html_message(&html);
            if !entities.is_empty() {
                input = input.fmt_entities(entities);
            }
        }
        self.call_with_timeout(&handle, handle.client.edit_message(peer, id, input))
            .await
    }

    async fn delete(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        for_everyone: bool,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let (peer, _) = self.resolve_forum_peer(remote_chat_id).await?;
        let id = mapping::parse_msg_id(remote_msg_id)?;

        if !for_everyone {
            if peer.id.kind() == PeerKind::Channel {
                // Telegram has no "delete for me only" for channel messages: the method removes the
                // message for every participant.
                return Err(ConnectorError::NotSupported {
                    feature: "delete_for_self".to_string(),
                });
            }
            self.invoke(
                &handle,
                &tl::functions::messages::DeleteMessages {
                    revoke: false,
                    id: vec![id],
                },
            )
            .await?;
            return Ok(());
        }
        self.call_with_timeout(&handle, handle.client.delete_messages(peer, &[id]))
            .await?;
        Ok(())
    }

    async fn react(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        emoji: &str,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let (peer, _) = self.resolve_forum_peer(remote_chat_id).await?;
        let id = mapping::parse_msg_id(remote_msg_id)?;

        // Sending a reaction replaces this account's previous one, which is exactly the single
        // reaction per message the capability promises.
        self.call_with_timeout(&handle, handle.client.send_reactions(peer, id, emoji))
            .await
    }

    async fn unreact(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        _emoji: &str,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let (peer, _) = self.resolve_forum_peer(remote_chat_id).await?;
        let id = mapping::parse_msg_id(remote_msg_id)?;

        // The remaining set after removing one of one is empty.
        self.call_with_timeout(
            &handle,
            handle
                .client
                .send_reactions(peer, id, InputReactions::remove()),
        )
        .await
    }

    async fn mark_read(
        &self,
        remote_chat_id: &str,
        up_to_remote_msg_id: &str,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let (peer, topic) = self.resolve_forum_peer(remote_chat_id).await?;
        let id = mapping::parse_msg_id(up_to_remote_msg_id)?;

        if let Some(topic_id) = topic {
            // A topic's read position is its own, which Telegram sets through `readDiscussion`.
            self.invoke(
                &handle,
                &tl::functions::messages::ReadDiscussion {
                    peer: peer.into(),
                    msg_id: topic_id,
                    read_max_id: id,
                },
            )
            .await?;
            return Ok(());
        }
        if peer.id.kind() == PeerKind::Channel {
            self.invoke(
                &handle,
                &tl::functions::channels::ReadHistory {
                    channel: peer.into(),
                    max_id: id,
                },
            )
            .await?;
        } else {
            self.invoke(
                &handle,
                &tl::functions::messages::ReadHistory {
                    peer: peer.into(),
                    max_id: id,
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn set_typing(&self, remote_chat_id: &str, typing: bool) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let (peer, topic) = self.resolve_forum_peer(remote_chat_id).await?;

        let action: tl::enums::SendMessageAction = if typing {
            tl::types::SendMessageTypingAction {}.into()
        } else {
            tl::types::SendMessageCancelAction {}.into()
        };
        self.invoke(
            &handle,
            &tl::functions::messages::SetTyping {
                peer: peer.into(),
                top_msg_id: topic,
                action,
            },
        )
        .await?;
        Ok(())
    }

    async fn set_chat_pinned(
        &self,
        remote_chat_id: &str,
        pinned: bool,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let peer = self.resolve_peer(remote_chat_id).await?;

        // Telegram puts a newly pinned dialog at the top of the main folder's pinned list.
        self.run_rpc_with_timeout(
            handle.generation,
            RPC_TIMEOUT,
            handle
                .client
                .invoke(&tl::functions::messages::ToggleDialogPin {
                    pinned,
                    peer: dialog_peer(peer),
                }),
        )
        .await
        .map_err(map_pin_timeout)?;
        Ok(())
    }

    async fn reorder_pinned_chats(&self, remote_chat_ids: &[String]) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let mut order = Vec::with_capacity(remote_chat_ids.len());
        for remote_chat_id in remote_chat_ids {
            // An id that cannot be resolved is the caller's mistake, reported before any request.
            order.push(dialog_peer(self.resolve_peer(remote_chat_id).await?));
        }

        // `force` makes the list authoritative: dialogs not named here are unpinned, which is the
        // contract's definition of a reorder. The archive keeps its own list and is left alone.
        self.run_rpc_with_timeout(
            handle.generation,
            RPC_TIMEOUT,
            handle
                .client
                .invoke(&tl::functions::messages::ReorderPinnedDialogs {
                    force: true,
                    folder_id: 0,
                    order,
                }),
        )
        .await
        .map_err(map_pin_timeout)?;
        Ok(())
    }

    async fn set_message_pinned(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        pinned: bool,
    ) -> Result<(), ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let peer = self.resolve_peer(remote_chat_id).await?;
        let id = mapping::parse_msg_id(remote_msg_id)?;

        // The returned updates are also delivered on the update stream, where the pump maps them
        // to `MessagePinned`; nothing in them is needed here.
        self.invoke(
            &handle,
            &tl::functions::messages::UpdatePinnedMessage {
                silent: false,
                unpin: !pinned,
                pm_oneside: false,
                peer: peer.into(),
                id,
            },
        )
        .await?;
        Ok(())
    }

    async fn fetch_media(&self, media: &MediaRef, dest_path: &Path) -> Result<u64, ConnectorError> {
        self.require_login()?;
        let handle = self.client().await?;
        let pointer = mapping::decode_pointer(&media.remote_ref)?;
        let rpc = LiveMediaFetchRpc {
            connector: self,
            handle: &handle,
        };
        fetch_media_with(&rpc, &pointer, dest_path).await
    }

    async fn logout(&self) -> Result<(), ConnectorError> {
        let client = if self.shared.logged_in() {
            self.inner.lock().await.client.clone()
        } else {
            None
        };
        if let Some(client) = client {
            // Best effort with a bounded wait: a stalled revocation must not hang logout or keep
            // local credentials alive.
            match tokio::time::timeout(LOGOUT_TIMEOUT, client.sign_out()).await {
                Ok(Ok(_)) => {}
                Ok(Err(failure)) => {
                    warn!(error = %failure, "telegram logout request failed; wiping locally anyway");
                }
                Err(_) => {
                    warn!("telegram logout request timed out; wiping locally anyway");
                }
            }
        }
        let mut inner = self.inner.lock().await;
        drop_pool(&mut inner);
        inner.login = None;
        session::wipe(&self.shared.session).await?;
        self.shared.wipe();
        Ok(())
    }
}

impl Shared {
    /// Whether a host event sink is currently attached.
    pub(crate) fn has_sink(&self) -> bool {
        lock(&self.sink).is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_sink(&self, sink: Option<Sender<ConnectorEvent>>) {
        *lock(&self.sink) = sink;
    }

    /// Sends one event to the host, if it is listening.
    pub(crate) async fn emit(&self, event: ConnectorEvent) {
        let sink = lock(&self.sink).clone();
        if let Some(sink) = sink
            && let Err(error) = sink.send(event).await
        {
            debug!(error = %error, "telegram event sink is closed");
        }
    }

    /// Builds the current session blob and reports it as [`ConnectorEvent::SessionUpdated`].
    ///
    /// Does nothing while no host is listening: the blob is only useful to a listener, and building
    /// it walks the whole peer cache.
    pub(crate) async fn emit_session(&self) -> Result<(), ConnectorError> {
        if lock(&self.sink).is_none() {
            return Ok(());
        }
        // Clear dirty before snapshotting so concurrent mutations during serialization re-dirty
        // the session instead of being lost.
        let was_dirty = self.dirty.swap(false, Ordering::SeqCst);
        let dc_keys = self.current_dc_keys();
        let blob = match self.blob().await {
            Ok(blob) => blob,
            Err(error) => {
                if was_dirty {
                    self.dirty.store(true, Ordering::SeqCst);
                }
                return Err(error);
            }
        };
        *lock(&self.last_dc_keys) = dc_keys;
        self.mark_checkpoint();
        self.emit(ConnectorEvent::SessionUpdated { session: blob })
            .await;
        Ok(())
    }

    /// Marks the session state as needing persistence on the next checkpoint tick or flush.
    pub(crate) fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Returns `true` if any DC auth key in `MemorySession` has changed since the last emitted
    /// `SessionUpdated`.
    pub(crate) fn dc_changed(&self) -> bool {
        self.current_dc_keys() != *lock(&self.last_dc_keys)
    }

    /// Returns `true` if any local session state or any DC auth key in `MemorySession` has changed
    /// since the last emitted `SessionUpdated`.
    pub(crate) fn is_dirty_or_dc_changed(&self) -> bool {
        self.dirty.load(Ordering::SeqCst) || self.dc_changed()
    }

    /// Returns `true` when `list_chats` should flush a session snapshot after a dialog page.
    ///
    /// Intermediate pages defer snapshots until the final page (`is_final_page`), a due
    /// checkpoint ([`CHECKPOINT_INTERVAL`]), or a DC auth key change ([`Self::dc_changed`]).
    pub(crate) fn should_emit_after_list_chats_page(&self, is_final_page: bool) -> bool {
        let dc_changed = self.dc_changed();
        if dc_changed {
            return true;
        }
        self.dirty.load(Ordering::SeqCst) && (is_final_page || self.checkpoint_due())
    }

    /// Emits a session snapshot after a `list_chats` page if a flush condition holds.
    ///
    /// Skipped intermediate pages leave `dirty` set so the background update pump checkpoint
    /// timer and [`TelegramConnector::stop`] still flush newly cached peers.
    pub(crate) async fn flush_session_after_list_chats_page(
        &self,
        is_final_page: bool,
    ) -> Result<bool, ConnectorError> {
        if !self.should_emit_after_list_chats_page(is_final_page) {
            return Ok(false);
        }
        self.emit_session().await?;
        Ok(true)
    }

    fn current_dc_keys(&self) -> Vec<(i32, Option<[u8; 256]>)> {
        let dc_ids = lock(&self.dc_ids).clone();
        dc_ids
            .into_iter()
            .map(|id| {
                let key = self
                    .session
                    .dc_option(id)
                    .ok()
                    .flatten()
                    .and_then(|option| option.auth_key);
                (id, key)
            })
            .collect()
    }

    /// The current session blob, as the host must persist it.
    async fn blob(&self) -> Result<SessionBlob, ConnectorError> {
        let peers = self.peers_snapshot();
        let myself = self.self_profile();
        let dc_ids = lock(&self.dc_ids).clone();
        let envelope = session::snapshot(&self.session, peers, myself.as_ref(), &dc_ids).await?;
        Ok(SessionBlob::new(session::encode(&envelope)?))
    }

    /// Whether the session is authorized.
    fn logged_in(&self) -> bool {
        self.logged_in.load(Ordering::SeqCst)
    }

    fn set_logged_in(&self, logged_in: bool) {
        self.logged_in.store(logged_in, Ordering::SeqCst);
    }

    /// This account’s Telegram user id.
    pub(crate) fn self_bare_id(&self) -> Option<i64> {
        self.self_profile().map(|profile| profile.bare_id)
    }

    /// The account this connector is logged in as.
    pub(crate) fn self_profile(&self) -> Option<SelfProfile> {
        self.myself
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn set_self(&self, profile: SelfProfile) {
        let mut slot = self
            .myself
            .write()
            .unwrap_or_else(|error| error.into_inner());
        if slot.as_ref() != Some(&profile) {
            *slot = Some(profile);
            self.mark_dirty();
        }
    }

    /// Connector id → resolvable peer, for the session blob.
    fn peers_snapshot(&self) -> PeerCache {
        self.peers
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// The resolvable reference cached for a remote id.
    fn peer_ref(&self, remote_chat_id: &str) -> Option<PeerRef> {
        let peers = self.peers.read().unwrap_or_else(|error| error.into_inner());
        let cached = peers.get(remote_chat_id)?;
        mapping::peer_ref(remote_chat_id, cached.auth)
    }

    /// Caches a resolvable peer.
    pub(crate) fn insert_peer(&self, kind: PeerKindTag, bare_id: i64, auth: i64) {
        let entry = session::CachedPeer {
            bare_id,
            kind,
            auth,
        };
        let previous = self
            .peers
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .insert(mapping::encode_peer(kind, bare_id), entry);
        if previous != Some(entry) {
            self.mark_dirty();
        }
    }

    /// Caches a peer grammers handed us, keeping its access hash.
    pub(crate) fn remember_peer(&self, reference: PeerRef) {
        if let Some((kind, bare_id)) = mapping::tag_of(reference) {
            self.insert_peer(kind, bare_id, reference.auth.hash());
        }
    }

    /// Caches a peer from a dialog response.
    pub(crate) fn remember_entry(&self, entry: &PeerEntry) {
        self.insert_peer(entry.kind, entry.bare_id, entry.auth);
        if entry.is_forum {
            self.remember_forum(&entry.id);
        }
    }

    /// Records that a peer is a forum, so messages in it are filed under their topics.
    pub(crate) fn remember_forum(&self, remote_chat_id: &str) {
        self.forums
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .insert(remote_chat_id.to_string());
    }

    /// Whether a remote chat id is a known forum.
    pub(crate) fn is_forum(&self, remote_chat_id: &str) -> bool {
        self.forums
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .contains(remote_chat_id)
    }

    /// Remembers where a locally sent or observed message lives.
    pub(crate) fn remember_message(&self, id: i32, chat: String, txn_id: Option<String>) {
        lock(&self.index).insert(id, chat, txn_id);
    }

    /// The transaction id of a locally sent message, while it is remembered.
    pub(crate) fn txn_of(&self, id: i32) -> Option<String> {
        lock(&self.index).txn_id(id)
    }

    /// The chat a remembered message belongs to.
    pub(crate) fn chat_of_message(&self, id: i32) -> Option<String> {
        lock(&self.index).chat(id)
    }

    /// Forgets a message that will never need attributing again.
    pub(crate) fn forget_message(&self, id: i32) {
        lock(&self.index).remove(id);
    }

    /// Records a datacenter so the next blob carries its address.
    fn note_dc(&self, dc_id: i32) {
        if lock(&self.dc_ids).insert(dc_id) {
            self.mark_dirty();
        }
    }

    /// Whether the session checkpoint is due.
    pub(crate) fn checkpoint_due(&self) -> bool {
        let checkpoint = lock(&self.checkpoint);
        checkpoint
            .as_ref()
            .is_none_or(|last| last.elapsed() >= CHECKPOINT_INTERVAL)
    }

    /// Records that a checkpoint was just written.
    pub(crate) fn mark_checkpoint(&self) {
        *lock(&self.checkpoint) = Some(Instant::now());
    }

    /// Applies the state of a restored blob.
    fn load(&self, envelope: &Envelope) {
        *self
            .peers
            .write()
            .unwrap_or_else(|error| error.into_inner()) = envelope.peers.clone();
        *self
            .myself
            .write()
            .unwrap_or_else(|error| error.into_inner()) = envelope.myself.clone();
        let mut dc_ids = lock(&self.dc_ids);
        dc_ids.clear();
        dc_ids.extend(1..=5);
        dc_ids.extend(session::datacenters(envelope));
        drop(dc_ids);
        *lock(&self.checkpoint) = None;
        *lock(&self.last_dc_keys) = self.current_dc_keys();
        self.set_logged_in(false);
        lock(&self.sticker_cache).invalidate();
        self.dirty.store(false, Ordering::SeqCst);
    }

    /// Captures the sticker-sync generation token under the cache lock, only while logged in.
    ///
    /// Called before any await in `sticker_library`, so an account replacement during the client
    /// or RPC awaits bumps the generation and the stale result fails to commit.
    fn begin_sticker_sync(&self) -> Result<(u64, StickerLibraryCache), ConnectorError> {
        let mut cache = lock(&self.sticker_cache);
        if !self.logged_in() {
            return Err(ConnectorError::Unauthorized);
        }
        Ok(cache.begin_sync())
    }

    /// Commits a finished sticker sync, failing closed when superseded or logged out.
    fn finish_sticker_sync(
        &self,
        generation: u64,
        next_cache: StickerLibraryCache,
    ) -> Result<(), ConnectorError> {
        let mut cache = lock(&self.sticker_cache);
        let logged_in = self.logged_in();
        cache.finish_sync(generation, next_cache, logged_in)
    }

    /// Forgets everything the logged-out account left behind.
    fn wipe(&self) {
        self.peers
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        *self
            .myself
            .write()
            .unwrap_or_else(|error| error.into_inner()) = None;
        *lock(&self.sink) = None;
        *lock(&self.index) = MessageIndex::new(MESSAGE_INDEX_CAPACITY);
        let mut dc_ids = lock(&self.dc_ids);
        dc_ids.clear();
        dc_ids.extend(1..=5);
        drop(dc_ids);
        *lock(&self.checkpoint) = None;
        lock(&self.last_dc_keys).clear();
        self.set_logged_in(false);
        lock(&self.sticker_cache).invalidate();
        self.dirty.store(false, Ordering::SeqCst);
    }
}

/// RAII guard for a replacement `SenderPool` whose `stream_updates` catch-up is still in flight.
///
/// Ensures that errors, timeouts, stale generations, or task cancellation always quit the handle
/// and abort the temporary runner instead of leaking tasks.
struct PendingPool {
    handle: Option<SenderPoolFatHandle>,
    runner: Option<JoinHandle<()>>,
}

impl PendingPool {
    fn take(&mut self) -> (SenderPoolFatHandle, JoinHandle<()>) {
        (
            self.handle.take().expect("pending pool handle"),
            self.runner.take().expect("pending pool runner"),
        )
    }
}

impl Drop for PendingPool {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.quit();
        }
        if let Some(runner) = self.runner.take() {
            runner.abort();
        }
    }
}

/// Rebuilds the underlying `SenderPool` and `UpdateStream` in place for the running pump after a
/// watchdog pong timeout, keeping the pump task and its retry schedule intact.
pub(crate) async fn rebuild_pool_for_pump(
    shared: &Arc<Shared>,
    weak_inner: &Weak<Mutex<Inner>>,
    expected_generation: u64,
) -> Result<(Client, UpdateStream, u64), String> {
    rebuild_pool_for_pump_with(
        shared,
        weak_inner,
        expected_generation,
        RPC_TIMEOUT,
        |client, updates| async move {
            client
                .stream_updates(updates, UpdatesConfiguration { catch_up: true })
                .await
                .map_err(|error| error.to_string())
        },
    )
    .await
}

async fn rebuild_pool_for_pump_with<F, Fut>(
    shared: &Arc<Shared>,
    weak_inner: &Weak<Mutex<Inner>>,
    expected_generation: u64,
    timeout: Duration,
    make_stream: F,
) -> Result<(Client, UpdateStream, u64), String>
where
    F: FnOnce(Client, Receiver<grammers_session::updates::UpdatesLike>) -> Fut,
    Fut: Future<Output = Result<UpdateStream, String>>,
{
    let Some(inner_arc) = weak_inner.upgrade() else {
        return Err("connector dropped".to_string());
    };
    {
        let inner = inner_arc.lock().await;
        let Some(runtime) = inner.pool.as_ref() else {
            return Err("pool stopped".to_string());
        };
        if runtime.generation != expected_generation {
            return Err("pool already replaced".to_string());
        }
    }

    let pool = SenderPool::with_configuration(
        Arc::clone(&shared.session),
        shared.config.api_id,
        connection_params(&shared.config),
    );
    let SenderPool {
        runner,
        handle,
        updates,
    } = pool;
    let new_client = Client::new(handle.clone());
    let new_runner = tokio::spawn(runner.run());
    let mut pending = PendingPool {
        handle: Some(handle),
        runner: Some(new_runner),
    };

    let stream_result =
        match tokio::time::timeout(timeout, make_stream(new_client.clone(), updates)).await {
            Ok(result) => result,
            Err(_) => Err("telegram update stream catch-up timed out".to_string()),
        };

    let new_stream = match stream_result {
        Ok(stream) => stream,
        Err(error) => {
            // Only the replacement pool goes away. The pool this pump already owns stays, both
            // when the failure is the current generation's (offline catch-up) and when a newer
            // generation replaced it: the next retry needs a pool to replace, and dropping the
            // only one would leave the pump unable to rebuild until the app restarts.
            drop(pending);
            return Err(error);
        }
    };

    let mut inner = inner_arc.lock().await;
    match inner.pool.as_ref() {
        None => return Err("pool stopped".to_string()),
        Some(runtime) if runtime.generation != expected_generation => {
            return Err("pool already replaced".to_string());
        }
        Some(_) => {}
    }

    let (handle, new_runner) = pending.take();
    if let Ok(home) = shared.session.home_dc_id() {
        shared.note_dc(home);
    }
    let new_generation = inner.next_generation();
    inner.client = Some(new_client.clone());
    if let Some(runtime) = inner.pool.as_mut() {
        // Tear down the stalled runner and sockets only once the replacement is ready to swap in.
        runtime.handle.quit();
        runtime.runner.abort();
        runtime.generation = new_generation;
        runtime.handle = handle;
        runtime.runner = new_runner;
        runtime.updates = None;
        // A rebuilt pool may be reported as stalled again by a fresh timeout.
        runtime.rebuild_signalled_for = None;
    }
    Ok((new_client, new_stream, new_generation))
}

/// Whether `state` already carries a saved update checkpoint that `restore()` must preserve.
fn has_saved_updates_state(state: &UpdatesState) -> bool {
    state.pts != 0
        || state.qts != 0
        || state.date != 0
        || state.seq != 0
        || !state.channels.is_empty()
}

/// Closes the pool and stops reporting updates.
fn drop_pool(inner: &mut Inner) {
    if let Some(runtime) = inner.pool.take() {
        drop(runtime);
    }
    inner.client = None;
}

/// A random id for a raw send or ping, unique within this process.
///
/// Telegram uses it to drop duplicate sends and correlate pings, so it only has to differ between
/// requests.
pub(crate) fn next_random_id() -> i64 {
    static NEXT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos() as i64);
    let base = NEXT.fetch_add(1, Ordering::Relaxed);
    now.wrapping_add(base)
}

/// Seam for [`fetch_media_with`], so the reference-refresh loop is testable without a network.
trait MediaFetchRpc {
    fn resolve_forum_peer(
        &self,
        remote_chat_id: &str,
    ) -> impl Future<Output = Result<PeerRef, ConnectorError>> + Send;

    fn download(
        &self,
        location: &MediaLocation,
        dest: &Path,
    ) -> impl Future<Output = Result<u64, DownloadFailure>> + Send;

    fn refresh_sticker(
        &self,
        pointer: &MediaPointer,
    ) -> impl Future<Output = Result<Option<MediaLocation>, ConnectorError>> + Send;

    fn refresh_message(
        &self,
        pointer: &MediaPointer,
        peer: PeerRef,
    ) -> impl Future<Output = Result<Option<MediaLocation>, ConnectorError>> + Send;
}

struct LiveMediaFetchRpc<'a> {
    connector: &'a TelegramConnector,
    handle: &'a ClientHandle,
}

impl MediaFetchRpc for LiveMediaFetchRpc<'_> {
    async fn resolve_forum_peer(&self, remote_chat_id: &str) -> Result<PeerRef, ConnectorError> {
        self.connector
            .resolve_forum_peer(remote_chat_id)
            .await
            .map(|(peer, _topic)| peer)
    }

    async fn download(
        &self,
        location: &MediaLocation,
        dest: &Path,
    ) -> Result<u64, DownloadFailure> {
        self.connector
            .download_once(self.handle, location, dest)
            .await
    }

    async fn refresh_sticker(
        &self,
        pointer: &MediaPointer,
    ) -> Result<Option<MediaLocation>, ConnectorError> {
        self.connector
            .refreshed_sticker_location(self.handle, pointer)
            .await
    }

    async fn refresh_message(
        &self,
        pointer: &MediaPointer,
        peer: PeerRef,
    ) -> Result<Option<MediaLocation>, ConnectorError> {
        self.connector
            .refreshed_location(self.handle, pointer, peer)
            .await
    }
}

/// Downloads media, refreshing its file reference once on `FILE_REFERENCE_EXPIRED`.
async fn fetch_media_with<R: MediaFetchRpc>(
    rpc: &R,
    pointer: &MediaPointer,
    dest_path: &Path,
) -> Result<u64, ConnectorError> {
    // Pack stickers carry no chat/message and download directly via InputDocumentFileLocation.
    // Every other media pointer names the chat its message lives in (stripping any topic suffix
    // because Telegram resolves files and message ids on the forum itself).
    let peer = if pointer.kind == PointerKind::Sticker {
        None
    } else {
        Some(rpc.resolve_forum_peer(&pointer.chat).await?)
    };

    let mut location = Some(mapping::pointer_location(pointer, peer)?);
    for attempt in 0..MAX_MEDIA_ATTEMPTS {
        let current = location
            .clone()
            .ok_or_else(|| ConnectorError::InvalidInput {
                message: "the media message no longer carries a file".to_string(),
            })?;
        match rpc.download(&current, dest_path).await {
            Ok(written) => return Ok(written),
            Err(DownloadFailure::Io(error)) => {
                return Err(ConnectorError::InvalidInput {
                    message: format!("cannot write {}: {error}", dest_path.display()),
                });
            }
            Err(DownloadFailure::Timeout) => {
                return Err(ConnectorError::Network {
                    message: format!("downloading {} timed out", dest_path.display()),
                });
            }
            Err(DownloadFailure::Rpc(failure))
                if failure.is("FILE_REFERENCE_EXPIRED") && attempt + 1 < MAX_MEDIA_ATTEMPTS =>
            {
                location = if pointer.kind == PointerKind::Sticker {
                    rpc.refresh_sticker(pointer).await?
                } else {
                    let peer = peer.expect("non-sticker media always resolves a peer");
                    rpc.refresh_message(pointer, peer).await?
                };
            }
            Err(DownloadFailure::Rpc(failure)) => return Err(error::map_invocation(failure)),
        }
    }

    Err(ConnectorError::InvalidInput {
        message: "the media reference expired twice".to_string(),
    })
}

/// Live RPC adapter for [`stickers::sync_sticker_library`].
struct LiveStickerLibraryRpc<'a> {
    connector: &'a TelegramConnector,
    handle: &'a ClientHandle,
}

impl StickerLibraryRpc for LiveStickerLibraryRpc<'_> {
    async fn get_all_stickers(
        &self,
        hash: i64,
    ) -> Result<tl::enums::messages::AllStickers, StickerRpcError> {
        self.connector
            .invoke_raw(
                self.handle,
                &tl::functions::messages::GetAllStickers { hash },
            )
            .await
    }

    async fn get_sticker_set(
        &self,
        stickerset: tl::enums::InputStickerSet,
        hash: i32,
    ) -> Result<tl::enums::messages::StickerSet, StickerRpcError> {
        self.connector
            .invoke_raw(
                self.handle,
                &tl::functions::messages::GetStickerSet { stickerset, hash },
            )
            .await
    }

    async fn get_faved_stickers(
        &self,
        hash: i64,
    ) -> Result<tl::enums::messages::FavedStickers, StickerRpcError> {
        self.connector
            .invoke_raw(
                self.handle,
                &tl::functions::messages::GetFavedStickers { hash },
            )
            .await
    }

    async fn get_recent_stickers(
        &self,
        attached: bool,
        hash: i64,
    ) -> Result<tl::enums::messages::RecentStickers, StickerRpcError> {
        self.connector
            .invoke_raw(
                self.handle,
                &tl::functions::messages::GetRecentStickers { attached, hash },
            )
            .await
    }
}

/// Live RPC adapter for [`stickers::send_sticker_media`].
struct LiveStickerSendRpc<'a> {
    connector: &'a TelegramConnector,
    handle: &'a ClientHandle,
    peer: PeerRef,
    reply: Option<tl::enums::InputReplyTo>,
    txn_id: &'a str,
}

impl StickerSendRpc for LiveStickerSendRpc<'_> {
    async fn send_media(
        &self,
        media: tl::enums::InputMedia,
    ) -> Result<(i32, i64), StickerRpcError> {
        let updates = self
            .connector
            .invoke_raw(
                self.handle,
                &tl::functions::messages::SendMedia {
                    silent: false,
                    background: false,
                    clear_draft: false,
                    noforwards: false,
                    update_stickersets_order: false,
                    invert_media: false,
                    allow_paid_floodskip: false,
                    peer: self.peer.into(),
                    reply_to: self.reply.clone(),
                    media,
                    message: String::new(),
                    random_id: next_random_id(),
                    reply_markup: None,
                    entities: None,
                    schedule_date: None,
                    schedule_repeat_period: None,
                    send_as: None,
                    quick_reply_shortcut: None,
                    effect: None,
                    allow_paid_stars: None,
                    suggested_post: None,
                },
            )
            .await?;
        sent_from_updates(&updates).map_err(StickerRpcError::Connector)
    }

    async fn get_sticker_set(
        &self,
        stickerset: tl::enums::InputStickerSet,
    ) -> Result<tl::enums::messages::StickerSet, StickerRpcError> {
        self.connector
            .invoke_raw(
                self.handle,
                &tl::functions::messages::GetStickerSet {
                    stickerset,
                    hash: 0,
                },
            )
            .await
    }

    async fn upload_sticker(
        &self,
        upload: &StickerUpload,
    ) -> Result<tl::enums::InputFile, ConnectorError> {
        let uploaded = self
            .connector
            .upload_attachment(self.handle, &upload.attachment, self.txn_id)
            .await?;
        Ok(uploaded.uploaded.raw)
    }
}

/// Builds the TL reply header for raw sends in plain chats and forum topics.
fn reply_to_input(topic: Option<i32>, reply_to: Option<i32>) -> Option<tl::enums::InputReplyTo> {
    let reply_to_msg_id = match (topic, reply_to) {
        (Some(topic_id), reply) => reply.unwrap_or(topic_id),
        (None, Some(reply_id)) => reply_id,
        (None, None) => return None,
    };
    Some(
        tl::types::InputReplyToMessage {
            reply_to_msg_id,
            top_msg_id: topic,
            reply_to_peer_id: None,
            quote_text: None,
            quote_entities: None,
            quote_offset: None,
            monoforum_peer_id: None,
            todo_item_id: None,
            poll_option: None,
            quote_rich: None,
        }
        .into(),
    )
}

/// The id and send date of a message a raw send created, from the updates Telegram answered with.
fn sent_from_updates(updates: &tl::enums::Updates) -> Result<(i32, i64), ConnectorError> {
    match updates {
        tl::enums::Updates::UpdateShortSentMessage(sent) => {
            Ok((sent.id, mapping::seconds_to_ms(sent.date)))
        }
        tl::enums::Updates::Updates(batch) => sent_from_update_list(&batch.updates),
        tl::enums::Updates::Combined(batch) => sent_from_update_list(&batch.updates),
        _ => Err(ConnectorError::Protocol {
            message: "telegram accepted the message without returning its id".to_string(),
        }),
    }
}

fn sent_from_update_list(updates: &[tl::enums::Update]) -> Result<(i32, i64), ConnectorError> {
    updates
        .iter()
        .find_map(|update| match update {
            tl::enums::Update::NewMessage(new) => Some(&new.message),
            tl::enums::Update::NewChannelMessage(new) => Some(&new.message),
            _ => None,
        })
        .and_then(|raw| {
            Some((
                mapping::message_id(raw),
                mapping::seconds_to_ms(mapping::raw_date(raw)?),
            ))
        })
        .ok_or_else(|| ConnectorError::Protocol {
            message: "telegram accepted the message without its update".to_string(),
        })
}

/// An attachment uploaded to Telegram, with what its message needs to present it.
struct UploadedAttachment {
    uploaded: Uploaded,
    name: String,
    mime: String,
    /// How the message presents the audio, when the file carries any.
    audio: Option<mapping::AudioTag>,
}

/// How often an upload reports its progress. The host's strip only needs a few updates a second;
/// every smaller read would only flood the event channel.
const UPLOAD_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Wraps an `AsyncRead`, notifying the idle-timeout watchdog and counting the bytes read for
/// upload progress, without capping total transfer duration.
struct ProgressReader<R> {
    inner: R,
    idle: Arc<Notify>,
    sent: Arc<AtomicU64>,
}

impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for ProgressReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &poll
            && buf.filled().len() > before
        {
            self.idle.notify_one();
            let read = (buf.filled().len() - before) as u64;
            self.sent.fetch_add(read, Ordering::Relaxed);
        }
        poll
    }
}

/// Runs one upload while reporting how many bytes it has read: at most one event per
/// [`UPLOAD_PROGRESS_INTERVAL`], plus one when the upload settles, whose `sent_bytes` is the whole
/// file. A full event channel drops an intermediate tick — the next one follows — but the final
/// event is always awaited, so the host's bar always ends at the total.
async fn drive_with_progress<T, F>(
    future: F,
    sent: Arc<AtomicU64>,
    total_bytes: u64,
    txn_id: &str,
    sink: Option<Sender<ConnectorEvent>>,
) -> T
where
    F: Future<Output = T>,
{
    async fn report(
        sink: &Option<Sender<ConnectorEvent>>,
        txn_id: &str,
        sent_bytes: u64,
        total_bytes: u64,
    ) {
        let Some(sink) = sink else { return };
        let event = ConnectorEvent::UploadProgress {
            txn_id: txn_id.to_string(),
            sent_bytes: sent_bytes.min(total_bytes),
            total_bytes,
        };
        if let Err(error) = sink.send(event).await {
            debug!(error = %error, "telegram event sink is closed");
        }
    }

    tokio::pin!(future);
    let mut ticker = tokio::time::interval(UPLOAD_PROGRESS_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first tick of an interval fires immediately; the first byte has not moved yet.
    ticker.tick().await;
    loop {
        tokio::select! {
            result = &mut future => {
                let sent = sent.load(Ordering::Relaxed);
                report(&sink, txn_id, sent, total_bytes).await;
                return result;
            }
            _ = ticker.tick() => {
                let sent = sent.load(Ordering::Relaxed);
                // Intermediate ticks are best-effort: the reader runs on the upload task and must
                // not park while a full event queue drains.
                if let Some(sink) = &sink {
                    let _ = sink.try_send(ConnectorEvent::UploadProgress {
                        txn_id: txn_id.to_string(),
                        sent_bytes: sent.min(total_bytes),
                        total_bytes,
                    });
                }
            }
        }
    }
}

/// Drives `future` to completion as long as `progress` fires at least once every `idle_timeout`.
async fn run_with_idle_timeout<T, F>(
    idle_timeout: Duration,
    progress: Arc<Notify>,
    future: F,
) -> Result<T, ()>
where
    F: Future<Output = T>,
{
    tokio::pin!(future);
    let deadline = tokio::time::sleep(idle_timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            result = &mut future => return Ok(result),
            () = progress.notified() => {
                deadline
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle_timeout);
            }
            () = &mut deadline => return Err(()),
        }
    }
}

/// Maps an error from `Client::upload_stream` into [`ConnectorError`].
///
/// `grammers-client` wraps [`InvocationError`] values inside `io::Error::other`, so we unwrap and
/// route them through [`error::map_invocation`] (preserving `RateLimited`, `Unauthorized`, and
/// retryable `Network` errors). Bare transport I/O errors and server rejections also become
/// `Network`, while local file-access errors remain `InvalidInput`.
fn map_upload_error(path: &str, error: std::io::Error) -> ConnectorError {
    let kind = error.kind();
    let display = error.to_string();
    if let Some(inner) = error.into_inner()
        && let Ok(invocation) = inner.downcast::<InvocationError>()
    {
        return error::map_invocation(*invocation);
    }
    match kind {
        std::io::ErrorKind::NotFound
        | std::io::ErrorKind::PermissionDenied
        | std::io::ErrorKind::IsADirectory
        | std::io::ErrorKind::InvalidInput => ConnectorError::InvalidInput {
            message: format!("cannot upload {path}: {display}"),
        },
        _ => ConnectorError::Network {
            message: format!("cannot upload {path}: {display}"),
        },
    }
}

fn map_rpc_timeout(error: RpcTimeoutError<InvocationError>) -> ConnectorError {
    match error {
        RpcTimeoutError::Inner(invocation) => error::map_invocation(invocation),
        RpcTimeoutError::TimedOut => ConnectorError::Network {
            message: "telegram request timed out".to_string(),
        },
    }
}

fn map_pin_timeout(error: RpcTimeoutError<InvocationError>) -> ConnectorError {
    match error {
        RpcTimeoutError::Inner(invocation) => map_pin_error(invocation),
        RpcTimeoutError::TimedOut => ConnectorError::Network {
            message: "telegram request timed out".to_string(),
        },
    }
}

fn map_login_timeout(error: RpcTimeoutError<InvocationError>, field: &str) -> LoginFailure {
    match error {
        RpcTimeoutError::Inner(invocation) => error::map_login(invocation, field),
        RpcTimeoutError::TimedOut => LoginFailure::Network {
            message: "telegram request timed out".to_string(),
        },
    }
}

/// The text and entities a topic message is sent with. Formatted HTML supplies its own plain text
/// when it has entities, so their offsets line up with that text; otherwise the body is sent as is.
fn topic_text(
    body: Option<String>,
    formatted: Option<String>,
) -> (String, Option<Vec<tl::enums::MessageEntity>>) {
    match formatted {
        Some(html) => {
            let (plain, parsed) = grammers_client::parsers::parse_html_message(&html);
            if parsed.is_empty() {
                (body.unwrap_or_default(), None)
            } else {
                (plain, Some(parsed))
            }
        }
        None => (body.unwrap_or_default(), None),
    }
}

/// Wraps a resolved peer as the dialog reference the pin requests take.
fn dialog_peer(peer: PeerRef) -> tl::enums::InputDialogPeer {
    tl::enums::InputDialogPeer::Peer(tl::types::InputDialogPeer { peer: peer.into() })
}

/// Maps a failed pin request: the pin limit is a refusal of the input, not a transport problem.
fn map_pin_error(error: InvocationError) -> ConnectorError {
    match error {
        InvocationError::Rpc(rpc) if rpc.name == "PINNED_DIALOGS_TOO_MUCH" => {
            ConnectorError::InvalidInput {
                message: "Telegram's pinned chat limit is reached".to_string(),
            }
        }
        other => error::map_invocation(other),
    }
}

/// Telegram’s `303` migration code carries the datacenter to move to.
fn migration_dc(error: &InvocationError) -> Option<i32> {
    match error {
        InvocationError::Rpc(rpc) if rpc.code == 303 => {
            rpc.value.and_then(|value| i32::try_from(value).ok())
        }
        _ => None,
    }
}

fn connection_params(config: &TelegramConfig) -> ConnectionParams {
    ConnectionParams {
        device_model: config.device_model.clone(),
        system_version: config.system_version.clone(),
        app_version: config.app_version.clone(),
        lang_code: config.lang_code.clone(),
        // Surface flood waits to the host as `RateLimited` instead of sleeping inside grammers;
        // the host owns retry policy.
        retry_policy: Box::new(NoRetries),
        ..ConnectionParams::default()
    }
}

/// Builds the duration of an Ogg file from its tail, if the file can be read.
async fn ogg_duration(path: &Path) -> Option<Duration> {
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

    const TAIL: u64 = 64 * 1024;

    let mut file = tokio::fs::File::open(path).await.ok()?;
    let length = file.metadata().await.ok()?.len();
    file.seek(std::io::SeekFrom::Start(length.saturating_sub(TAIL)))
        .await
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).await.ok()?;
    mapping::ogg_duration(&tail)
}

/// Maps a data-call error into a login failure.
fn login_failure(error: &ConnectorError) -> LoginFailure {
    match error {
        ConnectorError::RateLimited { retry_after_ms } => LoginFailure::RateLimited {
            retry_after_ms: *retry_after_ms,
        },
        ConnectorError::InvalidInput { message } => LoginFailure::InvalidInput {
            field: None,
            message: message.clone(),
        },
        ConnectorError::NotSupported { feature } => LoginFailure::InvalidInput {
            field: None,
            message: format!("Telegram does not support {feature} here"),
        },
        ConnectorError::Protocol { message } | ConnectorError::Network { message } => {
            LoginFailure::Network {
                message: message.clone(),
            }
        }
        ConnectorError::Unauthorized => LoginFailure::Network {
            message: "the stored session is no longer valid".to_string(),
        },
        // Telegram has no encrypted history archive, so these never reach a login step.
        ConnectorError::PinBackupUnavailable
        | ConnectorError::PinRejected { .. }
        | ConnectorError::PinLockedOut => LoginFailure::NotSupported,
    }
}

impl Debug for TelegramConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramConnector")
            .field("api_id", &self.shared.config.api_id)
            .field("logged_in", &self.shared.logged_in())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
impl TelegramConnector {
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
    use std::sync::atomic::AtomicUsize;

    use grammers_mtsender::RpcError;
    use grammers_session::types::ChannelState;

    use super::*;

    const FORUM_ID: i64 = 2_734_773_276;

    /// A connector with the forum already cached, so resolving it needs no network call.
    fn connector_with_forum() -> TelegramConnector {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        connector
            .shared
            .insert_peer(PeerKindTag::Channel, FORUM_ID, 42);
        connector
    }

    /// Points home DC 2 at a local listener that accepts TCP without answering, so tests never
    /// touch Telegram's production datacenters and `start()` stays pending instead of faking
    /// `Online`.
    async fn logged_in_local_connector() -> (TelegramConnector, tokio::net::TcpListener) {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind local test listener");
        let port = listener.local_addr().expect("listener addr").port();

        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let mut dc = connector
            .shared
            .session
            .dc_option(2)
            .expect("dc_option")
            .expect("default dc 2");
        dc.ipv4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        dc.ipv6 = SocketAddrV6::new(Ipv6Addr::LOCALHOST, port, 0, 0);
        dc.auth_key = Some([1u8; 256]);
        connector
            .shared
            .session
            .set_dc_option(&dc)
            .await
            .expect("set local dc");
        connector
            .shared
            .session
            .set_home_dc_id(2)
            .await
            .expect("home dc");
        connector.shared.set_logged_in(true);
        (connector, listener)
    }

    fn sample_user() -> tl::enums::User {
        tl::types::User {
            is_self: true,
            contact: false,
            mutual_contact: false,
            deleted: false,
            bot: false,
            bot_chat_history: false,
            bot_nochats: false,
            verified: false,
            restricted: false,
            min: false,
            bot_inline_geo: false,
            support: false,
            scam: false,
            apply_min_photo: false,
            fake: false,
            bot_attach_menu: false,
            premium: false,
            attach_menu_enabled: false,
            bot_can_edit: false,
            close_friend: false,
            stories_hidden: false,
            stories_unavailable: false,
            contact_require_premium: false,
            bot_business: false,
            bot_has_main_app: false,
            bot_forum_view: false,
            bot_forum_can_manage_topics: false,
            bot_can_manage_bots: false,
            bot_guestchat: false,
            bot_guard: false,
            bot_forum_sidebar: false,
            id: 42,
            access_hash: Some(99),
            first_name: Some("Ada".to_string()),
            last_name: None,
            username: Some("ada".to_string()),
            phone: None,
            photo: None,
            status: None,
            bot_info_version: None,
            restriction_reason: None,
            bot_inline_placeholder: None,
            lang_code: None,
            emoji_status: None,
            usernames: None,
            stories_max_id: None,
            color: None,
            profile_color: None,
            bot_active_users: None,
            bot_verification_icon: None,
            send_paid_messages_stars: None,
            linked_community_id: None,
        }
        .into()
    }

    #[test]
    fn user_mapping_prefers_primary_then_first_active_username() {
        let tl::enums::User::User(mut user) = sample_user() else {
            unreachable!()
        };
        let alias = |name: &str, active| {
            tl::types::Username {
                editable: false,
                active,
                deletable: false,
                expired: false,
                username: name.to_owned(),
            }
            .into()
        };
        user.usernames = Some(vec![
            alias("old", false),
            alias("first", true),
            alias("second", true),
        ]);
        let mapped = |user: &tl::types::User| {
            RemoteUser::from(mapping::entry_from_user(&user.clone().into()).expect("user")).username
        };
        assert_eq!(mapped(&user).as_deref(), Some("ada"));
        user.username = None;
        assert_eq!(mapped(&user).as_deref(), Some("first"));
        user.username = Some(String::new());
        assert_eq!(mapped(&user).as_deref(), Some("first"));
    }

    #[tokio::test]
    async fn resolve_peer_strips_a_forum_topic_suffix() {
        // A topic's id is its forum's id plus `/t<N>`; the forum is the peer every call takes.
        let connector = connector_with_forum();
        let peer = connector
            .resolve_peer(&format!("ch{FORUM_ID}/t2052"))
            .await
            .expect("the topic resolves to its forum");
        assert_eq!(
            peer.id,
            mapping::peer_id(PeerKindTag::Channel, FORUM_ID).expect("a valid channel id")
        );
    }

    #[tokio::test]
    async fn resolve_peer_rejects_a_topic_suffix_that_is_not_a_number() {
        let connector = connector_with_forum();
        let err = connector
            .resolve_peer(&format!("ch{FORUM_ID}/tx"))
            .await
            .expect_err("a malformed topic suffix is invalid input");
        assert!(
            matches!(&err, ConnectorError::InvalidInput { message } if message.contains("invalid chat id")),
            "{err:?}"
        );
    }

    // --- CONN-2 ---

    #[tokio::test]
    async fn establish_preserves_saved_updates_state_and_channels() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let saved = UpdatesState {
            pts: 1234,
            qts: 56,
            date: 1_700_000_000,
            seq: 78,
            channels: vec![
                ChannelState { id: 101, pts: 555 },
                ChannelState { id: 202, pts: 888 },
            ],
        };
        connector
            .shared
            .session
            .set_update_state(UpdateState::All(saved.clone()))
            .await
            .expect("seed saved checkpoint");

        let get_state_calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&get_state_calls);
        let profile = connector
            .establish_with(&sample_user(), move || async move {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                Some(UpdatesState {
                    pts: 9999,
                    qts: 9999,
                    date: 1_900_000_000,
                    seq: 9999,
                    channels: Vec::new(),
                })
            })
            .await
            .expect("establish");

        assert_eq!(profile.remote_user_id, "u42");
        assert_eq!(
            get_state_calls.load(Ordering::SeqCst),
            0,
            "restore must not call updates.getState when a checkpoint is already imported"
        );
        let after = connector
            .shared
            .session
            .updates_state()
            .await
            .expect("read updates state");
        assert_eq!(
            after, saved,
            "saved pts/qts/seq and channel pts must stay intact"
        );
    }

    #[tokio::test]
    async fn establish_seeds_updates_state_when_no_checkpoint_exists() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let seeded = UpdatesState {
            pts: 42,
            qts: 3,
            date: 1_700_000_100,
            seq: 9,
            channels: Vec::new(),
        };
        let get_state_calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&get_state_calls);
        let seeded_clone = seeded.clone();

        connector
            .establish_with(&sample_user(), move || async move {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                Some(seeded_clone)
            })
            .await
            .expect("establish");

        assert_eq!(get_state_calls.load(Ordering::SeqCst), 1);
        let after = connector
            .shared
            .session
            .updates_state()
            .await
            .expect("read updates state");
        assert_eq!(after, seeded);
    }

    // --- CONN-3 ---

    #[tokio::test]
    async fn stop_drops_pool_and_client() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, _rx) = mpsc::channel(32);

        connector.start(tx).await.expect("start");
        {
            let inner = connector.inner.lock().await;
            assert!(inner.pool.is_some(), "pool should exist after start");
            assert!(inner.client.is_some(), "client should exist after start");
        }

        connector.stop().await.expect("stop");
        {
            let inner = connector.inner.lock().await;
            assert!(inner.pool.is_none(), "stop() must drop inner.pool");
            assert!(inner.client.is_none(), "stop() must drop inner.client");
        }
        assert!(!connector.shared.has_sink(), "stop() must clear sink");
    }

    /// Kills the pool runner the way a lost network stack does, and waits for it to be gone.
    async fn kill_pool_runner(connector: &TelegramConnector) -> u64 {
        let (runner, generation) = {
            let mut inner = connector.inner.lock().await;
            let runtime = inner.pool.as_mut().expect("pool");
            runtime.runner.abort();
            (
                std::mem::replace(&mut runtime.runner, tokio::spawn(async {})),
                runtime.generation,
            )
        };
        let _ = runner.await;
        generation
    }

    /// Waits (bounded) until `check` holds on the connector state.
    async fn wait_for<F>(connector: &TelegramConnector, limit: Duration, what: &str, check: F)
    where
        F: Fn(&Inner) -> bool,
    {
        let deadline = std::time::Instant::now() + limit;
        loop {
            if check(&*connector.inner.lock().await) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Drains events until one matches, or the timeout expires.
    async fn next_matching(
        events: &mut mpsc::Receiver<ConnectorEvent>,
        limit: Duration,
        what: &str,
        matches: impl Fn(&ConnectorEvent) -> bool,
    ) -> ConnectorEvent {
        let deadline = std::time::Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match tokio::time::timeout(left, events.recv()).await {
                Ok(Some(event)) if matches(&event) => return event,
                Ok(Some(_)) => {}
                Ok(None) => panic!("event channel closed while waiting for {what}"),
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    #[tokio::test]
    async fn dead_runner_request_fails_fast_and_the_pump_rebuilds_without_start() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, _rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        let gen1 = kill_pool_runner(&connector).await;

        // The engine calls `start()` once per session. A request that finds the runner gone must not
        // replace the pool under the live pump: it fails as a retryable network error, and the pump
        // rebuilds on its own (see the next test).
        let error = connector
            .client()
            .await
            .err()
            .expect("a request on a dead runner must fail instead of replacing the pool");
        assert!(
            matches!(&error, ConnectorError::Network { message } if message.contains("restarting")),
            "expected a retryable Network error, got {error:?}"
        );
        {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("pool");
            assert_eq!(
                pool.generation, gen1,
                "the request must leave the pump's pool alone"
            );
        }
        wait_for(
            &connector,
            Duration::from_secs(5),
            "the pump to replace the dead pool",
            |inner| {
                inner.pool.as_ref().is_some_and(|pool| {
                    pool.generation > gen1
                        && pool.pump.as_ref().is_some_and(|pump| !pump.is_finished())
                })
            },
        )
        .await;
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn duplicate_stalled_pool_reports_rebuild_once() {
        let connector = Arc::new(logged_in_local_connector().await.0);
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        let gen1 = {
            let mut inner = connector.inner.lock().await;
            let pool = inner.pool.as_mut().expect("pool");
            pool.generation
        };

        // Nine concurrent request timeouts on the same generation must produce one report and one
        // rebuild, not nine: each extra Rebuild would cut the served countdown short and replace
        // the generation the previous one just built.
        let mut callers = Vec::new();
        for _ in 0..9 {
            let connector = Arc::clone(&connector);
            callers.push(tokio::spawn(async move {
                connector
                    .reset_pool_if_generation(gen1, "telegram request timed out")
                    .await;
            }));
        }
        for caller in callers {
            caller.await.expect("reset task");
        }

        let offline = next_matching(
            &mut rx,
            Duration::from_secs(3),
            "one Offline for the stalled pool",
            |event| {
                matches!(
                    event,
                    ConnectorEvent::Connection {
                        state: ConnectionState::Offline { .. }
                    }
                )
            },
        )
        .await;
        assert!(
            matches!(
                offline,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline {
                        attempt: Some(1),
                        next_retry_millis: Some(_),
                        ..
                    }
                }
            ),
            "expected a single served countdown, got {offline:?}"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(300), rx.recv())
                .await
                .is_err(),
            "no second Offline may follow a coalesced report"
        );

        wait_for(
            &connector,
            Duration::from_secs(5),
            "the pump to rebuild once",
            |inner| {
                inner.pool.as_ref().is_some_and(|pool| {
                    pool.generation > gen1
                        && pool.pump.as_ref().is_some_and(|pump| !pump.is_finished())
                })
            },
        )
        .await;
        let gen2 = {
            let inner = connector.inner.lock().await;
            inner.pool.as_ref().expect("pool").generation
        };
        assert_eq!(
            gen2,
            gen1 + 1,
            "nine reports on one generation must rebuild it exactly once"
        );
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn dead_pool_runner_lets_the_pump_rebuild_on_its_own() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        let gen1 = kill_pool_runner(&connector).await;

        // No request is made: grammers answers `Dropped` on the dead pool, and the pump must rebuild
        // instead of retrying the same dead client forever.
        wait_for(
            &connector,
            Duration::from_secs(5),
            "the pump to rebuild the dead pool",
            |inner| {
                inner.pool.as_ref().is_some_and(|pool| {
                    pool.generation > gen1
                        && pool.pump.as_ref().is_some_and(|pump| !pump.is_finished())
                })
            },
        )
        .await;

        next_matching(
            &mut rx,
            Duration::from_secs(2),
            "Offline before the rebuild",
            |event| {
                matches!(
                    event,
                    ConnectorEvent::Connection {
                        state: ConnectionState::Offline {
                            attempt: Some(1),
                            next_retry_millis: Some(_),
                            ..
                        }
                    }
                )
            },
        )
        .await;
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn stalled_request_lets_the_live_pump_rebuild_and_keep_its_stream() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        let gen1 = {
            let inner = connector.inner.lock().await;
            inner.pool.as_ref().expect("pool").generation
        };

        connector
            .reset_pool_if_generation(gen1, "telegram request timed out")
            .await;

        // The pump owns the stream and the schedule: it reports the stall with a countdown it
        // serves, then rebuilds the pool itself.
        let offline = next_matching(
            &mut rx,
            Duration::from_secs(3),
            "the pump to report the stall",
            |event| {
                matches!(
                    event,
                    ConnectorEvent::Connection {
                        state: ConnectionState::Offline {
                            next_retry_millis: Some(_),
                            ..
                        }
                    }
                )
            },
        )
        .await;
        assert!(
            matches!(
                &offline,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline { reason, .. }
                } if reason.contains("timed out")
            ),
            "expected the request-timeout reason, got {offline:?}"
        );
        wait_for(
            &connector,
            Duration::from_secs(5),
            "the pump to rebuild the stalled pool",
            |inner| {
                inner.pool.as_ref().is_some_and(|pool| {
                    pool.generation > gen1
                        && pool.pump.as_ref().is_some_and(|pump| !pump.is_finished())
                })
            },
        )
        .await;
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn failed_pump_restart_after_a_pool_reset_reports_disconnected() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        let gen1 = {
            let mut inner = connector.inner.lock().await;
            let pool = inner.pool.as_mut().expect("pool");
            // A finished handle keeps "a pump existed" true while nothing is running.
            let done = tokio::spawn(async {});
            while !done.is_finished() {
                tokio::task::yield_now().await;
            }
            pool.pump = Some(done);
            pool.generation
        };

        connector
            .reset_pool_if_generation_with(gen1, "telegram request timed out", || async {
                Err(ConnectorError::Network {
                    message: "catch-up failed".to_string(),
                })
            })
            .await;

        next_matching(&mut rx, Duration::from_secs(1), "Offline", |event| {
            matches!(
                event,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline {
                        attempt: Some(1),
                        next_retry_millis: None,
                        ..
                    }
                }
            )
        })
        .await;
        let disconnected = next_matching(
            &mut rx,
            Duration::from_secs(1),
            "Disconnected once nothing retries",
            |event| {
                matches!(
                    event,
                    ConnectorEvent::Connection {
                        state: ConnectionState::Disconnected { .. }
                    }
                )
            },
        )
        .await;
        assert!(
            matches!(
                &disconnected,
                ConnectorEvent::Connection {
                    state: ConnectionState::Disconnected { reason }
                } if reason.contains("catch-up failed")
            ),
            "expected the restart failure to be named, got {disconnected:?}"
        );
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn start_after_stop_spawns_new_pool_and_pump_without_faking_online() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx1, mut rx1) = mpsc::channel(32);

        connector.start(tx1).await.expect("first start");
        let gen1 = {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("pool present");
            assert!(
                pool.pump.as_ref().is_some_and(|pump| !pump.is_finished()),
                "pump must be running"
            );
            pool.generation
        };

        // First event must be Connecting, followed by SessionUpdated — never a premature Online
        // when the local TCP listener never completes an MTProto handshake/pong.
        let ev1 = tokio::time::timeout(Duration::from_secs(1), rx1.recv())
            .await
            .expect("connecting event")
            .expect("channel open");
        assert_eq!(
            ev1,
            ConnectorEvent::Connection {
                state: ConnectionState::Connecting,
            }
        );
        let ev2 = tokio::time::timeout(Duration::from_secs(1), rx1.recv())
            .await
            .expect("session event")
            .expect("channel open");
        assert!(matches!(ev2, ConnectorEvent::SessionUpdated { .. }));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), rx1.recv())
                .await
                .is_err(),
            "start() must not emit Online before the connection and pump are verified live"
        );

        connector.stop().await.expect("stop");
        assert!(connector.inner.lock().await.pool.is_none());

        let (tx2, mut rx2) = mpsc::channel(32);
        connector.start(tx2).await.expect("second start");
        let gen2 = {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("new pool after restart");
            assert!(
                pool.pump.as_ref().is_some_and(|pump| !pump.is_finished()),
                "new pump must be running after restart"
            );
            pool.generation
        };
        assert!(gen2 > gen1, "restart must spawn a new pool generation");

        let ev = tokio::time::timeout(Duration::from_secs(1), rx2.recv())
            .await
            .expect("connecting on restart")
            .expect("channel open");
        assert_eq!(
            ev,
            ConnectorEvent::Connection {
                state: ConnectionState::Connecting,
            }
        );
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn ensure_pump_rebuilds_when_pump_finished_or_updates_missing() {
        let (connector, _listener) = logged_in_local_connector().await;

        // Case 1: pump task already exited -> ensure_pump must rebuild pool & spawn a live pump.
        let gen1 = {
            let mut inner = connector.inner.lock().await;
            let handle = connector.ensure_pool(&mut inner);
            let exited = tokio::spawn(async {});
            tokio::task::yield_now().await;
            while !exited.is_finished() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            inner.pool.as_mut().expect("pool").pump = Some(exited);
            inner.pool.as_mut().expect("pool").updates = None;
            handle.generation
        };
        let started = connector
            .ensure_pump()
            .await
            .expect("rebuild after exited pump");
        assert!(started);
        {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("rebuilt pool");
            assert!(pool.generation > gen1, "must rebuild pool");
            assert!(pool.pump.as_ref().is_some_and(|p| !p.is_finished()));
        }

        // Case 2: updates receiver was taken (`None`) and no pump exists -> must rebuild.
        let gen2 = {
            let mut inner = connector.inner.lock().await;
            let handle = connector.spawn_pool(&mut inner);
            inner.pool.as_mut().expect("pool").updates = None;
            handle.generation
        };
        let started = connector
            .ensure_pump()
            .await
            .expect("rebuild after missing updates receiver");
        assert!(started);
        {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("rebuilt pool");
            assert!(pool.generation > gen2, "must rebuild pool");
            assert!(pool.pump.as_ref().is_some_and(|p| !p.is_finished()));
        }

        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn failed_ensure_pump_does_not_leave_pool_in_pumpless_state() {
        let (connector, _listener) = logged_in_local_connector().await;
        {
            let mut inner = connector.inner.lock().await;
            connector.ensure_pool(&mut inner);
        }
        let err = connector
            .ensure_pump_with(RPC_TIMEOUT, |_client, _updates| async {
                Err(ConnectorError::Network {
                    message: "simulated stream_updates failure".to_string(),
                })
            })
            .await
            .expect_err("simulated failure must propagate");
        assert!(matches!(err, ConnectorError::Network { .. }));
        {
            let inner = connector.inner.lock().await;
            assert!(
                inner.pool.is_none() && inner.client.is_none(),
                "failed ensure_pump must drop the pool instead of leaving updates=None, pump=None"
            );
        }

        // A subsequent ensure_pump recovers cleanly by spawning a fresh pool + live pump.
        let started = connector
            .ensure_pump()
            .await
            .expect("recovery after failed ensure_pump");
        assert!(started);
        {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("fresh pool");
            assert!(pool.pump.as_ref().is_some_and(|p| !p.is_finished()));
        }
        connector.stop().await.expect("cleanup");
    }

    // --- CONN-4 ---

    #[tokio::test]
    async fn concurrent_calls_do_not_serialize_behind_inner_lock() {
        let (connector, _listener) = logged_in_local_connector().await;
        let connector = Arc::new(connector);
        let handle = connector.client().await.expect("clone client");

        // Start a long-running RPC future via `run_rpc_with_timeout`; `inner` must NOT be locked
        // while it awaits network I/O.
        let gate = Arc::new(Notify::new());
        let gate_wait = Arc::clone(&gate);
        let c1 = Arc::clone(&connector);
        let stalled = tokio::spawn(async move {
            c1.run_rpc_with_timeout(handle.generation, Duration::from_secs(5), async move {
                gate_wait.notified().await;
                Ok::<(), InvocationError>(())
            })
            .await
        });

        tokio::task::yield_now().await;

        // A second concurrent caller acquires `client()` immediately without blocking.
        let second = tokio::time::timeout(Duration::from_millis(100), connector.client())
            .await
            .expect("second caller must not block behind inner lock")
            .expect("second client");
        assert_eq!(second.generation, handle.generation);

        gate.notify_one();
        assert!(stalled.await.expect("task").is_ok());
        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn stalled_rpc_trips_timeout_and_resets_pool() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        // Drain initial Connecting + SessionUpdated.
        let _ = rx.recv().await;
        let _ = rx.recv().await;

        let handle = connector.client().await.expect("client");
        let gen_before = handle.generation;

        let result = connector
            .run_rpc_with_timeout(
                handle.generation,
                Duration::from_millis(25),
                std::future::pending::<Result<(), InvocationError>>(),
            )
            .await
            .map_err(map_rpc_timeout);

        assert!(
            matches!(result, Err(ConnectorError::Network { ref message }) if message.contains("timed out")),
            "stalled RPC must time out as Network error, got {result:?}"
        );

        // The live pump owns the stream and the schedule, so the timeout is reported to it instead
        // of tearing its pool down under it; the pump rebuilds on its own backoff.
        let offline = next_matching(&mut rx, Duration::from_secs(3), "offline event", |event| {
            matches!(
                event,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline {
                        next_retry_millis: Some(_),
                        ..
                    }
                }
            )
        })
        .await;
        assert!(
            matches!(
                offline,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline { .. }
                }
            ),
            "expected Offline after pool reset, got {offline:?}"
        );
        wait_for(
            &connector,
            Duration::from_secs(5),
            "the pump to rebuild the timed-out pool",
            |inner| {
                inner.pool.as_ref().is_some_and(|pool| {
                    pool.generation > gen_before
                        && pool.pump.as_ref().is_some_and(|pump| !pump.is_finished())
                })
            },
        )
        .await;

        connector.stop().await.expect("cleanup");
    }

    // Paused clock: tokio advances time only when every task is waiting, so the 15ms chunks always
    // land inside the 35ms idle window, however loaded the CI runner is.
    #[tokio::test(start_paused = true)]
    async fn idle_timeout_allows_progressing_transfer_and_aborts_stall() {
        // 1. A transfer whose total runtime (75ms) exceeds the idle timeout (35ms) MUST succeed as
        //    long as chunks keep ticking progress.
        let progress = Arc::new(Notify::new());
        let p = Arc::clone(&progress);
        let completed = run_with_idle_timeout(Duration::from_millis(35), progress, async move {
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(15)).await;
                p.notify_one();
            }
            42_usize
        })
        .await;
        assert_eq!(completed, Ok(42));

        // 2. A stalled transfer with zero progress MUST fail at the idle timeout.
        let progress = Arc::new(Notify::new());
        let stalled = run_with_idle_timeout(
            Duration::from_millis(25),
            progress,
            std::future::pending::<usize>(),
        )
        .await;
        assert_eq!(stalled, Err(()));
    }

    #[tokio::test]
    async fn rebuild_pool_for_pump_replaces_pool_and_rejects_stale_generation() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, _rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");

        let gen1 = {
            let inner = connector.inner.lock().await;
            inner.pool.as_ref().expect("pool").generation
        };
        let weak = Arc::downgrade(&connector.inner);

        let (_new_client, _new_stream, gen2) =
            rebuild_pool_for_pump(&connector.shared, &weak, gen1)
                .await
                .expect("rebuild succeeds for current generation");
        assert!(gen2 > gen1, "rebuild must increment pool generation");
        {
            let inner = connector.inner.lock().await;
            let pool = inner.pool.as_ref().expect("pool still present");
            assert_eq!(pool.generation, gen2);
            assert!(
                pool.pump.as_ref().is_some_and(|p| !p.is_finished()),
                "in-place rebuild must keep the pump handle intact"
            );
        }

        // Rebuilding with the superseded generation must be a no-op error.
        let stale = rebuild_pool_for_pump(&connector.shared, &weak, gen1).await;
        assert!(stale.is_err(), "stale generation must not rebuild pool");

        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn ensure_pump_releases_inner_lock_for_client_and_stop() {
        let (connector, _listener) = logged_in_local_connector().await;
        let connector = Arc::new(connector);

        let entered = Arc::new(Notify::new());
        let gate = Arc::new(Notify::new());
        let entered_task = Arc::clone(&entered);
        let gate_task = Arc::clone(&gate);
        let c1 = Arc::clone(&connector);

        let pump_task = tokio::spawn(async move {
            c1.ensure_pump_with(Duration::from_secs(5), |client, updates| async move {
                entered_task.notify_one();
                gate_task.notified().await;
                client
                    .stream_updates(updates, UpdatesConfiguration { catch_up: false })
                    .await
                    .map_err(|error| ConnectorError::Network {
                        message: error.to_string(),
                    })
            })
            .await
        });

        entered.notified().await;

        // `client()` must complete immediately while `ensure_pump_with` awaits `stream_updates`.
        let handle = tokio::time::timeout(Duration::from_millis(100), connector.client())
            .await
            .expect("client() must not block behind inner lock during stream_updates")
            .expect("client handle");
        assert!(handle.generation > 0);

        // `stop()` must also complete immediately without waiting for `stream_updates`.
        tokio::time::timeout(Duration::from_millis(100), connector.stop())
            .await
            .expect("stop() must not block behind inner lock during stream_updates")
            .expect("stop");

        gate.notify_one();
        let started = pump_task
            .await
            .expect("pump task join")
            .expect("superseded ensure_pump_with returns Ok(false)");
        assert!(
            !started,
            "ensure_pump_with must not attach a pump after stop()"
        );

        let inner = connector.inner.lock().await;
        assert!(
            inner.pool.is_none() && inner.client.is_none(),
            "stopped pool must stay empty after in-flight ensure_pump_with finishes"
        );
    }

    #[tokio::test]
    async fn ensure_pump_timeout_drops_matching_generation_and_preserves_newer() {
        let (connector, _listener) = logged_in_local_connector().await;
        let connector = Arc::new(connector);

        // Case 1: timeout drops the matching pool generation so it is not left pump-less.
        let err = connector
            .ensure_pump_with(Duration::from_millis(25), |_client, _updates| {
                std::future::pending::<Result<UpdateStream, ConnectorError>>()
            })
            .await
            .expect_err("stalled stream_updates must time out");
        assert!(
            matches!(err, ConnectorError::Network { ref message } if message.contains("timed out")),
            "expected timeout Network error, got {err:?}"
        );
        {
            let inner = connector.inner.lock().await;
            assert!(
                inner.pool.is_none() && inner.client.is_none(),
                "timed-out ensure_pump must drop the matching pool generation"
            );
        }

        // Case 2: if a newer pool replaced the generation before timeout, keep the newer pool.
        let entered = Arc::new(Notify::new());
        let entered_task = Arc::clone(&entered);
        let c1 = Arc::clone(&connector);
        let stalled = tokio::spawn(async move {
            c1.ensure_pump_with(Duration::from_millis(80), |_client, _updates| async move {
                entered_task.notify_one();
                std::future::pending::<Result<UpdateStream, ConnectorError>>().await
            })
            .await
        });

        entered.notified().await;

        let gen_new = {
            let mut inner = connector.inner.lock().await;
            connector.spawn_pool(&mut inner).generation
        };

        let err = stalled
            .await
            .expect("stalled task join")
            .expect_err("stalled stream_updates must time out");
        assert!(
            matches!(err, ConnectorError::Network { ref message } if message.contains("timed out")),
            "expected timeout Network error, got {err:?}"
        );
        {
            let inner = connector.inner.lock().await;
            let pool = inner
                .pool
                .as_ref()
                .expect("newer pool must remain intact after older ensure_pump times out");
            assert_eq!(pool.generation, gen_new);
        }

        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn rebuild_pool_for_pump_releases_inner_lock_for_client_and_stop() {
        let (connector, _listener) = logged_in_local_connector().await;
        let connector = Arc::new(connector);
        let (tx, _rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");

        let gen1 = {
            let inner = connector.inner.lock().await;
            inner.pool.as_ref().expect("pool").generation
        };
        let shared = Arc::clone(&connector.shared);
        let weak = Arc::downgrade(&connector.inner);

        let entered = Arc::new(Notify::new());
        let gate = Arc::new(Notify::new());
        let entered_task = Arc::clone(&entered);
        let gate_task = Arc::clone(&gate);

        let rebuild_task = tokio::spawn(async move {
            rebuild_pool_for_pump_with(
                &shared,
                &weak,
                gen1,
                Duration::from_secs(5),
                |client, updates| async move {
                    entered_task.notify_one();
                    gate_task.notified().await;
                    client
                        .stream_updates(updates, UpdatesConfiguration { catch_up: false })
                        .await
                        .map_err(|error| error.to_string())
                },
            )
            .await
        });

        entered.notified().await;

        // `client()` must complete immediately while `rebuild_pool_for_pump` awaits catch-up.
        let handle = tokio::time::timeout(Duration::from_millis(100), connector.client())
            .await
            .expect("client() must not block behind inner lock during rebuild")
            .expect("client handle");
        assert_eq!(handle.generation, gen1);

        // `stop()` must also complete immediately without waiting for catch-up.
        tokio::time::timeout(Duration::from_millis(100), connector.stop())
            .await
            .expect("stop() must not block behind inner lock during rebuild")
            .expect("stop");

        gate.notify_one();
        let err = rebuild_task
            .await
            .expect("rebuild task join")
            .err()
            .expect("rebuild must fail after stop()");
        assert!(
            err.contains("pool stopped"),
            "expected 'pool stopped', got {err:?}"
        );

        let inner = connector.inner.lock().await;
        assert!(
            inner.pool.is_none() && inner.client.is_none(),
            "stopped pool must remain untouched after superseded rebuild completes"
        );
    }

    #[tokio::test]
    async fn rebuild_pool_for_pump_failure_keeps_the_pool_and_preserves_newer() {
        let (connector, _listener) = logged_in_local_connector().await;
        let connector = Arc::new(connector);
        let (tx, _rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");

        let gen1 = {
            let inner = connector.inner.lock().await;
            inner.pool.as_ref().expect("pool").generation
        };
        let weak = Arc::downgrade(&connector.inner);

        // Case 1: a failed catch-up (still offline) keeps the pool the pump owns, so its next
        // retry has a pool to replace instead of dying on "pool stopped" until an app restart.
        let err = rebuild_pool_for_pump_with(
            &connector.shared,
            &weak,
            gen1,
            Duration::from_millis(25),
            |_client, _updates| std::future::pending::<Result<UpdateStream, String>>(),
        )
        .await
        .err()
        .expect("stalled rebuild must time out");
        assert!(
            err.contains("timed out"),
            "expected timeout error, got {err:?}"
        );
        {
            let inner = connector.inner.lock().await;
            let pool = inner
                .pool
                .as_ref()
                .expect("a failed rebuild must keep the pool for the next retry");
            assert_eq!(pool.generation, gen1, "the kept pool must be the same one");
        }
        let (_, _, gen2) = rebuild_pool_for_pump(&connector.shared, &weak, gen1)
            .await
            .expect("the retry after a failed rebuild must be able to rebuild");
        assert!(
            gen2 > gen1,
            "the retry must replace the kept pool, got {gen1} -> {gen2}"
        );

        // Case 2: if a newer pool replaced the generation before timeout, keep the newer pool.
        let (tx2, _rx2) = mpsc::channel(32);
        connector.start(tx2).await.expect("restart");
        let gen2 = {
            let inner = connector.inner.lock().await;
            inner.pool.as_ref().expect("pool").generation
        };
        let shared = Arc::clone(&connector.shared);
        let weak2 = Arc::downgrade(&connector.inner);
        let entered = Arc::new(Notify::new());
        let entered_task = Arc::clone(&entered);

        let stalled = tokio::spawn(async move {
            rebuild_pool_for_pump_with(
                &shared,
                &weak2,
                gen2,
                Duration::from_millis(80),
                |_client, _updates| async move {
                    entered_task.notify_one();
                    std::future::pending::<Result<UpdateStream, String>>().await
                },
            )
            .await
        });

        entered.notified().await;

        let gen3 = {
            let mut inner = connector.inner.lock().await;
            connector.spawn_pool(&mut inner).generation
        };

        let err = stalled
            .await
            .expect("stalled rebuild join")
            .err()
            .expect("stalled rebuild must time out");
        assert!(
            err.contains("timed out"),
            "expected timeout error, got {err:?}"
        );
        {
            let inner = connector.inner.lock().await;
            let pool = inner
                .pool
                .as_ref()
                .expect("newer pool must remain intact after older rebuild times out");
            assert_eq!(pool.generation, gen3);
        }

        connector.stop().await.expect("cleanup");
    }

    // --- CONN-12 (Telegram half) ---

    #[test]
    fn upload_error_mapping_preserves_invocation_and_transport_errors() {
        let flood = std::io::Error::other(InvocationError::Rpc(RpcError {
            code: 420,
            name: "FLOOD_WAIT".to_string(),
            value: Some(12),
            caused_by: None,
        }));
        assert_eq!(
            map_upload_error("/tmp/photo.jpg", flood),
            ConnectorError::RateLimited {
                retry_after_ms: 12_000,
            }
        );

        let dead_session = std::io::Error::other(InvocationError::Rpc(RpcError {
            code: 401,
            name: "AUTH_KEY_UNREGISTERED".to_string(),
            value: None,
            caused_by: None,
        }));
        assert_eq!(
            map_upload_error("/tmp/photo.jpg", dead_session),
            ConnectorError::Unauthorized
        );

        let dropped = std::io::Error::other(InvocationError::Dropped("socket closed"));
        assert!(matches!(
            map_upload_error("/tmp/photo.jpg", dropped),
            ConnectorError::Network { .. }
        ));

        let server_500 = std::io::Error::other(InvocationError::Rpc(RpcError {
            code: 500,
            name: "INTERNAL".to_string(),
            value: None,
            caused_by: None,
        }));
        assert!(matches!(
            map_upload_error("/tmp/photo.jpg", server_500),
            ConnectorError::Network { .. }
        ));

        let bad_request = std::io::Error::other(InvocationError::Rpc(RpcError {
            code: 400,
            name: "FILE_PARTS_INVALID".to_string(),
            value: None,
            caused_by: None,
        }));
        assert!(matches!(
            map_upload_error("/tmp/photo.jpg", bad_request),
            ConnectorError::InvalidInput { .. }
        ));

        // Bare transport I/O errors and server rejection must be retryable `Network`, never fatal
        // `InvalidInput`.
        for kind in [
            std::io::ErrorKind::ConnectionReset,
            std::io::ErrorKind::BrokenPipe,
            std::io::ErrorKind::TimedOut,
            std::io::ErrorKind::UnexpectedEof,
            std::io::ErrorKind::Other,
        ] {
            let err = std::io::Error::new(kind, "server failed to store uploaded data");
            assert!(
                matches!(
                    map_upload_error("/tmp/photo.jpg", err),
                    ConnectorError::Network { .. }
                ),
                "expected Network for {kind:?}"
            );
        }

        // Local missing/permission file errors stay InvalidInput.
        let missing = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        assert!(matches!(
            map_upload_error("/tmp/missing.jpg", missing),
            ConnectorError::InvalidInput { .. }
        ));
    }

    // --- CONN-13 ---

    #[tokio::test]
    async fn start_emits_session_updated_when_attaching_sink() {
        let (connector, _listener) = logged_in_local_connector().await;
        // Mutate peers and DC auth key while sink is None (just like login/restore/list_chats).
        connector
            .shared
            .insert_peer(PeerKindTag::Channel, 777, 12_345);
        let mut dc4 = connector
            .shared
            .session
            .dc_option(4)
            .expect("dc_option")
            .expect("dc 4");
        dc4.auth_key = Some([9u8; 256]);
        connector
            .shared
            .session
            .set_dc_option(&dc4)
            .await
            .expect("set dc4 key");

        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");

        let first = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("first event")
            .expect("open");
        assert_eq!(
            first,
            ConnectorEvent::Connection {
                state: ConnectionState::Connecting,
            }
        );

        let second = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("session event on start")
            .expect("open");
        let ConnectorEvent::SessionUpdated { session } = second else {
            panic!("expected SessionUpdated after Connecting, got {second:?}");
        };
        let envelope = session::decode(session.as_bytes()).expect("valid session blob");
        assert!(
            envelope.peers.contains_key("ch777"),
            "peer mutated before start must be persisted in SessionUpdated"
        );
        let dc4_saved = envelope
            .data
            .dc_options
            .iter()
            .find(|option| option.id == 4)
            .expect("dc 4 recorded");
        assert_eq!(dc4_saved.auth_key, Some([9u8; 256]));

        connector.stop().await.expect("cleanup");
    }

    #[tokio::test]
    async fn stop_flushes_session_updated_before_clearing_sink() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        // Drain initial Connecting + SessionUpdated.
        let _ = rx.recv().await;
        let _ = rx.recv().await;

        // Mutate peer and DC auth key while running, then gracefully stop.
        connector.shared.insert_peer(PeerKindTag::User, 888, 54_321);
        let mut dc3 = connector
            .shared
            .session
            .dc_option(3)
            .expect("dc_option")
            .expect("dc 3");
        dc3.auth_key = Some([5u8; 256]);
        connector
            .shared
            .session
            .set_dc_option(&dc3)
            .await
            .expect("set dc3 key");

        connector.stop().await.expect("stop");

        let mut flushed_session = None;
        while let Ok(event) = rx.try_recv() {
            if let ConnectorEvent::SessionUpdated { session } = event {
                flushed_session = Some(session);
            }
        }
        let session =
            flushed_session.expect("stop() must flush SessionUpdated before clearing sink");
        let envelope = session::decode(session.as_bytes()).expect("valid session blob");
        assert!(envelope.peers.contains_key("u888"));
        let dc3_saved = envelope
            .data
            .dc_options
            .iter()
            .find(|option| option.id == 3)
            .expect("dc 3 recorded");
        assert_eq!(dc3_saved.auth_key, Some([5u8; 256]));
        assert!(!connector.shared.has_sink());
    }

    /// A file of `bytes` under a per-test name in the system temp dir, removed by
    /// [`remove_test_file`].
    fn test_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("alloy-telegram-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the temp dir");
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write the test clip");
        path
    }

    fn remove_test_file(path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    fn voice_attachment(path: &Path, mime: &str, duration_ms: Option<u32>) -> LocalAttachment {
        LocalAttachment {
            path: path.to_string_lossy().into_owned(),
            mime: Some(mime.to_string()),
            file_name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            voice: true,
            duration_ms,
        }
    }

    const LIVE_WEBM: &[u8] = include_bytes!("../tests/fixtures/voice-live.webm");
    const EXTERNAL_OGG: &[u8] = include_bytes!("../tests/fixtures/ffmpeg-remux.ogg");

    /// MEDIA-4: a clip recorded by the Chromium recorder is WebM/Opus, and Telegram only shows a
    /// voice note for Ogg/Opus, so the upload must be rewrapped — in memory, leaving the file the
    /// user recorded untouched.
    #[tokio::test]
    async fn a_webm_voice_clip_is_remuxed_to_ogg_and_tagged_as_a_voice_note() {
        let path = test_file("voice.webm", LIVE_WEBM);
        let prepared = prepare_upload(&voice_attachment(
            &path,
            "audio/webm;codecs=opus",
            Some(2_400),
        ))
        .await;

        assert_eq!(prepared.mime, "audio/ogg");
        assert!(
            prepared.audio.is_some_and(mapping::AudioTag::is_voice),
            "a recorded clip is a voice note, not an audio track"
        );
        assert_eq!(
            prepared.audio.map(mapping::AudioTag::duration),
            Some(Duration::from_secs(2)),
            "the duration is the recorder's own count, rounded to whole seconds"
        );
        assert_eq!(
            prepared.name, "voice.ogg",
            "the name follows the real container"
        );
        let UploadBytes::Memory(ogg) = &prepared.bytes else {
            panic!("the remuxed clip is uploaded from memory, never written over the original");
        };
        assert!(ogg.starts_with(b"OggS"), "the upload is an Ogg stream");
        assert!(
            mapping::ogg_duration(ogg).is_some(),
            "the remuxed stream is a readable Ogg/Opus file"
        );
        assert_eq!(
            std::fs::read(&path).expect("read the original"),
            LIVE_WEBM,
            "the user's recording is never altered"
        );
        remove_test_file(&path);
    }

    #[tokio::test]
    async fn an_ogg_voice_clip_passes_through_unchanged() {
        let path = test_file("voice.ogg", EXTERNAL_OGG);
        let prepared = prepare_upload(&voice_attachment(&path, "audio/ogg", None)).await;

        assert_eq!(prepared.mime, "audio/ogg");
        assert!(prepared.audio.is_some_and(mapping::AudioTag::is_voice));
        let duration = prepared.audio.map(mapping::AudioTag::duration).unwrap();
        assert!(
            duration >= Duration::from_secs(1),
            "without a recorder count the Ogg granule supplies the length, got {duration:?}"
        );
        match &prepared.bytes {
            UploadBytes::File(uploaded) => assert_eq!(uploaded, &path),
            UploadBytes::Memory(_) => panic!("an Ogg/Opus clip needs no remux"),
        }
        remove_test_file(&path);
    }

    #[tokio::test]
    async fn a_voice_clip_telegram_cannot_show_falls_back_to_an_audio_file() {
        let path = test_file("voice.wav", b"RIFF....WAVE");
        let prepared = prepare_upload(&voice_attachment(&path, "audio/wav", Some(1_000))).await;

        assert_eq!(prepared.mime, "audio/wav");
        match &prepared.bytes {
            UploadBytes::File(uploaded) => assert_eq!(uploaded, &path),
            UploadBytes::Memory(_) => panic!("an unsupported clip is sent as it is"),
        }
        assert!(
            prepared.audio.is_some_and(|audio| !audio.is_voice()),
            "the fallback is an ordinary audio file, never a voice note"
        );
        remove_test_file(&path);
    }

    #[tokio::test]
    async fn a_webm_that_does_not_remux_still_sends_as_a_file() {
        let path = test_file("broken.webm", b"not an ebml document at all");
        let prepared = prepare_upload(&voice_attachment(&path, "audio/webm", Some(900))).await;

        assert_eq!(prepared.mime, "audio/webm");
        match &prepared.bytes {
            UploadBytes::File(uploaded) => assert_eq!(uploaded, &path),
            UploadBytes::Memory(_) => panic!("a failed remux must not invent bytes"),
        }
        assert!(
            prepared.audio.is_some_and(|audio| !audio.is_voice()),
            "a failed remux never fails the send; the clip goes out as an audio file"
        );
        remove_test_file(&path);
    }

    /// MEDIA-1: the byte counter reports at most once per [`UPLOAD_PROGRESS_INTERVAL`] and always
    /// ends at the total, so the host's strip can resolve.
    #[tokio::test]
    async fn upload_progress_is_throttled_and_ends_at_the_total() {
        let (tx, mut rx) = mpsc::channel(64);
        let sent = Arc::new(AtomicU64::new(0));
        let total = 10_000u64;

        let counter = Arc::clone(&sent);
        let upload = async move {
            // 30 reads over ~300 ms: well inside one 250 ms window, so the ticks, not the reads,
            // decide how many events arrive.
            for _ in 0..30 {
                counter.fetch_add(total / 30, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            counter.store(total, Ordering::Relaxed);
        };
        let started = Instant::now();
        drive_with_progress(upload, sent, total, "txn-progress", Some(tx)).await;
        let elapsed = started.elapsed();

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            let ConnectorEvent::UploadProgress {
                txn_id,
                sent_bytes,
                total_bytes,
            } = event
            else {
                panic!("only progress is emitted by the counter");
            };
            assert_eq!(txn_id, "txn-progress");
            assert_eq!(total_bytes, total);
            events.push(sent_bytes);
        }

        assert_eq!(
            events.last(),
            Some(&total),
            "the last event carries the whole file"
        );
        let windows = u64::try_from(elapsed.as_millis() / 250).unwrap_or(0) + 1;
        assert!(
            events.len() as u64 <= windows + 1,
            "at most one event per 250 ms tick plus the final one, got {} over {elapsed:?}: {events:?}",
            events.len()
        );
    }

    #[tokio::test]
    async fn list_chats_defers_intermediate_pages_and_emits_once_on_final_page() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let (tx, mut rx) = mpsc::channel(32);
        connector.shared.set_sink(Some(tx));
        connector.shared.emit_session().await.expect("initial emit");
        let _ = rx.try_recv().expect("initial SessionUpdated");

        // Intermediate pages mutate peers, skip SessionUpdated, and leave dirty set.
        for page in 0..3 {
            connector
                .shared
                .insert_peer(PeerKindTag::User, 1_000 + page, 10 + page);
            let emitted = connector
                .shared
                .flush_session_after_list_chats_page(false)
                .await
                .expect("intermediate flush");
            assert!(
                !emitted,
                "intermediate page {page} must defer session snapshot"
            );
            assert!(
                connector.shared.is_dirty_or_dc_changed(),
                "dirty must stay set after skipped intermediate page"
            );
            assert!(
                rx.try_recv().is_err(),
                "no SessionUpdated may be emitted on intermediate page {page}"
            );
        }

        // Final page (next_cursor.is_none()) emits once with all accumulated peers.
        connector.shared.insert_peer(PeerKindTag::User, 2_000, 99);
        let emitted = connector
            .shared
            .flush_session_after_list_chats_page(true)
            .await
            .expect("final flush");
        assert!(emitted, "final page must emit session snapshot");
        assert!(
            !connector.shared.is_dirty_or_dc_changed(),
            "dirty must clear after final page snapshot"
        );

        let ConnectorEvent::SessionUpdated { session } =
            rx.try_recv().expect("final SessionUpdated")
        else {
            panic!("expected SessionUpdated on final page");
        };
        assert!(rx.try_recv().is_err(), "final page must emit exactly once");

        let envelope = session::decode(session.as_bytes()).expect("valid blob");
        for expected in ["u1000", "u1001", "u1002", "u2000"] {
            assert!(
                envelope.peers.contains_key(expected),
                "final snapshot must contain {expected}"
            );
        }

        // A clean final page does not emit redundantly.
        let emitted = connector
            .shared
            .flush_session_after_list_chats_page(true)
            .await
            .expect("clean final flush");
        assert!(!emitted, "clean final page must not emit");
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn list_chats_flushes_intermediate_page_when_checkpoint_is_due() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let (tx, mut rx) = mpsc::channel(32);
        connector.shared.set_sink(Some(tx));
        connector.shared.emit_session().await.expect("initial emit");
        let _ = rx.try_recv().expect("initial SessionUpdated");

        connector.shared.insert_peer(PeerKindTag::Channel, 42, 777);
        *lock(&connector.shared.checkpoint) = Instant::now().checked_sub(CHECKPOINT_INTERVAL);
        assert!(connector.shared.checkpoint_due());

        let emitted = connector
            .shared
            .flush_session_after_list_chats_page(false)
            .await
            .expect("checkpoint flush");
        assert!(emitted, "due checkpoint must flush intermediate page");
        assert!(!connector.shared.checkpoint_due());
        assert!(!connector.shared.is_dirty_or_dc_changed());

        let ConnectorEvent::SessionUpdated { session } =
            rx.try_recv().expect("checkpoint SessionUpdated")
        else {
            panic!("expected SessionUpdated when checkpoint is due");
        };
        let envelope = session::decode(session.as_bytes()).expect("valid blob");
        assert!(envelope.peers.contains_key("ch42"));

        // Subsequent intermediate page within CHECKPOINT_INTERVAL is deferred again.
        connector.shared.insert_peer(PeerKindTag::Channel, 43, 888);
        let emitted = connector
            .shared
            .flush_session_after_list_chats_page(false)
            .await
            .expect("post-checkpoint intermediate flush");
        assert!(!emitted);
        assert!(connector.shared.is_dirty_or_dc_changed());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn list_chats_flushes_intermediate_page_immediately_on_dc_key_change() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let (tx, mut rx) = mpsc::channel(32);
        connector.shared.set_sink(Some(tx));
        connector.shared.emit_session().await.expect("initial emit");
        let _ = rx.try_recv().expect("initial SessionUpdated");
        assert!(!connector.shared.dc_changed());

        // Mutate a DC auth key without setting `dirty`.
        let mut dc4 = connector
            .shared
            .session
            .dc_option(4)
            .expect("dc_option")
            .expect("dc 4");
        dc4.auth_key = Some([11u8; 256]);
        connector
            .shared
            .session
            .set_dc_option(&dc4)
            .await
            .expect("set dc4 key");
        assert!(connector.shared.dc_changed());
        assert!(connector.shared.is_dirty_or_dc_changed());

        let emitted = connector
            .shared
            .flush_session_after_list_chats_page(false)
            .await
            .expect("dc key flush");
        assert!(emitted, "DC key change must flush immediately");
        assert!(!connector.shared.dc_changed());

        let ConnectorEvent::SessionUpdated { session } =
            rx.try_recv().expect("dc change SessionUpdated")
        else {
            panic!("expected SessionUpdated on DC key change");
        };
        let envelope = session::decode(session.as_bytes()).expect("valid blob");
        let dc4_saved = envelope
            .data
            .dc_options
            .iter()
            .find(|option| option.id == 4)
            .expect("dc 4 recorded");
        assert_eq!(dc4_saved.auth_key, Some([11u8; 256]));
    }

    #[tokio::test]
    async fn list_chats_50_page_sync_reduces_snapshots_and_peer_lookups_from_quadratic_to_linear() {
        const PAGES: usize = 50;
        const PEERS_PER_PAGE: usize = 100;
        const TOTAL_PEERS: usize = PAGES * PEERS_PER_PAGE;

        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let (tx, mut rx) = mpsc::channel(PAGES + 4);
        connector.shared.set_sink(Some(tx));
        connector.shared.emit_session().await.expect("initial emit");
        let _ = rx.try_recv().expect("initial SessionUpdated");

        for page in 0..PAGES {
            let mut infos = Vec::with_capacity(PEERS_PER_PAGE);
            for offset in 0..PEERS_PER_PAGE {
                let bare_id = (page * PEERS_PER_PAGE + offset + 1) as i64;
                let auth = bare_id * 31;
                connector
                    .shared
                    .insert_peer(PeerKindTag::User, bare_id, auth);
                infos.push(PeerInfo::User {
                    id: bare_id,
                    auth: Some(PeerAuth::from_hash(auth)),
                    bot: Some(false),
                    is_self: Some(false),
                });
            }
            connector
                .shared
                .session
                .cache_peers(infos)
                .await
                .expect("cache page peers");

            let is_final_page = page + 1 == PAGES;
            let _ = connector
                .shared
                .flush_session_after_list_chats_page(is_final_page)
                .await
                .expect("page flush");
        }

        let mut emitted_sessions = 0usize;
        let mut total_peer_lookups = 0usize;
        let mut last_peer_count = 0usize;
        while let Ok(event) = rx.try_recv() {
            if let ConnectorEvent::SessionUpdated { session } = event {
                emitted_sessions += 1;
                let envelope = session::decode(session.as_bytes()).expect("valid blob");
                // Each PeerInfo in the snapshot is populated by one `session.peer(id).await`.
                total_peer_lookups += envelope.data.peer_infos.len();
                last_peer_count = envelope.peers.len();
            }
        }

        let quadratic_baseline_emissions = PAGES;
        let quadratic_baseline_peer_lookups = PAGES * (PAGES + 1) / 2 * PEERS_PER_PAGE;

        assert_eq!(
            emitted_sessions, 1,
            "50-page sync must emit once instead of {quadratic_baseline_emissions} times"
        );
        assert_eq!(
            total_peer_lookups, TOTAL_PEERS,
            "50-page sync must perform O(P) ({TOTAL_PEERS}) peer lookups instead of O(P^2) ({quadratic_baseline_peer_lookups})"
        );
        assert!(total_peer_lookups < quadratic_baseline_peer_lookups);
        assert_eq!(last_peer_count, TOTAL_PEERS);
    }

    #[tokio::test]
    async fn stop_flushes_dirty_peers_left_by_truncated_paginated_sync() {
        let (connector, _listener) = logged_in_local_connector().await;
        let (tx, mut rx) = mpsc::channel(32);
        connector.start(tx).await.expect("start");
        // Drain initial Connecting + SessionUpdated.
        let _ = rx.recv().await;
        let _ = rx.recv().await;

        // Simulate a paginated sync that stops with next_cursor.is_some() (e.g. MAX_SYNC_PAGES or
        // network error).
        connector.shared.insert_peer(PeerKindTag::User, 9_001, 4242);
        let emitted = connector
            .shared
            .flush_session_after_list_chats_page(false)
            .await
            .expect("truncated intermediate page");
        assert!(!emitted);
        assert!(connector.shared.is_dirty_or_dc_changed());

        connector.stop().await.expect("stop");

        let mut flushed = None;
        while let Ok(event) = rx.try_recv() {
            if let ConnectorEvent::SessionUpdated { session } = event {
                flushed = Some(session);
            }
        }
        let session = flushed.expect("stop() must flush deferred peers");
        let envelope = session::decode(session.as_bytes()).expect("valid blob");
        assert!(envelope.peers.contains_key("u9001"));
    }

    #[tokio::test]
    async fn sticker_send_while_disconnected_returns_network_error() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        connector.shared.set_logged_in(true);
        connector.shared.insert_peer(PeerKindTag::User, 7, 123);

        // Put the connector into the disconnected/restarting state: runner finished while pump is
        // still alive, so `client()` rejects with a retryable Network error.
        {
            let mut inner = connector.inner.lock().await;
            let _ = connector.spawn_pool(&mut inner);
            let runtime = inner.pool.as_mut().expect("pool");
            runtime.runner.abort();
            runtime.pump = Some(tokio::spawn(std::future::pending::<()>()));
        }
        tokio::task::yield_now().await;

        let pointer = mapping::encode_pointer(&MediaPointer {
            kind: PointerKind::Sticker,
            chat: String::new(),
            msg: 0,
            id: 777,
            access_hash: 9_001,
            file_reference: "AQID".to_string(),
            dc_id: Some(2),
            thumb: String::new(),
            size: Some(4_096),
            set: Some(mapping::StickerSetPointer {
                id: 10,
                access_hash: 20,
            }),
        });
        let err = connector
            .send(OutgoingMessage {
                txn_id: "txn-offline-sticker".to_string(),
                remote_chat_id: "u7".to_string(),
                body: None,
                formatted: None,
                reply_to: None,
                attachment: None,
                sticker: Some(alloy_connector::OutgoingSticker {
                    native_ref: Some(pointer),
                    set_short_name: None,
                    remote_id: None,
                    catalogue_id: None,
                    file: None,
                    animated_webp: None,
                    still: None,
                    emoji: Some("⭐".to_string()),
                    width: Some(512),
                    height: Some(512),
                }),
            })
            .await
            .expect_err("disconnected sticker send must fail");

        assert!(matches!(err, ConnectorError::Network { .. }), "got {err:?}");
        assert!(err.is_retryable());
    }

    #[tokio::test]
    async fn sticker_library_result_rejects_superseded_and_relogged_syncs() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        assert_eq!(
            connector
                .shared
                .begin_sticker_sync()
                .expect_err("logged-out sync cannot start"),
            ConnectorError::Unauthorized
        );
        connector.shared.set_logged_in(true);

        let (slow, _) = connector.shared.begin_sticker_sync().expect("logged in");
        let (fast, _) = connector.shared.begin_sticker_sync().expect("logged in");
        connector
            .shared
            .finish_sticker_sync(fast, StickerLibraryCache::with_all_hash_for_test(2))
            .expect("newer sync commits");
        let err = connector
            .shared
            .finish_sticker_sync(slow, StickerLibraryCache::with_all_hash_for_test(1))
            .expect_err("slower sync must fail even while still logged in");
        assert!(matches!(err, ConnectorError::Network { .. }), "got {err:?}");
        assert_eq!(
            lock(&connector.shared.sticker_cache).all_hash_for_test(),
            2,
            "the newer cache must stay committed"
        );

        // Invalidate and log another account in before the old sync finishes.
        let (inflight, _) = connector.shared.begin_sticker_sync().expect("logged in");
        connector.shared.wipe();
        connector.shared.set_logged_in(true);
        let err = connector
            .shared
            .finish_sticker_sync(inflight, StickerLibraryCache::with_all_hash_for_test(9))
            .expect_err("sync from the old account must fail after wipe and relogin");
        assert!(matches!(err, ConnectorError::Network { .. }), "got {err:?}");
        assert_eq!(
            lock(&connector.shared.sticker_cache).all_hash_for_test(),
            0,
            "the wiped account cache must stay empty"
        );

        // Account restore + relogin must also reject an in-flight sync from the prior account.
        let (inflight, _) = connector.shared.begin_sticker_sync().expect("logged in");
        let blob = connector.shared.blob().await.expect("session blob");
        let envelope = session::decode(blob.as_bytes()).expect("valid envelope");
        connector.shared.load(&envelope);
        connector.shared.set_logged_in(true);
        let err = connector
            .shared
            .finish_sticker_sync(inflight, StickerLibraryCache::with_all_hash_for_test(9))
            .expect_err("sync from the prior account must fail after restore and relogin");
        assert!(matches!(err, ConnectorError::Network { .. }), "got {err:?}");
        assert_eq!(
            lock(&connector.shared.sticker_cache).all_hash_for_test(),
            0,
            "the restored account cache must stay empty"
        );
    }

    #[tokio::test]
    async fn logout_and_account_load_invalidate_inflight_sticker_sync() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let (generation, _) = lock(&connector.shared.sticker_cache).begin_sync();
        connector.shared.wipe();
        assert!(
            !lock(&connector.shared.sticker_cache)
                .commit_sync(generation, stickers::StickerLibraryCache::default()),
            "a sync finishing after logout must not commit"
        );

        let blob = connector.shared.blob().await.expect("session blob");
        let envelope = session::decode(blob.as_bytes()).expect("valid envelope");
        let (generation, _) = lock(&connector.shared.sticker_cache).begin_sync();
        connector.shared.load(&envelope);
        assert!(
            !lock(&connector.shared.sticker_cache)
                .commit_sync(generation, stickers::StickerLibraryCache::default()),
            "a sync finishing after account restore must not commit"
        );
    }

    struct FakeMediaFetchRpc {
        results: StdMutex<Vec<Result<u64, DownloadFailure>>>,
        refreshes: StdMutex<Vec<Option<MediaLocation>>>,
        downloads: StdMutex<Vec<MediaLocation>>,
        set_refresh_calls: AtomicUsize,
        message_refresh_calls: AtomicUsize,
        peer_resolutions: AtomicUsize,
    }

    impl FakeMediaFetchRpc {
        fn new(
            results: Vec<Result<u64, DownloadFailure>>,
            refreshes: Vec<Option<MediaLocation>>,
        ) -> Self {
            Self {
                results: StdMutex::new(results),
                refreshes: StdMutex::new(refreshes),
                downloads: StdMutex::new(Vec::new()),
                set_refresh_calls: AtomicUsize::new(0),
                message_refresh_calls: AtomicUsize::new(0),
                peer_resolutions: AtomicUsize::new(0),
            }
        }
    }

    impl MediaFetchRpc for FakeMediaFetchRpc {
        async fn resolve_forum_peer(
            &self,
            _remote_chat_id: &str,
        ) -> Result<PeerRef, ConnectorError> {
            self.peer_resolutions.fetch_add(1, Ordering::SeqCst);
            Ok(mapping::peer_ref("u1", 1).expect("valid test peer"))
        }

        async fn download(
            &self,
            location: &MediaLocation,
            _dest: &Path,
        ) -> Result<u64, DownloadFailure> {
            self.downloads.lock().unwrap().push(location.clone());
            self.results.lock().unwrap().remove(0)
        }

        async fn refresh_sticker(
            &self,
            _pointer: &MediaPointer,
        ) -> Result<Option<MediaLocation>, ConnectorError> {
            self.set_refresh_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.refreshes.lock().unwrap().remove(0))
        }

        async fn refresh_message(
            &self,
            _pointer: &MediaPointer,
            _peer: PeerRef,
        ) -> Result<Option<MediaLocation>, ConnectorError> {
            self.message_refresh_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.refreshes.lock().unwrap().remove(0))
        }
    }

    fn expired_reference() -> InvocationError {
        InvocationError::Rpc(RpcError {
            code: 400,
            name: "FILE_REFERENCE_EXPIRED".to_string(),
            value: None,
            caused_by: None,
        })
    }

    fn sticker_media_pointer(file_reference: &[u8]) -> MediaPointer {
        use base64::Engine as _;
        MediaPointer {
            kind: PointerKind::Sticker,
            chat: String::new(),
            msg: 0,
            id: 777,
            access_hash: 9_001,
            file_reference: base64::engine::general_purpose::STANDARD.encode(file_reference),
            dc_id: Some(2),
            thumb: String::new(),
            size: Some(4_096),
            set: Some(mapping::StickerSetPointer {
                id: 10,
                access_hash: 20,
            }),
        }
    }

    fn location_file_reference(location: &MediaLocation) -> Vec<u8> {
        let tl::enums::InputFileLocation::InputDocumentFileLocation(doc) = &location.location
        else {
            panic!("expected document file location");
        };
        doc.file_reference.clone()
    }

    #[tokio::test]
    async fn fetch_media_refreshes_expired_sticker_reference_and_retries_once() {
        let pointer = sticker_media_pointer(&[1, 2, 3]);
        let fresh_location =
            mapping::pointer_location(&sticker_media_pointer(&[9, 9]), None).expect("fresh loc");
        let rpc = FakeMediaFetchRpc::new(
            vec![Err(DownloadFailure::Rpc(expired_reference())), Ok(4_096)],
            vec![Some(fresh_location)],
        );

        let written = fetch_media_with(&rpc, &pointer, Path::new("/tmp/unused-sticker.webp"))
            .await
            .expect("second download with fresh reference succeeds");
        assert_eq!(written, 4_096);
        assert_eq!(rpc.set_refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(rpc.message_refresh_calls.load(Ordering::SeqCst), 0);
        assert_eq!(rpc.peer_resolutions.load(Ordering::SeqCst), 0);
        let downloads = rpc.downloads.lock().unwrap();
        assert_eq!(downloads.len(), 2);
        assert_eq!(location_file_reference(&downloads[0]), vec![1, 2, 3]);
        assert_eq!(location_file_reference(&downloads[1]), vec![9, 9]);
    }

    #[tokio::test]
    async fn fetch_media_double_expired_sticker_fails_without_looping() {
        let pointer = sticker_media_pointer(&[1, 2, 3]);
        let fresh_location =
            mapping::pointer_location(&sticker_media_pointer(&[9, 9]), None).expect("fresh loc");
        let rpc = FakeMediaFetchRpc::new(
            vec![
                Err(DownloadFailure::Rpc(expired_reference())),
                Err(DownloadFailure::Rpc(expired_reference())),
            ],
            vec![Some(fresh_location)],
        );

        let err = fetch_media_with(&rpc, &pointer, Path::new("/tmp/unused-sticker.webp"))
            .await
            .expect_err("second expiry must fail");
        assert!(
            matches!(err, ConnectorError::InvalidInput { .. }),
            "got {err:?}"
        );
        assert_eq!(rpc.set_refresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(rpc.message_refresh_calls.load(Ordering::SeqCst), 0);
        assert_eq!(rpc.peer_resolutions.load(Ordering::SeqCst), 0);
        let downloads = rpc.downloads.lock().unwrap();
        assert_eq!(downloads.len(), 2);
        assert_eq!(location_file_reference(&downloads[1]), vec![9, 9]);
    }

    #[tokio::test]
    async fn sticker_library_requires_login() {
        let connector = TelegramConnector::new(TelegramConfig::new(1, "0".repeat(32)));
        let err = connector
            .sticker_library()
            .await
            .expect_err("logged-out sticker_library must fail");
        assert_eq!(err, ConnectorError::Unauthorized);
    }

    #[test]
    fn reply_to_input_handles_plain_and_forum_topic_replies() {
        assert!(reply_to_input(None, None).is_none());

        let Some(tl::enums::InputReplyTo::Message(plain)) = reply_to_input(None, Some(42)) else {
            panic!("expected plain reply");
        };
        assert_eq!(plain.reply_to_msg_id, 42);
        assert_eq!(plain.top_msg_id, None);

        let Some(tl::enums::InputReplyTo::Message(topic_root)) = reply_to_input(Some(10), None)
        else {
            panic!("expected topic root reply");
        };
        assert_eq!(topic_root.reply_to_msg_id, 10);
        assert_eq!(topic_root.top_msg_id, Some(10));

        let Some(tl::enums::InputReplyTo::Message(topic_reply)) =
            reply_to_input(Some(10), Some(99))
        else {
            panic!("expected topic reply");
        };
        assert_eq!(topic_reply.reply_to_msg_id, 99);
        assert_eq!(topic_reply.top_msg_id, Some(10));
    }
}
