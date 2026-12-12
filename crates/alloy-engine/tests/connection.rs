//! Connection stability, startup retry, status replay, and sleep/wake recovery tests.
//!
//! Covers CONN-1 + ENG-3 (startup restore error classification, connector cleanup, cancellable
//! backoff retry), CONN-7 + ENG-4 (`AccountsChanged` with live capabilities on startup and
//! `ConnectionStatus` replay to late/lagged subscribers), CONN-14 (jittered backoff), and the
//! engine half of CONN-10 (wall-clock jump detection in the startup retry loop).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use alloy_connector::fake::{FAKE_CODE, FAKE_USER_ID, FakeConnector};
use alloy_connector::{
    Capabilities, ConnectionState, Connector, ConnectorError, ConnectorEvent, LoginInput,
    LoginStep, MediaRef, Network, OutgoingMessage, Page, RemoteChat, RemoteMessage, RemoteUser,
    SendAck, SessionBlob,
};
use alloy_engine::accounts::RetryPolicy;
use alloy_engine::factory::ConnectorFactory;
use alloy_engine::sink::forward_with_replay;
use alloy_engine::{AppEngine, Engine, EngineContext};
use alloy_protocol::{
    AccountId, AccountState, ConnectionStatus, EngineCommand, EngineEvent, EngineResponse,
    LoginInputDto, LoginStepDto, Network as ProtocolNetwork, NetworkInfoDto,
};
use alloy_storage::{InMemorySecretStore, SecretStore};
use alloy_store::{AccountState as StoreAccountState, Network as StoreNetwork, NewAccount, Store};
use async_trait::async_trait;
use tokio::sync::broadcast;
use tokio::sync::mpsc::Sender;

const KEY: [u8; 32] = [7; 32];
const ALT_KEY: [u8; 32] = [9; 32];
const WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct ScriptState {
    restore_outcomes: Mutex<VecDeque<Result<(), ConnectorError>>>,
    start_outcomes: Mutex<VecDeque<Result<(), ConnectorError>>>,
    created: AtomicUsize,
    restore_calls: AtomicUsize,
    start_calls: AtomicUsize,
    stop_calls: AtomicUsize,
    last_fake: Mutex<Option<Arc<FakeConnector>>>,
}

impl ScriptState {
    fn push_restore(&self, outcome: Result<(), ConnectorError>) {
        self.restore_outcomes.lock().unwrap().push_back(outcome);
    }

    fn push_start(&self, outcome: Result<(), ConnectorError>) {
        self.start_outcomes.lock().unwrap().push_back(outcome);
    }

    fn last_fake(&self) -> Option<Arc<FakeConnector>> {
        self.last_fake.lock().unwrap().clone()
    }
}

struct ScriptedConnector {
    inner: Arc<FakeConnector>,
    state: Arc<ScriptState>,
}

