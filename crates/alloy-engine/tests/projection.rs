//! Projection lifecycle: subscriptions leave no task or window behind, and an initial subscribe
//! does not drop a store change that lands while the snapshot is read.
//!
//! Every test drives the real [`subscribe_room_list`] / [`subscribe_timeline`] against an in-memory
//! store, so the assertions are about the engine's own registries and event stream, not a mock.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use alloy_connector::fake::{FAKE_CODE, FakeConnector};
use alloy_connector::{
    BackfillAnchor, Capabilities, Connector, ConnectorError, ConnectorEvent, HistoryCapabilities,
    LoginInput, LoginStep, MediaRef, MessageKind as ConnectorMessageKind,
    Network as ConnectorNetwork, OutgoingMessage, Page, RemoteChat, RemoteMessage, RemoteUser,
    SendAck, SessionBlob,
};
use alloy_engine::EngineContext;
use alloy_engine::accounts::start_with_connector;
use alloy_engine::factory::FakeConnectorFactory;
use alloy_engine::projection::{
    diff_values, paginate_backwards, subscribe_room_list, subscribe_room_list_with,
    subscribe_timeline, subscribe_timeline_with,
};
use alloy_protocol::{
    AccountId, EngineEvent, RoomId, RoomSummary, SubscriptionId, TimelineItemContent,
    TimelineItemDto, VectorDiffDto,
};
use alloy_storage::InMemorySecretStore;
use alloy_store::{
    AccountState, ChatKind, ChatUpsert, MessageKind, Network, NewAccount, NewMessage, Store,
};
use tempfile::TempDir;
use tokio::sync::mpsc::Sender;
use tokio::sync::{Notify, broadcast};

const KEY: [u8; 32] = [7; 32];
const WAIT: Duration = Duration::from_secs(10);

struct Harness {
    ctx: EngineContext,
    store: Store,
    account_id: AccountId,
    _dir: TempDir,
}

impl Harness {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_in_memory(KEY).expect("open store");
        let ctx = EngineContext::with_store(
            store.clone(),
            dir.path().to_path_buf(),
            Arc::new(InMemorySecretStore::new()),
            Arc::new(FakeConnectorFactory::new()),
        );
        let account = store
            .insert_account(NewAccount {
                account_id: None,
                network: Network::Fake,
                remote_user_id: Some("me".to_string()),
                display_name: Some("Me".to_string()),
                state: AccountState::Active,
            })
            .await
            .expect("insert account");
        Self {
            ctx,
            store,
            account_id: AccountId(account.account_id),
            _dir: dir,
        }
    }

    fn events(&self) -> broadcast::Receiver<EngineEvent> {
        self.ctx.sink.subscribe()
    }

    async fn add_chat(&self, title: &str) -> RoomId {
        let chat_id = self
            .store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: self.account_id.0.clone(),
                remote_chat_id: title.to_lowercase(),
                kind: ChatKind::Direct,
                title: Some(title.to_string()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(1_700_000_000_000),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("insert chat");
        self.ctx.bus.chats();
        RoomId(chat_id)
    }

    async fn add_message(&self, room: &RoomId, body: &str) -> alloy_store::MessageRecord {
        let message = self
            .store
            .upsert_message(NewMessage {
                chat_id: room.0.clone(),
                message_id: None,
                remote_msg_id: Some(format!("remote-{body}")),
                txn_id: None,
                sender_remote_id: "me".to_string(),
                is_own: true,
                sent_at: 1_700_000_000_000,
                edited_at: None,
                kind: MessageKind::Text,
                body: Some(body.to_string()),
                formatted: None,
                reply_to_message_id: None,
                media_id: None,
                send_state: None,
                extra: None,
            })
            .await
            .expect("insert message");
        self.ctx.bus.timeline(&room.0);
        message
    }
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
            Ok(Err(broadcast::error::RecvError::Closed)) => panic!("the event stream closed"),
            Err(_) => panic!("timed out waiting for an engine event"),
        }
    }
}

fn room_values(diff: &VectorDiffDto<RoomSummary>) -> Vec<RoomSummary> {
    match diff {
        VectorDiffDto::Reset { values } | VectorDiffDto::Append { values } => values.clone(),
        VectorDiffDto::PushFront { value } | VectorDiffDto::PushBack { value } => {
            vec![value.clone()]
        }
        VectorDiffDto::Insert { value, .. } | VectorDiffDto::Set { value, .. } => {
            vec![value.clone()]
        }
        _ => Vec::new(),
    }
}

fn timeline_values(diff: &VectorDiffDto<TimelineItemDto>) -> Vec<TimelineItemDto> {
    match diff {
        VectorDiffDto::Reset { values } | VectorDiffDto::Append { values } => values.clone(),
        VectorDiffDto::PushFront { value } | VectorDiffDto::PushBack { value } => {
            vec![value.clone()]
        }
        VectorDiffDto::Insert { value, .. } | VectorDiffDto::Set { value, .. } => {
            vec![value.clone()]
        }
        _ => Vec::new(),
    }
}

/// Waits until the registry settles at `expected`, so a task that is still winding down does not
/// make the test flaky in the other direction.
async fn wait_for_active_count(ctx: &EngineContext, expected: usize) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if ctx.subscriptions.active_count().await == expected {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the registry never reached {expected} active subscription(s)"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn resubscribing_the_room_list_keeps_one_task_and_forgets_the_old_one() {
    let harness = Harness::new().await;
    let first = subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list");
    let second = subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list again");

    assert_ne!(first, second, "a resubscribe is a new subscription id");
    wait_for_active_count(&harness.ctx, 1).await;
    assert!(
        !harness.ctx.subscriptions.is_active(&first).await,
        "the replaced subscription must not stay registered"
    );
    assert!(harness.ctx.subscriptions.is_active(&second).await);
}

#[tokio::test]
async fn closing_a_room_list_subscription_removes_its_task() {
    let harness = Harness::new().await;
    let subscription = subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list");
    assert_eq!(harness.ctx.subscriptions.active_count().await, 1);

    harness.ctx.subscriptions.cancel(&subscription).await;

    wait_for_active_count(&harness.ctx, 0).await;
}

