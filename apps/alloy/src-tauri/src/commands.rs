//! Tauri IPC commands.

use std::future::Future;
use std::pin::Pin;

use crate::AppState;
use alloy_engine::EngineContext;
use alloy_engine::router::{AppEngine, Engine};
use alloy_protocol::{EngineCommand, EngineError, EngineEvent, EngineResponse};
use tauri::ipc::Channel;

#[tauri::command]
pub async fn alloy_invoke(
    command: EngineCommand,
    state: tauri::State<'_, AppState>,
) -> Result<EngineResponse, EngineError> {
    state.engine.handle(command).await
}

/// Stops every projection the page that owns the current webview left behind.
///
/// A reload (`Cmd+R`, HMR, Android WebView recreation) replaces the page without telling the
/// engine: the old room-list and each open timeline keep re-querying the store on every `Change`
/// and pushing diffs into a channel nobody reads, which is the duplicate-scan leak ENG-11 measured.
///
/// The timeline windows carry the subscription ids their tasks are registered under, so they are
/// drained and cancelled first; `SubscriptionRegistry::clear` then sweeps the room list and
/// anything else still registered.
pub(crate) async fn clear_projections(engine: &AppEngine) {
    let ctx = engine.context();
    for subscription in ctx.timelines.clear().await {
        ctx.subscriptions.cancel(&subscription).await;
    }
    if let Some(window) = ctx.room_list.clear().await {
        ctx.subscriptions.cancel(&window.subscription_id).await;
    }
    ctx.subscriptions.clear().await;
}

/// The replay a subscriber gets on subscribe and again after its event channel lagged.
///
/// Connection statuses are absolute, but every other event is an index-based diff: the ones a
/// lagged channel dropped cannot be recovered, so the engine re-publishes each open projection as
/// a full `Reset` through the sink. Queuing them in the sink (rather than returning them as this
/// snapshot's events) keeps them behind whatever the channel has not read yet, so they land last
/// and leave the webview's vectors exactly as the engine knows them.
pub(crate) fn replay_snapshot(
    ctx: EngineContext,
) -> impl FnMut() -> Pin<Box<dyn Future<Output = Vec<EngineEvent>> + Send>> + Send {
    move || {
        let ctx = ctx.clone();
        Box::pin(async move {
            ctx.resend_projections().await;
            ctx.accounts.connection_status_events().await
        })
    }
}