#[async_trait]
impl Connector for ScriptedConnector {
    fn network(&self) -> Network {
        self.inner.network()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    async fn begin_login(&self) -> LoginStep {
        self.inner.begin_login().await
    }

    async fn submit_login(&self, input: LoginInput) -> LoginStep {
        self.inner.submit_login(input).await
    }

    async fn restore(&self, session: SessionBlob) -> Result<RemoteUser, ConnectorError> {
        self.state.restore_calls.fetch_add(1, Ordering::SeqCst);
        let scripted = self.state.restore_outcomes.lock().unwrap().pop_front();
        if let Some(Err(err)) = scripted {
            return Err(err);
        }
        self.inner.restore(session).await
    }

    async fn start(&self, events: Sender<ConnectorEvent>) -> Result<(), ConnectorError> {
        self.state.start_calls.fetch_add(1, Ordering::SeqCst);
        let scripted = self.state.start_outcomes.lock().unwrap().pop_front();
        if let Some(Err(err)) = scripted {
            return Err(err);
        }
        self.inner.start(events).await
    }

    async fn stop(&self) -> Result<(), ConnectorError> {
        self.state.stop_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.stop().await
    }

    async fn logout(&self) -> Result<(), ConnectorError> {
        self.inner.logout().await
    }

    async fn list_chats(
        &self,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<Page<RemoteChat>, ConnectorError> {
        self.inner.list_chats(cursor, limit).await
    }

    async fn list_topics(&self, remote_chat_id: &str) -> Result<Vec<RemoteChat>, ConnectorError> {
        self.inner.list_topics(remote_chat_id).await
    }

    async fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<String>,
        limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        self.inner.backfill(remote_chat_id, before, limit).await
    }

    async fn send(&self, message: OutgoingMessage) -> Result<SendAck, ConnectorError> {
        self.inner.send(message).await
    }

    async fn edit(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        body: String,
        formatted: Option<String>,
    ) -> Result<(), ConnectorError> {
        self.inner
            .edit(remote_chat_id, remote_msg_id, body, formatted)
            .await
    }

    async fn delete(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        for_everyone: bool,
    ) -> Result<(), ConnectorError> {
        self.inner
            .delete(remote_chat_id, remote_msg_id, for_everyone)
            .await
    }

    async fn react(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        emoji: &str,
    ) -> Result<(), ConnectorError> {
        self.inner.react(remote_chat_id, remote_msg_id, emoji).await
    }

    async fn unreact(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        emoji: &str,
    ) -> Result<(), ConnectorError> {
        self.inner
            .unreact(remote_chat_id, remote_msg_id, emoji)
            .await
    }

    async fn mark_read(
        &self,
        remote_chat_id: &str,
        up_to_remote_msg_id: &str,
    ) -> Result<(), ConnectorError> {
        self.inner
            .mark_read(remote_chat_id, up_to_remote_msg_id)
            .await
    }

    async fn set_typing(&self, remote_chat_id: &str, typing: bool) -> Result<(), ConnectorError> {
        self.inner.set_typing(remote_chat_id, typing).await
    }

    async fn fetch_media(
        &self,
        media: &MediaRef,
        destination: &Path,
    ) -> Result<u64, ConnectorError> {
        self.inner.fetch_media(media, destination).await
    }
}

struct ScriptedFactory {
    state: Arc<ScriptState>,
}

impl ScriptedFactory {
    fn new() -> (Self, Arc<ScriptState>) {
        let state = Arc::new(ScriptState::default());
        (
            Self {
                state: state.clone(),
            },
            state,
        )
    }
}

#[async_trait]
impl ConnectorFactory for ScriptedFactory {
    async fn networks(&self) -> Vec<NetworkInfoDto> {
        vec![NetworkInfoDto {
            network: ProtocolNetwork::Fake,
            ready: true,
            setup: None,
        }]
    }

    async fn create(
        &self,
        _network: ProtocolNetwork,
        _account_dir: PathBuf,
    ) -> Result<Arc<dyn Connector>, ConnectorError> {
        self.state.created.fetch_add(1, Ordering::SeqCst);
        let fake = Arc::new(FakeConnector::new());
        *self.state.last_fake.lock().unwrap() = Some(fake.clone());
        Ok(Arc::new(ScriptedConnector {
            inner: fake,
            state: self.state.clone(),
        }))
    }
}

async fn seed_active_account(store: &Store, with_secret: bool) -> String {
    let record = store
        .insert_account(NewAccount {
            account_id: None,
            network: StoreNetwork::Fake,
            remote_user_id: Some(FAKE_USER_ID.to_string()),
            display_name: Some("Ada".to_string()),
            state: StoreAccountState::Active,
        })
        .await
        .expect("insert account");
    if with_secret {
        let blob = format!("alloy-fake-session:v1:{FAKE_USER_ID}");
        store
            .put_secret(&record.account_id, blob.as_bytes())
            .await
            .expect("store session");
    }
    record.account_id
}

async fn wait_for<F>(events: &mut broadcast::Receiver<EngineEvent>, mut matches: F) -> EngineEvent
where
    F: FnMut(&EngineEvent) -> bool,
{
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Ok(event)) => {
                if matches(&event) {
                    return event;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) => panic!("event stream closed"),
            Err(_) => panic!("timed out waiting for engine event"),
        }
    }
}

