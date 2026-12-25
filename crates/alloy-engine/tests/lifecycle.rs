//! Engine lifecycle round 3: one runtime per account, awaited shutdown, visible panics, and a
//! startup that does not serialise accounts behind each other's first sync.
//!
//! Covers ENG-6 (per-account lifecycle serialisation: a logout cannot leave a zombie runtime and
//! two starts cannot produce two connectors), ENG-9 (stopping an account waits for its tasks), ENG-10
//! (a panicking task is logged and reports the account disconnected) and ENG-5 (accounts restore
//! concurrently, so one slow account does not starve the rest).

use std::collections::HashSet;
use std::fmt::Write as _;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_connector::fake::{FAKE_CHAT_DIRECT, FAKE_USER_ID, FakeConnector};
use alloy_connector::{
    BackfillAnchor, Capabilities, ConnectionState, Connector, ConnectorError, ConnectorEvent,
    LoginInput, LoginStep, MediaRef, Network, OutgoingMessage, Page, RemoteChat, RemoteMessage,
    RemoteUser, SendAck, SessionBlob,
};
use alloy_engine::accounts::start_stored_account;
use alloy_engine::factory::ConnectorFactory;
use alloy_engine::{AppEngine, Engine, EngineContext};
use alloy_protocol::{
    AccountId, ConnectionStatus, EngineCommand, EngineEvent, Network as ProtocolNetwork,
    NetworkInfoDto, RoomId,
};
use alloy_storage::InMemorySecretStore;
use alloy_store::{
    AccountRecord, AccountState as StoreAccountState, ChatKind, ChatUpsert, MessageKind,
    Network as StoreNetwork, NewAccount, NewMessage, NewOutboxItem, OutboxOp, OutboxState,
    SendState, Store,
};
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::{Notify, mpsc::Sender};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, Subscriber};

const KEY: [u8; 32] = [7; 32];
const WAIT: Duration = Duration::from_secs(5);

/// Gates and counters shared by the factory and every connector it builds.
#[derive(Default)]
struct Hooks {
    /// When set, `restore` reports that it started and then waits for the gate.
    restore_gate: Mutex<Option<Arc<Notify>>>,
    restore_entered: Notify,
    /// When set, `send` reports that it started and then waits for the gate.
    send_gate: Mutex<Option<Arc<Notify>>>,
    send_entered: Notify,
    /// True once a blocked `send` future was dropped (i.e. its task really ended).
    send_dropped: AtomicBool,
    /// When set, `list_chats` reports that it started and then waits for the gate.
    list_chats_gate: Mutex<Option<Arc<Notify>>>,
    list_chats_entered: Notify,
    /// True once a blocked `list_chats` future was dropped (i.e. the startup sync really ended).
    list_chats_dropped: AtomicBool,
    created: AtomicUsize,
    /// Account ids whose restore waits, so only the account under test is slowed down.
    slow_accounts: Mutex<HashSet<String>>,
    /// The fake behind the most recently built connector, so a test can emit events into the live
    /// runtime and prove the actor is still draining them.
    last: Mutex<Option<Arc<FakeConnector>>>,
    /// Makes the next `send` panic inside the supervised outbox worker; one shot.
    panic_send: AtomicBool,
    /// Makes the next `list_chats` panic inside the supervised startup sync; one shot.
    panic_list_chats: AtomicBool,
}

/// Marks the `send` future as dropped when its task ends, blocked or not.
struct SendDropFlag(Arc<Hooks>);

impl Drop for SendDropFlag {
    fn drop(&mut self) {
        self.0.send_dropped.store(true, Ordering::SeqCst);
    }
}

/// Marks a blocked startup-sync call as dropped when its task ends.
struct SyncDropFlag(Arc<Hooks>);

impl Drop for SyncDropFlag {
    fn drop(&mut self) {
        self.0.list_chats_dropped.store(true, Ordering::SeqCst);
    }
}

struct HookedConnector {
    inner: Arc<FakeConnector>,
    hooks: Arc<Hooks>,
    account_id: String,
}