#[tokio::test]
async fn a_finished_projection_task_removes_its_own_registry_entry() {
    let harness = Harness::new().await;
    // A task that ends by itself — the change bus closing, a panic, an abort from the runtime —
    // is what leaked one entry per reload. The guard it holds must clear the entry either way.
    let subscription = SubscriptionId("finishes-on-its-own".to_string());
    let ctx = harness.ctx.clone();
    let guard = ctx.subscriptions.guard(subscription.clone());
    let task = tokio::spawn(async move {
        let _guard = guard;
    });
    ctx.subscriptions
        .register(subscription.clone(), task.abort_handle())
        .await;
    assert!(ctx.subscriptions.is_active(&subscription).await);
    task.await.expect("the task ends cleanly");

    wait_for_active_count(&harness.ctx, 0).await;
}

/// Waits until `chat_id` has no open window, so a task that is still winding down does not fail
/// the assertion in the other direction.
async fn wait_for_no_window(ctx: &EngineContext, chat_id: &str) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while ctx.timelines.get(chat_id).await.is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the timeline window was never dropped"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn closing_a_timeline_removes_its_task_and_its_window() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    let mut events = harness.events();
    let subscription = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("subscribe the timeline");
    // The `Reset` proves the task is running before the window is asserted on.
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { diff, .. } if matches!(diff.as_ref(), VectorDiffDto::Reset { .. }))
    })
    .await;
    assert!(harness.ctx.timelines.get(&room.0).await.is_some());
    assert_eq!(harness.ctx.subscriptions.active_count().await, 1);

    harness.ctx.subscriptions.cancel(&subscription).await;
    wait_for_active_count(&harness.ctx, 0).await;
    // The aborted task's guard drops the window it owned; a newer open would keep it.
    wait_for_no_window(&harness.ctx, &room.0).await;
}

#[tokio::test]
async fn reopening_one_timeline_keeps_one_task_and_one_window() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    let first = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");
    let second = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("reopen the timeline");

    wait_for_active_count(&harness.ctx, 1).await;
    assert!(
        !harness.ctx.subscriptions.is_active(&first).await,
        "the replaced timeline must not stay registered"
    );
    let window = harness
        .ctx
        .timelines
        .get(&room.0)
        .await
        .expect("one window stays open");
    assert_eq!(window.subscription_id, second);
}

#[tokio::test]
async fn a_chat_stored_while_the_room_list_snapshot_is_read_still_arrives() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Analytical Engine").await;
    let mut events = harness.events();

    // The hook runs after the initial query and before the task's first poll: the window the
    // subscription order has to cover. Without the receiver taken first, this chat is lost until
    // some later, unrelated change.
    let ctx = harness.ctx.clone();
    let hook_room = room.0.clone();
    let hook: alloy_engine::projection::SnapshotHook = Some(Box::new(move || {
        Box::pin(async move {
            ctx.store
                .upsert_chat(ChatUpsert {
                    stickers_as_photos: false,
                    account_id: ctx
                        .store
                        .get_chat(&hook_room)
                        .await
                        .expect("read the chat")
                        .expect("the chat exists")
                        .account_id,
                    remote_chat_id: "late-arrival".to_string(),
                    kind: ChatKind::Group,
                    title: Some("Late Arrival".to_string()),
                    avatar_media_id: None,
                    last_message_id: None,
                    last_activity_at: Some(1_700_000_001_000),
                    parent_remote_chat_id: None,
                    is_forum: false,
                })
                .await
                .expect("store the late chat");
            ctx.bus.chats();
        })
    }));

    let subscription = subscribe_room_list_with(&harness.ctx, None, hook)
        .await
        .expect("subscribe the room list");

    let event = wait_for(&mut events, |event| match event {
        EngineEvent::RoomListDiff {
            subscription_id,
            diff,
        } => {
            subscription_id == &subscription
                && room_values(diff)
                    .iter()
                    .any(|summary| summary.name.as_deref() == Some("Late Arrival"))
        }
        _ => false,
    })
    .await;
    let EngineEvent::RoomListDiff { diff, .. } = event else {
        panic!("unexpected event")
    };
    assert!(
        room_values(&diff)
            .iter()
            .any(|summary| summary.name.as_deref() == Some("Late Arrival")),
        "the chat stored during the snapshot read must reach the subscriber"
    );
}

#[tokio::test]
async fn reopen_includes_the_cached_anchor_up_to_200_messages() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Reopen").await;
    let mut ids = Vec::new();
    for i in 0..205 {
        ids.push(harness.add_message(&room, &i.to_string()).await.message_id);
    }
    // All timestamps tie, so the store breaks ties by message id.
    ids.sort();
    let mut events = harness.events();
    for (anchor, start) in [(125, 125), (0, 5)] {
        let id = alloy_protocol::EventId(ids[anchor].clone());
        let sub = subscribe_timeline_with(&harness.ctx, &room, Some(id), None)
            .await
            .unwrap();
        let EngineEvent::TimelineDiff {
            subscription_id,
            diff,
            ..
        } = events.recv().await.unwrap()
        else {
            panic!("expected timeline");
        };
        assert_eq!(subscription_id, sub);
        let VectorDiffDto::Reset { values } = *diff else {
            panic!("expected reset")
        };
        assert!(matches!(
            values[0].content,
            TimelineItemContent::DayDivider { .. }
        ));
        assert_eq!(
            values[1..]
                .iter()
                .map(|row| row.internal_id.clone())
                .collect::<Vec<_>>(),
            ids[start..]
        );
        let window = harness.ctx.timelines.get(&room.0).await.unwrap();
        assert_eq!(*window.items.lock().await, values);

        // Replay the real same-day prepend, including the shared leading divider.
        let mut replay = values;
        assert_eq!(
            paginate_backwards(&harness.ctx, &room, 2).await.unwrap(),
            None
        );
        for index in 1..=2 {
            let EngineEvent::TimelineDiff { diff, .. } = events.try_recv().expect("page diff")
            else {
                panic!("expected timeline");
            };
            assert!(matches!(*diff, VectorDiffDto::Insert { index: i, .. } if i == index));
            apply_diffs(&mut replay, &[*diff]);
        }
        assert_eq!(replay[1].internal_id, ids[start - 2]);
        assert_eq!(replay[2].internal_id, ids[start - 1]);
        assert_eq!(*window.items.lock().await, replay);
    }
}