fn fast_retry_policy() -> RetryPolicy {
    RetryPolicy {
        initial_backoff: Duration::from_millis(40),
        max_backoff: Duration::from_millis(200),
        poll_interval: Duration::from_millis(10),
        wall_jump_threshold: Duration::from_secs(5),
        wall_clock: Arc::new(SystemTime::now),
    }
}

#[tokio::test]
async fn startup_restore_network_error_keeps_account_active_stops_connector_and_retries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    state.push_restore(Err(ConnectorError::Network {
        message: "dns lookup failed".to_string(),
    }));
    state.push_restore(Ok(()));

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    ctx.accounts.set_retry_policy(fast_retry_policy()).await;
    let engine = AppEngine::new(ctx);
    let mut status_events = engine.sink().subscribe();
    let mut account_events = engine.sink().subscribe();

    engine.start().await.expect("start engine");

    // Immediately after the failed first attempt: still Active (not NeedsRelogin), failed connector
    // stopped, and Reconnecting emitted + cached.
    let stored = engine
        .context()
        .store
        .get_account(&account_id)
        .await
        .expect("get account")
        .expect("account exists");
    assert_eq!(stored.state, StoreAccountState::Active);
    assert!(
        state.stop_calls.load(Ordering::SeqCst) >= 1,
        "failed startup attempt must stop the connector it created"
    );

    wait_for(&mut status_events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Reconnecting { attempt: 1, .. },
            } if id.0 == account_id
        )
    })
    .await;

    // Background retry succeeds: AccountsChanged announces live capabilities and status reaches Connected.
    // Use separate receivers because actor::run can emit Connected before or after AccountsChanged.
    let changed = wait_for(&mut account_events, |event| {
        matches!(
            event,
            EngineEvent::AccountsChanged { accounts }
                if accounts.iter().any(|a| a.id.0 == account_id && a.capabilities.reactions)
        )
    })
    .await;
    let EngineEvent::AccountsChanged { accounts } = changed else {
        unreachable!()
    };
    assert_eq!(accounts[0].state, AccountState::Active);
    assert!(accounts[0].capabilities.reactions);

    wait_for(&mut status_events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Connected,
            } if id.0 == account_id
        )
    })
    .await;

    assert!(engine.context().accounts.get(&account_id).await.is_some());
    assert!(!engine.context().accounts.is_retrying(&account_id).await);
    assert!(state.restore_calls.load(Ordering::SeqCst) >= 2);

    engine.stop().await;
}

#[tokio::test]
async fn startup_restore_unauthorized_marks_needs_relogin_and_stops_connector() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    state.push_restore(Err(ConnectorError::Unauthorized));

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    let engine = AppEngine::new(ctx);
    let mut events = engine.sink().subscribe();

    engine.start().await.expect("start engine");

    let stored = engine
        .context()
        .store
        .get_account(&account_id)
        .await
        .expect("get account")
        .expect("account exists");
    assert_eq!(stored.state, StoreAccountState::NeedsRelogin);
    assert_eq!(state.stop_calls.load(Ordering::SeqCst), 1);
    assert!(!engine.context().accounts.is_retrying(&account_id).await);

    wait_for(&mut events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Terminated,
            } if id.0 == account_id
        )
    })
    .await;

    engine.stop().await;
}

