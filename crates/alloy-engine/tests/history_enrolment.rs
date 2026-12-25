//! Enrolling this device in the account's encrypted history archive.
//!
//! The PIN is a one-shot secret: the engine hands it to the connector, stores nothing that
//! contains it and logs nothing that contains it. The expected shortfalls are typed outcomes, not
//! command failures, and none of them is a warning.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_connector::fake::{
    FAKE_CHAT_CHANNEL, FAKE_CHAT_DIRECT, FAKE_CHAT_FORUM, FAKE_CHAT_GROUP, FAKE_CODE,
    FAKE_TOPIC_GENERAL, FAKE_TOPIC_RELEASE_NOTES, FakeConnector,
};
use alloy_connector::{
    BackfillAnchor, Capabilities, Connector, ConnectorError, ConnectorEvent, HistoryCapabilities,
    HistoryEnrolment, LoginInput, LoginStep, MediaRef, MessageKind as ConnectorMessageKind,
    Network, OutgoingMessage, Page, RemoteChat, RemoteMember, RemoteMessage, RemoteUser, SendAck,
    SessionBlob,
};
use alloy_engine::accounts::start_with_connector;
use alloy_engine::factory::ConnectorFactory;
use alloy_engine::{AppEngine, Engine, EngineContext};
use alloy_protocol::{
    AccountId, EngineCommand, EngineResponse, HistoryEnrolmentOutcome, HistoryPin, NetworkInfoDto,
    TimelineItemContent,
};
use alloy_storage::InMemorySecretStore;
use alloy_store::{
    AccountRecord, AccountState, ChatKind, ChatUpsert, MessageKind, Network as StoreNetwork,
    NewAccount, NewMedia, NewMessage, Store,
};
use tempfile::TempDir;
use tokio::sync::mpsc::Sender;
use tracing::field::{Field, Visit};
use tracing::span;
use tracing::{Event, Level, Metadata, Subscriber};

const KEY: [u8; 32] = [7; 32];
const PIN: &str = "481516";

/// Records the level and rendered fields of every event dispatched to it.
#[derive(Default)]
struct LogCapture {
    events: Mutex<Vec<(Level, String)>>,
}

impl LogCapture {
    fn new() -> Self {
        Self::default()
    }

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

    fn new_span(&self, _span: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

    fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = RenderedFields::default();
        event.record(&mut fields);
        self.events
            .lock()
            .expect("log capture lock")
            .push((*event.metadata().level(), fields.0));
    }

    fn enter(&self, _span: &span::Id) {}

    fn exit(&self, _span: &span::Id) {}
}

/// The factory seam these tests do not use: the account is started directly with a connector.
struct UnusedFactory;

#[async_trait::async_trait]
impl ConnectorFactory for UnusedFactory {
    async fn networks(&self) -> Vec<NetworkInfoDto> {
        Vec::new()
    }

    async fn create(
        &self,
        _network: alloy_protocol::Network,
        _account_dir: PathBuf,
    ) -> Result<Arc<dyn Connector>, ConnectorError> {
        Err(ConnectorError::NotSupported {
            feature: "test factory".to_string(),
        })
    }
}

/// Pages served for one chat, keyed by the `before` anchor each one answers.
type ScriptedPages = HashMap<String, HashMap<Option<String>, Page<RemoteMessage>>>;

/// A connector that predates the archive method: every required call is delegated, but
/// `enrol_history` is left to the trait's default body, which answers `NotSupported`. It can also
/// refuse `backfill` with a chosen error, so paging's honest reason can be exercised.
struct OlderConnector {
    inner: Arc<FakeConnector>,
    backfill_error: Mutex<Option<ConnectorError>>,
    /// Every `before` anchor `backfill` was handed, in call order: `None` is an unanchored ask
    /// for the chat's newest page.
    backfill_anchors: Mutex<Vec<Option<String>>>,
    /// Every remote chat id `backfill` was handed, in call order.
    backfill_chats: Mutex<Vec<String>>,
    /// Pages served for one chat instead of the fake's, keyed by the `before` anchor they answer:
    /// `None` is the newest page, then each page's `next_cursor` names the next one.
    scripted_pages: Mutex<ScriptedPages>,
    /// Whether `enrol_history` reaches the fake (a current connector) or keeps the trait's default
    /// `NotSupported` (a connector that predates the archive).
    supports_enrolment: bool,
}

impl OlderConnector {
    fn new(inner: Arc<FakeConnector>) -> Self {
        Self::with_enrolment(inner, false)
    }

    /// A connector that can also enrol in the archive, for tests that need the repair to run after
    /// the PIN is accepted.
    fn with_enrolment(inner: Arc<FakeConnector>, supports_enrolment: bool) -> Self {
        Self {
            inner,
            backfill_error: Mutex::new(None),
            backfill_anchors: Mutex::new(Vec::new()),
            backfill_chats: Mutex::new(Vec::new()),
            scripted_pages: Mutex::new(HashMap::new()),
            supports_enrolment,
        }
    }

