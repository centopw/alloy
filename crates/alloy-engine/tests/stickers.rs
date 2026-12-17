#![cfg(feature = "testing")]

use alloy_connector::{
    ConnectionState, Connector, ConnectorError, ConnectorEvent, MediaRef, RemoteMessage,
    RemotePackKind, RemoteSticker, RemoteStickerPack, SessionBlob, StickerFormat, StickerLibrary,
    fake::{FAKE_CHAT_DIRECT, FAKE_SESSION_PREFIX, FakeConnector},
};
use alloy_engine::{
    AppEngine, Engine, EngineContext, accounts::start_with_connector,
    factory::FakeConnectorFactory, stickers::sync_library,
};
use alloy_protocol::{
    AccountId, EngineCommand as Cmd, EngineEvent, EngineResponse as Response, EventId, MediaSource,
    RoomId, StickerDto, StickerPackDto, StickerPackKindDto,
};
use alloy_store::{AccountState, MessageKind, Network, NewAccount, SendState, Store};
use base64::Engine as _;
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::broadcast, time::timeout};

// Two self-made 4x4 solid frames, red then blue.
const WEBP: &str = "UklGRoQAAABXRUJQVlA4WAoAAAACAAAAAwAAAwAAQU5JTQYAAAAAAAAAAABBTk1GKAAAAAAAAAAAAAMAAAMAAFAAAAJWUDhMDwAAAC8DwAAABxD9j/4HIqL/AQBBTk1GKAAAAAAAAAAAAAMAAAMAAFAAAABWUDhMDwAAAC8DwAAABxDR//4HIqL/AQA=";
const WAIT: Duration = Duration::from_secs(12);
fn webp() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(WEBP)
        .unwrap()
}
fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    image::DynamicImage::new_rgba8(900, 450)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}
fn media(id: &str) -> MediaRef {
    MediaRef {
        remote_ref: id.into(),
        mime: "image/png".into(),
        width: Some(4),
        height: Some(4),
        size_bytes: None,
        duration_ms: None,
        file_name: None,
        thumbnail: None,
        catalogue_sticker_id: None,
    }
}
fn library(format: StickerFormat) -> StickerLibrary {
    let mut file = media("file");
    file.thumbnail = Some(Box::new(media("thumb")));
    StickerLibrary {
        packs: vec![RemoteStickerPack {
            kind: RemotePackKind::Set,
            remote_set_id: Some("1".into()),
            short_name: Some("Copper".into()),
            title: "Copper".into(),
            hash: None,
            stickers: vec![RemoteSticker {
                remote_id: "doc".into(),
                remote_ref: "native".into(),
                media: file,
                emoji: Some("Cu".into()),
                format,
            }],
        }],
    }
}
struct Harness {
    engine: AppEngine,
    dir: tempfile::TempDir,
}
struct User {
    fake: Arc<FakeConnector>,
    room: RoomId,
    id: String,
}
async fn changed(events: &mut broadcast::Receiver<EngineEvent>) {
    timeout(WAIT, async {
        while !matches!(events.recv().await.unwrap(), EngineEvent::StickersChanged) {}
    })
    .await
    .unwrap()
}
impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = EngineContext::with_store(
            Store::open_in_memory([7; 32]).unwrap(),
            dir.path().to_owned(),
            Arc::new(alloy_storage::InMemorySecretStore::new()),
            Arc::new(FakeConnectorFactory::new()),
        );
        Self {
            engine: AppEngine::new(ctx),
            dir,
        }
    }
    fn ctx(&self) -> &EngineContext {
        self.engine.context()
    }
    async fn add(&self, id: &str, network: Network, lib: StickerLibrary) -> User {
        let account = self
            .ctx()
            .store
            .insert_account(NewAccount {
                account_id: Some(id.into()),
                network,
                remote_user_id: Some(id.into()),
                display_name: None,
                state: AccountState::Active,
            })
            .await
            .unwrap();
        let fake = Arc::new(FakeConnector::new());
        fake.restore(SessionBlob::new(
            format!("{FAKE_SESSION_PREFIX}{id}").into_bytes(),
        ))
        .await
        .unwrap();
        fake.set_sticker_library(lib).await;
        let mut events = self.engine.sink().subscribe();
        start_with_connector(self.ctx(), account, fake.clone(), None, Default::default())
            .await
            .unwrap();
        if network != Network::Messenger {
            changed(&mut events).await;
            timeout(WAIT, fake.sync_started.notified()).await.unwrap();
        }
        let chat = self
            .ctx()
            .store
            .list_chats(Some(id.into()), false, 30)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.remote_chat_id == FAKE_CHAT_DIRECT)
            .unwrap();
        User {
            fake,
            room: RoomId(chat.chat_id),
            id: id.into(),
        }
    }
    async fn tg(&self, format: StickerFormat) -> User {
        self.add("ada", Network::Telegram, library(format)).await
    }
    async fn meta(&self) -> User {
        self.add("bea", Network::Messenger, StickerLibrary::default())
            .await
    }
    async fn list(&self) -> (Vec<StickerPackDto>, Vec<StickerDto>) {
        let Response::StickersListed { packs, recent } =
            self.engine.handle(Cmd::ListStickers).await.unwrap()
        else {
            panic!()
        };
        (packs, recent)
    }
    async fn first(&self) -> StickerDto {
        self.list().await.0[0].stickers[0].clone()
    }
    async fn import(&self, data: &[u8]) -> Result<StickerDto, alloy_engine::EngineError> {
        let p = self.dir.path().join("demo.webp");
        fs::write(&p, data).unwrap();
        self.ctx().allow_attachment_path(&p).unwrap();
        let Response::StickerSaved { sticker } = self
            .engine
            .handle(Cmd::ImportSticker {
                file_path: p.to_string_lossy().into(),
            })
            .await?
        else {
            panic!()
        };
        Ok(sticker)
    }
    async fn send(&self, u: &User, s: &StickerDto) -> Result<String, alloy_engine::EngineError> {
        let Response::MessageQueued { txn_id } = self
            .engine
            .handle(Cmd::SendSticker {
                room_id: u.room.clone(),
                sticker_id: s.id.clone(),
                txn_id: None,
                reply_to: None,
            })
            .await?
        else {
            panic!()
        };
        Ok(txn_id)
    }
    async fn state(&self, txn: &str, state: SendState) -> alloy_store::MessageRecord {
        let mut bus = self.ctx().bus.subscribe();
        timeout(WAIT, async {
            loop {
                let msg = self
                    .ctx()
                    .store
                    .find_message_by_txn(txn)
                    .await
                    .unwrap()
                    .unwrap();
                if msg.send_state == Some(state) {
                    return msg;
                }
                bus.recv().await.unwrap();
            }
        })
        .await
        .unwrap()
    }
    async fn sent(&self, u: &User, s: &StickerDto) -> alloy_connector::OutgoingSticker {
        let txn = self.send(u, s).await.unwrap();
        self.state(&txn, SendState::Sent).await;
        u.fake.sent_messages().await.pop().unwrap().sticker.unwrap()
    }
    async fn logout(&self, u: &User) {
        self.engine
            .handle(Cmd::Logout {
                account_id: AccountId(u.id.clone()),
            })
            .await
            .unwrap();
    }
    async fn convert(&self, s: &StickerDto) -> (String, String) {
        let dir = self.dir.path().join("stickers");
        fs::create_dir_all(&dir).unwrap();
        let still = dir.join("still.png");
        let animated = dir.join("animation.webp");
        fs::write(&still, png()).unwrap();
        fs::write(&animated, webp()).unwrap();
        let a = animated.to_str().unwrap();
        let b = still.to_str().unwrap();
        self.ctx()
            .store
            .set_sticker_conversion(&s.id, Some(a), b)
            .await
            .unwrap();
        (a.into(), b.into())
    }
}