#[tokio::test]
async fn startup_restore_missing_secret_and_decrypt_error_mark_needs_relogin() {
    // Subcase A: missing secret blob marks NeedsRelogin without constructing a connector.
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
        let (factory, state) = ScriptedFactory::new();
        let store = Store::open_in_memory(KEY).expect("open store");
        let account_id = seed_active_account(&store, false).await;

        let ctx =
            EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
        let engine = AppEngine::new(ctx);
        engine.start().await.expect("start engine");

        let stored = engine
            .context()
            .store
            .get_account(&account_id)
            .await
            .expect("get account")
            .expect("account exists");
        assert_eq!(stored.state, StoreAccountState::NeedsRelogin);
        assert_eq!(state.created.load(Ordering::SeqCst), 0);
        assert_eq!(
            engine
                .context()
                .accounts
                .connection_status(&account_id)
                .await,
            Some(ConnectionStatus::Terminated)
        );
    }

    // Subcase B: StoreError::Decrypt (mismatched store key) marks NeedsRelogin.
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("alloy.db");
        let account_id = {
            let store = Store::open(&db, KEY).expect("open store with KEY");
            seed_active_account(&store, true).await
        };

        let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
        let (factory, state) = ScriptedFactory::new();
        let store = Store::open(&db, ALT_KEY).expect("reopen store with wrong key");
        let ctx =
            EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
        let engine = AppEngine::new(ctx);
        engine.start().await.expect("start engine");

        let stored = engine
            .context()
            .store
            .get_account(&account_id)
            .await
            .expect("get account")
            .expect("account exists");
        assert_eq!(stored.state, StoreAccountState::NeedsRelogin);
        assert_eq!(state.created.load(Ordering::SeqCst), 0);
        assert_eq!(
            engine
                .context()
                .accounts
                .connection_status(&account_id)
                .await,
            Some(ConnectionStatus::Terminated)
        );
    }
}

#[tokio::test]
async fn startup_restore_non_retryable_protocol_error_keeps_active_and_stops_connector() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    state.push_restore(Err(ConnectorError::Protocol {
        message: "unexpected handshake".to_string(),
    }));

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    let engine = AppEngine::new(ctx);
    engine.start().await.expect("start engine");

    let stored = engine
        .context()
        .store
        .get_account(&account_id)
        .await
        .expect("get account")
        .expect("account exists");
    assert_eq!(stored.state, StoreAccountState::Active);
    assert_eq!(state.stop_calls.load(Ordering::SeqCst), 1);
    assert!(!engine.context().accounts.is_retrying(&account_id).await);
    assert_eq!(
        engine
            .context()
            .accounts
            .connection_status(&account_id)
            .await,
        Some(ConnectionStatus::Disconnected)
    );
}

#[tokio::test]
async fn startup_retry_is_cancelled_on_logout_and_stop() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    state.push_restore(Err(ConnectorError::Network {
        message: "offline".to_string(),
    }));

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    ctx.accounts
        .set_retry_policy(RetryPolicy {
            initial_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(300),
            poll_interval: Duration::from_millis(20),
            wall_jump_threshold: Duration::from_secs(5),
            wall_clock: Arc::new(SystemTime::now),
        })
        .await;
    let engine = AppEngine::new(ctx);
    engine.start().await.expect("start engine");

    assert!(engine.context().accounts.is_retrying(&account_id).await);
    assert!(
        !engine
            .context()
            .accounts
            .connection_status_events()
            .await
            .is_empty()
    );

    engine
        .handle(EngineCommand::Logout {
            account_id: AccountId(account_id.clone()),
        })
        .await
        .expect("logout cancels retry");
    assert!(!engine.context().accounts.is_retrying(&account_id).await);
    assert!(
        engine
            .context()
            .accounts
            .connection_status_events()
            .await
            .is_empty()
    );

    engine.stop().await;
}

