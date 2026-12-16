//! Store-to-UI projections: the room list and one timeline per open chat.
//!
//! Projections are derived from the database on demand and refreshed through [`ChangeBus`], a
//! broadcast of store mutations. Nothing polls: every write that matters sends a [`Change`], and
//! the subscription tasks re-query and emit a minimal [`VectorDiffDto`] against what they last
//! sent.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use alloy_connector::BackfillAnchor;
use alloy_protocol::{
    AccountId, EngineEvent, EventId, HistoryLimit, MediaSource, NotificationCount, ReactionSummary,
    RoomId, RoomSummary, SubscriptionId, TimelineItemContent, TimelineItemDto, TimelineItemPreview,
    UserId, VectorDiffDto,
};
use alloy_store::{
    AccountRecord, ChatKind, ChatRecord, MediaRecord, MessageKind as StoreMessageKind,
    MessageRecord, ParticipantRecord, ReactionRecord, ReadMarkerRecord,
};
use tokio::sync::{Mutex, broadcast};
use uuid::Uuid;

use crate::context::EngineContext;
use crate::convert;
use crate::error::{EngineError, map_store};

/// How many chats of each archive state the room list may show.
const MAX_ROOM_LIST: u32 = 500;
/// Messages loaded when a timeline opens.
const PAGE_MESSAGES: u32 = 50;
/// Extra messages a live update reads, so a new message never pushes a loaded page out of view.
const LIVE_SLACK: u32 = 50;
const REOPEN_WINDOW: u32 = 200;
const DAY_MILLIS: i64 = 86_400_000;

/// A store mutation a projection must observe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Any chat row changed: title, counters, flags, preview.
    Chats,
    /// A message of `chat_id` was added, changed or removed.
    Timeline(String),
}

/// Broadcast fan-out of store changes.
#[derive(Clone, Debug)]
pub struct ChangeBus {
    sender: broadcast::Sender<Change>,
}

impl ChangeBus {
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(512);
        Self { sender }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.sender.subscribe()
    }

    pub fn chats(&self) {
        let _ = self.sender.send(Change::Chats);
    }

    pub fn timeline(&self, chat_id: &str) {
        let _ = self.sender.send(Change::Timeline(chat_id.to_string()));
    }
}

impl Default for ChangeBus {
    fn default() -> Self {
        Self::new()
    }
}

/// Work the projections did, so a test can assert coalescing instead of guessing from timing.
#[derive(Clone, Debug, Default)]
pub struct ProjectionCounters {
    timeline_requeries: Arc<AtomicU64>,
    room_list_message_reads: Arc<AtomicU64>,
}

impl ProjectionCounters {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store re-queries a timeline made after its subscription opened.
    pub fn timeline_requeries(&self) -> u64 {
        self.timeline_requeries.load(Ordering::Relaxed)
    }

    /// Message reads a room-list refresh made for the last-message previews.
    pub fn room_list_message_reads(&self) -> u64 {
        self.room_list_message_reads.load(Ordering::Relaxed)
    }

    fn record_timeline_requery(&self) {
        self.timeline_requeries.fetch_add(1, Ordering::Relaxed);
    }

    fn record_room_list_message_read(&self) {
        self.room_list_message_reads.fetch_add(1, Ordering::Relaxed);
    }
}

/// One open timeline: what the UI last received plus where to send the next diff.
pub struct TimelineWindow {
    pub subscription_id: SubscriptionId,
    pub chat_id: String,
    pub items: Mutex<Vec<TimelineItemDto>>,
    pagination: Mutex<()>,
}

/// The room list's last sent state, kept beside its subscription.
///
/// A lagged webview needs an absolute `Reset`; the projection task publishes every diff while
/// holding `items`, so a reset captured under the same lock can never be reordered before a diff
/// it does not contain.
pub struct RoomListWindow {
    pub subscription_id: SubscriptionId,
    pub filter: Option<String>,
    pub items: Mutex<Vec<RoomSummary>>,
}

/// The one room-list window, if the UI has it open.
#[derive(Clone, Default)]
pub struct RoomListRegistry {
    window: Arc<std::sync::Mutex<Option<Arc<RoomListWindow>>>>,
}

impl RoomListRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<RoomListWindow>>> {
        self.window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub async fn get(&self) -> Option<Arc<RoomListWindow>> {
        self.lock().clone()
    }

    /// Inserts `window`, returning the window it replaced.
    pub async fn insert(&self, window: Arc<RoomListWindow>) -> Option<Arc<RoomListWindow>> {
        self.lock().replace(window)
    }

    /// Forgets the window, returning it so the caller can cancel its subscription.
    pub async fn clear(&self) -> Option<Arc<RoomListWindow>> {
        self.lock().take()
    }

    /// Drops the window only when `subscription_id` still owns it.
    fn remove_if_owner(&self, subscription_id: &SubscriptionId) -> bool {
        let mut window = self.lock();
        let owned = window
            .as_ref()
            .is_some_and(|window| window.subscription_id == *subscription_id);
        if owned {
            window.take();
        }
        owned
    }
}

/// The open timeline windows, one per subscribed chat.
///
/// A plain `std::sync::Mutex`: every critical section is a map operation with no `await` inside it,
/// and the projection task must be able to remove its own window from `Drop`, which cannot await.
#[derive(Clone, Default)]
pub struct TimelineRegistry {
    windows: Arc<std::sync::Mutex<HashMap<String, Arc<TimelineWindow>>>>,
}

impl TimelineRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<TimelineWindow>>> {
        self.windows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub async fn get(&self, chat_id: &str) -> Option<Arc<TimelineWindow>> {
        self.lock().get(chat_id).cloned()
    }

    /// Inserts `window`, returning the window it replaced for the same chat.
    ///
    /// The swap is atomic, so two opens of one chat racing each other can never leave a window
    /// the caller then has no handle to cancel. The caller cancels the returned window's
    /// subscription.
    pub async fn insert(&self, window: Arc<TimelineWindow>) -> Option<Arc<TimelineWindow>> {
        self.lock().insert(window.chat_id.clone(), window)
    }