#[tokio::test]
async fn a_message_stored_while_the_timeline_snapshot_is_read_still_arrives() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    harness.add_message(&room, "before").await;
    let mut events = harness.events();

    let ctx = harness.ctx.clone();
    let hook_room = room.0.clone();
    let hook: alloy_engine::projection::SnapshotHook = Some(Box::new(move || {
        Box::pin(async move {
            ctx.store
                .upsert_message(NewMessage {
                    chat_id: hook_room.clone(),
                    message_id: None,
                    remote_msg_id: Some("remote-during-the-open".to_string()),
                    txn_id: None,
                    sender_remote_id: "me".to_string(),
                    is_own: true,
                    sent_at: 1_700_000_002_000,
                    edited_at: None,
                    kind: MessageKind::Text,
                    body: Some("during the open".to_string()),
                    formatted: None,
                    reply_to_message_id: None,
                    media_id: None,
                    send_state: None,
                    extra: None,
                })
                .await
                .expect("store the late message");
            ctx.bus.timeline(&hook_room);
        })
    }));

    let subscription = subscribe_timeline_with(&harness.ctx, &room, None, hook)
        .await
        .expect("open the timeline");

    let event = wait_for(&mut events, |event| match event {
        EngineEvent::TimelineDiff {
            subscription_id,
            diff,
            ..
        } => {
            subscription_id == &subscription
                && timeline_values(diff)
                    .iter()
                    .any(|item| match &item.content {
                        TimelineItemContent::TextMessage { body, .. } => body == "during the open",
                        _ => false,
                    })
        }
        _ => false,
    })
    .await;
    assert!(matches!(event, EngineEvent::TimelineDiff { .. }));
}

#[tokio::test]
async fn clearing_the_session_leaves_no_subscription_or_window() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    let _rooms = subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list");
    let _timeline = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");
    assert_eq!(harness.ctx.subscriptions.active_count().await, 2);

    // What a reload or a closed IPC channel must do: stop every task and forget every window.
    let windows = harness.ctx.timelines.clear().await;
    for subscription in windows {
        harness.ctx.subscriptions.cancel(&subscription).await;
    }
    harness.ctx.subscriptions.clear().await;

    wait_for_active_count(&harness.ctx, 0).await;
    assert!(harness.ctx.timelines.get(&room.0).await.is_none());
}

// === PERF-3: coalescing and the linear diff ===

#[derive(Clone, Debug, PartialEq)]
struct Row {
    id: &'static str,
    value: u32,
}

fn row(id: &'static str, value: u32) -> Row {
    Row { id, value }
}

fn apply_diffs<T: Clone + std::fmt::Debug>(current: &mut Vec<T>, diffs: &[VectorDiffDto<T>]) {
    for diff in diffs {
        match diff {
            VectorDiffDto::Reset { values } => *current = values.clone(),
            VectorDiffDto::Append { values } => current.extend(values.iter().cloned()),
            VectorDiffDto::Insert { index, value } => current.insert(*index, value.clone()),
            VectorDiffDto::Set { index, value } => current[*index] = value.clone(),
            VectorDiffDto::Remove { index } => {
                current.remove(*index);
            }
            other => panic!("unexpected diff kind: {other:?}"),
        }
    }
}

fn assert_diff_result(current: Vec<Row>, next: Vec<Row>) {
    let mut applied = current.clone();
    let diffs = diff_values(&current, next.clone(), |row: &Row| row.id.to_string());
    apply_diffs(&mut applied, &diffs);
    assert_eq!(
        applied, next,
        "diffs {diffs:?} must reproduce the next state"
    );
}

#[test]
fn diff_values_reproduces_inserts_removes_moves_and_updates() {
    // Insert in the middle.
    assert_diff_result(
        vec![row("a", 0), row("b", 0)],
        vec![row("a", 0), row("x", 0), row("b", 0)],
    );
    // Remove from the middle and the tail.
    assert_diff_result(
        vec![row("a", 0), row("b", 0), row("c", 0), row("d", 0)],
        vec![row("a", 0), row("c", 0)],
    );
    // Move the tail to the front.
    assert_diff_result(
        vec![row("a", 0), row("b", 0), row("c", 0)],
        vec![row("c", 0), row("a", 0), row("b", 0)],
    );
    // Update a value while keeping the id.
    assert_diff_result(
        vec![row("a", 1), row("b", 2)],
        vec![row("a", 9), row("b", 2)],
    );
    // Replace the whole set.
    assert_diff_result(
        vec![row("a", 0), row("b", 0)],
        vec![row("c", 0), row("d", 0)],
    );
    // Shrink to nothing and grow from nothing.
    assert_diff_result(vec![row("a", 0)], Vec::new());
    assert_diff_result(Vec::new(), vec![row("a", 0)]);
    // Longer next than current: the tail is appended.
    assert_diff_result(
        vec![row("a", 0)],
        vec![row("a", 0), row("b", 0), row("c", 0)],
    );
}

async fn wait_for_timeline_requeries(ctx: &EngineContext, expected: u64) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while ctx.counters.timeline_requeries() < expected {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the timeline never re-queried: {} < {expected}",
            ctx.counters.timeline_requeries()
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        ctx.counters.timeline_requeries(),
        expected,
        "a burst of queued changes must cost exactly one re-query"
    );
}

#[tokio::test]
async fn a_burst_of_timeline_changes_re_queries_once() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    let mut events = harness.events();
    let subscription = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, .. } if subscription_id == &subscription)
    })
    .await;
    let before = harness.ctx.counters.timeline_requeries();

    // No await in this loop: the projection task cannot run between the sends, so all eight
    // changes are queued when it wakes and must collapse into a single query.
    for _ in 0..8 {
        harness.ctx.bus.timeline(&room.0);
    }
    wait_for_timeline_requeries(&harness.ctx, before + 1).await;

    // A few more yields must not produce another query for the same burst.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(harness.ctx.counters.timeline_requeries(), before + 1);
}

// === PERF-10: a lagged receiver republishes its full state ===