#[tokio::test]
async fn reconnect_account_starts_account_waiting_in_startup_retry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    state.push_restore(Err(ConnectorError::Network {
        message: "offline".to_string(),
    }));
    state.push_restore(Ok(()));

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    ctx.accounts
        .set_retry_policy(RetryPolicy {
            initial_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(300),
            poll_interval: Duration::from_millis(50),
            wall_jump_threshold: Duration::from_secs(5),
            wall_clock: Arc::new(SystemTime::now),
        })
        .await;
    let engine = AppEngine::new(ctx);
    let mut events = engine.sink().subscribe();
    engine.start().await.expect("start engine");

    assert!(engine.context().accounts.is_retrying(&account_id).await);
    assert!(engine.context().accounts.get(&account_id).await.is_none());

    let response = engine
        .handle(EngineCommand::ReconnectAccount {
            account_id: AccountId(account_id.clone()),
        })
        .await
        .expect("ReconnectAccount wakes retrying account");
    assert_eq!(response, EngineResponse::AccountReconnected);
    assert!(!engine.context().accounts.is_retrying(&account_id).await);
    assert!(engine.context().accounts.get(&account_id).await.is_some());

    wait_for(&mut events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Connected,
            } if id.0 == account_id
        )
    })
    .await;

    engine.stop().await;
}

#[tokio::test]
async fn startup_retry_wakes_immediately_on_wall_clock_jump() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    state.push_restore(Err(ConnectorError::Network {
        message: "laptop asleep".to_string(),
    }));
    state.push_restore(Ok(()));

    let wall_ms = Arc::new(AtomicU64::new(1_700_000_000_000));
    let clock_ref = wall_ms.clone();

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    ctx.accounts
        .set_retry_policy(RetryPolicy {
            initial_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(300),
            poll_interval: Duration::from_millis(10),
            wall_jump_threshold: Duration::from_secs(5),
            wall_clock: Arc::new(move || {
                SystemTime::UNIX_EPOCH + Duration::from_millis(clock_ref.load(Ordering::SeqCst))
            }),
        })
        .await;
    let engine = AppEngine::new(ctx);
    let mut events = engine.sink().subscribe();

    engine.start().await.expect("start engine");
    assert!(engine.context().accounts.is_retrying(&account_id).await);

    // Let the retry task enter its 60s sleep, then jump the wall clock forward by 120s.
    tokio::time::sleep(Duration::from_millis(25)).await;
    wall_ms.fetch_add(120_000, Ordering::SeqCst);

    // Must wake and connect well before the 60s backoff would expire.
    let connected = tokio::time::timeout(
        Duration::from_secs(2),
        wait_for(&mut events, |event| {
            matches!(
                event,
                EngineEvent::ConnectionStatus {
                    account_id: id,
                    status: ConnectionStatus::Connected,
                } if id.0 == account_id
            )
        }),
    )
    .await
    .expect("wall-clock jump must trigger immediate retry");
    assert!(matches!(connected, EngineEvent::ConnectionStatus { .. }));
    assert!(engine.context().accounts.get(&account_id).await.is_some());

    engine.stop().await;
}

#[tokio::test]
async fn complete_login_network_start_failure_keeps_active_and_retries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");

    // First connector.start() during complete_login fails with Network; retry succeeds.
    state.push_start(Err(ConnectorError::Network {
        message: "transient socket reset".to_string(),
    }));
    state.push_start(Ok(()));

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    ctx.accounts.set_retry_policy(fast_retry_policy()).await;
    let engine = AppEngine::new(ctx);
    let mut events = engine.sink().subscribe();

    let EngineResponse::LoginStep { login_id, .. } = engine
        .handle(EngineCommand::BeginLogin {
            network: ProtocolNetwork::Fake,
        })
        .await
        .expect("begin login")
    else {
        panic!("expected login step");
    };
    engine
        .handle(EngineCommand::SubmitLogin {
            login_id: login_id.clone(),
            input: LoginInputDto::PhoneNumber {
                phone: "+15550100".to_string(),
            },
        })
        .await
        .expect("phone");
    let EngineResponse::LoginStep {
        step: LoginStepDto::Done { account },
        ..
    } = engine
        .handle(EngineCommand::SubmitLogin {
            login_id,
            input: LoginInputDto::Code {
                code: FAKE_CODE.to_string(),
            },
        })
        .await
        .expect("code")
    else {
        panic!("expected Done step");
    };

    // Account must stay Active (not NeedsRelogin) and the failed connector must have been stopped.
    assert_eq!(account.state, AccountState::Active);
    assert!(state.stop_calls.load(Ordering::SeqCst) >= 1);

    wait_for(&mut events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Connected,
            } if *id == account.id
        )
    })
    .await;
    assert!(engine.context().accounts.get(&account.id.0).await.is_some());

    engine.stop().await;
}