    pub async fn remove(&self, chat_id: &str) -> Option<Arc<TimelineWindow>> {
        self.lock().remove(chat_id)
    }

    /// Drops the window owning `subscription_id`, for `Unsubscribe`.
    pub async fn remove_by_subscription(
        &self,
        subscription_id: &SubscriptionId,
    ) -> Option<Arc<TimelineWindow>> {
        let mut windows = self.lock();
        let chat_id = windows
            .iter()
            .find(|(_, window)| window.subscription_id == *subscription_id)
            .map(|(chat_id, _)| chat_id.clone());
        match chat_id {
            Some(chat_id) => windows.remove(&chat_id),
            None => None,
        }
    }

    /// Drops the window with `chat_id` only when `subscription_id` still owns it, returning
    /// whether it was removed.
    fn remove_if_owner(&self, chat_id: &str, subscription_id: &SubscriptionId) -> bool {
        let mut windows = self.lock();
        let owned = windows
            .get(chat_id)
            .is_some_and(|window| window.subscription_id == *subscription_id);
        if owned {
            windows.remove(chat_id);
        }
        owned
    }

    /// Forgets every open window, returning the subscriptions whose tasks the caller must abort.
    pub async fn clear(&self) -> Vec<SubscriptionId> {
        self.lock()
            .drain()
            .map(|(_, window)| window.subscription_id.clone())
            .collect()
    }

    /// Every open window, for a lag reset of the whole UI.
    pub async fn all(&self) -> Vec<Arc<TimelineWindow>> {
        self.lock().values().cloned().collect()
    }
}

/// Removes a chat's window when the projection task ends, unless a newer subscription owns it.
struct TimelineGuard {
    timelines: TimelineRegistry,
    chat_id: String,
    subscription_id: SubscriptionId,
}

impl Drop for TimelineGuard {
    fn drop(&mut self) {
        self.timelines
            .remove_if_owner(&self.chat_id, &self.subscription_id);
    }
}

/// Removes the room-list window when its projection task ends, unless a newer subscription owns
/// it.
struct RoomListGuard {
    room_list: RoomListRegistry,
    subscription_id: SubscriptionId,
}

impl Drop for RoomListGuard {
    fn drop(&mut self) {
        self.room_list.remove_if_owner(&self.subscription_id);
    }
}

impl EngineContext {
    /// Re-sends every open projection as an absolute `Reset`.
    ///
    /// The webview receives index-based diffs, so dropping any of them corrupts the vector it
    /// applies the next one to. After `RecvError::Lagged` the only safe continuation is the full
    /// current state: each window publishes its diffs while holding its item lock, and this
    /// captures and emits under the same lock, so a reset is never ordered before a diff it does
    /// not contain. The events go through the sink rather than straight to the channel for the
    /// same reason: the sink still holds every event the webview has not read yet, and a reset
    /// queued after them is applied last.
    pub async fn resend_projections(&self) {
        if let Some(window) = self.room_list.get().await {
            let items = window.items.lock().await;
            self.sink.emit(EngineEvent::RoomListDiff {
                subscription_id: window.subscription_id.clone(),
                diff: Box::new(VectorDiffDto::Reset {
                    values: items.clone(),
                }),
            });
        }
        for window in self.timelines.all().await {
            let items = window.items.lock().await;
            self.sink.emit(EngineEvent::TimelineDiff {
                subscription_id: window.subscription_id.clone(),
                room_id: RoomId(window.chat_id.clone()),
                diff: Box::new(VectorDiffDto::Reset {
                    values: items.clone(),
                }),
            });
        }
    }
}

/// Runs between taking the change receiver and reading the snapshot, in tests only.
///
/// It is the seam the ordering test needs: a store write made here lands after the projection's
/// receiver exists and before its first query, which is exactly the window an initial subscribe
/// used to drop.
pub type SnapshotHook =
    Option<Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>>;

/// Computes the diffs that turn `current` into `next`, identified by `id`.
///
/// The walk is keyed by id and linear in the two vectors: a set answers whether a row survives,
/// and the survivors are compared by position without inserting into the middle of a `Vec` once
/// per row. The emitted sequence is the one an ordered tail-remove then front-to-back walk
/// produces, so a client applying it ends with exactly `next`.
pub fn diff_values<T, F>(current: &[T], next: Vec<T>, id: F) -> Vec<VectorDiffDto<T>>
where
    T: Clone + PartialEq,
    F: Fn(&T) -> String,
{
    if current.is_empty() {
        return if next.is_empty() {
            Vec::new()
        } else {
            vec![VectorDiffDto::Reset { values: next }]
        };
    }

    // Rows the next state no longer has disappear from the tail first, so indices shift only
    // towards the front. The survivors keep their order.
    let next_ids: HashSet<String> = next.iter().map(&id).collect();
    let mut kept = Vec::with_capacity(current.len());
    let mut removed = Vec::new();
    for (index, item) in current.iter().enumerate() {
        if next_ids.contains(&id(item)) {
            kept.push(item.clone());
        } else {
            removed.push(index);
        }
    }
    let mut diffs = Vec::new();
    for index in removed.into_iter().rev() {
        diffs.push(VectorDiffDto::Remove { index });
    }

    // Front to back: an id that matches consumes the survivor, everything else is an insert at
    // that position. Once the survivors run out the rest can only be an append.
    let next_len = next.len();
    let mut inserted = 0usize;
    let mut appended = 0usize;
    let mut source = 0usize;
    let mut position = 0usize;
    let mut next = next.into_iter();
    while let Some(wanted) = next.next() {
        if source >= kept.len() {
            let mut values = vec![wanted];
            values.extend(next.by_ref());
            appended = values.len();
            diffs.push(VectorDiffDto::Append { values });
            break;
        }
        if id(&kept[source]) == id(&wanted) {
            if kept[source] != wanted {
                diffs.push(VectorDiffDto::Set {
                    index: position,
                    value: wanted,
                });
            }
            source += 1;
        } else {
            inserted += 1;
            diffs.push(VectorDiffDto::Insert {
                index: position,
                value: wanted,
            });
        }
        position += 1;
    }

    // Inserts shifted the surplus survivors past `next_len`, where the ordered walk trims them.
    let total = kept.len() + inserted + appended;
    for offset in (0..total.saturating_sub(next_len)).rev() {
        diffs.push(VectorDiffDto::Remove {
            index: next_len + offset,
        });
    }

    diffs
}