#[async_trait]
impl Connector for HookedConnector {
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
        let gate = self.hooks.restore_gate.lock().unwrap().clone();
        if let Some(gate) = gate
            && self
                .hooks
                .slow_accounts
                .lock()
                .unwrap()
                .contains(&self.account_id)
        {
            self.hooks.restore_entered.notify_waiters();
            gate.notified().await;
        }
        self.inner.restore(session).await
    }

    async fn start(&self, events: Sender<ConnectorEvent>) -> Result<(), ConnectorError> {
        self.inner.start(events).await
    }

    async fn stop(&self) -> Result<(), ConnectorError> {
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
        if self.hooks.panic_list_chats.swap(false, Ordering::SeqCst) {
            panic!("the startup sync was poisoned");
        }
        let gate = self.hooks.list_chats_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            let _flag = SyncDropFlag(self.hooks.clone());
            self.hooks.list_chats_entered.notify_waiters();
            gate.notified().await;
        }
        self.inner.list_chats(cursor, limit).await
    }

    async fn list_topics(&self, remote_chat_id: &str) -> Result<Vec<RemoteChat>, ConnectorError> {
        self.inner.list_topics(remote_chat_id).await
    }

    async fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<BackfillAnchor>,
        limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        self.inner.backfill(remote_chat_id, before, limit).await
    }

    async fn send(&self, message: OutgoingMessage) -> Result<SendAck, ConnectorError> {
        if self.hooks.panic_send.swap(false, Ordering::SeqCst) {
            panic!("the outbox worker was poisoned");
        }
        let _flag = SendDropFlag(self.hooks.clone());
        let gate = self.hooks.send_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            self.hooks.send_entered.notify_waiters();
            gate.notified().await;
        }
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

struct HookedFactory {
    hooks: Arc<Hooks>,
}

#[async_trait]
impl ConnectorFactory for HookedFactory {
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
        account_dir: PathBuf,
    ) -> Result<Arc<dyn Connector>, ConnectorError> {
        self.hooks.created.fetch_add(1, Ordering::SeqCst);
        let account_id = account_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let inner = Arc::new(FakeConnector::new());
        *self.hooks.last.lock().unwrap() = Some(Arc::clone(&inner));
        Ok(Arc::new(HookedConnector {
            inner,
            hooks: self.hooks.clone(),
            account_id,
        }))
    }
}

async fn seed_account(store: &Store) -> AccountRecord {
    seed_named_account(store, FAKE_USER_ID).await
}

async fn seed_named_account(store: &Store, remote_user_id: &str) -> AccountRecord {
    let record = store
        .insert_account(NewAccount {
            account_id: None,
            network: StoreNetwork::Fake,
            remote_user_id: Some(remote_user_id.to_string()),
            display_name: Some("Ada".to_string()),
            state: StoreAccountState::Active,
        })
        .await
        .expect("insert account");
    let blob = format!("alloy-fake-session:v1:{remote_user_id}");
    store
        .put_secret(&record.account_id, blob.as_bytes())
        .await
        .expect("store session");
    record
}

struct Harness {
    engine: AppEngine,
    ctx: EngineContext,
    store: Store,
}

fn harness(dir: &Path, hooks: Arc<Hooks>) -> Harness {
    let secrets = Arc::new(InMemorySecretStore::new());
    let store = Store::open_in_memory(KEY).expect("open store");
    let ctx = EngineContext::with_store(
        store.clone(),
        dir.to_path_buf(),
        secrets,
        Arc::new(HookedFactory {
            hooks: hooks.clone(),
        }),
    );
    Harness {
        engine: AppEngine::new(ctx.clone()),
        ctx,
        store,
    }
}

/// Fails the test when the future does not complete in time.
async fn within<F: Future>(what: &str, future: F) -> F::Output {
    match tokio::time::timeout(WAIT, future).await {
        Ok(value) => value,
        Err(_) => panic!("timed out waiting for {what}"),
    }
}