    /// Serves `pages` for one chat, newest first and linked by their own `next_cursor`s, instead of
    /// the fake's history.
    fn script_pages(&self, remote_chat_id: &str, pages: Vec<Page<RemoteMessage>>) {
        let mut by_anchor = HashMap::new();
        let mut anchor: Option<String> = None;
        for page in pages {
            let next = page.next_cursor.clone();
            by_anchor.insert(anchor, page);
            anchor = next;
        }
        self.scripted_pages
            .lock()
            .expect("scripted pages lock")
            .insert(remote_chat_id.to_string(), by_anchor);
    }

    /// Takes the remote chat ids of every call made so far.
    fn take_backfill_chats(&self) -> Vec<String> {
        std::mem::take(&mut *self.backfill_chats.lock().expect("backfill lock"))
    }

    /// Refuses backfills from here on.
    fn refuse_backfill(&self, error: ConnectorError) {
        *self.backfill_error.lock().expect("backfill lock") = Some(error);
    }

    /// Lets backfills through again.
    fn allow_backfill(&self) {
        *self.backfill_error.lock().expect("backfill lock") = None;
    }

    /// Takes the anchors of every call made so far.
    fn take_backfill_anchors(&self) -> Vec<Option<String>> {
        std::mem::take(&mut *self.backfill_anchors.lock().expect("backfill lock"))
    }
}

#[async_trait::async_trait]
impl Connector for OlderConnector {
    fn network(&self) -> Network {
        Connector::network(self.inner.as_ref())
    }

    fn capabilities(&self) -> Capabilities {
        Connector::capabilities(self.inner.as_ref())
    }

    async fn begin_login(&self) -> LoginStep {
        self.inner.begin_login().await
    }

    async fn submit_login(&self, input: LoginInput) -> LoginStep {
        self.inner.submit_login(input).await
    }

    async fn restore(&self, session: SessionBlob) -> Result<RemoteUser, ConnectorError> {
        self.inner.restore(session).await
    }

    async fn enrol_history(
        &self,
        pin: alloy_connector::HistoryPin,
    ) -> Result<HistoryEnrolment, ConnectorError> {
        if self.supports_enrolment {
            self.inner.enrol_history(pin).await
        } else {
            Err(ConnectorError::NotSupported {
                feature: "history_pin".to_string(),
            })
        }
    }

    async fn start(&self, events: Sender<ConnectorEvent>) -> Result<(), ConnectorError> {
        self.inner.start(events).await
    }

    async fn stop(&self) -> Result<(), ConnectorError> {
        self.inner.stop().await
    }

