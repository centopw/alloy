use std::future::Future;

use alloy_protocol::EngineEvent;
use tokio::sync::broadcast;

const DEFAULT_CAPACITY: usize = 1024;

/// Clone-able event sink wrapping a tokio broadcast channel for fan-out.
#[derive(Clone, Debug)]
pub struct EventSink {
    sender: broadcast::Sender<EngineEvent>,
}

impl EventSink {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        Self { sender }
    }

    /// Emits an event to all active subscribers.
    ///
    /// If there are no receivers, the send error is ignored.
    pub fn emit(&self, event: EngineEvent) {
        let _ = self.sender.send(event);
    }

    /// Subscribes to the broadcast stream, returning a new `broadcast::Receiver`.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.sender.subscribe()
    }

    /// Returns the number of active receivers.
    pub fn receiver_count(&self) -> usize {
        self.sender.receiver_count()
    }
}

impl Default for EventSink {
    fn default() -> Self {
        Self::new()
    }
}

/// Forwards events from `rx` to `send`, replaying `snapshot()` immediately on subscribe and again
/// whenever the receiver lags behind (`RecvError::Lagged`).
///
/// The caller must call [`EventSink::subscribe`] before starting this loop so events emitted while
/// the initial snapshot is read are not missed.
pub async fn forward_with_replay<S, Fut, F>(
    mut rx: broadcast::Receiver<EngineEvent>,
    mut snapshot: S,
    mut send: F,
) where
    S: FnMut() -> Fut,
    Fut: Future<Output = Vec<EngineEvent>>,
    F: FnMut(EngineEvent) -> bool,
{
    for event in snapshot().await {
        if !send(event) {
            return;
        }
    }
    loop {
        match rx.recv().await {
            Ok(event) => {
                if !send(event) {
                    break;
                }
            }
            // A slow webview missed events. Ending the loop here would freeze the UI until
            // the window reloads, so keep forwarding and replay current status snapshots so
            // dropped ConnectionStatus transitions are never stuck stale.
            Err(broadcast::error::RecvError::Lagged(dropped)) => {
                tracing::warn!(dropped, "webview event stream lagged");
                // Throw away what is still queued. Relative to the snapshot below these events
                // are stale — anything index-based that survives them would be applied to a
                // vector that missed the dropped ones — and leaving them in a full channel makes
                // every event the snapshot queues displace one the receiver was about to read,
                // which lags the receiver again instead of catching it up.
                loop {
                    match rx.try_recv() {
                        Ok(_) => {}
                        Err(broadcast::error::TryRecvError::Empty) => break,
                        Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                        Err(broadcast::error::TryRecvError::Closed) => return,
                    }
                }
                for event in snapshot().await {
                    if !send(event) {
                        return;
                    }
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use alloy_protocol::{AccountId, ConnectionStatus};

    use super::*;

    fn status_event(account: &str, status: ConnectionStatus) -> EngineEvent {
        EngineEvent::ConnectionStatus {
            account_id: AccountId(account.to_string()),
            status,
        }
    }

    #[tokio::test]
    async fn forward_with_replay_sends_snapshot_and_replays_after_lag() {
        let sink = EventSink::with_capacity(2);
        let latest = Arc::new(Mutex::new(vec![status_event(
            "acc-1",
            ConnectionStatus::Connected,
        )]));
        let rx = sink.subscribe();

        let (delivered_tx, mut delivered_rx) = tokio::sync::mpsc::unbounded_channel();
        let latest_for_task = latest.clone();
        let forwarder = tokio::spawn(async move {
            forward_with_replay(
                rx,
                move || {
                    let latest = latest_for_task.clone();
                    async move { latest.lock().unwrap().clone() }
                },
                move |event| delivered_tx.send(event).is_ok(),
            )
            .await;
        });

        // Initial snapshot arrives immediately without any new emit.
        let first = tokio::time::timeout(std::time::Duration::from_secs(2), delivered_rx.recv())
            .await
            .expect("initial replay")
            .expect("event");
        assert_eq!(first, status_event("acc-1", ConnectionStatus::Connected));

        // Update cached status and overflow the tiny broadcast buffer so the receiver lags.
        *latest.lock().unwrap() = vec![status_event(
            "acc-1",
            ConnectionStatus::Reconnecting {
                attempt: 2,
                next_retry_millis: 4_000,
            },
        )];
        for i in 0..8 {
            sink.emit(EngineEvent::ToastNotice {
                message: format!("burst-{i}"),
                level: "info".to_string(),
            });
        }

        // After lag, the forwarder must replay the latest ConnectionStatus snapshot.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut saw_replayed = false;
        while let Ok(Some(event)) = tokio::time::timeout_at(deadline, delivered_rx.recv()).await {
            if event
                == status_event(
                    "acc-1",
                    ConnectionStatus::Reconnecting {
                        attempt: 2,
                        next_retry_millis: 4_000,
                    },
                )
            {
                saw_replayed = true;
                break;
            }
        }
        assert!(saw_replayed, "expected ConnectionStatus replay after lag");

        drop(delivered_rx);
        sink.emit(EngineEvent::ToastNotice {
            message: "close".to_string(),
            level: "info".to_string(),
        });
        let _ = forwarder.await;
    }
}