/// Waits for one account's connection status event.
async fn wait_for_status(
    events: &mut tokio::sync::broadcast::Receiver<EngineEvent>,
    account_id: &str,
    wanted: ConnectionStatus,
) {
    within("the connection status report", async {
        loop {
            if let EngineEvent::ConnectionStatus {
                account_id: id,
                status,
            } = events.recv().await.expect("events")
                && id.0 == account_id
                && status == wanted
            {
                return;
            }
        }
    })
    .await;
}

/// Emits `state`, then a chat upsert on the same channel, and waits until that chat is stored.
///
/// The stored row proves the actor applied the connection report that preceded it, so a status
/// assertion after this can never race the actor.
async fn emit_connection_then_chat(
    h: &Harness,
    connector: &Arc<FakeConnector>,
    account_id: &str,
    state: ConnectionState,
    remote_chat_id: &str,
) {
    connector
        .emit_event(ConnectorEvent::Connection { state })
        .await
        .expect("emit the connection report");
    connector
        .emit_event(ConnectorEvent::ChatUpserted {
            chat: RemoteChat {
                stickers_as_photos: false,
                remote_chat_id: remote_chat_id.to_string(),
                kind: alloy_connector::ChatKind::Direct,
                title: remote_chat_id.to_string(),
                avatar: None,
                last_activity_at: 1_000,
                unread_count: 0,
                is_pinned: false,
                pin_order: None,
                is_archived: false,
                is_muted: false,
                parent_remote_chat_id: None,
                is_forum: false,
            },
        })
        .await
        .expect("emit a chat behind the connection report");
    within("the actor to apply the connection report", async {
        loop {
            if h.store
                .find_chat(account_id, remote_chat_id)
                .await
                .expect("find chat")
                .is_some()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_logout_racing_a_slow_restore_leaves_no_runtime_behind() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gate = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    *hooks.restore_gate.lock().unwrap() = Some(gate.clone());
    hooks
        .slow_accounts
        .lock()
        .unwrap()
        .insert(record.account_id.clone());

    let start = {
        let ctx = h.ctx.clone();
        let record = record.clone();
        tokio::spawn(async move { start_stored_account(&ctx, record).await })
    };
    within("the restore to begin", hooks.restore_entered.notified()).await;

    let logout = {
        let account_id = AccountId(record.account_id.clone());
        let ctx = h.ctx.clone();
        tokio::spawn(async move {
            AppEngine::new(ctx)
                .handle(EngineCommand::Logout { account_id })
                .await
        })
    };
    // Give the logout time to reach the account's lifecycle lock, then let the restore finish.
    tokio::time::sleep(Duration::from_millis(50)).await;
    gate.notify_waiters();

    within("the restore to return", start)
        .await
        .expect("the restore task did not panic")
        .expect("the restore succeeded before the logout deleted the row");
    within("the logout", logout)
        .await
        .expect("the logout task did not panic")
        .expect("logout");

    assert!(
        h.ctx.accounts.get(&record.account_id).await.is_none(),
        "the account must not be left running after its logout"
    );
    assert!(
        h.store
            .get_account(&record.account_id)
            .await
            .expect("read account")
            .is_none(),
        "the account row must stay deleted"
    );
}

#[tokio::test]
async fn a_start_never_resurrects_an_account_deleted_while_it_waited() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    // The row disappears while a caller still holds the record it was started from.
    h.store
        .delete_account(&record.account_id)
        .await
        .expect("delete account");

    let result = start_stored_account(&h.ctx, record.clone()).await;

    assert!(result.is_err(), "a deleted account cannot be started");
    assert_eq!(
        hooks.created.load(Ordering::SeqCst),
        0,
        "no connector must be built for a row that no longer exists"
    );
    assert!(
        h.ctx.accounts.get(&record.account_id).await.is_none(),
        "a deleted account must not be inserted back as a zombie runtime"
    );
}

#[tokio::test]
async fn stopping_an_account_waits_for_its_tasks_to_end() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gate = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    *hooks.send_gate.lock().unwrap() = Some(gate.clone());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    let chat_id = h
        .store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: record.account_id.clone(),
            remote_chat_id: "remote-chat-1".to_string(),
            kind: ChatKind::Direct,
            title: Some("Chat".to_string()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(1_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("upsert chat");
    h.store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: None,
            remote_msg_id: None,
            txn_id: Some("txn-blocked".to_string()),
            sender_remote_id: FAKE_USER_ID.to_string(),
            is_own: true,
            sent_at: 1_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("hello".to_string()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: Some(SendState::Queued),
            extra: None,
        })
        .await
        .expect("insert message");
    h.store
        .enqueue_outbox(NewOutboxItem {
            txn_id: Some("txn-blocked".to_string()),
            account_id: record.account_id.clone(),
            chat_id: chat_id.clone(),
            op: OutboxOp::Send,
            payload: json!({ "body": "hello" }),
            next_attempt_at: 0,
            created_at: 0,
        })
        .await
        .expect("enqueue");

    start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    within("the outbox send to start", hooks.send_entered.notified()).await;

    let removed = h.ctx.accounts.remove(&record.account_id).await;
    assert!(removed.is_some(), "the runtime is removed");
    assert!(
        hooks.send_dropped.load(Ordering::SeqCst),
        "stopping the account must wait until its blocked send has really been dropped"
    );
    assert_eq!(
        h.store
            .pending_outbox_for_chat(&chat_id)
            .await
            .expect("pending queue")
            .iter()
            .map(|item| item.state)
            .collect::<Vec<_>>(),
        vec![OutboxState::InFlight],
        "the stopped account's own row is left for the restart-time recovery"
    );
}

#[tokio::test]
async fn stopping_an_account_waits_for_its_startup_sync_to_end() {
    // The startup sync is a task of its own: stopping the account must end it, not just stop
    // watching it, or a removed account keeps writing rows into a store that is about to delete
    // them (ENG-9 residual).
    let dir = tempfile::tempdir().expect("tempdir");
    let gate = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    *hooks.list_chats_gate.lock().unwrap() = Some(gate.clone());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;

    start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    within(
        "the startup sync to begin",
        hooks.list_chats_entered.notified(),
    )
    .await;

    let removed = h.ctx.accounts.remove(&record.account_id).await;

    assert!(removed.is_some(), "the runtime is removed");
    assert!(
        hooks.list_chats_dropped.load(Ordering::SeqCst),
        "stopping the account must wait until its startup sync has really been dropped"
    );
    gate.notify_waiters();
}

/// Records every tracing event so the test can prove a panic reached the logs.
#[derive(Default)]
struct LogCapture {
    events: Mutex<Vec<(Level, String)>>,
}

impl LogCapture {
    fn snapshot(&self) -> Vec<(Level, String)> {
        self.events.lock().expect("log capture lock").clone()
    }
}

#[derive(Default)]
struct RenderedFields(String);

impl Visit for RenderedFields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        let _ = write!(self.0, "{}={value:?}", field.name());
    }
}

