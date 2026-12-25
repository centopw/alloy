//! What an account start asks the network for, and what it must not.
//!
//! A start (the first one, a restart after an outage, or a runtime-replacing reconnect) lists the
//! chat list and nothing else: no history is fetched for any chat, so an empty conversation costs
//! the network nothing until the user opens it. The crawl itself stops as soon as a page repeats
//! what the store already holds, and a forum's topics are re-read only when that forum moved.
//!
//! The connector here wraps the deterministic fake and serves a scripted chat list (one the test
//! can change between starts) in pages of `PAGE_CAP` chats, recording every chat-list, topic and
//! history call. A real connector may page more tightly than `limit`; only `next_cursor` decides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use alloy_connector::fake::{FAKE_CODE, FakeConnector};
use alloy_connector::{
    BackfillAnchor, Capabilities, ChatKind, Connector, ConnectorError, ConnectorEvent, LoginInput,
    LoginStep, MediaRef, MessageKind, Network as ConnectorNetwork, OutgoingMessage, Page,
    RemoteChat, RemoteMessage, RemoteUser, SendAck, SessionBlob,
};
use alloy_engine::accounts::{AccountRuntime, start_stored_account};
use alloy_engine::factory::ConnectorFactory;
use alloy_engine::projection::{paginate_backwards, subscribe_timeline};
use alloy_engine::{AppEngine, Engine, EngineContext};
use alloy_protocol::{
    Account, AccountId, EngineCommand, EngineResponse, LoginId, LoginInputDto, LoginStepDto,
    Network, NetworkInfoDto, RoomId, TimelineItemContent, TimelineItemDto,
};
use alloy_storage::InMemorySecretStore;
use alloy_store::Store;
use tempfile::TempDir;
use tokio::sync::mpsc::Sender;

const KEY: [u8; 32] = [7; 32];
/// Chats one scripted chat-list page holds, whatever `limit` the caller asks for.
const PAGE_CAP: usize = 2;

/// One call the start made on the connector.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    ListChats(Option<String>),
    Topics(String),
    Backfill(String, Option<String>),
}

/// The network's state, shared by every connector the factory builds (as a network is).
#[derive(Default)]
struct Script {
    chats: Mutex<Vec<RemoteChat>>,
    /// Messages per chat, oldest first.
    messages: Mutex<HashMap<String, Vec<RemoteMessage>>>,
    /// Topics per forum remote id.
    topics: Mutex<HashMap<String, Vec<RemoteChat>>>,
    calls: Mutex<Vec<Call>>,
}

impl Script {
    fn add_chat(&self, chat: RemoteChat) {
        let mut chats = self.chats.lock().unwrap_or_else(PoisonError::into_inner);
        match chats
            .iter_mut()
            .find(|known| known.remote_chat_id == chat.remote_chat_id)
        {
            Some(known) => *known = chat,
            None => chats.push(chat),
        }
    }

    fn add_messages(&self, remote_chat_id: &str, messages: Vec<RemoteMessage>) {
        self.messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(remote_chat_id.to_string(), messages);
    }

    fn add_topics(&self, forum_remote_id: &str, topics: Vec<RemoteChat>) {
        self.topics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(forum_remote_id.to_string(), topics);
    }

