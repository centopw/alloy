use alloy_protocol::{RoomId, SubscriptionId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::task::AbortHandle;

/// One tracked background task and the room it belongs to, when it is scoped to one room.
#[derive(Debug)]
struct Subscription {
    handle: AbortHandle,
    room: Option<RoomId>,
}

/// The tracked tasks, plus the one room-list projection the UI may have open.
#[derive(Debug, Default)]
struct Inner {
    tasks: HashMap<SubscriptionId, Subscription>,
    /// The room list is one view: a reload replaces it rather than stacking a second task that
    /// would re-query the store on every change.
    room_list: Option<SubscriptionId>,
}

/// Tracks active background subscription tasks by `SubscriptionId`.
///
/// Cancelling a subscription aborts its corresponding background task immediately. Subscriptions
/// that are scoped to a room are also reachable by room, so closing a room can stop all of them.
///
/// An entry is not a promise that its task is alive: every task holds a [`SubscriptionGuard`] and
/// removes its own entry when it ends, however it ends — the change bus closing, an abort, or a
/// panic. The map therefore never grows past the number of live projections.
#[derive(Clone, Debug, Default)]
pub struct SubscriptionRegistry {
    inner: Arc<Mutex<Inner>>,
}

impl SubscriptionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a subscription with an explicit `AbortHandle`.
    pub async fn register(&self, id: SubscriptionId, handle: AbortHandle) {
        self.register_scoped(id, None, handle);
    }

    /// Registers a subscription that only makes sense while `room_id` is open, so closing that room
    /// can abort it.
    pub async fn register_for_room(
        &self,
        id: SubscriptionId,
        room_id: RoomId,
        handle: AbortHandle,
    ) {
        self.register_scoped(id, Some(room_id), handle);
    }

    /// Registers the room-list projection, aborting and forgetting the previous one.
    ///
    /// Returns the subscription it replaced, so the caller can tell the UI its old subscription is
    /// gone instead of leaving both tasks scanning the store on every chat change.
    pub async fn register_room_list(
        &self,
        id: SubscriptionId,
        handle: AbortHandle,
    ) -> Option<SubscriptionId> {
        let mut inner = self.lock();
        let replaced = inner.room_list.replace(id.clone());
        inner.tasks.insert(id, Subscription { handle, room: None });
        if let Some(replaced) = &replaced
            && let Some(old) = inner.tasks.remove(replaced)
        {
            old.handle.abort();
        }
        replaced
    }

    fn register_scoped(&self, id: SubscriptionId, room: Option<RoomId>, handle: AbortHandle) {
        let mut inner = self.lock();
        // If there was an existing handle with this ID, abort it first.
        if let Some(old) = inner.tasks.insert(id, Subscription { handle, room }) {
            old.handle.abort();
        }
    }

    /// Returns a guard that removes `id` when the task holding it ends.
    pub fn guard(&self, id: SubscriptionId) -> SubscriptionGuard {
        SubscriptionGuard {
            inner: Arc::clone(&self.inner),
            id,
        }
    }

    /// Cancels and removes a subscription by ID, aborting its background task.
    /// Returns `true` if a subscription existed and was aborted.
    pub async fn cancel(&self, id: &SubscriptionId) -> bool {
        let removed = {
            let mut inner = self.lock();
            if inner.room_list.as_ref() == Some(id) {
                inner.room_list = None;
            }
            inner.tasks.remove(id)
        };
        match removed {
            Some(subscription) => {
                subscription.handle.abort();
                true
            }
            None => false,
        }
    }

    /// Aborts every subscription scoped to `room_id` and returns how many were aborted.
    pub async fn cancel_room(&self, room_id: &RoomId) -> usize {
        let mut aborted = Vec::new();
        {
            let mut inner = self.lock();
            let matching: Vec<SubscriptionId> = inner
                .tasks
                .iter()
                .filter(|(_, subscription)| subscription.room.as_ref() == Some(room_id))
                .map(|(id, _)| id.clone())
                .collect();
            for id in matching {
                if let Some(subscription) = inner.tasks.remove(&id) {
                    aborted.push(subscription.handle);
                }
            }
        }
        let count = aborted.len();
        for handle in aborted {
            handle.abort();
        }
        count
    }

    /// Checks if a subscription is currently active in the registry.
    pub async fn is_active(&self, id: &SubscriptionId) -> bool {
        self.lock().tasks.contains_key(id)
    }

    /// Returns the number of currently tracked active subscriptions.
    pub async fn active_count(&self) -> usize {
        self.lock().tasks.len()
    }

    /// Aborts all active subscriptions and empties the registry.
    pub async fn clear(&self) {
        let drained: Vec<Subscription> = {
            let mut inner = self.lock();
            inner.room_list = None;
            inner
                .tasks
                .drain()
                .map(|(_, subscription)| subscription)
                .collect()
        };
        for subscription in drained {
            subscription.handle.abort();
        }
    }
}

/// Removes a subscription's registry entry when the task holding it ends.
#[derive(Debug)]
pub struct SubscriptionGuard {
    inner: Arc<Mutex<Inner>>,
    id: SubscriptionId,
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.tasks.remove(&self.id);
        if inner.room_list.as_ref() == Some(&self.id) {
            inner.room_list = None;
        }
    }
}