impl Subscriber for LogCapture {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = RenderedFields::default();
        event.record(&mut fields);
        self.events
            .lock()
            .expect("log capture lock")
            .push((*event.metadata().level(), fields.0));
    }
}

#[tokio::test]
async fn a_panicking_task_is_logged_and_reports_the_account_disconnected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    let runtime = start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    runtime.set_connection_status(ConnectionStatus::Connected);

    let capture = Arc::new(LogCapture::default());
    let _guard = tracing::subscriber::set_default(capture.clone());
    runtime.spawn_test_task(&h.ctx, "actor", async {
        panic!("the actor was poisoned");
    });
    // Keep the subscriber installed until the supervisor has logged the panic.
    let mut events = h.engine.sink().subscribe();
    wait_for_status(
        &mut events,
        &record.account_id,
        ConnectionStatus::Disconnected,
    )
    .await;
    drop(_guard);

    assert_eq!(
        runtime.connection_status(),
        Some(ConnectionStatus::Disconnected),
        "the account must stop reporting itself connected"
    );
    let snapshot = capture.snapshot();
    let errors: Vec<&str> = snapshot
        .iter()
        .filter(|(level, _)| *level == Level::ERROR)
        .map(|(_, fields)| fields.as_str())
        .filter(|fields| fields.contains("panicked") && fields.contains("the actor was poisoned"))
        .collect();
    assert!(
        !errors.is_empty(),
        "the panic must reach the debug log; got {:?}",
        capture.snapshot()
    );
}