// === Room list ===

/// Subscribes the room list: an immediate `Reset`, then minimal diffs on every chat change.
pub async fn subscribe_room_list(
    ctx: &EngineContext,
    filter: Option<String>,
) -> Result<SubscriptionId, EngineError> {
    subscribe_room_list_with(ctx, filter, None).await
}

/// [`subscribe_room_list`], with a hook the ordering test runs between the receiver and the query.
pub async fn subscribe_room_list_with(
    ctx: &EngineContext,
    filter: Option<String>,
    hook: SnapshotHook,
) -> Result<SubscriptionId, EngineError> {
    let subscription_id = SubscriptionId(Uuid::new_v4().to_string());
    // Take the receiver before reading the snapshot: a chat written while the snapshot is read
    // then reaches the loop below as a diff, instead of landing between the query and the
    // subscription and staying invisible until some later, unrelated change.
    let mut changes = ctx.bus.subscribe();
    let items = query_room_list(ctx, filter.as_deref()).await?;
    // The seam sits after the snapshot and before the task starts listening: a change written
    // here is queued in the receiver taken above, which is the exact window the ordering fixes.
    if let Some(hook) = hook {
        hook().await;
    }
    // The window is registered before the initial `Reset` is emitted so a webview lag right
    // after the subscribe can be answered with exactly the state it was given.
    let window = Arc::new(RoomListWindow {
        subscription_id: subscription_id.clone(),
        filter: filter.clone(),
        items: Mutex::new(items.clone()),
    });
    if let Some(replaced) = ctx.room_list.insert(window.clone()).await {
        ctx.subscriptions.cancel(&replaced.subscription_id).await;
    }
    ctx.sink.emit(EngineEvent::RoomListDiff {
        subscription_id: subscription_id.clone(),
        diff: Box::new(VectorDiffDto::Reset { values: items }),
    });

    // A room list is one view: replace the previous subscription instead of leaving a second task
    // re-querying the store on every change.
    let task_ctx = ctx.clone();
    let task_id = subscription_id.clone();
    let guard = ctx.subscriptions.guard(subscription_id.clone());
    let window_guard = RoomListGuard {
        room_list: ctx.room_list.clone(),
        subscription_id: subscription_id.clone(),
    };
    let handle = tokio::spawn(async move {
        let _guard = guard;
        let _window_guard = window_guard;
        loop {
            let mut lagged = match changes.recv().await {
                Ok(Change::Chats) => false,
                Ok(Change::Timeline(_)) => continue,
                // Everything the receiver missed is already reflected by the query below, but the
                // diffs that reached the UI before this point are index-based and may now be
                // inconsistent, so this pass publishes the whole list instead of a diff.
                Err(broadcast::error::RecvError::Lagged(_)) => true,
                Err(broadcast::error::RecvError::Closed) => break,
            };
            // Coalesce: a burst of writes lands as one query, and a lag is one too.
            loop {
                match changes.try_recv() {
                    Ok(Change::Chats) | Ok(Change::Timeline(_)) => {}
                    Err(broadcast::error::TryRecvError::Empty) => break,
                    Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
                    Err(broadcast::error::TryRecvError::Closed) => break,
                }
            }
            match query_room_list(&task_ctx, window.filter.as_deref()).await {
                Ok(fresh) => {
                    let mut items = window.items.lock().await;
                    if lagged {
                        task_ctx.sink.emit(EngineEvent::RoomListDiff {
                            subscription_id: task_id.clone(),
                            diff: Box::new(VectorDiffDto::Reset {
                                values: fresh.clone(),
                            }),
                        });
                    } else {
                        for diff in diff_values(&items, fresh.clone(), |summary: &RoomSummary| {
                            summary.id.0.clone()
                        }) {
                            task_ctx.sink.emit(EngineEvent::RoomListDiff {
                                subscription_id: task_id.clone(),
                                diff: Box::new(diff),
                            });
                        }
                    }
                    *items = fresh;
                }
                Err(err) => tracing::warn!(error = %err.message, "room list projection failed"),
            }
        }
    });
    // The task may end before the registration below; the guard then drops the stale entry.
    let _replaced = ctx
        .subscriptions
        .register_room_list(subscription_id.clone(), handle.abort_handle())
        .await;
    if handle.is_finished() {
        ctx.subscriptions.cancel(&subscription_id).await;
    }
    Ok(subscription_id)
}