    async fn list_chats(
        &self,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<Page<RemoteChat>, ConnectorError> {
        self.inner.list_chats(cursor, limit).await
    }

    async fn list_members(
        &self,
        remote_chat_id: &str,
    ) -> Result<Vec<RemoteMember>, ConnectorError> {
        self.inner.list_members(remote_chat_id).await
    }

    async fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<BackfillAnchor>,
        limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        self.backfill_anchors
            .lock()
            .expect("backfill lock")
            .push(before.as_ref().map(|a| a.remote_msg_id.clone()));
        self.backfill_chats
            .lock()
            .expect("backfill lock")
            .push(remote_chat_id.to_string());
        if let Some(error) = self.backfill_error.lock().expect("backfill lock").clone() {
            return Err(error);
        }
        let scripted = {
            let pages = self.scripted_pages.lock().expect("scripted pages lock");
            pages.get(remote_chat_id).map(|by_anchor| {
                by_anchor
                    .get(&before.as_ref().map(|a| a.remote_msg_id.clone()))
                    .cloned()
                    .unwrap_or(Page {
                        items: Vec::new(),
                        next_cursor: None,
                    })
            })
        };
        if let Some(page) = scripted {
            return Ok(page);
        }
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

    async fn fetch_media(&self, media: &MediaRef, dest_path: &Path) -> Result<u64, ConnectorError> {
        self.inner.fetch_media(media, dest_path).await
    }

    async fn logout(&self) -> Result<(), ConnectorError> {
        self.inner.logout().await
    }
}

/// A fake connector with a finished login, so `list_chats` is allowed.
async fn logged_in_fake() -> Arc<FakeConnector> {
    let fake = Arc::new(FakeConnector::new());
    assert!(matches!(fake.begin_login().await, LoginStep::PhoneNumber));
    let step = fake
        .submit_login(LoginInput::PhoneNumber {
            phone: "+15550100".to_string(),
        })
        .await;
    assert!(matches!(step, LoginStep::Code { .. }));
    let step = fake
        .submit_login(LoginInput::Code {
            code: FAKE_CODE.to_string(),
        })
        .await;
    assert!(matches!(step, LoginStep::Done { .. }), "{step:?}");
    fake
}

struct Harness {
    engine: AppEngine,
    ctx: EngineContext,
    store: Store,
    dir: TempDir,
    account_id: AccountId,
}

/// Starts one account on a file-backed store so the test can inspect what was written.
async fn harness(connector: Arc<dyn Connector>, history: HistoryCapabilities) -> Harness {
    harness_on(StoreNetwork::Fake, connector, history).await
}

/// A fresh file-backed store and engine context for one account, before any connector runs.
///
/// The account already exists, so a test can seed chats and media that must be present when the
/// startup sync finishes (the archive media repair runs at its end).
async fn seeded_account(network: StoreNetwork) -> (TempDir, Store, EngineContext, AccountRecord) {
    let dir = TempDir::new().expect("temp dir");
    let store = Store::open(dir.path().join("alloy.db"), KEY).expect("open the store");
    let record: AccountRecord = store
        .insert_account(NewAccount {
            account_id: None,
            network,
            remote_user_id: Some("fake-self".to_string()),
            display_name: Some("Test".to_string()),
            state: AccountState::Active,
        })
        .await
        .expect("store the account");
    let ctx = EngineContext::with_store(
        store.clone(),
        dir.path().to_path_buf(),
        Arc::new(InMemorySecretStore::new()),
        Arc::new(UnusedFactory),
    );
    (dir, store, ctx, record)
}

/// Starts the account in `seeded_account` and waits for its first sync.
async fn start_harness(
    dir: TempDir,
    store: Store,
    ctx: EngineContext,
    record: AccountRecord,
    connector: Arc<dyn Connector>,
    history: HistoryCapabilities,
) -> Harness {
    let runtime = start_with_connector(&ctx, record.clone(), connector, None, history)
        .await
        .expect("start the account");
    runtime.abort_tasks();
    Harness {
        engine: AppEngine::new(ctx.clone()),
        ctx,
        store,
        dir,
        account_id: AccountId(record.account_id),
    }
}

async fn harness_on(
    network: StoreNetwork,
    connector: Arc<dyn Connector>,
    history: HistoryCapabilities,
) -> Harness {
    let (dir, store, ctx, record) = seeded_account(network).await;
    start_harness(dir, store, ctx, record, connector, history).await
}

async fn enrol(harness: &Harness) -> HistoryEnrolmentOutcome {
    match harness
        .engine
        .handle(EngineCommand::EnrolHistory {
            account_id: harness.account_id.clone(),
            pin: HistoryPin::new(PIN),
        })
        .await
        .expect("enrol history")
    {
        EngineResponse::HistoryEnrolment { outcome } => outcome,
        other => panic!("unexpected response: {other:?}"),
    }
}

/// Every byte the store wrote, database and WAL alike.
fn store_bytes(dir: &Path) -> Vec<Vec<u8>> {
    ["alloy.db", "alloy.db-wal"]
        .iter()
        .filter_map(|name| std::fs::read(dir.join(name)).ok())
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn enrolling_calls_the_connector_once_and_stores_no_pin() {
    let capture = Arc::new(LogCapture::new());
    let _guard = tracing::subscriber::set_default(capture.clone());
    let fake = logged_in_fake().await;
    fake.set_history(true, false).await;
    let harness = harness(fake.clone(), HistoryCapabilities::default()).await;

    assert_eq!(enrol(&harness).await, HistoryEnrolmentOutcome::Enrolled);

    assert_eq!(
        fake.history_enrolment_calls().await,
        1,
        "the PIN is handed to the connector exactly once"
    );
    // Nothing was sealed as a connector secret: the enrolment lives in the sidecar's own blob.
    assert_eq!(
        harness
            .store
            .get_secret(&harness.account_id.0)
            .await
            .expect("read the secret row"),
        None,
        "enrolment must not write an account secret"
    );
    assert_eq!(
        harness
            .store
            .get_history_capabilities(&harness.account_id.0)
            .await
            .expect("read the archive flags"),
        alloy_store::HistoryCapabilities {
            pin_backup: true,
            enrolled: true,
        }
    );

    // Neither the database nor its WAL holds the PIN, and no log field does either.
    for bytes in store_bytes(harness.dir.path()) {
        assert!(
            !contains(&bytes, PIN.as_bytes()),
            "the store contains the archive PIN"
        );
    }
    let logs = capture.snapshot();
    assert!(
        !logs.iter().any(|(_, fields)| fields.contains(PIN)),
        "a log line leaked the archive PIN: {logs:?}"
    );
    assert!(
        !logs.iter().any(|(level, _)| *level == Level::WARN),
        "a successful enrolment warned: {logs:?}"
    );
}

#[tokio::test]
async fn a_rejected_pin_surfaces_the_attempts_left() {
    let fake = logged_in_fake().await;
    fake.set_history(true, false).await;
    fake.fail_history_enrolment(Some(ConnectorError::PinRejected {
        attempts_remaining: 3,
    }))
    .await;
    let harness = harness(fake, HistoryCapabilities::default()).await;

    assert_eq!(
        enrol(&harness).await,
        HistoryEnrolmentOutcome::PinRejected {
            attempts_remaining: 3
        }
    );
}

#[tokio::test]
async fn an_account_without_a_backup_is_a_capability_not_a_warning() {
    let capture = Arc::new(LogCapture::new());
    let _guard = tracing::subscriber::set_default(capture.clone());
    let fake = logged_in_fake().await;
    fake.set_history(true, false).await;
    fake.fail_history_enrolment(Some(ConnectorError::PinBackupUnavailable))
        .await;
    let harness = harness(fake, HistoryCapabilities::default()).await;

    assert_eq!(
        enrol(&harness).await,
        HistoryEnrolmentOutcome::PinBackupUnavailable
    );
    assert!(
        !capture
            .snapshot()
            .iter()
            .any(|(level, _)| *level == Level::WARN),
        "an account without an encrypted backup must not warn"
    );
    // The capability is corrected, so the UI stops offering a PIN that cannot work.
    assert_eq!(
        harness
            .store
            .get_history_capabilities(&harness.account_id.0)
            .await
            .expect("read the archive flags"),
        alloy_store::HistoryCapabilities {
            pin_backup: false,
            enrolled: false,
        }
    );
}

#[tokio::test]
async fn paging_says_an_unread_backup_is_not_enrolled_rather_than_the_start_of_the_chat() {
    let fake = logged_in_fake().await;
    let connector = Arc::new(OlderConnector::new(fake));
    // The account has a backup; this device simply has not entered its PIN yet.
    let harness = harness(
        connector.clone(),
        HistoryCapabilities {
            pin_backup: true,
            enrolled: false,
        },
    )
    .await;
    // The setup stored the chat list; the archive refuses this chat's history from here.
    connector.refuse_backfill(ConnectorError::NotSupported {
        feature: "backfill".to_string(),
    });
    let chat = harness
        .store
        .list_chats(Some(harness.account_id.0.clone()), false, 1)
        .await
        .expect("list the synced chats")
        .pop()
        .expect("a chat from the initial sync");
    let room = alloy_protocol::RoomId(chat.chat_id);
    alloy_engine::projection::subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");

    // Page until the local window is exhausted; the network answer is the reason paging stopped.
    let mut reason = None;
    for _ in 0..50 {
        match alloy_engine::projection::paginate_backwards(&harness.ctx, &room, 10)
            .await
            .expect("page history")
        {
            Some(limit) => {
                reason = Some(limit);
                break;
            }
            None => continue,
        }
    }
    assert_eq!(
        reason,
        Some(alloy_protocol::HistoryLimit::NotEnrolled),
        "a refusal from an account with an unenrolled backup must not read as the start of the chat"
    );
}

#[tokio::test]
async fn an_older_connector_answers_not_supported_without_a_protocol_break() {
    let fake = logged_in_fake().await;
    let older: Arc<dyn Connector> = Arc::new(OlderConnector::new(fake.clone()));
    let harness = harness(older, HistoryCapabilities::default()).await;

    assert_eq!(enrol(&harness).await, HistoryEnrolmentOutcome::NotSupported);
    assert_eq!(
        fake.history_enrolment_calls().await,
        0,
        "the default body never reaches an older connector"
    );
}

/// The chat the fake keeps on the network, with its history held back during setup so the store
/// has never seen a message for it.
async fn chat_with_network_only_history(harness: &Harness) -> alloy_protocol::RoomId {
    let chat = harness
        .store
        .list_chats(Some(harness.account_id.0.clone()), false, 20)
        .await
        .expect("list the synced chats")
        .into_iter()
        .find(|chat| chat.remote_chat_id == FAKE_CHAT_DIRECT)
        .expect("the direct chat from the initial sync");
    assert!(
        harness
            .store
            .page_messages(&chat.chat_id, None, 10)
            .await
            .expect("read the stored history")
            .is_empty(),
        "the setup must not have stored this chat's history"
    );
    let room = alloy_protocol::RoomId(chat.chat_id);
    alloy_engine::projection::subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");
    room
}

#[tokio::test]
async fn an_empty_chat_asks_the_network_for_its_newest_history() {
    let fake = logged_in_fake().await;
    let connector = Arc::new(OlderConnector::new(fake.clone()));
    // A start fetches no history at all, so the chat is known but empty locally.
    let harness = harness(connector.clone(), HistoryCapabilities::default()).await;
    let room = chat_with_network_only_history(&harness).await;
    connector.take_backfill_anchors();

    // The UI sends this for an empty chat too (Timeline.svelte's `loadOlder`).
    let response = harness
        .engine
        .handle(EngineCommand::PaginateBackwards {
            room_id: room.clone(),
            count: 10,
        })
        .await
        .expect("page an empty chat");
    assert_eq!(
        response,
        EngineResponse::Paginated {
            reached_start: false,
            history: None,
        },
        "an empty chat must load the network's page, not report the start of the conversation"
    );

    assert_eq!(
        connector.take_backfill_anchors(),
        vec![None],
        "the chat with nothing stored must be asked for its newest page, with no anchor"
    );

    let window = harness
        .ctx
        .timelines
        .get(&room.0)
        .await
        .expect("the open timeline");
    let bodies: Vec<String> = window
        .items
        .lock()
        .await
        .iter()
        .filter_map(|item| match &item.content {
            TimelineItemContent::TextMessage { body, .. } => Some(body.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        bodies,
        vec![
            "Are you free for a walk?",
            "The engine sketch is ready.",
            "I pushed the notes.",
            "Thanks!",
            "Talk tomorrow.",
        ],
        "the network's history must reach the open timeline"
    );

    let stored = harness
        .store
        .page_messages(&room.0, None, 10)
        .await
        .unwrap();
    let oldest = stored.iter().min_by_key(|m| m.sent_at).unwrap();
    harness
        .engine
        .handle(EngineCommand::PaginateBackwards {
            room_id: room,
            count: 10,
        })
        .await
        .expect("page past stored history");
    assert_eq!(
        fake.last_backfill_anchor().await,
        Some(BackfillAnchor {
            remote_msg_id: oldest.remote_msg_id.clone().unwrap(),
            sent_at: Some(oldest.sent_at),
        })
    );
}

#[tokio::test]
async fn an_empty_chat_refused_by_an_unenrolled_archive_is_not_its_start() {
    let fake = logged_in_fake().await;
    let connector = Arc::new(OlderConnector::new(fake));
    connector.refuse_backfill(ConnectorError::NotSupported {
        feature: "backfill".to_string(),
    });
    // The account has a backup; this device has not entered its PIN, so the archive refuses.
    let harness = harness(
        connector.clone(),
        HistoryCapabilities {
            pin_backup: true,
            enrolled: false,
        },
    )
    .await;
    let room = chat_with_network_only_history(&harness).await;
    connector.take_backfill_anchors();

    let response = harness
        .engine
        .handle(EngineCommand::PaginateBackwards {
            room_id: room,
            count: 10,
        })
        .await
        .expect("page an empty chat");
    assert_eq!(
        response,
        EngineResponse::Paginated {
            reached_start: true,
            history: Some(alloy_protocol::HistoryLimit::NotEnrolled),
        },
        "a refusal from an unenrolled backup must not read as the start of an empty chat"
    );
    assert_eq!(
        connector.take_backfill_anchors(),
        vec![None],
        "the refusal must come from a real unanchored request"
    );
}

/// The `sync_state` scope the one-shot archive media repair records completion under.
const REPAIR_SCOPE: &str = "archive_media_repair_v1";

fn archive_message(
    remote_chat_id: &str,
    remote_msg_id: &str,
    sent_at: i64,
    body: Option<&str>,
    media_ref: Option<&str>,
) -> RemoteMessage {
    RemoteMessage {
        remote_chat_id: remote_chat_id.to_string(),
        remote_msg_id: remote_msg_id.to_string(),
        txn_id: None,
        sender_remote_id: "e2ee-sender".to_string(),
        sender: None,
        is_own: false,
        sent_at,
        edited_at: None,
        kind: if media_ref.is_some() {
            ConnectorMessageKind::Image
        } else {
            ConnectorMessageKind::Text
        },
        body: body.map(str::to_owned),
        formatted: None,
        reply_to_remote_msg_id: None,
        media: media_ref.map(|remote_ref| MediaRef {
            catalogue_sticker_id: None,
            remote_ref: remote_ref.to_string(),
            mime: "image/jpeg".to_string(),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail: None,
        }),
        pinned: false,
    }
}

/// A newest page of text, then the archived message that now returns an `e2ee:` reference. The
/// affected message is on the second page, so the repair must follow the cursor to reach it.
fn archive_pages(remote_chat_id: &str, repaired: RemoteMessage) -> Vec<Page<RemoteMessage>> {
    vec![
        Page {
            items: vec![
                archive_message(remote_chat_id, "e2ee-newest", 3_000, Some("newest"), None),
                archive_message(remote_chat_id, "e2ee-middle", 2_000, Some("middle"), None),
            ],
            next_cursor: Some("e2ee-middle".to_string()),
        },
        Page {
            items: vec![repaired],
            next_cursor: None,
        },
    ]
}

/// Seeds one chat and one image message whose media carries `remote_ref`, returning
/// `(chat_id, media_id)`. `local_path` reproduces the ciphertext the pre-fix archive cached under
/// the plain URL.
async fn seed_plain_archive_message(
    store: &Store,
    account_id: &str,
    remote_chat_id: &str,
    remote_msg_id: &str,
    sent_at: i64,
    remote_ref: &str,
    local_path: Option<&str>,
) -> (String, String) {
    let chat_id = store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: account_id.to_owned(),
            remote_chat_id: remote_chat_id.to_owned(),
            kind: ChatKind::Group,
            title: None,
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(sent_at),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("seed chat");
    let media_id = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account_id.to_owned(),
            remote_ref: remote_ref.to_owned(),
            mime: Some("image/jpeg".to_owned()),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("seed media");
    if let Some(path) = local_path {
        store
            .set_media_local_path(
                &media_id,
                Some(path.to_owned()),
                Some("sha".to_owned()),
                Some(1),
            )
            .await
            .expect("cache the ciphertext");
    }
    store
        .upsert_message(NewMessage {
            chat_id: chat_id.clone(),
            message_id: None,
            remote_msg_id: Some(remote_msg_id.to_owned()),
            txn_id: None,
            sender_remote_id: "e2ee-sender".to_owned(),
            is_own: false,
            sent_at,
            edited_at: None,
            kind: MessageKind::Image,
            body: None,
            formatted: None,
            reply_to_message_id: None,
            media_id: Some(media_id.clone()),
            send_state: None,
            extra: None,
        })
        .await
        .expect("seed message");
    (chat_id, media_id)
}

/// Stores one text message in every chat the fake lists, so the startup sync has nothing to
/// backfill and a test can count exactly the calls the archive repair makes.
async fn seed_fake_chat_histories(store: &Store, account_id: &str) {
    for (remote_chat_id, sent_at) in [
        (FAKE_CHAT_DIRECT, 4_000),
        (FAKE_CHAT_GROUP, 5_000),
        (FAKE_CHAT_CHANNEL, 6_000),
        (FAKE_CHAT_FORUM, 7_000),
        (FAKE_TOPIC_GENERAL, 8_000),
        (FAKE_TOPIC_RELEASE_NOTES, 8_500),
    ] {
        let chat_id = store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: account_id.to_owned(),
                remote_chat_id: remote_chat_id.to_owned(),
                kind: ChatKind::Group,
                title: None,
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(sent_at),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("seed a fake chat");
        store
            .upsert_message(NewMessage {
                chat_id,
                message_id: None,
                remote_msg_id: Some(format!("stored-{remote_chat_id}")),
                txn_id: None,
                sender_remote_id: "fake-self".to_owned(),
                is_own: false,
                sent_at,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some("stored before the repair".to_owned()),
                formatted: None,
                reply_to_message_id: None,
                media_id: None,
                send_state: None,
                extra: None,
            })
            .await
            .expect("seed a stored message");
    }
}

async fn repair_marker(harness: &Harness) -> Option<String> {
    harness
        .store
        .get_sync_cursor(&harness.account_id.0, REPAIR_SCOPE)
        .await
        .expect("read the repair marker")
}

/// Waits for the background repair the enrolment handler spawns.
async fn wait_for_repair(harness: &Harness) {
    for _ in 0..300 {
        if repair_marker(harness).await.as_deref() == Some("done") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the archive media repair did not finish");
}

#[tokio::test]
async fn archive_media_repair_repoints_plain_archive_media_across_pages_once() {
    let fake = logged_in_fake().await;
    fake.set_history(true, true).await;
    let connector = Arc::new(OlderConnector::with_enrolment(fake, true));
    connector.script_pages(
        "e2ee:archive-group",
        archive_pages(
            "e2ee:archive-group",
            archive_message(
                "e2ee:archive-group",
                "e2ee-old",
                1_000,
                None,
                Some("e2ee:repaired-key"),
            ),
        ),
    );

    let (dir, store, ctx, record) = seeded_account(StoreNetwork::Messenger).await;
    let account_id = record.account_id.clone();
    let (chat_id, plain_media_id) = seed_plain_archive_message(
        &store,
        &account_id,
        "e2ee:archive-group",
        "e2ee-old",
        1_000,
        "https://cdn.example/old.enc",
        Some("/cache/old.enc"),
    )
    .await;
    // The same shape on an unencrypted chat is legitimate and must never be backfilled.
    let (plain_chat_id, plain_chat_media_id) = seed_plain_archive_message(
        &store,
        &account_id,
        "fbsess-plain",
        "plain-1",
        800,
        "https://cdn.example/plain.jpg",
        None,
    )
    .await;
    seed_fake_chat_histories(&store, &account_id).await;

    let harness = start_harness(
        dir,
        store,
        ctx,
        record,
        connector.clone(),
        HistoryCapabilities {
            pin_backup: true,
            enrolled: true,
        },
    )
    .await;

    let record = harness
        .store
        .find_message_by_remote(&chat_id, "e2ee-old")
        .await
        .expect("read the message")
        .expect("the message survived");
    let repaired_media_id = record.media_id.expect("a media message keeps a media id");
    assert_ne!(
        repaired_media_id, plain_media_id,
        "the repair must point the message at a new e2ee media row"
    );
    let repaired = harness
        .store
        .get_media(&repaired_media_id)
        .await
        .expect("read the repaired row")
        .expect("the repaired row");
    assert_eq!(repaired.remote_ref, "e2ee:repaired-key");
    assert_eq!(
        repaired.local_path, None,
        "the repaired row starts with no cached ciphertext"
    );

    let old = harness
        .store
        .get_media(&plain_media_id)
        .await
        .expect("read the old row")
        .expect("the old row is left intact");
    assert_eq!(
        old.local_path.as_deref(),
        Some("/cache/old.enc"),
        "the repair never rewrites or deletes the old row or its cache"
    );

    assert_eq!(
        repair_marker(&harness).await.as_deref(),
        Some("done"),
        "a finished pass records itself"
    );

    let calls = connector.take_backfill_chats();
    assert_eq!(
        calls,
        vec![
            "e2ee:archive-group".to_string(),
            "e2ee:archive-group".to_string()
        ],
        "only the affected chat is paged, twice: the second page holds the message to repair"
    );
    let plain_record = harness
        .store
        .find_message_by_remote(&plain_chat_id, "plain-1")
        .await
        .expect("read the plain message")
        .expect("the plain message");
    assert_eq!(
        plain_record.media_id.as_deref(),
        Some(plain_chat_media_id.as_str())
    );

    // The second startup sync must not repair again: the marker is the whole one-shot guarantee.
    let runtime = harness
        .ctx
        .accounts
        .get(&harness.account_id.0)
        .await
        .expect("the running account");
    alloy_engine::accounts::initial_sync(&harness.ctx, &runtime).await;
    let repeated = connector.take_backfill_chats();
    assert!(
        repeated.is_empty(),
        "the one-shot marker stops every backfill of a second sync: {repeated:?}"
    );
}

#[tokio::test]
async fn an_unenrolled_account_defers_the_archive_media_repair_until_enrolment() {
    let fake = logged_in_fake().await;
    fake.set_history(true, false).await;
    let connector = Arc::new(OlderConnector::with_enrolment(fake, true));
    connector.script_pages(
        "e2ee:archive-late",
        archive_pages(
            "e2ee:archive-late",
            archive_message(
                "e2ee:archive-late",
                "e2ee-late",
                1_000,
                None,
                Some("e2ee:late-key"),
            ),
        ),
    );

    let (dir, store, ctx, record) = seeded_account(StoreNetwork::Messenger).await;
    let account_id = record.account_id.clone();
    let (chat_id, plain_media_id) = seed_plain_archive_message(
        &store,
        &account_id,
        "e2ee:archive-late",
        "e2ee-late",
        1_000,
        "https://cdn.example/late.enc",
        Some("/cache/late.enc"),
    )
    .await;

    let harness = start_harness(
        dir,
        store,
        ctx,
        record,
        connector.clone(),
        HistoryCapabilities {
            pin_backup: true,
            enrolled: false,
        },
    )
    .await;

    assert_eq!(
        repair_marker(&harness).await,
        None,
        "an unenrolled device must not claim the repair finished"
    );
    let calls = connector.take_backfill_chats();
    assert!(
        !calls.iter().any(|chat| chat == "e2ee:archive-late"),
        "nothing can be read from the archive before the PIN: {calls:?}"
    );
    let still_plain = harness
        .store
        .find_message_by_remote(&chat_id, "e2ee-late")
        .await
        .expect("read the message")
        .expect("the message");
    assert_eq!(
        still_plain.media_id.as_deref(),
        Some(plain_media_id.as_str())
    );

    assert_eq!(enrol(&harness).await, HistoryEnrolmentOutcome::Enrolled);
    wait_for_repair(&harness).await;

    let repaired = harness
        .store
        .find_message_by_remote(&chat_id, "e2ee-late")
        .await
        .expect("read the message")
        .expect("the message");
    let repaired_media_id = repaired.media_id.expect("a media message keeps a media id");
    assert_ne!(repaired_media_id, plain_media_id);
    assert_eq!(
        harness
            .store
            .get_media(&repaired_media_id)
            .await
            .expect("read the repaired row")
            .expect("the repaired row")
            .remote_ref,
        "e2ee:late-key"
    );
    assert!(
        connector
            .take_backfill_chats()
            .iter()
            .any(|chat| chat == "e2ee:archive-late"),
        "enrolment runs the pass the startup sync had to skip"
    );
}

/// Seeds one Messenger account whose archive holds a chat the repair must revisit, and returns its
/// harness plus the remote chat id.
async fn flaky_archive_account(connector: Arc<OlderConnector>) -> (Harness, Arc<OlderConnector>) {
    connector.refuse_backfill(ConnectorError::Network {
        message: "connection reset".to_string(),
    });
    let (dir, store, ctx, record) = seeded_account(StoreNetwork::Messenger).await;
    let account_id = record.account_id.clone();
    seed_plain_archive_message(
        &store,
        &account_id,
        "e2ee:flaky-group",
        "e2ee-flaky",
        1_000,
        "https://cdn.example/flaky.enc",
        Some("/cache/flaky.enc"),
    )
    .await;
    let harness = start_harness(
        dir,
        store,
        ctx,
        record,
        connector.clone(),
        HistoryCapabilities {
            pin_backup: true,
            enrolled: true,
        },
    )
    .await;
    (harness, connector)
}

/// Starts the account again on the same store, the way a relaunch after a reconnect does.
async fn restart(
    harness: &Harness,
    connector: Arc<dyn Connector>,
) -> Arc<alloy_engine::accounts::AccountRuntime> {
    harness.ctx.accounts.remove(&harness.account_id.0).await;
    let record = harness
        .store
        .get_account(&harness.account_id.0)
        .await
        .expect("read the account")
        .expect("the account exists");
    start_with_connector(
        &harness.ctx,
        record,
        connector,
        None,
        HistoryCapabilities {
            pin_backup: true,
            enrolled: true,
        },
    )
    .await
    .expect("restart the account")
}

#[tokio::test]
async fn a_chat_that_keeps_failing_is_paged_a_bounded_number_of_times_across_starts() {
    let fake = logged_in_fake().await;
    fake.set_history(true, true).await;
    let (harness, connector) =
        flaky_archive_account(Arc::new(OlderConnector::with_enrolment(fake, true))).await;

    assert_eq!(
        connector.take_backfill_chats(),
        vec!["e2ee:flaky-group".to_string()],
        "the first start tries the failing chat once"
    );
    assert_eq!(
        repair_marker(&harness).await.as_deref(),
        Some("attempts:1"),
        "a pass that did not finish records the attempt it spent"
    );

    for attempt in 2..=3 {
        let runtime = restart(&harness, connector.clone()).await;
        runtime.abort_tasks();
        assert_eq!(
            connector.take_backfill_chats(),
            vec!["e2ee:flaky-group".to_string()],
            "start {attempt} still gives the failing chat its pass"
        );
        assert_eq!(
            repair_marker(&harness).await,
            Some(format!("attempts:{attempt}"))
        );
    }

    let runtime = restart(&harness, connector.clone()).await;
    runtime.abort_tasks();
    assert!(
        connector.take_backfill_chats().is_empty(),
        "past its cap the repair must not page the archive on a reconnect again"
    );
    assert_eq!(
        repair_marker(&harness).await.as_deref(),
        Some("abandoned"),
        "the abandoned marker is what stops the next start"
    );

    let runtime = restart(&harness, connector.clone()).await;
    runtime.abort_tasks();
    assert!(
        connector.take_backfill_chats().is_empty(),
        "an abandoned repair stays abandoned"
    );
}

#[tokio::test]
async fn a_successful_enrolment_gives_an_abandoned_repair_a_new_set_of_attempts() {
    let fake = logged_in_fake().await;
    fake.set_history(true, true).await;
    let (harness, connector) =
        flaky_archive_account(Arc::new(OlderConnector::with_enrolment(fake, true))).await;

    for _ in 0..3 {
        let runtime = restart(&harness, connector.clone()).await;
        runtime.abort_tasks();
    }
    assert_eq!(
        repair_marker(&harness).await.as_deref(),
        Some("abandoned"),
        "three passes spent every attempt"
    );
    connector.take_backfill_chats();

    connector.script_pages(
        "e2ee:flaky-group",
        archive_pages(
            "e2ee:flaky-group",
            archive_message(
                "e2ee:flaky-group",
                "e2ee-flaky",
                1_000,
                None,
                Some("e2ee:flaky-key"),
            ),
        ),
    );
    connector.allow_backfill();

    assert_eq!(enrol(&harness).await, HistoryEnrolmentOutcome::Enrolled);
    wait_for_repair(&harness).await;
    assert_eq!(
        repair_marker(&harness).await.as_deref(),
        Some("done"),
        "the PIN the user changed is what earns the archive another pass"
    );
    let repaired = harness
        .store
        .find_message_by_remote(
            &harness
                .store
                .list_chats(Some(harness.account_id.0.clone()), false, u32::MAX)
                .await
                .expect("list the chats")
                .iter()
                .find(|chat| chat.remote_chat_id == "e2ee:flaky-group")
                .expect("the seeded chat")
                .chat_id,
            "e2ee-flaky",
        )
        .await
        .expect("read the message")
        .expect("the message");
    let media_id = repaired.media_id.expect("a media message keeps a media id");
    assert_eq!(
        harness
            .store
            .get_media(&media_id)
            .await
            .expect("read the media row")
            .expect("the media row")
            .remote_ref,
        "e2ee:flaky-key"
    );
}