#[tokio::test]
async fn import_rejects_non_image_and_leaves_nothing() {
    let h = Harness::new();
    let dir = h.dir.path().join("stickers");
    for data in [
        vec![],
        vec![0; 25_000_000],
        png()[..40].to_vec(),
        b"%PDF-1.4".to_vec(),
    ] {
        assert!(!h.import(&data).await.unwrap_err().message.is_empty());
        assert!(!dir.exists() || fs::read_dir(&dir).unwrap().next().is_none());
    }
    if dir.exists() {
        fs::remove_dir(&dir).unwrap();
    }
    fs::write(&dir, b"blocked").unwrap();
    assert!(!h.import(&png()).await.unwrap_err().message.is_empty());
    assert!(h.list().await.0.is_empty());
}

async fn conversion_needed(network: Network) {
    let h = Harness::new();
    let mut lib = library(StickerFormat::Video);
    lib.packs[0].short_name = None;
    h.add("ada", Network::Telegram, lib).await;
    let u = h.add("bea", network, StickerLibrary::default()).await;
    let err = h.send(&u, &h.first().await).await.unwrap_err();
    assert_eq!(err.code, "invalid_input");
    assert_eq!(err.reason.as_deref(), Some("sticker_needs_conversion"));
    assert!(u.fake.sent_messages().await.is_empty());
    assert!(
        h.ctx()
            .store
            .pending_outbox_for_chat(&u.room.0)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(h.list().await.1.is_empty());
}
#[tokio::test]
async fn send_needs_conversion_reason_for_foreign_telegram_account() {
    conversion_needed(Network::Telegram).await
}
#[tokio::test]
async fn send_animated_to_messenger_without_conversion_is_rejected() {
    conversion_needed(Network::Messenger).await
}

#[tokio::test]
async fn failed_sync_rolls_back_media_and_library() {
    let h = Harness::new();
    let u = h.tg(StickerFormat::Static).await;
    let before = h.list().await;
    let ids = h.ctx().store.media_ids_for_account(&u.id).await.unwrap();
    let mut lib = library(StickerFormat::Video);
    lib.packs[0].stickers[0].media.remote_ref = "changed".into();
    lib.packs.push(lib.packs[0].clone());
    u.fake.set_sticker_library(lib).await;
    let rt = h.ctx().accounts.get(&u.id).await.unwrap();
    assert!(sync_library(h.ctx(), &rt).await.is_err());
    assert_eq!(before, h.list().await);
    assert_eq!(
        ids,
        h.ctx().store.media_ids_for_account(&u.id).await.unwrap()
    );
}

#[tokio::test]
async fn concurrent_sync_runs_once_more_not_twice() {
    let h = Harness::new();
    let u = h.tg(StickerFormat::Static).await;
    let mut events = h.engine.sink().subscribe();
    let hold = u.fake.sticker_gate.lock().await;
    u.fake
        .emit_event(ConnectorEvent::StickersChanged)
        .await
        .unwrap();
    timeout(WAIT, u.fake.sync_started.notified()).await.unwrap();
    for _ in 0..100 {
        u.fake
            .emit_event(ConnectorEvent::StickersChanged)
            .await
            .unwrap();
    }
    u.fake
        .emit_event(ConnectorEvent::Connection {
            state: ConnectionState::Connecting,
        })
        .await
        .unwrap();
    timeout(WAIT, async {
        while !matches!(
            events.recv().await.unwrap(),
            EngineEvent::ConnectionStatus {
                status: alloy_protocol::ConnectionStatus::Connecting,
                ..
            }
        ) {}
    })
    .await
    .unwrap();
    assert_eq!(u.fake.sticker_calls().await, 2);
    drop(hold);
    changed(&mut events).await;
    changed(&mut events).await;
    assert_eq!(u.fake.sticker_calls().await, 3);
}

#[tokio::test]
async fn evicted_pack_file_is_fetched_again_before_send() {
    let h = Harness::new();
    let tg = h.tg(StickerFormat::Static).await;
    let m = h.meta().await;
    tg.fake.set_media_bytes("file", png()).await;
    let s = h.first().await;
    let id = s.media_id.clone().unwrap();
    let Response::Media { path } = h
        .engine
        .handle(Cmd::GetMedia {
            source: MediaSource { media_id: id },
            kind: "file".into(),
            mime_type: None,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    fs::remove_file(&path).unwrap();
    let sent = h.sent(&m, &s).await;
    assert_eq!(sent.file.unwrap().path, path);
    assert_eq!(fs::read(path).unwrap(), png());
}
#[tokio::test]
async fn logout_keeps_saved_and_deletes_converted_pack_files() {
    let h = Harness::new();
    let u = h.tg(StickerFormat::Lottie).await;
    let (a, b) = h.convert(&h.first().await).await;
    let saved = h.import(&png()).await.unwrap();
    let gate = u.fake.sticker_gate.lock().await;
    u.fake
        .emit_event(ConnectorEvent::StickersChanged)
        .await
        .unwrap();
    timeout(WAIT, u.fake.sync_started.notified()).await.unwrap();
    let send_gate = u.fake.send_gate.lock().await;
    let txn = h.send(&u, &saved).await.unwrap();
    timeout(WAIT, u.fake.send_started.notified()).await.unwrap();
    timeout(WAIT, h.logout(&u)).await.unwrap();
    drop((gate, send_gate));
    assert!(!Path::new(&a).exists() && !Path::new(&b).exists());
    assert!(Path::new(saved.file_path.as_ref().unwrap()).exists());
    assert_eq!(h.first().await, saved);
    assert!(
        h.ctx()
            .store
            .find_message_by_txn(&txn)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        h.ctx()
            .store
            .media_ids_for_account(&u.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(h.list().await.0.len(), 1);
}

#[tokio::test]
async fn offline_retry_and_removed_queued_sticker() {
    let h = Harness::new();
    let u = h.meta().await;
    let saved = h.import(&png()).await.unwrap();
    let removed = h.import(&webp()).await.unwrap();
    u.fake
        .fail_sends(Some(ConnectorError::Network {
            message: "offline".into(),
        }))
        .await;
    let txn = h.send(&u, &saved).await.unwrap();
    timeout(WAIT, u.fake.send_started.notified()).await.unwrap();
    let other = h.send(&u, &removed).await.unwrap();
    timeout(WAIT, u.fake.send_started.notified()).await.unwrap();
    assert_eq!(
        h.state(&txn, SendState::Sending).await.kind,
        MessageKind::Sticker
    );
    h.engine
        .handle(Cmd::RemoveSticker {
            sticker_id: removed.id,
        })
        .await
        .unwrap();
    assert!(!Path::new(&removed.file_path.unwrap()).exists());
    u.fake.fail_sends(None).await;
    u.fake
        .emit_event(ConnectorEvent::Connection {
            state: ConnectionState::Online,
        })
        .await
        .unwrap();
    h.state(&txn, SendState::Sent).await;
    let failed = h.state(&other, SendState::Failed).await;
    assert!(failed.extra.unwrap().to_string().contains("sticker"));
    assert_eq!(u.fake.sent_messages().await.len(), 1);
}

#[tokio::test]
async fn restart_recovers_in_flight_sticker_once() {
    let h = Harness::new();
    let u = h.meta().await;
    let gate = u.fake.send_gate.lock().await;
    let txn = h.send(&u, &h.import(&png()).await.unwrap()).await.unwrap();
    timeout(WAIT, u.fake.send_started.notified()).await.unwrap();
    h.engine.stop().await;
    drop(gate);
    let ctx = h.ctx();
    let account = ctx.store.get_account(&u.id).await.unwrap().unwrap();
    start_with_connector(ctx, account, u.fake.clone(), None, Default::default())
        .await
        .unwrap();
    h.state(&txn, SendState::Sent).await;
    assert_eq!(u.fake.sent_messages().await.len(), 1);
    assert_eq!(u.fake.sent_messages().await[0].txn_id, txn);
}

#[tokio::test]
async fn save_failed_download_then_catalogue_survives_logout() {
    let h = Harness::new();
    let m = h.meta().await;
    let mut file = media("incoming");
    file.catalogue_sticker_id = Some("123".into());
    file.mime = "image/webp".into();
    let mut bus = h.ctx().bus.subscribe();
    m.fake
        .emit_event(ConnectorEvent::Message {
            message: RemoteMessage {
                remote_chat_id: FAKE_CHAT_DIRECT.into(),
                remote_msg_id: "1".into(),
                txn_id: None,
                sender_remote_id: "ada".into(),
                sender: None,
                is_own: false,
                sent_at: 1,
                edited_at: None,
                kind: alloy_connector::MessageKind::Sticker,
                body: Some("Cu".into()),
                formatted: None,
                reply_to_remote_msg_id: None,
                media: Some(file),
                pinned: false,
            },
        })
        .await
        .unwrap();
    timeout(WAIT,async{while !matches!(bus.recv().await.unwrap(),alloy_engine::projection::Change::Timeline(id) if id==m.room.0){}}).await.unwrap();
    let msg = h
        .ctx()
        .store
        .find_message_by_remote(&m.room.0, "1")
        .await
        .unwrap()
        .unwrap();
    let save = Cmd::SaveSticker {
        room_id: m.room.clone(),
        event_id: EventId(msg.message_id),
    };
    m.fake
        .fail_media(Some(ConnectorError::Network {
            message: "timeout".into(),
        }))
        .await;
    assert_eq!(
        h.engine.handle(save.clone()).await.unwrap_err().code,
        "network_error"
    );
    assert!(h.list().await.0.is_empty());
    assert!(fs::read_dir(h.ctx().media_dir()).unwrap().next().is_none());
    m.fake.fail_media(None).await;
    m.fake.set_media_bytes("incoming", png()).await;
    let Response::StickerSaved { sticker } = h.engine.handle(save).await.unwrap() else {
        panic!()
    };
    assert_eq!(sticker.emoji.as_deref(), Some("Cu"));
    let sent = h.sent(&m, &sticker).await;
    assert_eq!(sent.catalogue_id.as_deref(), Some("123"));
    assert_eq!(sent.file.unwrap().mime.as_deref(), Some("image/png"));
    h.engine.handle(Cmd::ClearMediaCache).await.unwrap();
    h.logout(&m).await;
    assert_eq!(fs::read(sticker.file_path.unwrap()).unwrap(), png());
}

#[tokio::test]
async fn sync_stores_library_and_seeds_recent_once() {
    let h = Harness::new();
    let mut lib = library(StickerFormat::Static);
    let mut recent = lib.packs[0].clone();
    recent.kind = RemotePackKind::Recent;
    recent.remote_set_id = None;
    recent.stickers[0].remote_id = "other".into();
    recent.stickers[0].media = media("other");
    recent.stickers[0].emoji = Some("recent".into());
    lib.packs.push(recent);
    let u = h.add("ada", Network::Telegram, lib.clone()).await;
    let (packs, items) = h.list().await;
    assert_eq!(packs.len(), 1);
    assert_eq!(items[0].emoji.as_deref(), Some("recent"));
    let id = packs[0].stickers[0].media_id.as_ref().unwrap();
    assert_eq!(
        h.ctx()
            .store
            .get_media(id)
            .await
            .unwrap()
            .unwrap()
            .thumbnail_ref
            .as_deref(),
        Some("thumb")
    );
    lib.packs[1].stickers.insert(
        0,
        library(StickerFormat::Static)
            .packs
            .remove(0)
            .stickers
            .remove(0),
    );
    u.fake.set_sticker_library(lib).await;
    let mut events = h.engine.sink().subscribe();
    u.fake
        .emit_event(ConnectorEvent::StickersChanged)
        .await
        .unwrap();
    changed(&mut events).await;
    assert_eq!(h.list().await, (packs, items));
    assert_eq!(
        h.ctx()
            .store
            .media_ids_for_account(&u.id)
            .await
            .unwrap()
            .len(),
        2
    );
}
#[tokio::test]
async fn list_dedupes_a_set_installed_on_two_accounts() {
    let h = Harness::new();
    h.tg(StickerFormat::Static).await;
    let first = h.first().await;
    h.add("bea", Network::Telegram, library(StickerFormat::Lottie))
        .await;
    assert_eq!(h.list().await.0.len(), 1);
    assert_eq!(h.first().await, first);
}
#[tokio::test]
async fn list_orders_saved_favourites_and_sets() {
    let h = Harness::new();
    let mut lib = library(StickerFormat::Static);
    let mut favourites = lib.packs[0].clone();
    favourites.kind = RemotePackKind::Favourites;
    favourites.remote_set_id = None;
    favourites.short_name = None;
    favourites.title = "Favourites".into();
    lib.packs.insert(0, favourites);
    h.add("ada", Network::Telegram, lib).await;
    let saved = h.import(&png()).await.unwrap();
    let (packs, _) = h.list().await;
    let kinds = packs.iter().map(|p| p.kind).collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            StickerPackKindDto::Saved,
            StickerPackKindDto::TelegramFavourites,
            StickerPackKindDto::TelegramSet,
        ]
    );
    assert_eq!(packs[0].stickers, [saved]);
}
#[tokio::test]
async fn send_to_same_account_carries_native_ref() {
    let h = Harness::new();
    let u = h.tg(StickerFormat::Lottie).await;
    let sent = h.sent(&u, &h.first().await).await;
    assert_eq!(sent.native_ref.as_deref(), Some("native"));
    assert_eq!(sent.remote_id.as_deref(), Some("doc"));
}
#[tokio::test]
async fn send_to_other_account_carries_short_name_not_ref() {
    let h = Harness::new();
    h.tg(StickerFormat::Video).await;
    let u = h
        .add("bea", Network::Telegram, StickerLibrary::default())
        .await;
    let sent = h.sent(&u, &h.first().await).await;
    assert_eq!(sent.native_ref, None);
    assert_eq!(sent.set_short_name.as_deref(), Some("Copper"));
    assert_eq!(sent.remote_id.as_deref(), Some("doc"));
}
#[tokio::test]
async fn send_after_conversion_carries_animated_and_still() {
    let h = Harness::new();
    h.tg(StickerFormat::Lottie).await;
    let m = h.meta().await;
    let s = h.first().await;
    let (a, b) = h.convert(&s).await;
    let sent = h.sent(&m, &s).await;
    assert_eq!(sent.animated_webp.unwrap().path, a);
    assert_eq!(sent.still.unwrap().path, b);
    assert!(sent.native_ref.is_none());
}
#[tokio::test]
async fn import_keeps_small_animated_webp_as_is() {
    let h = Harness::new();
    let m = h.meta().await;
    let s = h.import(&webp()).await.unwrap();
    assert!(s.converted);
    let sent = h.sent(&m, &s).await;
    assert_eq!(fs::read(sent.animated_webp.unwrap().path).unwrap(), webp());
    let still = sent.still.unwrap().path;
    assert_eq!(Some(&still), s.file_path.as_ref());
    assert_eq!(
        image::open(still).unwrap().to_rgba8().get_pixel(1, 1).0,
        [255, 0, 0, 255]
    );
}
#[tokio::test]
async fn sticker_send_shows_sending_then_sent() {
    let h = Harness::new();
    let m = h.meta().await;
    let s = h.import(&png()).await.unwrap();
    assert_eq!((s.width, s.height), (Some(512), Some(256)));
    let hold = m.fake.send_gate.lock().await;
    let txn = h.send(&m, &s).await.unwrap();
    timeout(WAIT, m.fake.send_started.notified()).await.unwrap();
    let echo = h.state(&txn, SendState::Sending).await;
    assert_eq!(echo.kind, MessageKind::Sticker);
    let file = h
        .ctx()
        .store
        .get_media(&echo.media_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    let cached = file.local_path.unwrap();
    assert!(Path::new(&cached).is_file());
    assert_ne!(Path::new(&cached), Path::new(s.file_path.as_ref().unwrap()));
    assert_eq!(
        fs::read(&cached).unwrap(),
        fs::read(s.file_path.as_ref().unwrap()).unwrap()
    );
    drop(hold);
    assert_eq!(
        h.state(&txn, SendState::Sent).await.kind,
        MessageKind::Sticker
    );
    assert_eq!(h.list().await.1, [s]);
}
#[tokio::test]
async fn rapid_sends_preserve_order() {
    let h = Harness::new();
    let m = h.meta().await;
    let s = h.import(&png()).await.unwrap();
    let hold = m.fake.send_gate.lock().await;
    let mut ids = vec![];
    for _ in 0..20 {
        ids.push(h.send(&m, &s).await.unwrap());
    }
    drop(hold);
    for id in &ids {
        h.state(id, SendState::Sent).await;
    }
    assert_eq!(
        ids,
        m.fake
            .sent_messages()
            .await
            .into_iter()
            .map(|s| s.txn_id)
            .collect::<Vec<_>>()
    );
}
#[tokio::test]
async fn save_from_telegram_keeps_reference_emoji_and_header_check() {
    let h = Harness::new();
    let u = h.tg(StickerFormat::Static).await;
    let mut good = media("incoming-tg");
    good.mime = "image/webp".into();
    u.fake.set_media_bytes("incoming-tg", png()).await;
    let mut bad = media("incoming-bad");
    bad.mime = "image/webp".into();
    u.fake
        .set_media_bytes("incoming-bad", b"%PDF-1.4 not an image".to_vec())
        .await;
    let mut bus = h.ctx().bus.subscribe();
    for (remote_id, media_ref, body) in [("1", good, Some("Cu".to_string())), ("2", bad, None)] {
        u.fake
            .emit_event(ConnectorEvent::Message {
                message: RemoteMessage {
                    remote_chat_id: FAKE_CHAT_DIRECT.into(),
                    remote_msg_id: remote_id.into(),
                    txn_id: None,
                    sender_remote_id: "ada".into(),
                    sender: None,
                    is_own: false,
                    sent_at: 1,
                    edited_at: None,
                    kind: alloy_connector::MessageKind::Sticker,
                    body,
                    formatted: None,
                    reply_to_remote_msg_id: None,
                    media: Some(media_ref),
                    pinned: false,
                },
            })
            .await
            .unwrap();
    }
    timeout(WAIT, async {
        loop {
            let a = h
                .ctx()
                .store
                .find_message_by_remote(&u.room.0, "1")
                .await
                .unwrap();
            let b = h
                .ctx()
                .store
                .find_message_by_remote(&u.room.0, "2")
                .await
                .unwrap();
            if a.is_some() && b.is_some() {
                break;
            }
            bus.recv().await.unwrap();
        }
    })
    .await
    .unwrap();
    let first = h
        .ctx()
        .store
        .find_message_by_remote(&u.room.0, "1")
        .await
        .unwrap()
        .unwrap();
    let Response::StickerSaved { sticker } = h
        .engine
        .handle(Cmd::SaveSticker {
            room_id: u.room.clone(),
            event_id: EventId(first.message_id),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let record = h
        .ctx()
        .store
        .get_sticker(&sticker.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.native_ref.as_deref(), Some("incoming-tg"));
    assert_eq!(record.native_account_id.as_deref(), Some("ada"));
    assert_eq!(record.emoji.as_deref(), Some("Cu"));
    assert_eq!(record.format, alloy_store::StickerFormat::Static);
    let saved_path = sticker.file_path.clone().unwrap();
    assert!(saved_path.ends_with(".png"));
    assert_eq!(fs::read(&saved_path).unwrap(), png());
    let sent = h.sent(&u, &sticker).await;
    assert_eq!(sent.native_ref.as_deref(), Some("incoming-tg"));
    assert!(sent.remote_id.is_none());
    let second = h
        .ctx()
        .store
        .find_message_by_remote(&u.room.0, "2")
        .await
        .unwrap()
        .unwrap();
    let before = fs::read_dir(h.dir.path().join("stickers")).unwrap().count();
    let err = h
        .engine
        .handle(Cmd::SaveSticker {
            room_id: u.room.clone(),
            event_id: EventId(second.message_id),
        })
        .await
        .unwrap_err();
    assert!(!err.message.is_empty());
    assert_eq!(
        fs::read_dir(h.dir.path().join("stickers")).unwrap().count(),
        before
    );
    assert_eq!(h.list().await.0[0].stickers.len(), 1);
}

#[tokio::test]
async fn large_library_and_long_unicode() {
    let h = Harness::new();
    let long = "Chào\u{301}🟠\u{200b}مرحبا".repeat(40);
    let mut lib = StickerLibrary::default();
    for i in 0..200 {
        let mut pack = library(StickerFormat::Static).packs.remove(0);
        pack.remote_set_id = Some(i.to_string());
        let mut s = pack.stickers.remove(0);
        for j in 0..120 {
            s.remote_id = format!("{i}-{j}");
            s.media.remote_ref = s.remote_id.clone();
            pack.stickers.push(s.clone());
        }
        lib.packs.push(pack);
    }
    lib.packs[0].title = long.clone();
    lib.packs[0].stickers[0].emoji = Some(long.clone());
    h.add("ada", Network::Telegram, lib).await;
    let t = Instant::now();
    let packs = h.list().await.0;
    let elapsed = t.elapsed();
    eprintln!("ListStickers: {elapsed:?}");
    // Debug builds are slower on CI; keep the optimized-build target strict.
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(1_000)
    } else {
        Duration::from_millis(300)
    };
    assert!(
        elapsed < budget,
        "ListStickers took {elapsed:?}, budget {budget:?}"
    );
    assert_eq!(packs.len(), 200);
    assert!(packs.iter().all(|p| p.stickers.len() == 120));
    assert_eq!(packs[0].title, long);
    assert_eq!(packs[0].stickers[0].emoji, Some(long));
}

mod conversion {
    use super::*;
    use image::{Rgba, RgbaImage};

    async fn setup() -> (Harness, String) {
        let h = Harness::new();
        h.tg(StickerFormat::Lottie).await;
        let id = h.first().await.id;
        fs::create_dir(h.dir.path().join("stickers")).unwrap();
        (h, id)
    }

    fn frame(h: &Harness, img: &RgbaImage) -> String {
        let dir = h.dir.path().join("temp_voice");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
        img.save(&path).unwrap();
        path.into_os_string().into_string().unwrap()
    }

    fn frames(h: &Harness, channel: usize) -> Vec<String> {
        [100, 200, 250]
            .map(|v| {
                let mut color = [0, 0, 0, 255];
                color[channel] = v;
                frame(h, &RgbaImage::from_pixel(32, 32, Rgba(color)))
            })
            .to_vec()
    }

    async fn convert(
        h: &Harness,
        id: &str,
        paths: Vec<String>,
    ) -> Result<bool, alloy_engine::EngineError> {
        let Response::StickerConverted {
            sticker_id,
            animated,
        } = h
            .engine
            .handle(Cmd::ConvertSticker {
                sticker_id: id.into(),
                frame_paths: paths,
                frame_ms: 33,
            })
            .await?
        else {
            panic!("expected StickerConverted")
        };
        assert_eq!(sticker_id, id);
        Ok(animated)
    }

    fn count(h: &Harness, dir: &str) -> usize {
        fs::read_dir(h.dir.path().join(dir)).unwrap().count()
    }

    async fn failed(h: &Harness, id: &str, paths: Vec<String>, code: &str, message: &str) {
        let before = h.ctx().store.get_sticker(id).await.unwrap().unwrap();
        assert!(before.animated_path.is_none() && before.still_path.is_none());
        let err = convert(h, id, paths).await.unwrap_err();
        assert_eq!(err.code, code);
        assert!(err.message.contains(message), "{err:?}");
        assert_eq!(count(h, "temp_voice"), 0);
        assert_eq!(count(h, "stickers"), 0);
        assert_eq!(
            h.ctx().store.get_sticker(id).await.unwrap().unwrap(),
            before
        );
    }

    #[tokio::test]
    async fn corrupt_png() {
        let (h, id) = setup().await;
        let p = frames(&h, 0);
        fs::write(&p[1], b"not PNG").unwrap();
        failed(&h, &id, p, "invalid_argument", "cannot decode frame").await;
    }

    #[tokio::test]
    async fn missing_frame() {
        let (h, id) = setup().await;
        let p = frames(&h, 0);
        fs::remove_file(&p[1]).unwrap();
        failed(&h, &id, p, "invalid_argument", "missing").await;
    }

    #[tokio::test]
    async fn mixed_and_empty() {
        let (h, id) = setup().await;
        let mut p = frames(&h, 0);
        p.push(frame(&h, &RgbaImage::new(9, 9)));
        failed(&h, &id, p, "invalid_argument", "inconsistent dimensions").await;
        failed(&h, &id, vec![], "invalid_argument", "no frames").await;
    }

    #[tokio::test]
    async fn outside_frames() {
        let (h, id) = setup().await;
        let outside = h.dir.path().join("outside.png");
        fs::write(&outside, b"private").unwrap();
        for path in [
            h.dir.path().join("temp_voice/../outside.png"),
            outside.clone(),
        ] {
            let mut p = frames(&h, 0);
            p.insert(1, path.to_string_lossy().into_owned());
            failed(&h, &id, p, "forbidden", "not allowed").await;
            assert_eq!(fs::read(&outside).unwrap(), b"private");
        }
    }

    #[tokio::test]
    async fn invalid_id_cannot_replace_files() {
        let (h, _) = setup().await;
        let outside = h.dir.path().join("outside.still.webp");
        fs::write(&outside, b"private").unwrap();
        assert_eq!(
            convert(&h, "../outside", frames(&h, 0))
                .await
                .unwrap_err()
                .code,
            "forbidden"
        );
        assert_eq!(
            convert(&h, &uuid::Uuid::new_v4().to_string(), frames(&h, 0))
                .await
                .unwrap_err()
                .code,
            "not_found"
        );
        assert_eq!(fs::read(outside).unwrap(), b"private");
        assert_eq!(count(&h, "temp_voice"), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unwritable_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (h, id) = setup().await;
        let dir = h.dir.path().join("stickers");
        let old = fs::metadata(&dir).unwrap().permissions();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let result = convert(&h, &id, frames(&h, 0)).await;
        fs::set_permissions(dir, old).unwrap();
        let err = result.unwrap_err();
        assert_eq!(err.code, "internal_error");
        assert!(err.message.contains("cannot write sticker"), "{err:?}");
        assert_eq!(count(&h, "temp_voice"), 0);
        assert_eq!(count(&h, "stickers"), 0);
    }

    #[tokio::test]
    async fn restart_removes_part_and_frame() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "stickers/a.anim.webp.1.part",
            "temp_voice/a.png",
            "temp_voice/voice.ogg",
        ] {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"unfinished").unwrap();
        }
        EngineContext::open(
            dir.path().to_owned(),
            Arc::new(alloy_storage::InMemorySecretStore::new()),
            Arc::new(FakeConnectorFactory::new()),
        )
        .await
        .unwrap();
        assert!(!dir.path().join("stickers/a.anim.webp.1.part").exists());
        assert!(!dir.path().join("temp_voice/a.png").exists());
        assert!(dir.path().join("temp_voice/voice.ogg").exists());
    }
    async fn pair(h: &Harness, id: &str) -> [u8; 4] {
        let row = h.ctx().store.get_sticker(id).await.unwrap().unwrap();
        let dir = h.dir.path().join("stickers");
        let anim = dir.join(format!("{id}.anim.webp"));
        let still = dir.join(format!("{id}.still.webp"));
        assert_eq!(row.animated_path.is_some(), anim.exists());
        assert_eq!(Path::new(row.animated_path.as_ref().unwrap()), anim);
        assert_eq!(Path::new(row.still_path.as_ref().unwrap()), still);
        let bytes = fs::read(anim).unwrap();
        let decoded = webp_animation::Decoder::new(&bytes).unwrap();
        let middle = decoded.into_iter().nth(1).unwrap();
        let pixel = image::open(still).unwrap().to_rgba8().get_pixel(0, 0).0;
        assert!(pixel == [200, 0, 0, 255] || pixel == [0, 200, 0, 255]);
        for (a, b) in middle.data()[..4].iter().zip(pixel) {
            assert!(a.abs_diff(b) < 10);
        }
        pixel
    }

    #[tokio::test]
    async fn single_frame_replaces_old_animation() {
        let (h, id) = setup().await;
        assert!(convert(&h, &id, frames(&h, 0)).await.unwrap());
        let path = frame(&h, &RgbaImage::new(8, 8));
        assert!(!convert(&h, &id, vec![path]).await.unwrap());
        let row = h.ctx().store.get_sticker(&id).await.unwrap().unwrap();
        assert!(row.animated_path.is_none());
        assert!(Path::new(&row.still_path.unwrap()).is_file());
        assert_eq!(count(&h, "stickers"), 1);
        assert_eq!(count(&h, "temp_voice"), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn same_sticker() {
        let (h, id) = setup().await;
        for round in 0..20 {
            let (a, b) = tokio::join!(
                convert(&h, &id, frames(&h, round % 2)),
                convert(&h, &id, frames(&h, (round + 1) % 2))
            );
            assert!(a.unwrap() && b.unwrap());
            pair(&h, &id).await;
        }
        assert_eq!(count(&h, "stickers"), 2);
        assert_eq!(count(&h, "temp_voice"), 0);
    }

    #[tokio::test]
    async fn failed_reconversion_preserves_previous_pair() {
        let (h, id) = setup().await;
        assert!(convert(&h, &id, frames(&h, 0)).await.unwrap());
        let row_before = h.ctx().store.get_sticker(&id).await.unwrap().unwrap();
        let still_before = fs::read(row_before.still_path.as_ref().unwrap()).unwrap();
        let anim_before = fs::read(row_before.animated_path.as_ref().unwrap()).unwrap();
        let anim = h.dir.path().join(format!("stickers/{id}.anim.webp"));
        let blocked = anim.with_extension("webp.part");
        fs::create_dir(&blocked).unwrap();
        let error = convert(&h, &id, frames(&h, 1)).await.unwrap_err();
        assert_eq!(error.code, "internal_error");
        let row_after = h.ctx().store.get_sticker(&id).await.unwrap().unwrap();
        assert_eq!(row_after, row_before);
        assert_eq!(
            fs::read(row_after.still_path.unwrap()).unwrap(),
            still_before
        );
        assert_eq!(fs::read(anim).unwrap(), anim_before);
        fs::remove_dir(blocked).unwrap();
        assert_eq!(count(&h, "stickers"), 2);
        assert_eq!(count(&h, "temp_voice"), 0);
    }

    #[tokio::test]
    async fn different_stickers() {
        let h = Harness::new();
        let mut lib = library(StickerFormat::Lottie);
        let mut second = lib.packs[0].stickers[0].clone();
        second.remote_id = "second".into();
        lib.packs[0].stickers.push(second);
        h.add("ada", Network::Telegram, lib).await;
        let id = h.first().await.id;
        let other = h
            .list()
            .await
            .0
            .into_iter()
            .flat_map(|p| p.stickers)
            .find(|s| s.id != id)
            .unwrap()
            .id;
        let (a, b) = tokio::join!(
            convert(&h, &id, frames(&h, 0)),
            convert(&h, &other, frames(&h, 1))
        );
        assert!(a.unwrap() && b.unwrap());
        assert_eq!(pair(&h, &id).await, [200, 0, 0, 255]);
        assert_eq!(pair(&h, &other).await, [0, 200, 0, 255]);
        assert_eq!(count(&h, "stickers"), 4);
        assert_eq!(count(&h, "temp_voice"), 0);
    }

    #[tokio::test]
    async fn motion_90() {
        let (h, id) = setup().await;
        let paths: Vec<_> = (0..90)
            .map(|i: i32| {
                let mut img = RgbaImage::new(512, 512);
                let cx = 76 + 4 * i;
                let cy = 256 + (140.0 * (i as f32 * 0.12).sin()) as i32;
                for y in cy - 64..=cy + 64 {
                    for x in cx - 64..=cx + 64 {
                        let d = (x - cx).pow(2) + (y - cy).pow(2);
                        if d <= 4096 {
                            img.put_pixel(
                                x as u32,
                                y as u32,
                                Rgba([
                                    220,
                                    (x - cx + 100) as u8,
                                    60,
                                    if d > 3600 { 128 } else { 255 },
                                ]),
                            );
                        }
                    }
                }
                frame(&h, &img)
            })
            .collect();
        let input: Vec<_> = paths.iter().map(std::path::PathBuf::from).collect();
        let start = Instant::now();
        let encoded = alloy_engine::stickers::encode_sticker(&input, 33, 500_000).unwrap();
        eprintln!("90 x 512x512 encode {:?}", start.elapsed());
        let start = Instant::now();
        assert!(convert(&h, &id, paths).await.unwrap());
        let elapsed = start.elapsed();
        let bytes = fs::read(h.dir.path().join(format!("stickers/{id}.anim.webp"))).unwrap();
        eprintln!("handler {elapsed:?}, {} bytes", bytes.len());
        assert!(bytes.len() < 500_000);
        assert_eq!(bytes, encoded.animated.unwrap());
        let decoder = webp_animation::Decoder::new(&bytes).unwrap();
        assert_eq!(decoder.dimensions(), (512, 512));
        let mut n = 0;
        for f in decoder {
            assert_eq!(f.data()[3], 0);
            if n == 0 || n > 20 {
                assert_eq!(
                    f.data()[(256 * 512 + 76) * 4 + 3],
                    if n == 0 { 255 } else { 0 }
                );
            }
            n += 1;
        }
        assert_eq!(n, 90);
        assert_eq!(count(&h, "temp_voice"), 0);
    }
}