    fn take_calls(&self) -> Vec<Call> {
        std::mem::take(&mut *self.calls.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn record(&self, call: Call) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn list_chats(&self, cursor: Option<String>, limit: usize) -> Page<RemoteChat> {
        self.record(Call::ListChats(cursor.clone()));
        let mut chats = self
            .chats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        // The connector contract: newest activity first, stably.
        chats.sort_by(|a, b| {
            b.last_activity_at
                .cmp(&a.last_activity_at)
                .then_with(|| a.remote_chat_id.cmp(&b.remote_chat_id))
        });
        let offset = cursor
            .map(|cursor| cursor.parse::<usize>().expect("a numeric cursor"))
            .unwrap_or(0);
        let items: Vec<RemoteChat> = chats
            .iter()
            .skip(offset)
            .take(limit.min(PAGE_CAP))
            .cloned()
            .collect();
        let consumed = offset + items.len();
        Page {
            items,
            next_cursor: (consumed < chats.len()).then(|| consumed.to_string()),
        }
    }

    fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<String>,
        limit: usize,
    ) -> Page<RemoteMessage> {
        self.record(Call::Backfill(remote_chat_id.to_string(), before.clone()));
        let messages = self.messages.lock().unwrap_or_else(PoisonError::into_inner);
        let all = messages.get(remote_chat_id).cloned().unwrap_or_default();
        let end = match before {
            None => all.len(),
            Some(anchor) => all
                .iter()
                .position(|message| message.remote_msg_id == anchor)
                .expect("the anchor is a served message"),
        };
        let start = end.saturating_sub(limit);
        let items: Vec<RemoteMessage> = all[start..end].iter().rev().cloned().collect();
        Page {
            items,
            next_cursor: (start > 0).then(|| all[start].remote_msg_id.clone()),
        }
    }
}

/// The deterministic fake, with its chat list and history replaced by a [`Script`].
struct ScriptedConnector {
    inner: Arc<FakeConnector>,
    script: Arc<Script>,
}

#[async_trait::async_trait]
impl Connector for ScriptedConnector {
    fn network(&self) -> ConnectorNetwork {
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
        self.inner.restore(session).await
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
        Ok(self.script.list_chats(cursor, limit))
    }

    async fn list_topics(&self, remote_chat_id: &str) -> Result<Vec<RemoteChat>, ConnectorError> {
        self.script.record(Call::Topics(remote_chat_id.to_string()));
        let topics = self
            .script
            .topics
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Ok(topics.get(remote_chat_id).cloned().unwrap_or_default())
    }

    async fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<BackfillAnchor>,
        limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        Ok(self
            .script
            .backfill(remote_chat_id, before.map(|a| a.remote_msg_id), limit))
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

/// Builds a fresh [`ScriptedConnector`] per account start, all against the same [`Script`].
struct ScriptedFactory {
    script: Arc<Script>,
}

#[async_trait::async_trait]
impl ConnectorFactory for ScriptedFactory {
    async fn networks(&self) -> Vec<NetworkInfoDto> {
        vec![NetworkInfoDto {
            network: Network::Fake,
            ready: true,
            setup: None,
        }]
    }

    async fn create(
        &self,
        network: Network,
        _account_dir: PathBuf,
    ) -> Result<Arc<dyn Connector>, ConnectorError> {
        if network != Network::Fake {
            return Err(ConnectorError::NotSupported {
                feature: "scripted".to_string(),
            });
        }
        Ok(Arc::new(ScriptedConnector {
            inner: Arc::new(FakeConnector::new()),
            script: self.script.clone(),
        }))
    }
}

struct Harness {
    engine: AppEngine,
    ctx: EngineContext,
    store: Store,
    script: Arc<Script>,
    account_id: AccountId,
    _dir: TempDir,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_in_memory(KEY).expect("open store");
        let script = Arc::new(Script::default());
        let factory = Arc::new(ScriptedFactory {
            script: script.clone(),
        });
        let ctx = EngineContext::with_store(
            store.clone(),
            dir.path().to_path_buf(),
            Arc::new(InMemorySecretStore::new()),
            factory,
        );
        Self {
            engine: AppEngine::new(ctx.clone()),
            ctx,
            store,
            script,
            account_id: AccountId(String::new()),
            _dir: dir,
        }
    }

    /// Signs in through the engine, which starts the account and its first sync.
    async fn login(&mut self) {
        let account = login(&self.engine).await;
        self.account_id = account.id;
    }