/// Every chat of every account, archived included, ordered pinned first then by last activity.
pub async fn query_room_list(
    ctx: &EngineContext,
    filter: Option<&str>,
) -> Result<Vec<RoomSummary>, EngineError> {
    let records = ctx.store.list_accounts().await.map_err(map_store)?;
    let accounts: HashMap<String, AccountRecord> = records
        .into_iter()
        .map(|record| (record.account_id.clone(), record))
        .collect();

    // The store returns live and archived chats in their final order, so the list is neither
    // fetched twice nor sorted twice: pinned first in the order the network gave, then by the
    // time of the latest message.
    let chats = ctx
        .store
        .list_room_list_chats(MAX_ROOM_LIST)
        .await
        .map_err(map_store)?;

    // A topic names its forum by the network's id; resolve each distinct forum once, not per row.
    let mut forums: HashMap<(String, String), Option<RoomId>> = HashMap::new();
    for chat in &chats {
        let Some(parent) = &chat.parent_remote_chat_id else {
            continue;
        };
        let key = (chat.account_id.clone(), parent.clone());
        if forums.contains_key(&key) {
            continue;
        }
        let local = ctx
            .store
            .find_chat(&chat.account_id, parent)
            .await
            .map_err(map_store)?
            .map(|forum| RoomId(forum.chat_id));
        forums.insert(key, local);
    }

    let needle = filter
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());

    // One message read for the whole refresh: every last-message preview comes from a single
    // `WHERE message_id IN (...)` query rather than one `get_message` per chat.
    let latest_ids: Vec<String> = chats
        .iter()
        .filter_map(|chat| chat.last_message_id.clone())
        .collect();
    let latest = if latest_ids.is_empty() {
        HashMap::new()
    } else {
        ctx.counters.record_room_list_message_read();
        ctx.store
            .messages_by_ids(&latest_ids)
            .await
            .map_err(map_store)?
    };

    let mut summaries = Vec::with_capacity(chats.len());
    for chat in chats {
        let Some(account) = accounts.get(&chat.account_id) else {
            continue;
        };
        if let Some(needle) = &needle {
            let title = chat.title.as_deref().unwrap_or_default().to_lowercase();
            if !title.contains(needle.as_str()) {
                continue;
            }
        }
        let parent_id = chat.parent_remote_chat_id.as_ref().and_then(|parent| {
            forums
                .get(&(chat.account_id.clone(), parent.clone()))
                .cloned()
                .flatten()
        });
        let last_message = chat
            .last_message_id
            .as_ref()
            .and_then(|message_id| latest.get(message_id));
        summaries.push(room_summary(&chat, account, parent_id, last_message));
    }
    Ok(summaries)
}

fn room_summary(
    chat: &ChatRecord,
    account: &AccountRecord,
    parent_id: Option<RoomId>,
    latest: Option<&MessageRecord>,
) -> RoomSummary {
    let latest_event = latest.map(|message| TimelineItemPreview {
        sender: UserId(message.sender_remote_id.clone()),
        timestamp_millis: u64::try_from(message.sent_at).unwrap_or(0),
        body: message
            .body
            .clone()
            .unwrap_or_else(|| preview_label(message.kind)),
    });

    let is_topic = chat.parent_remote_chat_id.is_some();

    RoomSummary {
        stickers_as_photos: chat.stickers_as_photos,
        id: RoomId(chat.chat_id.clone()),
        account_id: AccountId(chat.account_id.clone()),
        network: convert::network_store_to_protocol(account.network),
        name: chat.title.clone(),
        avatar: chat
            .avatar_media_id
            .clone()
            .map(|media_id| MediaSource { media_id }),
        kind: convert::chat_kind_store_to_protocol(chat.kind),
        is_direct: chat.kind == ChatKind::Direct,
        unread_notifications: NotificationCount {
            highlight_count: u64::try_from(chat.mention_count).unwrap_or(0),
            notification_count: u64::try_from(chat.unread_count).unwrap_or(0),
        },
        latest_event,
        last_activity_millis: chat.last_activity_at.and_then(|at| u64::try_from(at).ok()),
        pinned: !is_topic && chat.is_pinned,
        pin_order: chat
            .pin_order
            .filter(|_| chat.is_pinned && !is_topic)
            .and_then(|order| u32::try_from(order).ok()),
        is_forum: chat.is_forum,
        parent_id,
        archived: chat.is_archived,
        muted_until: muted_until(chat),
        marked_unread: chat.is_marked_unread,
        tags: chat.local_tags.clone(),
        draft: chat.draft.clone(),
    }
}

fn muted_until(chat: &ChatRecord) -> Option<u64> {
    if !chat.is_muted {
        return None;
    }
    match chat.muted_until {
        // `i64::MAX` is the store's "muted forever"; the protocol spells it `u64::MAX`.
        Some(value) if value >= i64::MAX - 1 => Some(u64::MAX),
        Some(value) => Some(u64::try_from(value).unwrap_or(0)),
        None => Some(u64::MAX),
    }
}

fn preview_label(kind: StoreMessageKind) -> String {
    match kind {
        StoreMessageKind::Text => "Message",
        StoreMessageKind::Image => "Photo",
        StoreMessageKind::Video => "Video",
        StoreMessageKind::Audio => "Audio",
        StoreMessageKind::Voice => "Voice message",
        StoreMessageKind::File => "File",
        StoreMessageKind::Sticker => "Sticker",
        StoreMessageKind::Location => "Location",
        StoreMessageKind::System => "System message",
    }
    .to_string()
}

// === Timeline ===

/// Subscribes one chat's timeline: an immediate `Reset`, then live diffs.
pub async fn subscribe_timeline(
    ctx: &EngineContext,
    room_id: &RoomId,
) -> Result<SubscriptionId, EngineError> {
    subscribe_timeline_with(ctx, room_id, None, None).await
}

