//! Projection lifecycle: subscriptions leave no task or window behind, and an initial subscribe
//! does not drop a store change that lands while the snapshot is read.
//!
//! Every test drives the real [`subscribe_room_list`] / [`subscribe_timeline`] against an in-memory
//! store, so the assertions are about the engine's own registries and event stream, not a mock.

use std::sync::Arc;
use std::time::Duration;

use alloy_engine::EngineContext;
use alloy_engine::factory::FakeConnectorFactory;
use alloy_engine::projection::{
    diff_values, subscribe_room_list, subscribe_room_list_with, subscribe_timeline,
    subscribe_timeline_with,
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
use tokio::sync::broadcast;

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

    let subscription = subscribe_timeline_with(&harness.ctx, &room, hook)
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

fn apply_diffs(current: &mut Vec<Row>, diffs: &[VectorDiffDto<Row>]) {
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