    /// Replaces the running account with a fresh runtime, as a reconnect after an outage does,
    /// and returns it so a later page can run against it.
    async fn restart(&self) -> Arc<AccountRuntime> {
        let record = self
            .store
            .get_account(&self.account_id.0)
            .await
            .expect("read the account")
            .expect("the account exists");
        self.ctx.accounts.remove(&self.account_id.0).await;
        let runtime = start_stored_account(&self.ctx, record)
            .await
            .expect("restart the account");
        runtime.wait_initial_sync().await;
        runtime
    }

    async fn chat_record(&self, remote_chat_id: &str) -> alloy_store::ChatRecord {
        self.store
            .list_chats(Some(self.account_id.0.clone()), false, u32::MAX)
            .await
            .expect("list the stored chats")
            .into_iter()
            .find(|chat| chat.remote_chat_id == remote_chat_id)
            .unwrap_or_else(|| panic!("the stored chat '{remote_chat_id}'"))
    }

    async fn archived_chat_record(&self, remote_chat_id: &str) -> alloy_store::ChatRecord {
        self.store
            .list_chats(Some(self.account_id.0.clone()), true, u32::MAX)
            .await
            .expect("list the stored archived chats")
            .into_iter()
            .find(|chat| chat.remote_chat_id == remote_chat_id)
            .unwrap_or_else(|| panic!("the stored archived chat '{remote_chat_id}'"))
    }

    /// Opens a chat and pages its newest history, the request the UI sends on open.
    async fn open_and_page(&self, remote_chat_id: &str, count: usize) -> Vec<TimelineItemDto> {
        let chat = self.chat_record(remote_chat_id).await;
        let room = RoomId(chat.chat_id);
        subscribe_timeline(&self.ctx, &room)
            .await
            .expect("open the timeline");
        paginate_backwards(&self.ctx, &room, count)
            .await
            .expect("page the chat's history");
        let window = self
            .ctx
            .timelines
            .get(&room.0)
            .await
            .expect("the open timeline");
        window.items.lock().await.clone()
    }
}

async fn begin_login(engine: &AppEngine) -> (LoginId, LoginStepDto) {
    match engine
        .handle(EngineCommand::BeginLogin {
            network: Network::Fake,
        })
        .await
        .expect("begin login")
    {
        EngineResponse::LoginStep { login_id, step } => (login_id, step),
        other => panic!("unexpected response: {other:?}"),
    }
}

async fn submit_login(
    engine: &AppEngine,
    login_id: &LoginId,
    input: LoginInputDto,
) -> LoginStepDto {
    match engine
        .handle(EngineCommand::SubmitLogin {
            login_id: login_id.clone(),
            input,
        })
        .await
        .expect("submit login")
    {
        EngineResponse::LoginStep { step, .. } => step,
        other => panic!("unexpected response: {other:?}"),
    }
}

async fn login(engine: &AppEngine) -> Account {
    let (login_id, step) = begin_login(engine).await;
    assert_eq!(step, LoginStepDto::PhoneNumber);
    let step = submit_login(
        engine,
        &login_id,
        LoginInputDto::PhoneNumber {
            phone: "+15550100".to_string(),
        },
    )
    .await;
    assert!(matches!(step, LoginStepDto::Code { .. }));
    let step = submit_login(
        engine,
        &login_id,
        LoginInputDto::Code {
            code: FAKE_CODE.to_string(),
        },
    )
    .await;
    match step {
        LoginStepDto::Done { account } => account,
        other => panic!("login did not finish: {other:?}"),
    }
}

fn chat(remote_chat_id: &str, title: &str, activity: i64) -> RemoteChat {
    RemoteChat {
        stickers_as_photos: false,
        remote_chat_id: remote_chat_id.to_string(),
        kind: ChatKind::Direct,
        title: title.to_string(),
        avatar: None,
        last_activity_at: activity,
        unread_count: 0,
        is_pinned: false,
        pin_order: None,
        is_archived: false,
        is_muted: false,
        parent_remote_chat_id: None,
        is_forum: false,
    }
}

fn forum(remote_chat_id: &str, title: &str, activity: i64) -> RemoteChat {
    RemoteChat {
        is_forum: true,
        ..chat(remote_chat_id, title, activity)
    }
}

fn archived(remote_chat_id: &str, title: &str, activity: i64) -> RemoteChat {
    RemoteChat {
        is_archived: true,
        ..chat(remote_chat_id, title, activity)
    }
}

fn pinned(remote_chat_id: &str, title: &str, activity: i64, order: u32) -> RemoteChat {
    RemoteChat {
        is_pinned: true,
        pin_order: Some(order),
        ..chat(remote_chat_id, title, activity)
    }
}

fn message(remote_chat_id: &str, remote_msg_id: &str, body: &str, sent_at: i64) -> RemoteMessage {
    RemoteMessage {
        remote_chat_id: remote_chat_id.to_string(),
        remote_msg_id: remote_msg_id.to_string(),
        txn_id: None,
        sender_remote_id: "friend".to_string(),
        sender: None,
        is_own: false,
        sent_at,
        edited_at: None,
        kind: MessageKind::Text,
        body: Some(body.to_string()),
        formatted: None,
        reply_to_remote_msg_id: None,
        media: None,
        pinned: false,
    }
}

fn text_bodies(items: &[TimelineItemDto]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match &item.content {
            TimelineItemContent::TextMessage { body, .. } => Some(body.clone()),
            _ => None,
        })
        .collect()
}