/// REC-1: a supervised worker that panics leaves its runtime unusable in place — a dead outbox
/// worker strands the send it claimed, and a dead actor closes the event channel. Reconnect used to
/// restart the connector into that dead runtime and report success; it must replace it instead.
#[tokio::test]
async fn a_failed_worker_is_replaced_so_a_reconnect_resumes_the_claimed_send() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    let runtime = start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    runtime.set_connection_status(ConnectionStatus::Connected);
    within("the first sync", runtime.wait_initial_sync()).await;
    let chat_id = h
        .store
        .find_chat(&record.account_id, FAKE_CHAT_DIRECT)
        .await
        .expect("find chat")
        .expect("the first sync imported the direct chat")
        .chat_id;
    let dead = Arc::as_ptr(&runtime);

    // One deliberate panic inside the supervised outbox worker, before its network call: the row
    // is claimed, then the worker dies with it.
    hooks.panic_send.store(true, Ordering::SeqCst);
    let mut events = h.engine.sink().subscribe();
    h.engine
        .handle(EngineCommand::SendText {
            room_id: RoomId(chat_id.clone()),
            body: "hello".to_string(),
            reply_to: None,
            txn_id: Some("txn-panic".to_string()),
        })
        .await
        .expect("enqueue the send");
    wait_for_status(
        &mut events,
        &record.account_id,
        ConnectionStatus::Disconnected,
    )
    .await;

    // A late "connected" event must not overwrite the failure, even with the actor still live.
    let stale_connector = hooks
        .last
        .lock()
        .unwrap()
        .clone()
        .expect("a connector was built");
    emit_connection_then_chat(
        &h,
        &stale_connector,
        &record.account_id,
        ConnectionState::Online,
        "late-chat",
    )
    .await;
    assert_eq!(
        runtime.connection_status(),
        Some(ConnectionStatus::Disconnected),
        "a late online event must not overwrite the failure"
    );

    assert_eq!(
        h.store
            .pending_outbox_for_chat(&chat_id)
            .await
            .expect("queue")
            .len(),
        1,
        "the send is claimed by the worker that died, and unfinished"
    );
    // The dead runtime stays registered (nothing respawns it) but is marked, so a reconnect knows
    // it must be replaced instead of restarted in place.
    let stale = h
        .ctx
        .accounts
        .get(&record.account_id)
        .await
        .expect("the failed runtime is still registered until something replaces it");
    assert!(
        stale.has_failed(),
        "a runtime whose worker ended must be marked as failed"
    );
    assert!(
        Arc::ptr_eq(&stale, &runtime),
        "sanity: the registry entry is the runtime that failed"
    );

    within(
        "the reconnect",
        AppEngine::new(h.ctx.clone()).handle(EngineCommand::ReconnectAccount {
            account_id: AccountId(record.account_id.clone()),
        }),
    )
    .await
    .expect("reconnect");

    let fresh = h
        .ctx
        .accounts
        .get(&record.account_id)
        .await
        .expect("a runtime is registered after the reconnect");
    assert!(
        !std::ptr::eq(Arc::as_ptr(&fresh), dead),
        "the reconnect must build a new runtime instead of reusing the dead one"
    );
    assert!(!fresh.has_failed(), "the replacement runtime is healthy");

    // The row the dead worker claimed resumes on the replacement outbox, exactly once.
    within("the claimed send to resume", async {
        loop {
            if h.store
                .pending_outbox_for_chat(&chat_id)
                .await
                .expect("queue")
                .is_empty()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let replacement = hooks
        .last
        .lock()
        .unwrap()
        .clone()
        .expect("the replacement connector");
    let sent = replacement.sent_messages().await;
    assert_eq!(sent.len(), 1, "the claimed row is sent exactly once");
    assert_eq!(sent[0].body.as_deref(), Some("hello"));
}

/// REC-2: `wait_initial_sync` and shutdown shared one `take()`-able slot, so a login waiting for
/// its first sync could consume it and a logout then deleted the account while that sync was
/// still paging chats into the store.
#[tokio::test]
async fn a_logout_waits_for_a_startup_sync_a_login_waits_on() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gate = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    *hooks.list_chats_gate.lock().unwrap() = Some(gate.clone());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;

    let runtime = start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    within(
        "the startup sync to begin",
        hooks.list_chats_entered.notified(),
    )
    .await;

    // `complete_login` waits for the first sync through `wait_initial_sync`. One biased poll proves
    // the waiter is pending against the never-released gate while the ready branch ends the probe;
    // the same future stays alive, so only the logout aborting the sync can end it.
    let mut waiter = Box::pin(runtime.wait_initial_sync());
    tokio::select! {
        biased;
        () = &mut waiter => panic!("the sync wait ended while the startup sync is still gated"),
        () = std::future::ready(()) => {}
    }

    let logout = {
        let ctx = h.ctx.clone();
        let account_id = AccountId(record.account_id.clone());
        tokio::spawn(async move {
            AppEngine::new(ctx)
                .handle(EngineCommand::Logout { account_id })
                .await
        })
    };
    within("the logout", logout)
        .await
        .expect("logout task")
        .expect("logout");
    within("the login's sync wait", waiter).await;

    assert!(
        hooks.list_chats_dropped.load(Ordering::SeqCst),
        "the startup sync must be gone once the account is"
    );
    assert!(
        h.store
            .get_account(&record.account_id)
            .await
            .expect("read account")
            .is_none(),
        "the account row is deleted"
    );
}

/// A `NeedsRelogin` report is terminal for its runtime: a later `Online` from the same connector
/// must not put the account back to connected, and the replay agrees.
#[tokio::test]
async fn a_late_online_cannot_overwrite_needs_relogin() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    let runtime = start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    within("the first sync", runtime.wait_initial_sync()).await;
    let connector = hooks
        .last
        .lock()
        .unwrap()
        .clone()
        .expect("a connector was built");

    let mut events = h.engine.sink().subscribe();
    connector
        .emit_event(ConnectorEvent::Connection {
            state: ConnectionState::NeedsRelogin,
        })
        .await
        .expect("emit NeedsRelogin");
    wait_for_status(
        &mut events,
        &record.account_id,
        ConnectionStatus::Terminated,
    )
    .await;
    within("the stored account state", async {
        loop {
            let state = h
                .store
                .get_account(&record.account_id)
                .await
                .expect("get account")
                .expect("account exists")
                .state;
            if state == StoreAccountState::NeedsRelogin {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;

    // A late Online must not overwrite the terminal report, whichever order the actor sees them.
    emit_connection_then_chat(
        &h,
        &connector,
        &record.account_id,
        ConnectionState::Online,
        "after-terminated",
    )
    .await;

    assert_eq!(
        runtime.connection_status(),
        Some(ConnectionStatus::Terminated),
        "a late Online must not overwrite NeedsRelogin"
    );
    assert_eq!(
        h.ctx.accounts.connection_status(&record.account_id).await,
        Some(ConnectionStatus::Terminated),
        "the replayed status stays terminated"
    );
    assert!(
        h.ctx
            .accounts
            .connection_status_events()
            .await
            .iter()
            .any(|event| matches!(
                event,
                EngineEvent::ConnectionStatus { account_id, status }
                    if account_id.0 == record.account_id
                        && *status == ConnectionStatus::Terminated
            )),
        "late subscribers replay the terminated status, not the late Online"
    );
}

/// A panicked startup sync is a failed runtime: a plain reconnect never re-runs a sync, so the
/// reconnect must replace the runtime and start a fresh sync.
#[tokio::test]
async fn a_panicked_startup_sync_is_replaced_by_a_reconnect() {
    let dir = tempfile::tempdir().expect("tempdir");
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    hooks.panic_list_chats.store(true, Ordering::SeqCst);

    let mut events = h.engine.sink().subscribe();
    let runtime = start_stored_account(&h.ctx, record.clone())
        .await
        .expect("start the account");
    wait_for_status(
        &mut events,
        &record.account_id,
        ConnectionStatus::Disconnected,
    )
    .await;
    assert!(
        runtime.has_failed(),
        "a panicked startup sync leaves the runtime unusable in place"
    );

    within(
        "the reconnect",
        AppEngine::new(h.ctx.clone()).handle(EngineCommand::ReconnectAccount {
            account_id: AccountId(record.account_id.clone()),
        }),
    )
    .await
    .expect("reconnect");
    let fresh = h
        .ctx
        .accounts
        .get(&record.account_id)
        .await
        .expect("a runtime is registered after the reconnect");
    assert!(
        !Arc::ptr_eq(&fresh, &runtime),
        "the panicked sync's runtime is replaced, so its sync runs again"
    );
    assert!(!fresh.has_failed());
    assert_eq!(
        hooks.created.load(Ordering::SeqCst),
        2,
        "the replacement builds one new connector"
    );
}

/// Shutdown must be final: a restore pass still blocked inside a connector must not insert its
/// runtime after `stop` returned.
#[tokio::test]
async fn stop_racing_a_gated_startup_leaves_no_runtime_behind() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gate = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let record = seed_account(&h.store).await;
    *hooks.restore_gate.lock().unwrap() = Some(gate.clone());
    hooks
        .slow_accounts
        .lock()
        .unwrap()
        .insert(record.account_id.clone());

    let start = {
        let engine = AppEngine::new(h.ctx.clone());
        tokio::spawn(async move { engine.start().await })
    };
    within(
        "the slow restore to begin",
        hooks.restore_entered.notified(),
    )
    .await;
    let stop = {
        let engine = AppEngine::new(h.ctx.clone());
        tokio::spawn(async move { engine.stop().await })
    };
    // Let the stop reach the restore gate (or finish early, which is the defect).
    tokio::time::sleep(Duration::from_millis(50)).await;
    gate.notify_waiters();
    within("the start pass", start)
        .await
        .expect("the start task did not panic")
        .expect("start");
    within("the stop", stop)
        .await
        .expect("the stop task did not panic");

    assert!(
        h.ctx.accounts.get(&record.account_id).await.is_none(),
        "stop returned before a concurrent restore pass finished, so the account reopened"
    );
}

#[tokio::test]
async fn one_slow_account_does_not_delay_another_accounts_start() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gate = Arc::new(Notify::new());
    let hooks = Arc::new(Hooks::default());
    let h = harness(dir.path(), hooks.clone());
    let first = seed_account(&h.store).await;
    let second = seed_named_account(&h.store, "second-user").await;
    *hooks.restore_gate.lock().unwrap() = Some(gate.clone());
    hooks
        .slow_accounts
        .lock()
        .unwrap()
        .insert(first.account_id.clone());

    let start = {
        let ctx = h.ctx.clone();
        tokio::spawn(async move { AppEngine::new(ctx).start().await })
    };
    within(
        "the slow restore to begin",
        hooks.restore_entered.notified(),
    )
    .await;

    // The second account must be connected while the first is still restoring.
    let mut second_running = None;
    let deadline = tokio::time::Instant::now() + WAIT;
    while tokio::time::Instant::now() < deadline {
        if let Some(runtime) = h.ctx.accounts.get(&second.account_id).await {
            second_running = Some(runtime);
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let second_running = second_running.unwrap_or_else(|| {
        panic!("the second account was starved behind the first account's restore")
    });
    within(
        "the second account to serve its first sync",
        second_running.wait_initial_sync(),
    )
    .await;
    assert!(
        h.ctx.accounts.get(&first.account_id).await.is_none(),
        "the first account is still blocked in its restore"
    );

    gate.notify_waiters();
    within("the restore pass", start)
        .await
        .expect("the start task did not panic")
        .expect("start");
    assert!(
        h.ctx.accounts.get(&first.account_id).await.is_some(),
        "the first account connects once its restore returns"
    );
}