/// [`subscribe_timeline`], with a hook the ordering test runs between the receiver and the query.
pub async fn subscribe_timeline_with(
    ctx: &EngineContext,
    room_id: &RoomId,
    oldest_event_id: Option<EventId>,
    hook: SnapshotHook,
) -> Result<SubscriptionId, EngineError> {
    let chat = ctx
        .store
        .get_chat(&room_id.0)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found(format!("chat '{}'", room_id.0)))?;

    // Take the receiver before reading the snapshot, for the reason `subscribe_room_list_with`
    // documents: a message written during the query must still arrive as a diff.
    let changes = ctx.bus.subscribe();
    let limit = if oldest_event_id.is_some() {
        REOPEN_WINDOW
    } else {
        PAGE_MESSAGES
    };
    let items = load_timeline(ctx, &chat, limit, oldest_event_id).await?;
    // See `subscribe_room_list_with`: the hook lands in the window between the snapshot and the
    // task's first poll, which is what the receiver taken above now covers.
    if let Some(hook) = hook {
        hook().await;
    }
    let subscription_id = SubscriptionId(Uuid::new_v4().to_string());
    let window = Arc::new(TimelineWindow {
        subscription_id: subscription_id.clone(),
        chat_id: chat.chat_id.clone(),
        items: Mutex::new(items.clone()),
        pagination: Mutex::new(()),
    });
    // Registered before the initial `Reset` so a webview lag right after the subscribe can be
    // answered with exactly the state it was given.
    // One window per chat: the insert swaps atomically, and the window it displaced is cancelled
    // here, so two opens racing each other leave exactly one live task.
    if let Some(replaced) = ctx.timelines.insert(window.clone()).await {
        ctx.subscriptions.cancel(&replaced.subscription_id).await;
    }
    ctx.sink.emit(EngineEvent::TimelineDiff {
        subscription_id: subscription_id.clone(),
        room_id: room_id.clone(),
        diff: Box::new(VectorDiffDto::Reset { values: items }),
    });

    let guard = ctx.subscriptions.guard(subscription_id.clone());
    let window_guard = TimelineGuard {
        timelines: ctx.timelines.clone(),
        chat_id: chat.chat_id.clone(),
        subscription_id: subscription_id.clone(),
    };
    let task = tokio::spawn(run_timeline(
        ctx.clone(),
        room_id.clone(),
        window,
        changes,
        guard,
        window_guard,
    ));
    ctx.subscriptions
        .register_for_room(
            subscription_id.clone(),
            room_id.clone(),
            task.abort_handle(),
        )
        .await;
    if task.is_finished() {
        ctx.subscriptions.cancel(&subscription_id).await;
    }
    Ok(subscription_id)
}