#[tauri::command]
pub async fn alloy_subscribe(
    on_event: Channel<EngineEvent>,
    state: tauri::State<'_, AppState>,
) -> Result<(), EngineError> {
    // A fresh channel means a fresh page: every `alloy_subscribe` call is the page's first, and
    // `TauriTransport::invoke` awaits this command before sending anything, so the subscriptions
    // the next command creates are the only ones left when it arrives. The previous page's
    // projections stop here instead of running next to the new page's for the rest of the session.
    clear_projections(&state.engine).await;

    let rx = state.engine.sink().subscribe();
    let ctx = state.engine.context().clone();

    // Subscribe before spawning so no live event is missed while the initial snapshot is read.
    // Replaying on subscribe and after `RecvError::Lagged` keeps the webview in sync with statuses
    // emitted during startup and with the full state of every projection behind any diff the
    // burst dropped.
    tokio::spawn(async move {
        alloy_engine::sink::forward_with_replay(rx, replay_snapshot(ctx), move |event| {
            on_event.send(event).is_ok()
        })
        .await;
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_engine::context::EngineContext;
    use alloy_engine::factory::DefaultConnectorFactory;
    use alloy_engine::projection::{subscribe_room_list, subscribe_timeline};
    use alloy_engine::sink::forward_with_replay;
    use alloy_protocol::{RoomId, VectorDiffDto};
    use alloy_storage::InMemorySecretStore;
    use alloy_store::{AccountState, ChatKind, ChatUpsert, Network, NewAccount, Store};
    use std::sync::Arc;

    const KEY: [u8; 32] = [3; 32];

    /// A real engine over an in-memory database, so the assertions are about the engine's own
    /// registries and event stream rather than a stand-in.
    async fn engine() -> (AppEngine, EngineContext, Store, RoomId) {
        let dir = std::env::temp_dir().join(format!("alloy-clear-ui-{}", std::process::id()));
        let store = Store::open_in_memory(KEY).expect("in-memory store");
        let secrets: Arc<dyn alloy_storage::SecretStore> = Arc::new(InMemorySecretStore::new());
        let factory = Arc::new(DefaultConnectorFactory::new(
            secrets.clone(),
            None,
            dir.clone(),
        ));
        let ctx = EngineContext::with_store(store.clone(), dir, secrets, factory);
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
        let chat_id = store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: account.account_id,
                remote_chat_id: "chat".to_string(),
                kind: ChatKind::Direct,
                title: Some("Chat".to_string()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(1_700_000_000_000),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("insert chat");
        (AppEngine::new(ctx.clone()), ctx, store, RoomId(chat_id))
    }

    #[test]
    fn a_reloaded_page_leaves_no_projection_running() {
        tauri::async_runtime::block_on(async {
            let (engine, ctx, _store, room) = engine().await;
            subscribe_room_list(&ctx, None)
                .await
                .expect("subscribe the room list");
            subscribe_timeline(&ctx, &room)
                .await
                .expect("open the timeline");
            assert_eq!(ctx.subscriptions.active_count().await, 2);

            // What the next page's `alloy_subscribe` does before it binds its own channel.
            clear_projections(&engine).await;
            assert_eq!(
                ctx.subscriptions.active_count().await,
                0,
                "the previous page's tasks must stop"
            );
            assert!(
                ctx.timelines.get(&room.0).await.is_none(),
                "its timeline window must be forgotten"
            );
            assert!(
                ctx.room_list.get().await.is_none(),
                "its room-list window must be forgotten"
            );

            // A store change must no longer reach a channel: nothing may re-query and emit.
            let mut events = ctx.sink.subscribe();
            ctx.bus.chats();
            ctx.bus.timeline(&room.0);
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
            assert!(
                events.try_recv().is_err(),
                "a cleared projection must not emit a diff for the next change"
            );
        });
    }

    #[test]
    fn a_lagged_webview_channel_gets_a_reset_for_every_projection() {
        // A single-threaded runtime makes the burst deterministic: the forwarder cannot run while
        // the test emits, so the receiver lag is guaranteed instead of racing a worker thread.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        runtime.block_on(async {
            let (_engine, ctx, _store, room) = engine().await;
            subscribe_room_list(&ctx, None)
                .await
                .expect("subscribe the room list");
            subscribe_timeline(&ctx, &room)
                .await
                .expect("open the timeline");

            // The production forwarder: its snapshot replays statuses and resets every projection.
            let (delivered_tx, mut delivered_rx) = tokio::sync::mpsc::unbounded_channel();
            let rx = ctx.sink.subscribe();
            let _forwarder = tokio::spawn(forward_with_replay(
                rx,
                replay_snapshot(ctx.clone()),
                move |event| delivered_tx.send(event).is_ok(),
            ));

            // Drain the two initial Resets so the next ones can only come from the lag path.
            let mut room_list_reset = false;
            let mut timeline_reset = false;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            while !(room_list_reset && timeline_reset) {
                let event = tokio::time::timeout_at(deadline, delivered_rx.recv())
                    .await
                    .expect("the initial replay")
                    .expect("an event");
                match event {
                    EngineEvent::RoomListDiff { diff, .. } => {
                        room_list_reset = matches!(diff.as_ref(), VectorDiffDto::Reset { .. });
                    }
                    EngineEvent::TimelineDiff { diff, .. } => {
                        timeline_reset = matches!(diff.as_ref(), VectorDiffDto::Reset { .. });
                    }
                    _ => {}
                }
            }

            // More events than the sink's capacity, emitted without yielding: the forwarder's
            // receiver must lag, and its next snapshot must republish both projections.
            for index in 0..1200 {
                ctx.sink.emit(EngineEvent::ToastNotice {
                    message: format!("burst-{index}"),
                    level: "info".to_string(),
                });
            }

            let mut room_list_reset = false;
            let mut timeline_reset = false;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            while !(room_list_reset && timeline_reset) {
                let event = tokio::time::timeout_at(deadline, delivered_rx.recv())
                    .await
                    .expect("a reset after the lag")
                    .expect("an event");
                match event {
                    EngineEvent::RoomListDiff { diff, .. } => {
                        room_list_reset = matches!(diff.as_ref(), VectorDiffDto::Reset { .. });
                    }
                    EngineEvent::TimelineDiff { diff, .. } => {
                        timeline_reset = matches!(diff.as_ref(), VectorDiffDto::Reset { .. });
                    }
                    _ => {}
                }
            }
        });
    }
}