#[tokio::test]
async fn a_lagged_timeline_receiver_emits_a_reset() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    harness.add_message(&room, "before").await;
    let mut events = harness.events();
    let subscription = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");
    // Consume the initial Reset so the next one can only come from the lag.
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, .. } if subscription_id == &subscription)
    })
    .await;

    // More changes than the ChangeBus capacity, sent without yielding: the projection task's
    // receiver must lag.
    for _ in 0..600 {
        harness.ctx.bus.timeline(&room.0);
    }
    let event = wait_for(&mut events, |event| match event {
        EngineEvent::TimelineDiff {
            subscription_id,
            diff,
            ..
        } => {
            subscription_id == &subscription && matches!(diff.as_ref(), VectorDiffDto::Reset { .. })
        }
        _ => false,
    })
    .await;
    let EngineEvent::TimelineDiff { diff, .. } = event else {
        panic!("unexpected event");
    };
    assert!(
        timeline_values(&diff)
            .iter()
            .any(|item| matches!(&item.content, TimelineItemContent::TextMessage { body, .. } if body == "before")),
        "the reset must carry the timeline's full current state"
    );
}

#[tokio::test]
async fn a_lagged_room_list_receiver_emits_a_reset() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    let mut events = harness.events();
    let subscription = subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list");
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::RoomListDiff { subscription_id, .. } if subscription_id == &subscription)
    })
    .await;

    for _ in 0..600 {
        harness.ctx.bus.chats();
    }
    let event = wait_for(&mut events, |event| match event {
        EngineEvent::RoomListDiff {
            subscription_id,
            diff,
        } => {
            subscription_id == &subscription && matches!(diff.as_ref(), VectorDiffDto::Reset { .. })
        }
        _ => false,
    })
    .await;
    let EngineEvent::RoomListDiff { diff, .. } = event else {
        panic!("unexpected event");
    };
    assert!(
        room_values(&diff)
            .iter()
            .any(|summary| summary.id == RoomId(room.0.clone())),
        "the reset must carry the room list's full current state"
    );
}

#[tokio::test]
async fn a_webview_lag_replays_every_open_projection() {
    let harness = Harness::new().await;
    let room = harness.add_chat("Ada Lovelace").await;
    harness.add_message(&room, "hello").await;
    let mut events = harness.events();
    let room_list = subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list");
    let timeline = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("open the timeline");
    // Drain the two initial Resets.
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::RoomListDiff { subscription_id, .. } if subscription_id == &room_list)
    })
    .await;
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, .. } if subscription_id == &timeline)
    })
    .await;

    // What `alloy_subscribe`'s forwarder does after its channel reports a lag.
    harness.ctx.resend_projections().await;

    let event = wait_for(&mut events, |event| {
        matches!(event, EngineEvent::RoomListDiff { subscription_id, diff }
            if subscription_id == &room_list && matches!(diff.as_ref(), VectorDiffDto::Reset { .. }))
    })
    .await;
    let EngineEvent::RoomListDiff { diff, .. } = event else {
        panic!("unexpected event");
    };
    assert!(room_values(&diff).iter().any(|summary| summary.id == room));

    let event = wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, diff, .. }
            if subscription_id == &timeline && matches!(diff.as_ref(), VectorDiffDto::Reset { .. }))
    })
    .await;
    let EngineEvent::TimelineDiff { diff, .. } = event else {
        panic!("unexpected event");
    };
    assert!(timeline_values(&diff).iter().any(|item| {
        matches!(&item.content, TimelineItemContent::TextMessage { body, .. } if body == "hello")
    }));
}

// === PERF-9: one message read per room-list refresh ===

#[tokio::test]
async fn a_room_list_refresh_reads_last_messages_once_for_every_chat() {
    let harness = Harness::new().await;
    for title in ["One", "Two", "Three"] {
        let room = harness.add_chat(title).await;
        let message = harness.add_message(&room, title).await;
        harness
            .store
            .update_chat_meta(&room.0, None, None, Some(message.message_id), None)
            .await
            .expect("set the last message");
    }

    subscribe_room_list(&harness.ctx, None)
        .await
        .expect("subscribe the room list");
    assert_eq!(
        harness.ctx.counters.room_list_message_reads(),
        1,
        "three chats with a last message must cost one batched read, not three"
    );
}

// === Pagination lock release & redundant requery suppression ===

struct DelayedBackfillConnector {
    inner: Arc<FakeConnector>,
    entered: Arc<Notify>,
    release: Arc<Notify>,
    pages: std::sync::Mutex<Vec<Page<RemoteMessage>>>,
}