#[tokio::test]
async fn start_emits_accounts_changed_with_live_capabilities_and_late_subscriber_gets_cached_status()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    let engine = AppEngine::new(ctx);

    // Before start(), ListAccounts reports no_capabilities().
    let EngineResponse::AccountsList { accounts: before } = engine
        .handle(EngineCommand::ListAccounts)
        .await
        .expect("list before start")
    else {
        panic!("expected AccountsList");
    };
    assert!(!before[0].capabilities.reactions);

    let mut account_events = engine.sink().subscribe();
    let mut status_events = engine.sink().subscribe();
    engine.start().await.expect("start engine");

    // ENG-4: start_with_connector emits AccountsChanged with live capabilities after insert.
    let changed = wait_for(&mut account_events, |event| {
        matches!(
            event,
            EngineEvent::AccountsChanged { accounts }
                if accounts.iter().any(|a| a.id.0 == account_id && a.capabilities.reactions)
        )
    })
    .await;
    let EngineEvent::AccountsChanged { accounts } = changed else {
        unreachable!()
    };
    assert!(accounts[0].capabilities.edit);
    assert!(accounts[0].capabilities.reactions);

    // Wait for actor to record Connected on AccountRuntime (may arrive before or after AccountsChanged).
    wait_for(&mut status_events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Connected,
            } if id.0 == account_id
        )
    })
    .await;

    // CONN-7 + ENG-4: a late subscriber attaching AFTER start() immediately receives the cached
    // ConnectionStatus from AccountRuntime.
    let rx = engine.sink().subscribe();
    let accounts_mgr = engine.context().accounts.clone();
    let (tx, mut delivered) = tokio::sync::mpsc::unbounded_channel();
    let forwarder = tokio::spawn(async move {
        forward_with_replay(
            rx,
            move || {
                let accounts_mgr = accounts_mgr.clone();
                async move { accounts_mgr.connection_status_events().await }
            },
            move |event| tx.send(event).is_ok(),
        )
        .await;
    });

    let replayed = tokio::time::timeout(WAIT, delivered.recv())
        .await
        .expect("late replay timeout")
        .expect("replayed event");
    assert_eq!(
        replayed,
        EngineEvent::ConnectionStatus {
            account_id: AccountId(account_id.clone()),
            status: ConnectionStatus::Connected,
        }
    );

    // Emit an Offline state and verify AccountRuntime updates its cached status too.
    let fake = state.last_fake().expect("running fake connector");
    fake.emit_event(ConnectorEvent::Connection {
        state: ConnectionState::Offline {
            reason: "socket closed".to_string(),
            attempt: Some(2),
            next_retry_millis: Some(4_000),
        },
    })
    .await
    .expect("emit offline");

    let live = tokio::time::timeout(WAIT, delivered.recv())
        .await
        .expect("live event timeout")
        .expect("live event");
    assert_eq!(
        live,
        EngineEvent::ConnectionStatus {
            account_id: AccountId(account_id.clone()),
            status: ConnectionStatus::Reconnecting {
                attempt: 2,
                next_retry_millis: 4_000,
            },
        }
    );
    assert_eq!(
        engine
            .context()
            .accounts
            .connection_status(&account_id)
            .await,
        Some(ConnectionStatus::Reconnecting {
            attempt: 2,
            next_retry_millis: 4_000,
        })
    );

    drop(delivered);
    forwarder.abort();
    engine.stop().await;
}