fn chat_list_calls(calls: &[Call]) -> Vec<Option<String>> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::ListChats(cursor) => Some(cursor.clone()),
            _ => None,
        })
        .collect()
}

fn backfill_calls(calls: &[Call]) -> Vec<(String, Option<String>)> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Backfill(chat, before) => Some((chat.clone(), before.clone())),
            _ => None,
        })
        .collect()
}

fn topic_calls(calls: &[Call]) -> Vec<String> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Topics(chat) => Some(chat.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_start_and_a_restart_fetch_no_chat_history() {
    let mut harness = Harness::new();
    harness
        .script
        .add_chat(chat("chat-a", "Ada", 1_700_000_300_000));
    harness
        .script
        .add_chat(chat("chat-b", "Grace", 1_700_000_200_000));
    harness.script.add_messages(
        "chat-a",
        vec![
            message("chat-a", "a-1", "first", 1_700_000_100_000),
            message("chat-a", "a-2", "second", 1_700_000_200_000),
            message("chat-a", "a-3", "third", 1_700_000_300_000),
        ],
    );

    harness.login().await;
    assert!(
        backfill_calls(&harness.script.take_calls()).is_empty(),
        "an account start must not fetch any chat's history"
    );
    assert!(
        harness
            .store
            .page_messages(&harness.chat_record("chat-a").await.chat_id, None, 10)
            .await
            .expect("read the stored history")
            .is_empty(),
        "the start stored the chat but none of its messages"
    );

    let runtime = harness.restart().await;
    assert!(
        backfill_calls(&harness.script.take_calls()).is_empty(),
        "a reconnect that replaces the runtime must not fetch history either"
    );

    let items = harness.open_and_page("chat-a", 10).await;
    assert_eq!(
        text_bodies(&items),
        ["first", "second", "third"],
        "opening the chat loads its newest page"
    );
    assert_eq!(
        backfill_calls(&harness.script.take_calls()),
        [("chat-a".to_string(), None)],
        "the chat's own timeline asks for its newest page, with no anchor"
    );
    assert_eq!(
        harness
            .store
            .page_messages(&harness.chat_record("chat-a").await.chat_id, None, 10)
            .await
            .expect("read the stored history")
            .len(),
        3,
        "the page the user asked for is stored"
    );

    runtime.abort_tasks();
}

#[tokio::test]
async fn a_first_start_crawls_every_chat_list_page() {
    let mut harness = Harness::new();
    for (index, id) in ["chat-a", "chat-b", "chat-c", "chat-d", "chat-e"]
        .into_iter()
        .enumerate()
    {
        harness
            .script
            .add_chat(chat(id, id, 1_700_000_000_000 - index as i64 * 1_000));
    }

    harness.login().await;
    assert_eq!(
        chat_list_calls(&harness.script.take_calls()),
        [None, Some("2".to_string()), Some("4".to_string())],
        "the store held no chats, so every page is read"
    );
    assert!(
        harness
            .store
            .list_chats(Some(harness.account_id.0.clone()), false, u32::MAX)
            .await
            .expect("list the stored chats")
            .len()
            == 5,
        "every chat on every page is stored"
    );

    let runtime = harness.restart().await;
    assert_eq!(
        chat_list_calls(&harness.script.take_calls()),
        [None],
        "a restart reads the first page and stops there: it repeats the store"
    );
    runtime.abort_tasks();
}

#[tokio::test]
async fn restart_refreshes_titles_on_a_covered_page_without_chasing_stale_titles() {
    let mut harness = Harness::new();
    for (id, title, activity) in [
        ("e2ee:1", "username", 500),
        ("chat-b", "B", 400),
        ("e2ee:2", "username", 300),
        ("chat-d", "D", 200),
        ("chat-e", "E", 100),
    ] {
        harness.script.add_chat(chat(id, title, activity));
    }
    harness.login().await;
    harness.script.take_calls();
    harness.script.add_chat(chat("e2ee:1", "Ada", 500));
    harness.script.add_chat(chat("e2ee:2", "Grace", 300));

    let runtime = harness.restart().await;
    assert_eq!(
        chat_list_calls(&harness.script.take_calls()),
        [None],
        "a stale title beyond the covered first page does not extend the crawl"
    );
    assert_eq!(
        harness.chat_record("e2ee:1").await.title.as_deref(),
        Some("Ada")
    );
    assert_eq!(
        harness.chat_record("e2ee:2").await.title.as_deref(),
        Some("username")
    );
    runtime.abort_tasks();
}

#[tokio::test]
async fn a_chat_updated_while_the_app_was_idle_is_stored_on_the_restart() {
    let mut harness = Harness::new();
    for (index, id) in ["chat-a", "chat-b", "chat-c", "chat-d"]
        .into_iter()
        .enumerate()
    {
        harness
            .script
            .add_chat(chat(id, id, 1_700_000_000_000 - index as i64 * 1_000));
    }

    harness.login().await;
    harness.script.take_calls();

    // While the app was idle the last-ranked chat received a message and a name change, and a new
    // conversation was created: both rank ahead of everything the store holds.
    harness
        .script
        .add_chat(chat("chat-d", "Chat D reopened", 1_700_000_900_000));
    harness
        .script
        .add_chat(chat("chat-new", "Brand new", 1_700_000_800_000));

    let runtime = harness.restart().await;
    assert_eq!(
        chat_list_calls(&harness.script.take_calls()),
        [None, Some("2".to_string())],
        "the first page holds what moved; the crawl still checks the page behind it"
    );

    assert_eq!(
        harness.chat_record("chat-d").await.title.as_deref(),
        Some("Chat D reopened"),
        "a chat that moved while the app was idle is re-stored"
    );
    assert_eq!(
        harness.chat_record("chat-d").await.last_activity_at,
        Some(1_700_000_900_000)
    );
    assert_eq!(
        harness.chat_record("chat-new").await.title.as_deref(),
        Some("Brand new"),
        "a conversation created while the app was idle is stored"
    );
    runtime.abort_tasks();
}

#[tokio::test]
async fn an_archived_and_a_pinned_chat_that_moved_are_stored_on_the_restart() {
    let mut harness = Harness::new();
    harness
        .script
        .add_chat(chat("chat-a", "Ada", 1_700_000_000_000));
    harness
        .script
        .add_chat(chat("chat-b", "Grace", 1_699_999_999_000));
    harness
        .script
        .add_chat(chat("chat-c", "Edsger", 1_699_999_998_000));
    harness
        .script
        .add_chat(archived("chat-d", "Old group", 1_699_999_997_000));
    harness
        .script
        .add_chat(pinned("chat-e", "Pinned group", 1_699_999_996_000, 0));
    harness
        .script
        .add_chat(chat("chat-f", "Quiet group", 1_699_999_995_000));

    harness.login().await;
    assert_eq!(
        chat_list_calls(&harness.script.take_calls()),
        [None, Some("2".to_string()), Some("4".to_string())],
        "an empty store is crawled to the end"
    );
    assert!(harness.archived_chat_record("chat-d").await.is_archived);
    assert!(harness.chat_record("chat-e").await.is_pinned);

    // While the app was idle the archived chat and the pinned chat both received a message; their
    // neighbours did not move.
    harness
        .script
        .add_chat(archived("chat-d", "Old group reopened", 1_700_000_900_000));
    harness
        .script
        .add_chat(pinned("chat-e", "Pinned group busy", 1_700_000_800_000, 0));

    let runtime = harness.restart().await;
    assert_eq!(
        chat_list_calls(&harness.script.take_calls()),
        [None, Some("2".to_string())],
        "the first page holds both chats that moved, and the crawl stops behind them"
    );

    let archived_row = harness.archived_chat_record("chat-d").await;
    assert_eq!(
        archived_row.title.as_deref(),
        Some("Old group reopened"),
        "an archived chat that moved is re-stored"
    );
    assert_eq!(archived_row.last_activity_at, Some(1_700_000_900_000));
    assert!(
        archived_row.is_archived,
        "re-applying the row keeps it in the archive"
    );

    let pinned_row = harness.chat_record("chat-e").await;
    assert_eq!(
        pinned_row.title.as_deref(),
        Some("Pinned group busy"),
        "a pinned chat that moved is re-stored"
    );
    assert_eq!(pinned_row.last_activity_at, Some(1_700_000_800_000));
    assert!(pinned_row.is_pinned, "it keeps its pin");
    runtime.abort_tasks();
}

#[tokio::test]
async fn a_restart_re_reads_topics_only_for_a_forum_that_moved() {
    let mut harness = Harness::new();
    harness
        .script
        .add_chat(forum("forum-1", "Forum One", 1_700_000_300_000));
    harness
        .script
        .add_chat(forum("forum-2", "Forum Two", 1_700_000_200_000));
    harness.script.add_topics(
        "forum-1",
        vec![RemoteChat {
            stickers_as_photos: false,
            parent_remote_chat_id: Some("forum-1".to_string()),
            ..chat("forum-1/t1", "One: General", 1_700_000_300_000)
        }],
    );
    harness.script.add_topics(
        "forum-2",
        vec![RemoteChat {
            stickers_as_photos: false,
            parent_remote_chat_id: Some("forum-2".to_string()),
            ..chat("forum-2/t1", "Two: General", 1_700_000_200_000)
        }],
    );

    harness.login().await;
    assert_eq!(
        topic_calls(&harness.script.take_calls()),
        ["forum-1".to_string(), "forum-2".to_string()],
        "the first start reads every forum's topics"
    );
    harness.chat_record("forum-1/t1").await;
    harness.chat_record("forum-2/t1").await;

    let runtime = harness.restart().await;
    assert!(
        topic_calls(&harness.script.take_calls()).is_empty(),
        "a forum that did not move needs no topic re-read on a restart"
    );

    // Only the second forum moved.
    harness
        .script
        .add_chat(forum("forum-2", "Forum Two", 1_700_000_700_000));
    let runtime_after = harness.restart().await;
    assert_eq!(
        topic_calls(&harness.script.take_calls()),
        ["forum-2".to_string()],
        "only the forum that moved has its topics re-read"
    );
    runtime.abort_tasks();
    runtime_after.abort_tasks();
}
