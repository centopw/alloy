#![cfg(feature = "testing")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alloy_connector::fake::FakeConnector;
use alloy_connector::{
    BackfillAnchor, Capabilities, Connector, ConnectorError, ConnectorEvent, LoginInput, LoginStep,
    MediaRef, Network as ConnectorNetwork, OutgoingMessage, Page, RemoteChat, RemoteMessage,
    RemoteUser, SendAck, SessionBlob,
};
use alloy_engine::factory::ConnectorFactory;
use alloy_engine::{AppEngine, Engine, EngineContext};
use alloy_protocol::{EngineCommand, EngineResponse, Network as ProtocolNetwork, RoomId};
use alloy_storage::{InMemorySecretStore, SecretStore};
use alloy_store::{AccountState, ChatKind, ChatUpsert, Network, NewAccount, Store};
use async_trait::async_trait;
use tokio::sync::mpsc::Sender;

const KEY: [u8; 32] = [7; 32];

struct LargeUploadConnector {
    inner: Arc<FakeConnector>,
}

#[async_trait]
impl Connector for LargeUploadConnector {
    fn network(&self) -> ConnectorNetwork {
        self.inner.network()
    }
    fn capabilities(&self) -> Capabilities {
        let mut caps = self.inner.capabilities();
        caps.max_upload_bytes = Some(256 * 1024 * 1024);
        caps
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
        self.inner.list_chats(cursor, limit).await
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

struct LargeUploadFactory {
    connector: Arc<FakeConnector>,
}

#[async_trait]
impl ConnectorFactory for LargeUploadFactory {
    async fn networks(&self) -> Vec<alloy_protocol::NetworkInfoDto> {
        Vec::new()
    }

    async fn create(
        &self,
        _network: ProtocolNetwork,
        _account_dir: PathBuf,
    ) -> Result<Arc<dyn Connector>, ConnectorError> {
        Ok(Arc::new(LargeUploadConnector {
            inner: self.connector.clone(),
        }))
    }
}

fn percentile_ms(samples: &mut [Duration], pct: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_unstable();
    let idx = ((samples.len() as f64 - 1.0) * pct).round() as usize;
    samples[idx.min(samples.len() - 1)].as_secs_f64() * 1000.0
}

async fn measure_jitter<F, Fut>(work: F) -> (usize, f64, f64)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let done = Arc::new(AtomicBool::new(false));
    let done_probe = done.clone();
    let tick = Duration::from_millis(2);
    let probe = tokio::spawn(async move {
        let mut delays = Vec::new();
        while !done_probe.load(Ordering::Relaxed) {
            let start = Instant::now();
            tokio::time::sleep(tick).await;
            let elapsed = start.elapsed();
            delays.push(elapsed.saturating_sub(tick));
        }
        delays
    });
    tokio::time::sleep(Duration::from_millis(6)).await;
    tokio::spawn(work()).await.expect("work task");
    done.store(true, Ordering::Relaxed);
    let mut delays = probe.await.expect("probe task");
    let count = delays.len();
    let p95 = percentile_ms(&mut delays, 0.95);
    let max = delays
        .last()
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    (count, p95, max)
}

#[test]
fn measure_100mib_attachment_copy_and_1000_file_eviction_jitter() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("single-worker runtime");