/// A runtime does not outrank the store: an account terminated meanwhile (NeedsRelogin) must not be
/// brought back by pressing Reconnect just because a runtime is still registered.
#[tokio::test]
async fn reconnect_of_a_terminated_account_with_a_live_runtime_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, _state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    let engine = AppEngine::new(ctx);
    engine.start().await.expect("start engine");
    assert!(
        engine.context().accounts.get(&account_id).await.is_some(),
        "the account is running before it is terminated"
    );

    engine
        .context()
        .store
        .update_account_state(&account_id, StoreAccountState::NeedsRelogin)
        .await
        .expect("terminate the account");

    let result = engine
        .handle(EngineCommand::ReconnectAccount {
            account_id: AccountId(account_id.clone()),
        })
        .await;
    assert!(
        result.is_err(),
        "a terminated account must not be reconnected through its live runtime"
    );
    assert!(
        engine.context().accounts.get(&account_id).await.is_some(),
        "a rejected reconnect leaves the account's runtime untouched"
    );
    let stored = engine
        .context()
        .store
        .get_account(&account_id)
        .await
        .expect("get account")
        .expect("account exists");
    assert_eq!(stored.state, StoreAccountState::NeedsRelogin);

    engine.stop().await;
}

/// An in-place reconnect whose connector fails must not leave a runtime that claims to be
/// connected: it is cleaned up and the failure follows the startup classification (retry here).
#[tokio::test]
async fn a_failed_in_place_reconnect_is_removed_and_retried() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let (factory, state) = ScriptedFactory::new();
    let store = Store::open_in_memory(KEY).expect("open store");
    let account_id = seed_active_account(&store, true).await;

    let ctx =
        EngineContext::with_store(store, dir.path().to_path_buf(), secrets, Arc::new(factory));
    // Long backoff: this test drives the first failure, and the retry must stay parked.
    ctx.accounts
        .set_retry_policy(RetryPolicy {
            initial_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(300),
            poll_interval: Duration::from_millis(50),
            wall_jump_threshold: Duration::from_secs(5),
            wall_clock: Arc::new(SystemTime::now),
        })
        .await;
    let engine = AppEngine::new(ctx);
    let mut events = engine.sink().subscribe();
    engine.start().await.expect("start engine");
    assert!(engine.context().accounts.get(&account_id).await.is_some());

    state.push_start(Err(ConnectorError::Network {
        message: "socket closed".to_string(),
    }));
    let result = engine
        .handle(EngineCommand::ReconnectAccount {
            account_id: AccountId(account_id.clone()),
        })
        .await;
    assert!(
        result.is_err(),
        "a reconnect whose connector cannot start must not report success"
    );
    assert!(
        engine.context().accounts.get(&account_id).await.is_none(),
        "the failed runtime is removed instead of staying registered with a closed channel"
    );
    assert!(
        engine.context().accounts.is_retrying(&account_id).await,
        "a transient reconnect failure follows the startup retry classification"
    );
    assert!(
        state.stop_calls.load(Ordering::SeqCst) >= 2,
        "both the reconnect and its cleanup stop the connector"
    );
    wait_for(&mut events, |event| {
        matches!(
            event,
            EngineEvent::ConnectionStatus {
                account_id: id,
                status: ConnectionStatus::Reconnecting { attempt: 1, .. },
            } if id.0 == account_id
        )
    })
    .await;
    let stored = engine
        .context()
        .store
        .get_account(&account_id)
        .await
        .expect("get account")
        .expect("account exists");
    assert_eq!(
        stored.state,
        StoreAccountState::Active,
        "a transient failure keeps the account active for the retry"
    );

    engine.stop().await;
}