async fn run_timeline(
    ctx: EngineContext,
    room_id: RoomId,
    window: Arc<TimelineWindow>,
    mut changes: broadcast::Receiver<Change>,
    _subscription_guard: crate::registry::SubscriptionGuard,
    _window_guard: TimelineGuard,
) {
    loop {
        let mut lagged = match changes.recv().await {
            Ok(Change::Timeline(chat_id)) if chat_id == window.chat_id => false,
            Ok(_) => continue,
            // The receiver missed changes: the query below covers all of them, but the diffs it
            // still had queued were computed against a state the UI may not have fully received,
            // so this pass must publish the whole window.
            Err(broadcast::error::RecvError::Lagged(_)) => true,
            Err(broadcast::error::RecvError::Closed) => break,
        };
        // Coalesce a burst into one query: every change already queued is covered by it.
        loop {
            match changes.try_recv() {
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
                Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }

        let limit = {
            let items = window.items.lock().await;
            let loaded = items
                .iter()
                .filter(|item| !matches!(&item.content, TimelineItemContent::DayDivider { .. }))
                .count();
            u32::try_from(loaded)
                .unwrap_or(u32::MAX)
                .saturating_add(LIVE_SLACK)
                .max(PAGE_MESSAGES)
        };
        ctx.counters.record_timeline_requery();
        match query_timeline(&ctx, &window.chat_id, limit).await {
            Ok(fresh) => {
                let mut items = window.items.lock().await;
                if lagged {
                    ctx.sink.emit(EngineEvent::TimelineDiff {
                        subscription_id: window.subscription_id.clone(),
                        room_id: room_id.clone(),
                        diff: Box::new(VectorDiffDto::Reset {
                            values: fresh.clone(),
                        }),
                    });
                } else {
                    for diff in diff_values(&items, fresh.clone(), |item: &TimelineItemDto| {
                        item.internal_id.clone()
                    }) {
                        ctx.sink.emit(EngineEvent::TimelineDiff {
                            subscription_id: window.subscription_id.clone(),
                            room_id: room_id.clone(),
                            diff: Box::new(diff),
                        });
                    }
                }
                *items = fresh;
            }
            Err(err) => {
                tracing::warn!(chat = %window.chat_id, error = %err.message, "timeline projection failed");
            }
        }
    }
}

/// Loads the newest `limit` messages of a chat, oldest first, with day dividers.
pub async fn query_timeline(
    ctx: &EngineContext,
    chat_id: &str,
    limit: u32,
) -> Result<Vec<TimelineItemDto>, EngineError> {
    let chat = ctx
        .store
        .get_chat(chat_id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found(format!("chat '{chat_id}'")))?;
    load_timeline(ctx, &chat, limit, None).await
}

async fn load_timeline(
    ctx: &EngineContext,
    chat: &ChatRecord,
    limit: u32,
    oldest_event_id: Option<EventId>,
) -> Result<Vec<TimelineItemDto>, EngineError> {
    let chat_id = &chat.chat_id;
    let account = ctx
        .store
        .get_account(&chat.account_id)
        .await
        .map_err(map_store)?;
    let mut records = ctx
        .store
        .page_messages(chat_id, None, limit.max(1))
        .await
        .map_err(map_store)?;
    // Trim newest-first records before mapping so the first retained day gets its divider.
    if let Some(anchor) = oldest_event_id
        && let Some(index) = records.iter().position(|row| row.message_id == anchor.0)
    {
        records.truncate(index + 1);
    }
    map_messages(ctx, chat_id, records, account.as_ref()).await
}

/// Maps store rows (newest first, as the store returns them) to timeline items (oldest first).
pub async fn map_messages(
    ctx: &EngineContext,
    chat_id: &str,
    records: Vec<MessageRecord>,
    account: Option<&AccountRecord>,
) -> Result<Vec<TimelineItemDto>, EngineError> {
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut participants: HashMap<String, ParticipantRecord> = ctx
        .store
        .list_participants(chat_id)
        .await
        .map_err(map_store)?
        .into_iter()
        .map(|participant| (participant.remote_user_id.clone(), participant))
        .collect();
    // A channel post has no user behind it: the connector names the chat itself as the sender,
    // so the chat's own title and picture are the author's.
    if let Some(chat) = ctx.store.get_chat(chat_id).await.map_err(map_store)? {
        participants
            .entry(chat.remote_chat_id.clone())
            .or_insert(ParticipantRecord {
                chat_id: chat.chat_id,
                remote_user_id: chat.remote_chat_id,
                display_name: chat.title,
                username: None,
                avatar_media_id: chat.avatar_media_id,
                role: None,
            });
    }
    let ids: Vec<String> = records
        .iter()
        .map(|record| record.message_id.clone())
        .collect();
    let reactions = ctx.store.list_reactions(&ids).await.map_err(map_store)?;
    let mut by_message: HashMap<String, Vec<ReactionRecord>> = HashMap::new();
    for reaction in reactions {
        by_message
            .entry(reaction.message_id.clone())
            .or_default()
            .push(reaction);
    }
    let markers = ctx
        .store
        .list_read_markers(chat_id)
        .await
        .map_err(map_store)?;
    let own = account.and_then(|record| record.remote_user_id.clone());

    let page_ids: HashSet<&str> = records
        .iter()
        .map(|record| record.message_id.as_str())
        .collect();
    let mut missing_parent_seen: HashSet<&str> = HashSet::new();
    let mut missing_parent_ids: Vec<String> = Vec::new();
    for record in &records {
        if let Some(parent_id) = record.reply_to_message_id.as_deref()
            && !page_ids.contains(parent_id)
            && missing_parent_seen.insert(parent_id)
        {
            missing_parent_ids.push(parent_id.to_owned());
        }
    }
    let fetched_parents = if missing_parent_ids.is_empty() {
        HashMap::new()
    } else {
        ctx.store
            .messages_by_ids(&missing_parent_ids)
            .await
            .map_err(map_store)?
    };
    let mut parents: HashMap<&str, &MessageRecord> =
        HashMap::with_capacity(records.len() + fetched_parents.len());
    for record in &records {
        parents.insert(record.message_id.as_str(), record);
    }
    for (id, parent) in &fetched_parents {
        parents.insert(id.as_str(), parent);
    }

    let mut media_seen: HashSet<&str> = HashSet::new();
    let mut media_ids: Vec<String> = Vec::new();
    for record in records.iter().chain(fetched_parents.values()) {
        if record.deleted_at.is_none()
            && !matches!(
                record.kind,
                StoreMessageKind::Text | StoreMessageKind::System | StoreMessageKind::Location
            )
            && let Some(media_id) = record.media_id.as_deref()
            && media_seen.insert(media_id)
        {
            media_ids.push(media_id.to_owned());
        }
    }
    let media = if media_ids.is_empty() {
        HashMap::new()
    } else {
        ctx.store
            .media_by_ids(&media_ids)
            .await
            .map_err(map_store)?
    };

    let mut items = Vec::with_capacity(records.len() + 1);
    let mut last_day: Option<i64> = None;
    for record in records.iter().rev() {
        let day = record.sent_at.div_euclid(DAY_MILLIS);
        if last_day != Some(day) {
            items.push(day_divider(day.saturating_mul(DAY_MILLIS)));
            last_day = Some(day);
        }
        let reactions = by_message
            .get(&record.message_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        items.push(map_item(
            record,
            &participants,
            &parents,
            &media,
            reactions,
            &markers,
            own.as_deref(),
        ));
    }
    Ok(items)
}

fn map_item(
    record: &MessageRecord,
    participants: &HashMap<String, ParticipantRecord>,
    parents: &HashMap<&str, &MessageRecord>,
    media: &HashMap<String, MediaRecord>,
    reactions: &[ReactionRecord],
    markers: &[ReadMarkerRecord],
    own: Option<&str>,
) -> TimelineItemDto {
    let participant = participants.get(&record.sender_remote_id);
    let content = map_content(record, media);
    let reply_to = record
        .reply_to_message_id
        .as_deref()
        .and_then(|parent_id| parents.get(parent_id).copied())
        .map(|parent| Box::new(reply_preview(parent, participants, media)));

    let mut summaries: Vec<ReactionSummary> = Vec::new();
    for reaction in reactions {
        let by_me = own == Some(reaction.sender_remote_id.as_str());
        match summaries
            .iter_mut()
            .find(|summary| summary.key == reaction.emoji)
        {
            Some(summary) => {
                summary.count += 1;
                summary
                    .senders
                    .push(UserId(reaction.sender_remote_id.clone()));
                summary.by_me |= by_me;
            }
            None => summaries.push(ReactionSummary {
                key: reaction.emoji.clone(),
                count: 1,
                senders: vec![UserId(reaction.sender_remote_id.clone())],
                by_me,
            }),
        }
    }

    let read_by: Vec<UserId> = markers
        .iter()
        .filter(|marker| marker.up_to_message_id == record.message_id)
        .map(|marker| UserId(marker.remote_user_id.clone()))
        .collect();

    TimelineItemDto {
        internal_id: record.message_id.clone(),
        event_id: Some(EventId(record.message_id.clone())),
        sender: UserId(record.sender_remote_id.clone()),
        sender_display_name: participant.and_then(|participant| participant.display_name.clone()),
        sender_avatar: participant
            .and_then(|participant| participant.avatar_media_id.clone())
            .map(|media_id| MediaSource { media_id }),
        timestamp_millis: u64::try_from(record.sent_at).unwrap_or(0),
        content,
        send_state: send_state(record),
        is_own: record.is_own,
        reply_to,
        read_by,
        edited: record.edited_at.is_some(),
        reactions: summaries,
        transaction_id: record.txn_id.clone(),
        pinned: record.is_pinned,
    }
}

/// The quoted parent of a reply: same shape, without its own quote, reactions or receipts.
fn reply_preview(
    record: &MessageRecord,
    participants: &HashMap<String, ParticipantRecord>,
    media: &HashMap<String, MediaRecord>,
) -> TimelineItemDto {
    let participant = participants.get(&record.sender_remote_id);
    TimelineItemDto {
        internal_id: record.message_id.clone(),
        event_id: Some(EventId(record.message_id.clone())),
        sender: UserId(record.sender_remote_id.clone()),
        sender_display_name: participant.and_then(|participant| participant.display_name.clone()),
        sender_avatar: participant
            .and_then(|participant| participant.avatar_media_id.clone())
            .map(|media_id| MediaSource { media_id }),
        timestamp_millis: u64::try_from(record.sent_at).unwrap_or(0),
        content: map_content(record, media),
        send_state: send_state(record),
        is_own: record.is_own,
        reply_to: None,
        read_by: Vec::new(),
        edited: record.edited_at.is_some(),
        reactions: Vec::new(),
        transaction_id: record.txn_id.clone(),
        pinned: record.is_pinned,
    }
}

fn map_content(
    record: &MessageRecord,
    media: &HashMap<String, MediaRecord>,
) -> TimelineItemContent {
    if record.deleted_at.is_some() {
        return TimelineItemContent::Deleted;
    }
    let body = record.body.clone();
    match record.kind {
        StoreMessageKind::Text => TimelineItemContent::TextMessage {
            body: body.unwrap_or_default(),
            formatted_body: record.formatted.clone(),
            html_sanitized: false,
        },
        StoreMessageKind::System => TimelineItemContent::System {
            text: body.unwrap_or_default(),
        },
        StoreMessageKind::Location => TimelineItemContent::Location {
            geo_uri: body.unwrap_or_default(),
            description: None,
        },
        _ => {
            let media = record
                .media_id
                .as_deref()
                .and_then(|media_id| media.get(media_id));
            match media {
                Some(media) => media_content(record, media, body),
                // A media row that is missing (cache cleared, row pruned) still has text or a
                // caption to show; an empty bubble would be worse than the fallback.
                None => TimelineItemContent::TextMessage {
                    body: body.unwrap_or_default(),
                    formatted_body: record.formatted.clone(),
                    html_sanitized: false,
                },
            }
        }
    }
}

fn media_content(
    record: &MessageRecord,
    media: &MediaRecord,
    body: Option<String>,
) -> TimelineItemContent {
    TimelineItemContent::Media {
        source: MediaSource {
            media_id: media.media_id.clone(),
        },
        mime_type: media
            .mime
            .clone()
            .unwrap_or_else(|| "application/octet-stream".to_string()),
        size_bytes: media
            .size_bytes
            .map_or(0, |value| u64::try_from(value).unwrap_or(0)),
        body: body.or_else(|| media.file_name.clone()).unwrap_or_default(),
        media_kind: record.kind.as_str().to_string(),
        width: media.width.and_then(|value| u32::try_from(value).ok()),
        height: media.height.and_then(|value| u32::try_from(value).ok()),
        duration_ms: media
            .duration_ms
            .and_then(|value| u64::try_from(value).ok()),
        voice: record.kind == StoreMessageKind::Voice,
    }
}

fn send_state(record: &MessageRecord) -> alloy_protocol::EventSendState {
    use alloy_store::SendState;

    let transaction_id = record.txn_id.clone().unwrap_or_default();
    match record.send_state {
        Some(SendState::Queued) => alloy_protocol::EventSendState::Queued { transaction_id },
        Some(SendState::Sending) => alloy_protocol::EventSendState::Sending { transaction_id },
        Some(SendState::Failed) => {
            let extra = record.extra.as_ref();
            let error = extra
                .and_then(|value| value.get("send_error"))
                .and_then(|value| value.as_str())
                .unwrap_or("the message could not be sent")
                .to_string();
            let can_retry = extra
                .and_then(|value| value.get("can_retry"))
                .and_then(|value| value.as_bool())
                .unwrap_or(true);
            alloy_protocol::EventSendState::Failed { error, can_retry }
        }
        _ => alloy_protocol::EventSendState::Sent {
            event_id: Some(EventId(record.message_id.clone())),
        },
    }
}

fn day_divider(timestamp_millis: i64) -> TimelineItemDto {
    TimelineItemDto {
        internal_id: format!("day:{timestamp_millis}"),
        event_id: None,
        sender: UserId(String::new()),
        sender_display_name: None,
        sender_avatar: None,
        timestamp_millis: u64::try_from(timestamp_millis).unwrap_or(0),
        content: TimelineItemContent::DayDivider {
            timestamp_millis: u64::try_from(timestamp_millis).unwrap_or(0),
        },
        send_state: alloy_protocol::EventSendState::Sent { event_id: None },
        is_own: false,
        reply_to: None,
        read_by: Vec::new(),
        edited: false,
        reactions: Vec::new(),
        transaction_id: None,
        pinned: false,
    }
}

/// Prepends older history to an open timeline, backfilling through the connector when the store
/// has nothing older.
///
/// An empty window over a chat the store has never held is not the start of the conversation: the
/// UI asks for older history on an empty chat too, so that case asks the network for its newest
/// page, the same unanchored request the launch sync makes.
///
/// Returns `None` when older rows were added, and otherwise why paging stopped: the start of what
/// exists, or the reason this device cannot read this chat's history. An unreadable archive is an
/// answer, not a failure — only a real transport or store error is an `Err`.
pub async fn paginate_backwards(
    ctx: &EngineContext,
    room_id: &RoomId,
    count: usize,
) -> Result<Option<HistoryLimit>, EngineError> {
    let window = ctx
        .timelines
        .get(&room_id.0)
        .await
        .ok_or_else(|| EngineError::unavailable("the timeline is not open"))?;
    let count = u32::try_from(count).unwrap_or(u32::MAX).clamp(1, 200);

    let _pagination = window.pagination.lock().await;
    let oldest = {
        let items = window.items.lock().await;
        items.iter().find_map(|item| item.event_id.clone())
    };
    let chat = ctx
        .store
        .get_chat(&window.chat_id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found("chat"))?;

    let cursor = match &oldest {
        Some(event_id) => ctx
            .store
            .get_message(&event_id.0)
            .await
            .map_err(map_store)?
            .map(|record| (record.sent_at, record.message_id)),
        None => None,
    };

    let mut older = ctx
        .store
        .page_messages(&window.chat_id, cursor.clone(), count)
        .await
        .map_err(map_store)?;

    // `None` means the store already had older rows, so the network is not asked. `Some(anchor)`
    // means ask it: page before this remote message, or — for a chat both the window and the
    // store have never held — ask for its newest page with no anchor at all.
    let anchor = if !older.is_empty() {
        None
    } else if let Some(event_id) = &oldest {
        // A local message with no remote id cannot be paged before: the network has nothing to
        // anchor on, and an unanchored request would refetch the newest page this chat already
        // holds, so this is the start of what the device can read.
        ctx.store
            .get_message(&event_id.0)
            .await
            .map_err(map_store)?
            .and_then(|record| {
                record.remote_msg_id.map(|remote_msg_id| BackfillAnchor {
                    remote_msg_id,
                    sent_at: Some(record.sent_at),
                })
            })
            .map(Some)
    } else {
        Some(None)
    };
    // Set when the network would not hand over older history: `Start` when there is genuinely
    // nothing older, otherwise the reason this device cannot read it.
    let mut limit: Option<HistoryLimit> = None;
    if let (Some(anchor), Some(runtime)) = (anchor, ctx.accounts.get(&chat.account_id).await) {
        match runtime
            .connector
            .backfill(
                &chat.remote_chat_id,
                anchor,
                usize::try_from(count).unwrap_or(1),
            )
            .await
        {
            Ok(page) => {
                if !page.items.is_empty()
                    && let Err(err) = crate::actor::apply_messages_batch(
                        ctx,
                        &chat.account_id,
                        page.items,
                        false,
                        false,
                    )
                    .await
                {
                    tracing::warn!(chat = %chat.chat_id, error = %err.message, "failed to store older history");
                }
                older = ctx
                    .store
                    .page_messages(&window.chat_id, cursor, count)
                    .await
                    .map_err(map_store)?;
            }
            // A connector that cannot page history (Messenger's encrypted groups) answers
            // NotSupported every time the user scrolls up. That is the end of the reachable
            // conversation, not a failure worth a warning: the reason goes to the timeline.
            Err(alloy_connector::ConnectorError::NotSupported { .. }) => {
                let history = *runtime
                    .history
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                limit = Some(if history.pin_backup && !history.enrolled {
                    HistoryLimit::NotEnrolled
                } else {
                    HistoryLimit::NotInArchive
                });
                tracing::debug!(chat = %chat.chat_id, "this chat has no history to backfill");
            }
            // No archive at all is a capability of the account, never a warning.
            Err(alloy_connector::ConnectorError::PinBackupUnavailable) => {
                limit = Some(HistoryLimit::NoBackup);
                tracing::debug!(chat = %chat.chat_id, "this account has no encrypted archive");
            }
            Err(alloy_connector::ConnectorError::PinRejected { attempts_remaining }) => {
                limit = Some(HistoryLimit::PinRejected { attempts_remaining });
                tracing::debug!(chat = %chat.chat_id, "the archive rejected the PIN");
            }
            Err(alloy_connector::ConnectorError::PinLockedOut) => {
                limit = Some(HistoryLimit::LockedOut);
                tracing::debug!(chat = %chat.chat_id, "the archive PIN is locked");
            }
            Err(err) => {
                limit = Some(HistoryLimit::Unreadable);
                tracing::warn!(chat = %chat.chat_id, error = %err, "history backfill failed");
            }
        }
    }

    if older.is_empty() {
        return Ok(Some(limit.unwrap_or(HistoryLimit::Start)));
    }

    let account = ctx
        .store
        .get_account(&chat.account_id)
        .await
        .map_err(map_store)?;
    let prepended = map_messages(ctx, &window.chat_id, older, account.as_ref()).await?;

    let mut items = window.items.lock().await;
    let Some(combined) = merge_prepended_timeline(prepended, &items) else {
        return Ok(Some(limit.unwrap_or(HistoryLimit::Start)));
    };

    for diff in diff_values(&items, combined.clone(), |item: &TimelineItemDto| {
        item.internal_id.clone()
    }) {
        ctx.sink.emit(EngineEvent::TimelineDiff {
            subscription_id: window.subscription_id.clone(),
            room_id: room_id.clone(),
            diff: Box::new(diff),
        });
    }
    *items = combined;
    Ok(None)
}

/// Merges newly mapped older items ahead of `current`, dropping any item whose `event_id` is
/// already present in `current` (e.g. a live message that arrived during an unanchored backfill)
/// and keeping exactly one day divider per day boundary.
///
/// Returns `None` when every prepended message was already in `current`.
fn merge_prepended_timeline(
    prepended: Vec<TimelineItemDto>,
    current: &[TimelineItemDto],
) -> Option<Vec<TimelineItemDto>> {
    let existing_ids: HashSet<&str> = current
        .iter()
        .filter_map(|item| item.event_id.as_ref().map(|id| id.0.as_str()))
        .collect();

    let mut filtered = Vec::with_capacity(prepended.len());
    let mut pending_divider: Option<TimelineItemDto> = None;
    let mut last_prepended_day: Option<u64> = None;

    for item in prepended {
        if matches!(item.content, TimelineItemContent::DayDivider { .. }) {
            pending_divider = Some(item);
            continue;
        }
        let already_present = item
            .event_id
            .as_ref()
            .is_some_and(|id| existing_ids.contains(id.0.as_str()));
        if already_present {
            continue;
        }
        if let Some(divider) = pending_divider.take() {
            if let TimelineItemContent::DayDivider { timestamp_millis } = divider.content {
                last_prepended_day = Some(timestamp_millis);
            }
            filtered.push(divider);
        }
        filtered.push(item);
    }

    if filtered.is_empty() {
        return None;
    }

    // If `filtered` ends on the same day that `current` starts on, drop `current`'s leading
    // divider so the merged timeline has a single divider for that day.
    let skip_first_current = matches!(
        current.first().map(|item| &item.content),
        Some(TimelineItemContent::DayDivider { timestamp_millis })
            if Some(*timestamp_millis) == last_prepended_day
    );
    let current_slice = if skip_first_current {
        &current[1..]
    } else {
        current
    };

    let mut combined = Vec::with_capacity(filtered.len() + current_slice.len());
    combined.extend(filtered);
    combined.extend(current_slice.iter().cloned());
    Some(combined)
}