    rt.block_on(async {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_in_memory(KEY).expect("open store");
        let connector = Arc::new(FakeConnector::new());
        connector
            .fail_sends(Some(ConnectorError::Network {
                message: "offline".to_string(),
            }))
            .await;
        let factory: Arc<dyn ConnectorFactory> = Arc::new(LargeUploadFactory {
            connector: connector.clone(),
        });
        let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
        let ctx = EngineContext::with_store(
            store.clone(),
            dir.path().to_path_buf(),
            secrets,
            factory,
        )
        .allow_unrestricted_attachment_paths();

        let account = store
            .insert_account(NewAccount {
                account_id: None,
                network: Network::Fake,
                remote_user_id: Some("fake-self".to_string()),
                display_name: Some("Me".to_string()),
                state: AccountState::Active,
            })
            .await
            .expect("insert account");
        store
            .put_secret(&account.account_id, b"alloy-fake-session:v1:fake-self")
            .await
            .expect("store session");
        let chat_id = store
            .upsert_chat(ChatUpsert {
                stickers_as_photos: false,
                account_id: account.account_id.clone(),
                remote_chat_id: "fake-chat-direct".to_string(),
                kind: ChatKind::Direct,
                title: Some("Ada".to_string()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(1_000),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("insert chat");

        let engine = Arc::new(AppEngine::new(ctx.clone()));
        engine.start().await.expect("start engine");

        // 1. 100 MiB attachment copy
        let big_file = dir.path().join("big_100mib.bin");
        {
            use std::io::Write as _;
            let mut f = std::fs::File::create(&big_file).expect("create 100MiB file");
            let chunk = vec![0xABu8; 1024 * 1024];
            for _ in 0..100 {
                f.write_all(&chunk).expect("write 1MiB");
            }
            f.sync_all().expect("sync");
        }

        let big_path = big_file.to_string_lossy().into_owned();
        let engine_copy = engine.clone();
        let chat_id_copy = chat_id.clone();
        let (copy_samples, copy_p95, copy_max) = measure_jitter(move || async move {
            // Fast copy-on-write filesystems (APFS) can copy 100 MiB in ~15 ms, too brief for the
            // 5 ms timer probe to gather >= 5 samples in one shot. Repeat real copies until at
            // least 60 ms has elapsed so the jitter assertion exercises real work without flapping.
            let min_window = Duration::from_millis(60);
            let started = Instant::now();
            loop {
                let res = engine_copy
                    .handle(EngineCommand::SendAttachment {
                        room_id: RoomId(chat_id_copy.clone()),
                        file_path: big_path.clone(),
                        mime_type: Some("application/octet-stream".to_string()),
                        body: None,
                        txn_id: None,
                    })
                    .await
                    .expect("send attachment");
                assert!(matches!(res, EngineResponse::MessageQueued { .. }));
                if started.elapsed() >= min_window {
                    break;
                }
            }
        })
        .await;

        // 2. 1,000-file cache eviction pass
        let media_dir = ctx.media_dir();
        std::fs::create_dir_all(&media_dir).expect("create media dir");
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"media_cache":{"cap_bytes":102400}}"#,
        )
        .expect("write settings");
        let payload = vec![0xCDu8; 4096];
        for i in 0..1000 {
            let p = media_dir.join(format!("cached_{i:04}.bin"));
            std::fs::write(&p, &payload).expect("write cached file");
        }

        let ctx_evict = ctx.clone();
        let (evict_samples, evict_p95, evict_max) = measure_jitter(move || async move {
            let removed = alloy_engine::cache::enforce_cap(&ctx_evict)
                .await
                .expect("enforce_cap");
            assert!(removed >= 950, "expected >= 950 removed, got {removed}");
        })
        .await;

        println!(
            "JITTER_BENCH copy_100mib: samples={copy_samples} p95={copy_p95:.2}ms max={copy_max:.2}ms"
        );
        println!(
            "JITTER_BENCH evict_1000files: samples={evict_samples} p95={evict_p95:.2}ms max={evict_max:.2}ms"
        );
        assert!(
            copy_samples >= 5,
            "timer probe must keep firing during 100 MiB copy (got {copy_samples} samples)"
        );
        assert!(
            copy_max < 100.0,
            "single-worker timer stalled for {copy_max:.2}ms during 100 MiB copy"
        );
        assert!(
            evict_samples >= 3,
            "timer probe must keep firing during 1,000-file eviction (got {evict_samples} samples)"
        );
        assert!(
            evict_max < 100.0,
            "single-worker timer stalled for {evict_max:.2}ms during 1,000-file eviction"
        );
    });
}

#[tokio::test]
async fn concurrent_enforce_cap_calls_coalesce_and_enforce_cap_bytes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Store::open_in_memory(KEY).expect("open store");
    let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
    let factory: Arc<dyn ConnectorFactory> = Arc::new(LargeUploadFactory {
        connector: Arc::new(FakeConnector::new()),
    });
    let ctx = EngineContext::with_store(store, dir.path().to_path_buf(), secrets, factory);

    let cap: u64 = 100 * 1024;
    let media_dir = ctx.media_dir();
    std::fs::create_dir_all(&media_dir).expect("create media dir");
    std::fs::write(
        dir.path().join("settings.json"),
        format!(r#"{{"media_cache":{{"cap_bytes":{cap}}}}}"#),
    )
    .expect("write settings");

    let payload = vec![0x42u8; 4096];
    for i in 0..500 {
        std::fs::write(media_dir.join(format!("item_{i:04}.bin")), &payload)
            .expect("write cache item");
    }

    let before_passes = alloy_engine::cache::eviction_passes(&ctx);
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let task_ctx = ctx.clone();
        set.spawn(async move { alloy_engine::cache::enforce_cap(&task_ctx).await });
    }
    let mut total_removed = 0u64;
    while let Some(res) = set.join_next().await {
        let removed = res.expect("join").expect("enforce_cap");
        total_removed += removed;
    }

    let passes = alloy_engine::cache::eviction_passes(&ctx) - before_passes;
    assert!(
        (1..=2).contains(&passes),
        "20 concurrent enforce_cap calls must coalesce into 1 active + at most 1 follow-up pass, got {passes}"
    );
    assert!(
        total_removed >= 470,
        "expected >= 470 evicted files, got {total_removed}"
    );

    let remaining_bytes: u64 = std::fs::read_dir(&media_dir)
        .expect("read media_dir")
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum();
    assert!(
        remaining_bytes <= cap,
        "remaining cache size {remaining_bytes} exceeds cap {cap}"
    );
}