#[async_trait::async_trait]
impl Connector for DelayedBackfillConnector {
    fn network(&self) -> ConnectorNetwork {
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

    async fn start(&self, events: Sender<ConnectorEvent>) -> Result<(), ConnectorError> {
        self.inner.start(events).await
    }

    async fn stop(&self) -> Result<(), ConnectorError> {
        self.inner.stop().await
    }

    async fn list_chats(
        &self,
        _cursor: Option<String>,
        _limit: usize,
    ) -> Result<Page<RemoteChat>, ConnectorError> {
        // Keep startup sync empty so tests control the exact chats and backfill timing.
        Ok(Page {
            items: Vec::new(),
            next_cursor: None,
        })
    }

    async fn backfill(
        &self,
        _remote_chat_id: &str,
        _before: Option<BackfillAnchor>,
        _limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        self.entered.notify_one();
        self.release.notified().await;
        let page = self
            .pages
            .lock()
            .expect("pages lock")
            .pop()
            .unwrap_or(Page {
                items: Vec::new(),
                next_cursor: None,
            });
        Ok(page)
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

fn remote_text_message(
    remote_chat_id: &str,
    remote_msg_id: &str,
    body: &str,
    sent_at: i64,
) -> RemoteMessage {
    RemoteMessage {
        remote_chat_id: remote_chat_id.to_string(),
        remote_msg_id: remote_msg_id.to_string(),
        txn_id: None,
        sender_remote_id: "me".to_string(),
        sender: None,
        is_own: true,
        sent_at,
        edited_at: None,
        kind: ConnectorMessageKind::Text,
        body: Some(body.to_string()),
        formatted: None,
        reply_to_remote_msg_id: None,
        media: None,
        pinned: false,
    }
}

fn item_summary(item: &TimelineItemDto) -> String {
    match &item.content {
        TimelineItemContent::DayDivider { timestamp_millis } => format!("day:{timestamp_millis}"),
        TimelineItemContent::TextMessage { body, .. } => format!("msg:{body}"),
        other => format!("other:{other:?}"),
    }
}

#[tokio::test]
async fn paginate_backwards_does_not_block_live_updates_or_resend_and_avoids_requery() {
    const DAY_MS: i64 = 86_400_000;
    const DAY1: i64 = 19_600 * DAY_MS;
    const DAY2: i64 = 19_601 * DAY_MS;

    let harness = Harness::new().await;
    let account = harness
        .store
        .get_account(&harness.account_id.0)
        .await
        .expect("get account")
        .expect("account exists");

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let connector: Arc<dyn Connector> = Arc::new(DelayedBackfillConnector {
        inner: logged_in_fake().await,
        entered: entered.clone(),
        release: release.clone(),
        pages: std::sync::Mutex::new(vec![Page {
            items: vec![
                remote_text_message("backfill-room", "rm-old-day2", "old-day2", DAY2 + 1_000),
                remote_text_message("backfill-room", "rm-old-day1", "old-day1", DAY1 + 5_000),
            ],
            next_cursor: None,
        }]),
    });

    let runtime = start_with_connector(
        &harness.ctx,
        account,
        connector,
        None,
        HistoryCapabilities::default(),
    )
    .await
    .expect("start account");

    let chat_id = harness
        .store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: harness.account_id.0.clone(),
            remote_chat_id: "backfill-room".to_string(),
            kind: ChatKind::Direct,
            title: Some("Backfill Room".to_string()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(DAY2 + 2_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("insert chat");
    let room = RoomId(chat_id);

    harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("rm-existing-day2".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: DAY2 + 2_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("existing-day2".to_string()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert existing message");

    let mut events = harness.events();
    let subscription = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("subscribe timeline");
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, diff, .. }
            if subscription_id == &subscription && matches!(diff.as_ref(), VectorDiffDto::Reset { .. }))
    })
    .await;

    let paginate_ctx = harness.ctx.clone();
    let paginate_room = room.clone();
    let paginate_task =
        tokio::spawn(async move { paginate_backwards(&paginate_ctx, &paginate_room, 20).await });

    // Wait until `paginate_backwards` is blocked inside `connector.backfill()`.
    tokio::time::timeout(WAIT, entered.notified())
        .await
        .expect("backfill entered");

    // 1. `resend_projections` must complete immediately while backfill is waiting.
    tokio::time::timeout(Duration::from_secs(2), harness.ctx.resend_projections())
        .await
        .expect("resend_projections must not block on backfill");
    let reset_event = wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, diff, .. }
            if subscription_id == &subscription && matches!(diff.as_ref(), VectorDiffDto::Reset { .. }))
    })
    .await;
    let EngineEvent::TimelineDiff { diff, .. } = reset_event else {
        panic!("unexpected event");
    };
    assert!(
        timeline_values(&diff)
            .iter()
            .any(|item| matches!(&item.content, TimelineItemContent::TextMessage { body, .. } if body == "existing-day2")),
        "resend_projections reset must contain the current timeline state"
    );

    // 2. Live updates must emit immediately while backfill is waiting.
    harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("rm-live-day2".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: DAY2 + 3_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("live-day2".to_string()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert live message");
    harness.ctx.bus.timeline(&room.0);

    wait_for(&mut events, |event| match event {
        EngineEvent::TimelineDiff {
            subscription_id,
            diff,
            ..
        } => {
            subscription_id == &subscription
                && timeline_values(diff).iter().any(|item| {
                    matches!(&item.content, TimelineItemContent::TextMessage { body, .. } if body == "live-day2")
                })
        }
        _ => false,
    })
    .await;

    let requeries_before_finish = harness.ctx.counters.timeline_requeries();

    // Release backfill and let `paginate_backwards` finish.
    release.notify_one();
    let result = paginate_task
        .await
        .expect("paginate task joined")
        .expect("paginate succeeded");
    assert_eq!(result, None, "older rows were prepended");

    // Yield to confirm `run_timeline` was not woken for a redundant full-window query.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        harness.ctx.counters.timeline_requeries(),
        requeries_before_finish,
        "paginate_backwards must not trigger a redundant timeline re-query"
    );

    // Verify exact merged order and day dividers (cross-day + same-day boundary dedup).
    let window = harness
        .ctx
        .timelines
        .get(&room.0)
        .await
        .expect("window still open");
    let summaries: Vec<String> = window.items.lock().await.iter().map(item_summary).collect();
    assert_eq!(
        summaries,
        vec![
            format!("day:{DAY1}"),
            "msg:old-day1".to_string(),
            format!("day:{DAY2}"),
            "msg:old-day2".to_string(),
            "msg:existing-day2".to_string(),
            "msg:live-day2".to_string(),
        ]
    );

    runtime.abort_tasks();
}

#[tokio::test]
async fn unanchored_backfill_deduplicates_live_messages_arriving_in_flight() {
    const DAY_MS: i64 = 86_400_000;
    const DAY1: i64 = 19_600 * DAY_MS;
    const DAY2: i64 = 19_601 * DAY_MS;

    let harness = Harness::new().await;
    let account = harness
        .store
        .get_account(&harness.account_id.0)
        .await
        .expect("get account")
        .expect("account exists");

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let connector: Arc<dyn Connector> = Arc::new(DelayedBackfillConnector {
        inner: logged_in_fake().await,
        entered: entered.clone(),
        release: release.clone(),
        pages: std::sync::Mutex::new(vec![Page {
            items: vec![
                remote_text_message("empty-room", "rm-live-day2", "live-day2", DAY2 + 2_000),
                remote_text_message("empty-room", "rm-old-day1", "old-day1", DAY1 + 1_000),
            ],
            next_cursor: None,
        }]),
    });

    let runtime = start_with_connector(
        &harness.ctx,
        account,
        connector,
        None,
        HistoryCapabilities::default(),
    )
    .await
    .expect("start account");

    let chat_id = harness
        .store
        .upsert_chat(ChatUpsert {
            stickers_as_photos: false,
            account_id: harness.account_id.0.clone(),
            remote_chat_id: "empty-room".to_string(),
            kind: ChatKind::Direct,
            title: Some("Empty Room".to_string()),
            avatar_media_id: None,
            last_message_id: None,
            last_activity_at: Some(DAY2 + 2_000),
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("insert chat");
    let room = RoomId(chat_id);

    let mut events = harness.events();
    let subscription = subscribe_timeline(&harness.ctx, &room)
        .await
        .expect("subscribe timeline");
    wait_for(&mut events, |event| {
        matches!(event, EngineEvent::TimelineDiff { subscription_id, diff, .. }
            if subscription_id == &subscription && matches!(diff.as_ref(), VectorDiffDto::Reset { .. }))
    })
    .await;

    let paginate_ctx = harness.ctx.clone();
    let paginate_room = room.clone();
    let paginate_task =
        tokio::spawn(async move { paginate_backwards(&paginate_ctx, &paginate_room, 20).await });

    tokio::time::timeout(WAIT, entered.notified())
        .await
        .expect("backfill entered");

    // Live message arrives on the initially empty chat before unanchored backfill finishes.
    harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("rm-live-day2".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: DAY2 + 2_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("live-day2".to_string()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert live message");
    harness.ctx.bus.timeline(&room.0);

    wait_for(&mut events, |event| match event {
        EngineEvent::TimelineDiff {
            subscription_id,
            diff,
            ..
        } => {
            subscription_id == &subscription
                && timeline_values(diff).iter().any(|item| {
                    matches!(&item.content, TimelineItemContent::TextMessage { body, .. } if body == "live-day2")
                })
        }
        _ => false,
    })
    .await;

    let requeries_before_finish = harness.ctx.counters.timeline_requeries();

    release.notify_one();
    let result = paginate_task
        .await
        .expect("paginate task joined")
        .expect("paginate succeeded");
    assert_eq!(result, None, "older message was prepended");

    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        harness.ctx.counters.timeline_requeries(),
        requeries_before_finish
    );

    let window = harness
        .ctx
        .timelines
        .get(&room.0)
        .await
        .expect("window still open");
    let summaries: Vec<String> = window.items.lock().await.iter().map(item_summary).collect();
    assert_eq!(
        summaries,
        vec![
            format!("day:{DAY1}"),
            "msg:old-day1".to_string(),
            format!("day:{DAY2}"),
            "msg:live-day2".to_string(),
        ]
    );

    runtime.abort_tasks();
}

#[tokio::test]
async fn map_messages_preserves_text_media_replies_and_missing_media_fallback() {
    use alloy_engine::projection::query_timeline;
    use alloy_store::NewMedia;

    let harness = Harness::new().await;
    let room = harness.add_chat("Projection Shapes").await;

    // Older out-of-page media parent.
    let old_media_id = harness
        .store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: harness.account_id.0.clone(),
            remote_ref: "old-photo".to_string(),
            mime: Some("image/jpeg".to_string()),
            size_bytes: Some(4_096),
            width: Some(640),
            height: Some(480),
            duration_ms: None,
            file_name: Some("old.jpg".to_string()),
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("insert old media");
    let old_media_parent = harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("old-media-parent".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: 1_700_000_001_000,
            edited_at: None,
            kind: MessageKind::Image,
            body: Some("old caption".to_string()),
            formatted: None,
            reply_to_message_id: None,
            media_id: Some(old_media_id.clone()),
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert old media parent");

    // In-page text message.
    let text_msg = harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("text-1".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: 1_700_000_002_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("plain hello".to_string()),
            formatted: Some("<b>plain hello</b>".to_string()),
            reply_to_message_id: None,
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert text msg");

    // In-page media message.
    let page_media_id = harness
        .store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: harness.account_id.0.clone(),
            remote_ref: "page-photo".to_string(),
            mime: Some("image/png".to_string()),
            size_bytes: Some(8_192),
            width: Some(1280),
            height: Some(720),
            duration_ms: None,
            file_name: Some("page.png".to_string()),
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("insert page media");
    let media_msg = harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("media-1".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: 1_700_000_003_000,
            edited_at: None,
            kind: MessageKind::Image,
            body: None,
            formatted: None,
            reply_to_message_id: Some(text_msg.message_id.clone()),
            media_id: Some(page_media_id.clone()),
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert media msg");

    // Reply to out-of-page media parent.
    let reply_to_old_media = harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("reply-old".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: 1_700_000_004_000,
            edited_at: None,
            kind: MessageKind::Text,
            body: Some("replying to old photo".to_string()),
            formatted: None,
            reply_to_message_id: Some(old_media_parent.message_id.clone()),
            media_id: None,
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert reply to old media");

    // Media message whose media row is missing -> must fall back to TextMessage.
    let missing_media_msg = harness
        .store
        .upsert_message(NewMessage {
            chat_id: room.0.clone(),
            message_id: None,
            remote_msg_id: Some("missing-media".to_string()),
            txn_id: None,
            sender_remote_id: "me".to_string(),
            is_own: true,
            sent_at: 1_700_000_005_000,
            edited_at: None,
            kind: MessageKind::Image,
            body: Some("caption when media row missing".to_string()),
            formatted: None,
            reply_to_message_id: Some("nonexistent-parent".to_string()),
            media_id: Some("missing-media-id".to_string()),
            send_state: None,
            extra: None,
        })
        .await
        .expect("insert missing media msg");

    // Query only the newest 4 messages so `old_media_parent` is out-of-page.
    let items = query_timeline(&harness.ctx, &room.0, 4)
        .await
        .expect("query timeline");
    let messages: Vec<&TimelineItemDto> = items
        .iter()
        .filter(|item| !matches!(&item.content, TimelineItemContent::DayDivider { .. }))
        .collect();
    assert_eq!(messages.len(), 4);

    // 1. Text message.
    assert_eq!(messages[0].internal_id, text_msg.message_id);
    assert!(matches!(
        &messages[0].content,
        TimelineItemContent::TextMessage {
            body,
            formatted_body: Some(formatted),
            html_sanitized: false,
        } if body == "plain hello" && formatted == "<b>plain hello</b>"
    ));

    // 2. Media message replying to in-page text message.
    assert_eq!(messages[1].internal_id, media_msg.message_id);
    assert!(matches!(
        &messages[1].content,
        TimelineItemContent::Media {
            source,
            mime_type,
            size_bytes: 8_192,
            body,
            media_kind,
            width: Some(1280),
            height: Some(720),
            ..
        } if source.media_id == page_media_id
            && mime_type == "image/png"
            && body == "page.png"
            && media_kind == "image"
    ));
    let in_page_reply = messages[1]
        .reply_to
        .as_ref()
        .expect("in-page reply parent present");
    assert_eq!(in_page_reply.internal_id, text_msg.message_id);
    assert!(matches!(
        &in_page_reply.content,
        TimelineItemContent::TextMessage { body, .. } if body == "plain hello"
    ));

    // 3. Text reply to out-of-page media parent.
    assert_eq!(messages[2].internal_id, reply_to_old_media.message_id);
    let out_of_page_reply = messages[2]
        .reply_to
        .as_ref()
        .expect("out-of-page media reply parent present");
    assert_eq!(out_of_page_reply.internal_id, old_media_parent.message_id);
    assert!(matches!(
        &out_of_page_reply.content,
        TimelineItemContent::Media {
            source,
            mime_type,
            size_bytes: 4_096,
            body,
            width: Some(640),
            height: Some(480),
            ..
        } if source.media_id == old_media_id
            && mime_type == "image/jpeg"
            && body == "old caption"
    ));

    // 4. Media message with missing media row falls back to TextMessage, and missing parent -> None.
    assert_eq!(messages[3].internal_id, missing_media_msg.message_id);
    assert!(messages[3].reply_to.is_none());
    assert!(matches!(
        &messages[3].content,
        TimelineItemContent::TextMessage {
            body,
            formatted_body: None,
            html_sanitized: false,
        } if body == "caption when media row missing"
    ));
}

#[tokio::test]
async fn map_messages_and_room_media_use_constant_store_queries() {
    use alloy_engine::GroupHandler;
    use alloy_engine::handlers::rooms::RoomsHandler;
    use alloy_engine::projection::query_timeline;
    use alloy_protocol::{EngineCommand, EngineResponse, RoomMediaKind};
    use alloy_store::NewMedia;

    async fn populate_room(harness: &Harness, title: &str, count: usize) -> RoomId {
        let room = harness.add_chat(title).await;
        // One out-of-page media parent.
        let old_mid = harness
            .store
            .insert_media(NewMedia {
                catalogue_sticker_id: None,
                account_id: harness.account_id.0.clone(),
                remote_ref: format!("{title}-old-media"),
                mime: Some("image/jpeg".to_string()),
                size_bytes: Some(1_024),
                width: Some(320),
                height: Some(240),
                duration_ms: None,
                file_name: Some("old.jpg".to_string()),
                thumbnail_ref: None,
                thumbnail_mime: None,
            })
            .await
            .expect("insert old media");
        let old_parent = harness
            .store
            .upsert_message(NewMessage {
                chat_id: room.0.clone(),
                message_id: None,
                remote_msg_id: Some(format!("{title}-old")),
                txn_id: None,
                sender_remote_id: "me".to_string(),
                is_own: true,
                sent_at: 1_700_000_000_000,
                edited_at: None,
                kind: MessageKind::Image,
                body: Some("old".to_string()),
                formatted: None,
                reply_to_message_id: None,
                media_id: Some(old_mid),
                send_state: None,
                extra: None,
            })
            .await
            .expect("insert old parent");

        let mut page_ids: Vec<String> = Vec::with_capacity(count);
        for i in 0..count {
            let mid = harness
                .store
                .insert_media(NewMedia {
                    catalogue_sticker_id: None,
                    account_id: harness.account_id.0.clone(),
                    remote_ref: format!("{title}-media-{i}"),
                    mime: Some("image/png".to_string()),
                    size_bytes: Some(2_048 + i as i64),
                    width: Some(800),
                    height: Some(600),
                    duration_ms: None,
                    file_name: Some(format!("img-{i}.png")),
                    thumbnail_ref: None,
                    thumbnail_mime: None,
                })
                .await
                .expect("insert page media");
            let reply_to = if i % 2 == 0 || page_ids.is_empty() {
                Some(old_parent.message_id.clone())
            } else {
                Some(page_ids[i - 1].clone())
            };
            let msg = harness
                .store
                .upsert_message(NewMessage {
                    chat_id: room.0.clone(),
                    message_id: None,
                    remote_msg_id: Some(format!("{title}-msg-{i}")),
                    txn_id: None,
                    sender_remote_id: "me".to_string(),
                    is_own: true,
                    sent_at: 1_700_001_000_000 + (i as i64) * 1_000,
                    edited_at: None,
                    kind: MessageKind::Image,
                    body: Some(format!("msg {i}")),
                    formatted: None,
                    reply_to_message_id: reply_to,
                    media_id: Some(mid),
                    send_state: None,
                    extra: None,
                })
                .await
                .expect("insert page msg");
            page_ids.push(msg.message_id);
        }
        room
    }

    let harness = Harness::new().await;
    let small_room = populate_room(&harness, "small", 10).await;
    let large_room = populate_room(&harness, "large", 200).await;

    let before = harness.store.query_count();
    let small_items = query_timeline(&harness.ctx, &small_room.0, 10)
        .await
        .expect("query small timeline");
    let small_tl_queries = harness.store.query_count() - before;
    assert!(small_items.len() >= 10);

    let before = harness.store.query_count();
    let large_items = query_timeline(&harness.ctx, &large_room.0, 200)
        .await
        .expect("query large timeline");
    let large_tl_queries = harness.store.query_count() - before;
    assert!(large_items.len() >= 200);

    assert_eq!(
        small_tl_queries, large_tl_queries,
        "query_timeline query count must be constant regardless of page size (small={small_tl_queries}, large={large_tl_queries})"
    );
    assert!(
        large_tl_queries <= 10,
        "query_timeline(200) should execute a small constant number of queries, got {large_tl_queries}"
    );

    let rooms = RoomsHandler::new();
    let before = harness.store.query_count();
    let small_resp = rooms
        .handle(
            &harness.ctx,
            EngineCommand::GetRoomMedia {
                room_id: small_room,
                kind: RoomMediaKind::Media,
                before: None,
                limit: 10,
            },
        )
        .await
        .expect("small room_media");
    let small_rm_queries = harness.store.query_count() - before;
    assert!(matches!(
        small_resp,
        EngineResponse::RoomMedia { items, .. } if items.len() == 10
    ));

    let before = harness.store.query_count();
    let large_resp = rooms
        .handle(
            &harness.ctx,
            EngineCommand::GetRoomMedia {
                room_id: large_room,
                kind: RoomMediaKind::Media,
                before: None,
                limit: 200,
            },
        )
        .await
        .expect("large room_media");
    let large_rm_queries = harness.store.query_count() - before;
    assert!(matches!(
        large_resp,
        EngineResponse::RoomMedia { items, .. } if items.len() == 200
    ));

    assert_eq!(
        small_rm_queries, large_rm_queries,
        "room_media query count must be constant regardless of page size (small={small_rm_queries}, large={large_rm_queries})"
    );
    assert!(
        large_rm_queries <= 5,
        "room_media(200) should execute a small constant number of queries, got {large_rm_queries}"
    );
}

#[tokio::test]
#[ignore = "benchmark: run with -- --ignored --nocapture"]
async fn bench_200_message_room_with_replies_and_media() {
    use alloy_engine::GroupHandler;
    use alloy_engine::handlers::rooms::RoomsHandler;
    use alloy_engine::projection::query_timeline;
    use alloy_protocol::{EngineCommand, EngineResponse, RoomMediaKind};
    use alloy_store::NewMedia;
    use std::time::Instant;

    let harness = Harness::new().await;
    let room = harness.add_chat("Media & Replies Room").await;

    // 20 out-of-page parent messages (10 text + 10 image with media).
    let mut old_parents: Vec<String> = Vec::with_capacity(20);
    for i in 0..20_i64 {
        let (kind, media_id) = if i % 2 == 0 {
            let mid = harness
                .store
                .insert_media(NewMedia {
                    catalogue_sticker_id: None,
                    account_id: harness.account_id.0.clone(),
                    remote_ref: format!("old-media-{i}"),
                    mime: Some("image/jpeg".to_string()),
                    size_bytes: Some(12_345 + i),
                    width: Some(800),
                    height: Some(600),
                    duration_ms: None,
                    file_name: Some(format!("old-{i}.jpg")),
                    thumbnail_ref: None,
                    thumbnail_mime: None,
                })
                .await
                .expect("insert old media");
            (MessageKind::Image, Some(mid))
        } else {
            (MessageKind::Text, None)
        };
        let msg = harness
            .store
            .upsert_message(NewMessage {
                chat_id: room.0.clone(),
                message_id: None,
                remote_msg_id: Some(format!("old-{i}")),
                txn_id: None,
                sender_remote_id: "me".to_string(),
                is_own: true,
                sent_at: 1_700_000_000_000 + i * 1_000,
                edited_at: None,
                kind,
                body: Some(format!("old parent {i}")),
                formatted: None,
                reply_to_message_id: None,
                media_id,
                send_state: None,
                extra: None,
            })
            .await
            .expect("insert old parent");
        old_parents.push(msg.message_id);
    }

    // 200 page messages, all with media and replies (half to out-of-page parents, half to in-page).
    let mut page_ids: Vec<String> = Vec::with_capacity(200);
    for i in 0..200_i64 {
        let mid = harness
            .store
            .insert_media(NewMedia {
                catalogue_sticker_id: None,
                account_id: harness.account_id.0.clone(),
                remote_ref: format!("page-media-{i}"),
                mime: Some("image/png".to_string()),
                size_bytes: Some(50_000 + i),
                width: Some(1024),
                height: Some(768),
                duration_ms: None,
                file_name: Some(format!("page-{i}.png")),
                thumbnail_ref: None,
                thumbnail_mime: None,
            })
            .await
            .expect("insert page media");
        let reply_to = if i % 2 == 0 || page_ids.is_empty() {
            Some(old_parents[(i as usize) % old_parents.len()].clone())
        } else {
            Some(page_ids[(i as usize) - 1].clone())
        };
        let msg = harness
            .store
            .upsert_message(NewMessage {
                chat_id: room.0.clone(),
                message_id: None,
                remote_msg_id: Some(format!("page-{i}")),
                txn_id: None,
                sender_remote_id: "me".to_string(),
                is_own: true,
                sent_at: 1_700_001_000_000 + i * 1_000,
                edited_at: None,
                kind: MessageKind::Image,
                body: Some(format!("page msg {i}")),
                formatted: None,
                reply_to_message_id: reply_to,
                media_id: Some(mid),
                send_state: None,
                extra: None,
            })
            .await
            .expect("insert page msg");
        page_ids.push(msg.message_id);
    }

    // Warmup
    let _ = query_timeline(&harness.ctx, &room.0, 200)
        .await
        .expect("warmup timeline");
    let rooms = RoomsHandler::new();
    let _ = rooms
        .handle(
            &harness.ctx,
            EngineCommand::GetRoomMedia {
                room_id: room.clone(),
                kind: RoomMediaKind::Media,
                before: None,
                limit: 200,
            },
        )
        .await
        .expect("warmup room_media");

    const ITERS: usize = 10;

    let q_before = harness.store.query_count();
    let t0 = Instant::now();
    for _ in 0..ITERS {
        let items = query_timeline(&harness.ctx, &room.0, 200)
            .await
            .expect("query_timeline");
        assert!(items.len() >= 200);
    }
    let tl_elapsed = t0.elapsed();
    let tl_queries = (harness.store.query_count() - q_before) / (ITERS as u64);

    let q_before = harness.store.query_count();
    let t0 = Instant::now();
    for _ in 0..ITERS {
        let resp = rooms
            .handle(
                &harness.ctx,
                EngineCommand::GetRoomMedia {
                    room_id: room.clone(),
                    kind: RoomMediaKind::Media,
                    before: None,
                    limit: 200,
                },
            )
            .await
            .expect("room_media");
        match resp {
            EngineResponse::RoomMedia { items, .. } => assert_eq!(items.len(), 200),
            other => panic!("unexpected response: {other:?}"),
        }
    }
    let rm_elapsed = t0.elapsed();
    let rm_queries = (harness.store.query_count() - q_before) / (ITERS as u64);

    println!(
        "BENCH query_timeline(200): queries={tl_queries}, avg={:?}",
        tl_elapsed / (ITERS as u32)
    );
    println!(
        "BENCH room_media(200): queries={rm_queries}, avg={:?}",
        rm_elapsed / (ITERS as u32)
    );
}
