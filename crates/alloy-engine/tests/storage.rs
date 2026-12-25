//! The bounded media cache, thumbnails through the engine, and the startup sweep.
//!
//! Everything runs against the real `AppEngine` and the fake connector, so a test sees the same
//! paths the app does: a message lands in the store through the actor, `GetMedia` downloads
//! through the connector seam, and the cache is a real directory on disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use alloy_connector::fake::{FAKE_CODE, FakeConnector};
use alloy_connector::{ConnectorError, ConnectorEvent, MediaRef, MessageKind, RemoteMessage};
use alloy_engine::factory::FakeConnectorFactory;
use alloy_engine::sweep::{SweepReport, sweep};
use alloy_engine::{AppEngine, Engine, EngineContext};
use alloy_protocol::{
    Account, EngineCommand, EngineResponse, LoginInputDto, LoginStepDto, MediaSource, Network,
};
use alloy_storage::{InMemorySecretStore, SecretStore};
use alloy_store::{MediaRecord, Store};
use tempfile::TempDir;

const KEY: [u8; 32] = [7; 32];
const WAIT: Duration = Duration::from_secs(10);
const CHAT: &str = "fake-chat-direct";

struct Harness {
    engine: AppEngine,
    dir: TempDir,
    factory: Arc<FakeConnectorFactory>,
    _secrets: Arc<dyn SecretStore>,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let secrets: Arc<dyn SecretStore> = Arc::new(InMemorySecretStore::new());
        let factory = Arc::new(FakeConnectorFactory::new());
        let store = Store::open_in_memory(KEY).expect("open store");
        let ctx = EngineContext::with_store(
            store,
            dir.path().to_path_buf(),
            secrets.clone(),
            factory.clone(),
        );
        Self {
            engine: AppEngine::new(ctx),
            dir,
            factory,
            _secrets: secrets,
        }
    }

    fn media_dir(&self) -> PathBuf {
        self.dir.path().join("media")
    }

    fn connector(&self) -> Arc<FakeConnector> {
        self.factory.last().expect("the account's connector")
    }
}

async fn submit(
    engine: &AppEngine,
    login_id: &alloy_protocol::LoginId,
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
    let (login_id, step) = match engine
        .handle(EngineCommand::BeginLogin {
            network: Network::Fake,
        })
        .await
        .expect("begin login")
    {
        EngineResponse::LoginStep { login_id, step } => (login_id, step),
        other => panic!("unexpected response: {other:?}"),
    };
    assert_eq!(step, LoginStepDto::PhoneNumber);
    let step = submit(
        engine,
        &login_id,
        LoginInputDto::PhoneNumber {
            phone: "+15550100".to_string(),
        },
    )
    .await;
    assert!(matches!(step, LoginStepDto::Code { .. }));
    let step = submit(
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

fn media(remote_ref: &str, mime: &str) -> MediaRef {
    MediaRef {
        catalogue_sticker_id: None,
        remote_ref: remote_ref.to_string(),
        mime: mime.to_string(),
        size_bytes: None,
        width: None,
        height: None,
        duration_ms: None,
        file_name: None,
        thumbnail: None,
    }
}

/// Delivers a message carrying `media` through the connector's live event channel, exactly as a
/// network would, and returns the stored media row once the actor has written it.
async fn receive_media(
    harness: &Harness,
    account_id: &str,
    remote_msg_id: &str,
    media: MediaRef,
) -> MediaRecord {
    let connector = harness.connector();
    connector
        .emit_event(ConnectorEvent::Message {
            message: RemoteMessage {
                remote_chat_id: CHAT.to_string(),
                remote_msg_id: remote_msg_id.to_string(),
                txn_id: None,
                sender_remote_id: "fake-user-ada".to_string(),
                sender: None,
                is_own: false,
                sent_at: 1_700_000_000_000,
                edited_at: None,
                kind: MessageKind::Image,
                body: None,
                formatted: None,
                reply_to_remote_msg_id: None,
                media: Some(media),
                pinned: false,
            },
        })
        .await
        .expect("deliver the message");

    let store = &harness.engine.context().store;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(chat) = store
            .find_chat(account_id, CHAT)
            .await
            .expect("find the chat")
            && let Some(message) = store
                .find_message_by_remote(&chat.chat_id, remote_msg_id)
                .await
                .expect("find the message")
            && let Some(media_id) = message.media_id
            && let Some(row) = store.get_media(&media_id).await.expect("read media")
        {
            return row;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the message's media row never appeared"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn get(
    engine: &AppEngine,
    media_id: &str,
    kind: &str,
    mime: Option<&str>,
) -> Result<String, String> {
    match engine
        .handle(EngineCommand::GetMedia {
            source: MediaSource {
                media_id: media_id.to_string(),
            },
            kind: kind.to_string(),
            mime_type: mime.map(str::to_string),
        })
        .await
    {
        Ok(EngineResponse::Media { path }) => Ok(path),
        Ok(other) => panic!("unexpected response: {other:?}"),
        Err(err) => Err(err.message),
    }
}

fn write_settings(harness: &Harness, settings: serde_json::Value) {
    std::fs::write(
        harness.dir.path().join("settings.json"),
        serde_json::to_string(&settings).expect("serialize settings"),
    )
    .expect("write settings");
}

fn age_file(path: &Path, by: Duration) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open cached file");
    file.set_modified(SystemTime::now() - by)
        .expect("set an older mtime");
}

// === Task 9: thumbnails through the engine ===

#[tokio::test]
async fn a_messages_thumbnail_reference_is_stored_with_its_own_type() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let mut full = media("tg:photo-9", "video/mp4");
    full.thumbnail = Some(Box::new(media("tg:photo-9:small", "image/jpeg")));

    let row = receive_media(&harness, &account.id.0, "msg-thumb", full).await;
    assert_eq!(row.thumbnail_ref.as_deref(), Some("tg:photo-9:small"));
    assert_eq!(
        row.thumbnail_mime.as_deref(),
        Some("image/jpeg"),
        "the preview's own type, not the video row's mime"
    );
    assert!(row.thumbnail_path.is_none(), "nothing fetched yet");

    // A message without a preview keeps both columns empty.
    let plain = receive_media(
        &harness,
        &account.id.0,
        "msg-doc",
        media("tg:doc-1", "application/pdf"),
    )
    .await;
    assert!(plain.thumbnail_ref.is_none());
    assert!(plain.thumbnail_mime.is_none());
}

#[tokio::test]
async fn a_thumbnail_request_fetches_the_preview_into_its_own_cache_entry() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let mut full = media("tg:photo-10", "video/mp4");
    full.thumbnail = Some(Box::new(media("tg:photo-10:small", "image/jpeg")));
    let row = receive_media(&harness, &account.id.0, "msg-thumb-2", full).await;

    let path = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("fetch the thumbnail");
    assert_eq!(
        Path::new(&path),
        harness.media_dir().join(format!("{}.t.jpg", row.media_id)),
        "the preview is cached as jpeg, never as the row's mp4"
    );
    assert_eq!(
        std::fs::read(&path).expect("read the thumbnail"),
        b"fake-media:tg:photo-10:small:image/jpeg",
        "the network's preview reference was what got fetched"
    );
    let stored = harness
        .engine
        .context()
        .store
        .get_media(&row.media_id)
        .await
        .expect("read media")
        .expect("row");
    assert_eq!(stored.thumbnail_path.as_deref(), Some(path.as_str()));
    assert!(stored.local_path.is_none(), "the full file was not touched");

    // A second request is served from the cache: the fake would return the same bytes, but the
    // row's cached path is what answers it.
    let again = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("cached thumbnail");
    assert_eq!(again, path);
}

#[tokio::test]
async fn a_thumbnail_request_without_a_preview_falls_back_to_the_full_file() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let row = receive_media(
        &harness,
        &account.id.0,
        "msg-no-thumb",
        media("tg:video-1", "video/mp4"),
    )
    .await;

    let path = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("thumbnail falls back");
    assert_eq!(
        Path::new(&path),
        harness.media_dir().join(format!("{}.mp4", row.media_id)),
        "with no preview pointer the full file is served"
    );
    assert_eq!(
        std::fs::read(&path).expect("read the file"),
        b"fake-media:tg:video-1:video/mp4"
    );
}

async fn cached_image(
    h: &Harness,
    mime: &str,
    extension: &str,
    preview: bool,
) -> (String, PathBuf) {
    let account = login(&h.engine).await;
    let row = receive_media(h, &account.id.0, "photo", media("photo", mime)).await;
    std::fs::create_dir_all(h.media_dir()).unwrap();
    let id = row.media_id;
    let path = h.media_dir().join(format!("{id}.{extension}"));
    let stored = Some(path.to_string_lossy().into_owned());
    let store = &h.engine.context().store;
    if preview {
        store
            .set_media_thumbnail_path(&id, stored, Some(mime.into()))
            .await
            .unwrap();
    } else {
        store
            .set_media_local_path(&id, stored, None, None)
            .await
            .unwrap();
    }
    (id, path)
}

#[tokio::test]
async fn a_missing_preview_generates_an_upright_thumbnail_and_preserves_the_full_jpeg() {
    use image::ImageEncoder;
    let h = Harness::new();
    let (id, full) = cached_image(&h, "image/jpeg", "jpg", false).await;
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
    // Little-endian TIFF, one SHORT entry for orientation 6 (90 degrees clockwise).
    encoder
        .set_exif_metadata(vec![
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ])
        .unwrap();
    let photo = image::RgbImage::from_fn(1600, 800, |x, _| {
        image::Rgb([if x < 800 { 255 } else { 0 }, 0, 0])
    });
    encoder.encode_image(&photo).unwrap();
    std::fs::write(&full, &bytes).unwrap();
    let thumb = get(&h.engine, &id, "thumbnail", None).await.unwrap();
    assert_eq!(Path::new(&thumb), h.media_dir().join(format!("{id}.t.jpg")));
    let upright = image::open(&thumb).unwrap().into_rgb8();
    assert_eq!(upright.dimensions(), (400, 800));
    assert!(upright.get_pixel(200, 100)[0] > 240);
    assert!(upright.get_pixel(200, 700)[0] < 15);
    sweep(h.engine.context()).await.unwrap();
    let row = h
        .engine
        .context()
        .store
        .get_media(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.thumbnail_path.as_deref(), Some(thumb.as_str()));
    assert!(Path::new(&thumb).is_file());
    let file = get(&h.engine, &id, "file", None).await.unwrap();
    assert_eq!(Path::new(&file), full);
    assert_eq!(std::fs::read(file).unwrap(), bytes);
}

#[tokio::test]
async fn an_oversized_cached_preview_is_replaced_in_place() {
    let h = Harness::new();
    let (id, path) = cached_image(&h, "image/jpeg", "t.jpg", true).await;
    image::RgbImage::new(1200, 300).save(&path).unwrap();
    let thumb = get(&h.engine, &id, "thumbnail", None).await.unwrap();
    assert_eq!(Path::new(&thumb), path);
    assert_eq!(image::image_dimensions(path).unwrap(), (800, 200));
}

#[tokio::test]
async fn a_small_preview_needs_only_its_header() {
    let h = Harness::new();
    let (id, path) = cached_image(&h, "image/png", "t.png", true).await;
    image::RgbaImage::new(32, 32).save(&path).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let pixels = bytes.windows(4).position(|s| s == b"IDAT").unwrap();
    bytes.truncate(pixels + 4);
    std::fs::write(&path, &bytes).unwrap();
    assert!(image::open(&path).is_err());
    let thumb = get(&h.engine, &id, "thumbnail", None).await.unwrap();
    assert_eq!(Path::new(&thumb), path);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[tokio::test]
async fn png_and_webp_thumbnails_keep_alpha() {
    for (mime, ext) in [("image/png", "png"), ("image/webp", "webp")] {
        let h = Harness::new();
        let (id, path) = cached_image(&h, mime, ext, false).await;
        image::RgbaImage::from_pixel(1000, 250, image::Rgba([1, 2, 3, 77]))
            .save(&path)
            .unwrap();
        let thumb = get(&h.engine, &id, "thumbnail", None).await.unwrap();
        let pixels = image::open(thumb).unwrap().into_rgba8();
        assert_eq!(pixels.dimensions(), (800, 200));
        assert_eq!(pixels.get_pixel(0, 0)[3], 77);
    }
}

#[tokio::test]
async fn gif_and_video_fallbacks_keep_the_original_path() {
    for (mime, ext, data) in [
        ("image/gif", "gif", b"GIF89a".as_slice()),
        ("video/mp4", "mp4", b"\0\0\0\x18ftypmp42"),
    ] {
        let h = Harness::new();
        let (id, path) = cached_image(&h, mime, ext, false).await;
        std::fs::write(&path, data).unwrap();
        let thumb = get(&h.engine, &id, "thumbnail", None).await.unwrap();
        assert_eq!(Path::new(&thumb), path);
        assert_eq!(std::fs::read(path).unwrap(), data);
    }
}

#[tokio::test]
async fn a_file_request_is_unaffected_by_the_kind_field() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let mut full = media("tg:photo-11", "image/jpeg");
    full.thumbnail = Some(Box::new(media("tg:photo-11:small", "image/jpeg")));
    let row = receive_media(&harness, &account.id.0, "msg-file", full).await;

    let path = get(&harness.engine, &row.media_id, "file", None)
        .await
        .expect("fetch the full file");
    assert_eq!(
        Path::new(&path),
        harness.media_dir().join(format!("{}.jpg", row.media_id))
    );
    assert_eq!(
        std::fs::read(&path).expect("read the file"),
        b"fake-media:tg:photo-11:image/jpeg",
        "kind file fetches the message's own reference, not the preview"
    );
}

#[tokio::test]
async fn an_expired_preview_falls_back_to_the_full_file_instead_of_erroring() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let mut full = media("tg:photo-12", "image/jpeg");
    full.thumbnail = Some(Box::new(media("tg:photo-12:expired", "image/jpeg")));
    let row = receive_media(&harness, &account.id.0, "msg-expired", full).await;

    harness
        .connector()
        .fail_media_containing(
            "expired",
            Some(ConnectorError::Network {
                message: "the preview URL expired".to_string(),
            }),
        )
        .await;
    let path = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("a dead preview is not a user-visible failure");
    assert_eq!(
        Path::new(&path),
        harness.media_dir().join(format!("{}.jpg", row.media_id))
    );
    assert_eq!(
        std::fs::read(&path).expect("read the fallback file"),
        b"fake-media:tg:photo-12:image/jpeg"
    );
}

#[tokio::test]
async fn video_poster_is_bounded_by_its_own_format() {
    let h = Harness::new();
    let account = login(&h.engine).await;
    let mut video = media("video", "video/mp4");
    video.thumbnail = Some(Box::new(media("poster", "image/jpeg")));
    let row = receive_media(&h, &account.id.0, "video", video).await;
    let poster = get(&h.engine, &row.media_id, "thumbnail", None)
        .await
        .unwrap();
    image::RgbImage::new(1200, 600).save(&poster).unwrap();
    let thumb = get(&h.engine, &row.media_id, "thumbnail", None)
        .await
        .unwrap();
    assert_eq!(image::image_dimensions(thumb).unwrap(), (800, 400));
}

#[tokio::test]
async fn expired_preview_is_bounded_from_the_cached_full_photo() {
    let h = Harness::new();
    let account = login(&h.engine).await;
    let mut photo = media("photo", "image/jpeg");
    photo.thumbnail = Some(Box::new(media("expired", "image/jpeg")));
    let row = receive_media(&h, &account.id.0, "photo", photo).await;
    let full = get(&h.engine, &row.media_id, "file", None).await.unwrap();
    image::RgbImage::new(1600, 800).save(&full).unwrap();
    h.connector()
        .fail_media_containing(
            "expired",
            Some(ConnectorError::Network {
                message: "expired preview".into(),
            }),
        )
        .await;
    let thumb = get(&h.engine, &row.media_id, "thumbnail", None)
        .await
        .unwrap();
    assert_eq!(
        Path::new(&thumb),
        h.media_dir().join(format!("{}.t.jpg", row.media_id))
    );
    assert_eq!(image::image_dimensions(thumb).unwrap(), (800, 400));
    assert_eq!(image::image_dimensions(full).unwrap(), (1600, 800));
}

// === Task 10: cache cap and mtime LRU ===

/// Downloads `remote_msg_id`'s media into the cache and returns its row and path.
async fn cached_file(
    harness: &Harness,
    account_id: &str,
    remote_msg_id: &str,
    remote_ref: &str,
) -> (String, PathBuf) {
    let row = receive_media(
        harness,
        account_id,
        remote_msg_id,
        media(remote_ref, "image/jpeg"),
    )
    .await;
    let path = get(&harness.engine, &row.media_id, "file", None)
        .await
        .expect("download");
    (row.media_id, PathBuf::from(path))
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).expect("stat the cached file").len()
}

#[tokio::test]
async fn the_cap_evicts_the_oldest_file_and_clears_its_row_together() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;

    // Two equally sized files. A cap of one file plus a byte fits the first alone, so the second
    // download pushes the total over and the older file goes.
    let (old_id, old_path) = cached_file(&harness, &account.id.0, "msg-old", "tg:old1").await;
    write_settings(
        &harness,
        serde_json::json!({ "media_cache": { "cap_bytes": file_len(&old_path) + 1 } }),
    );
    age_file(&old_path, Duration::from_secs(3_600));
    let (new_id, new_path) = cached_file(&harness, &account.id.0, "msg-new", "tg:old2").await;

    let store = &harness.engine.context().store;
    let old_row = store.get_media(&old_id).await.expect("read").expect("row");
    assert!(!old_path.exists(), "the oldest file was evicted");
    assert_eq!(old_row.local_path, None, "the row and its file go together");
    assert_eq!(old_row.sha256, None);
    assert_eq!(old_row.fetched_at, None);
    assert!(new_path.exists(), "the newest file stays");
    let new_row = store.get_media(&new_id).await.expect("read").expect("row");
    assert_eq!(
        new_row.local_path.as_deref(),
        Some(new_path.to_str().unwrap())
    );
}

#[tokio::test]
async fn a_cache_hit_touches_the_file_and_moves_it_to_the_back_of_the_order() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let (first_id, first_path) = cached_file(&harness, &account.id.0, "msg-touch", "tg:tt1").await;
    let (second_id, second_path) =
        cached_file(&harness, &account.id.0, "msg-touch2", "tg:tt2").await;
    age_file(&first_path, Duration::from_secs(7_200));
    age_file(&second_path, Duration::from_secs(3_600));

    // Opening the older file again is a cache hit: the touch refreshes its mtime, so the other
    // file becomes the oldest.
    let served = get(&harness.engine, &first_id, "file", None)
        .await
        .expect("cache hit");
    assert_eq!(Path::new(&served), first_path);
    let touched = std::fs::metadata(&first_path)
        .expect("stat")
        .modified()
        .expect("mtime");
    assert!(
        SystemTime::now()
            .duration_since(touched)
            .unwrap_or_default()
            < Duration::from_secs(60),
        "a cache hit moves the file to the back of the eviction order"
    );

    // The cap fits the touched file and the newcomer together, so only the stale file goes.
    write_settings(
        &harness,
        serde_json::json!({ "media_cache": { "cap_bytes": file_len(&second_path) * 2 + 1 } }),
    );
    let _ = cached_file(&harness, &account.id.0, "msg-touch3", "tg:tt3").await;

    assert!(first_path.exists(), "the recently used file survives");
    assert!(!second_path.exists(), "the stale file was evicted instead");
    let second_row = harness
        .engine
        .context()
        .store
        .get_media(&second_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(second_row.local_path, None);
}

#[tokio::test]
async fn eviction_of_a_thumbnail_clears_only_the_thumbnail_columns() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;

    // One row with both files cached; the thumbnail is the older of the two.
    let mut previewed = media("tg:both1", "image/jpeg");
    previewed.thumbnail = Some(Box::new(media("tg:both1-small", "image/png")));
    let row = receive_media(&harness, &account.id.0, "msg-previewed", previewed).await;
    let full_path = get(&harness.engine, &row.media_id, "file", None)
        .await
        .expect("fetch the full file");
    let thumb_path = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("fetch the thumbnail");
    age_file(Path::new(&thumb_path), Duration::from_secs(7_200));
    age_file(Path::new(&full_path), Duration::from_secs(3_600));

    // The newcomer is the same size as the full file, so a cap of two files plus a byte fits
    // both and forces exactly the older thumbnail out.
    write_settings(
        &harness,
        serde_json::json!({ "media_cache": {
            "cap_bytes": file_len(Path::new(&full_path)) * 2 + 1
        } }),
    );
    let _ = cached_file(&harness, &account.id.0, "msg-previewed-2", "tg:both2").await;

    let stored = harness
        .engine
        .context()
        .store
        .get_media(&row.media_id)
        .await
        .expect("read")
        .expect("row");
    assert!(
        !Path::new(&thumb_path).exists(),
        "the thumbnail was evicted"
    );
    assert_eq!(stored.thumbnail_path, None, "its column was cleared");
    assert_eq!(
        stored.local_path.as_deref(),
        Some(full_path.as_str()),
        "a thumbnail eviction never touches the full-file columns"
    );
    assert_eq!(
        stored.thumbnail_ref.as_deref(),
        Some("tg:both1-small"),
        "the network pointer stays so the thumbnail can be fetched again"
    );
}

#[tokio::test]
async fn an_evicted_file_is_fetched_again_on_the_next_request() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let (row_id, path) = cached_file(&harness, &account.id.0, "msg-race", "tg:race1").await;

    write_settings(
        &harness,
        serde_json::json!({ "media_cache": { "cap_bytes": file_len(&path) + 1 } }),
    );
    // A second, equally sized download trips the cap and evicts the first file.
    let _ = cached_file(&harness, &account.id.0, "msg-race-2", "tg:race2").await;
    assert!(!path.exists(), "the cap evicted the file");

    // The next view re-fetches: a cleared row is a cache miss, never a broken reference.
    let again = get(&harness.engine, &row_id, "file", None)
        .await
        .expect("re-fetch after eviction");
    assert_eq!(again, path);
    assert_eq!(
        std::fs::read(&again).expect("read"),
        b"fake-media:tg:race1:image/jpeg"
    );
}

// === MEDIA-4: a cancelled send releases its copied file ===

#[tokio::test]
async fn cancelling_a_queued_attachment_deletes_the_engines_own_copy() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    // The upload keeps failing, so the send stays queued long enough to cancel.
    harness
        .connector()
        .fail_sends(Some(ConnectorError::Network {
            message: "offline".to_string(),
        }))
        .await;

    let picked = harness.dir.path().join("picked.png");
    std::fs::write(&picked, b"the bytes of the picked file").expect("write picked file");
    let ctx = harness.engine.context();
    ctx.allow_attachment_path(&picked).expect("allow the pick");

    let queued = harness
        .engine
        .handle(EngineCommand::SendAttachment {
            room_id: alloy_protocol::RoomId(chat_id(&harness, &account.id.0).await),
            file_path: picked.to_string_lossy().into_owned(),
            mime_type: Some("image/png".to_string()),
            body: None,
            txn_id: None,
        })
        .await
        .expect("queue the attachment");
    let EngineResponse::MessageQueued { txn_id } = queued else {
        panic!("expected a queued message, got {queued:?}");
    };

    let stored_path = wait_for_attachment_path(&harness, &account.id.0, &txn_id).await;
    assert!(
        Path::new(&stored_path).is_file(),
        "the engine copied the file for the upload"
    );
    assert_ne!(
        Path::new(&stored_path),
        picked.as_path(),
        "the copy lives in the engine's own directory"
    );

    harness
        .engine
        .handle(EngineCommand::CancelSend {
            room_id: alloy_protocol::RoomId(chat_id(&harness, &account.id.0).await),
            txn_id: txn_id.clone(),
        })
        .await
        .expect("cancel the send");

    assert!(
        !Path::new(&stored_path).exists(),
        "cancelling is final: the queued copy is deleted with the row"
    );
    assert!(picked.exists(), "the user's original is never touched");
}

#[tokio::test]
async fn cancelling_a_queued_text_message_deletes_nothing() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    harness
        .connector()
        .fail_sends(Some(ConnectorError::Network {
            message: "offline".to_string(),
        }))
        .await;
    let room = alloy_protocol::RoomId(chat_id(&harness, &account.id.0).await);
    let queued = harness
        .engine
        .handle(EngineCommand::SendText {
            room_id: room.clone(),
            body: "hello".to_string(),
            reply_to: None,
            txn_id: None,
        })
        .await
        .expect("queue the text");
    let EngineResponse::MessageQueued { txn_id } = queued else {
        panic!("expected a queued message, got {queued:?}");
    };

    harness
        .engine
        .handle(EngineCommand::CancelSend {
            room_id: room,
            txn_id,
        })
        .await
        .expect("cancel the send");
    // A text send has no attachment, so nothing on disk is touched; the directory still holds
    // whatever else it held.
    assert!(harness.dir.path().is_dir());
}

async fn chat_id(harness: &Harness, account_id: &str) -> String {
    harness
        .engine
        .context()
        .store
        .find_chat(account_id, CHAT)
        .await
        .expect("find the chat")
        .expect("the chat exists")
        .chat_id
}

/// Waits for the queued row's attachment path, which the account's worker may still be claiming
/// when the command returns.
async fn wait_for_attachment_path(harness: &Harness, account_id: &str, txn_id: &str) -> String {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let chat_id = chat_id(harness, account_id).await;
        if let Some(path) = harness
            .engine
            .context()
            .store
            .pending_outbox_for_chat(&chat_id)
            .await
            .expect("pending queue")
            .into_iter()
            .find(|item| item.txn_id == txn_id)
            .and_then(|item| {
                item.payload
                    .get("attachment")?
                    .get("path")?
                    .as_str()
                    .map(str::to_string)
            })
        {
            return path;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the queued attachment never appeared"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// === Task 11: startup sweep ===

#[tokio::test]
async fn the_sweep_removes_litter_and_clears_rows_whose_files_are_gone() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let (kept_id, kept_path) = cached_file(&harness, &account.id.0, "msg-kept", "tg:kept").await;
    let (stale_id, stale_path) =
        cached_file(&harness, &account.id.0, "msg-stale", "tg:stale").await;

    let media_dir = harness.media_dir();
    let partial = media_dir.join("deadbeef.0000-part.part");
    let orphan = media_dir.join("orphan.bin");
    std::fs::write(&partial, b"half a download").expect("plant a partial");
    std::fs::write(&orphan, b"nobody's file").expect("plant an orphan");
    std::fs::create_dir_all(media_dir.join("voice")).expect("voice dir");
    let voice = media_dir.join("voice/note.opus");
    std::fs::write(&voice, b"a sent voice note").expect("plant a voice note");
    std::fs::remove_file(&stale_path).expect("the referenced file vanished");

    let report: SweepReport = sweep(harness.engine.context()).await.expect("sweep");
    assert_eq!(report.partials_removed, 1);
    assert_eq!(report.orphans_removed, 1);
    assert_eq!(report.rows_cleared, 1);

    assert!(!partial.exists(), "the partial download was removed");
    assert!(!orphan.exists(), "the unreferenced file was removed");
    assert!(kept_path.exists(), "a referenced file survives");
    assert!(voice.exists(), "media/voice/ is not cache and is untouched");

    let store = &harness.engine.context().store;
    let stale = store
        .get_media(&stale_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(stale.local_path, None);
    assert_eq!(stale.fetched_at, None);
    let kept = store.get_media(&kept_id).await.expect("read").expect("row");
    assert_eq!(
        kept.local_path.as_deref(),
        Some(kept_path.to_str().unwrap())
    );
}

#[tokio::test]
async fn the_sweep_clears_a_missing_thumbnail_without_touching_the_full_file() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let mut previewed = media("tg:both", "image/jpeg");
    previewed.thumbnail = Some(Box::new(media("tg:both:small", "image/jpeg")));
    let row = receive_media(&harness, &account.id.0, "msg-both", previewed).await;
    let full_path = get(&harness.engine, &row.media_id, "file", None)
        .await
        .expect("fetch the file");
    let thumb_path = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("fetch the thumbnail");
    std::fs::remove_file(&thumb_path).expect("the thumbnail vanished");

    sweep(harness.engine.context()).await.expect("sweep");

    let row = harness
        .engine
        .context()
        .store
        .get_media(&row.media_id)
        .await
        .expect("read")
        .expect("row");
    assert!(
        row.thumbnail_path.is_none(),
        "the stale thumbnail was cleared"
    );
    assert_eq!(
        row.local_path.as_deref(),
        Some(full_path.as_str()),
        "the full file columns are untouched"
    );
}

#[tokio::test]
async fn opening_the_engine_sweeps_before_any_account_runs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let media_dir = dir.path().join("media");
    std::fs::create_dir_all(&media_dir).expect("media dir");
    let partial = media_dir.join("stale.part");
    std::fs::write(&partial, b"litter").expect("plant litter");

    let ctx = EngineContext::open(
        dir.path().to_path_buf(),
        Arc::new(InMemorySecretStore::new()) as Arc<dyn SecretStore>,
        Arc::new(FakeConnectorFactory::new()),
    )
    .await
    .expect("open the engine");
    assert!(!partial.exists(), "open sweeps the cache directory");
    let _ = ctx;
}

// === Task 12/13: the encrypted archive ===

use alloy_engine::maintenance::gate as reclaim_gate;
use alloy_store::NewMedia;

fn archive_root(folder: &Path) -> PathBuf {
    folder.join("alloy")
}

/// Every file under the archive root, as `shard/name` (or `key.blob`), sorted.
fn archive_files(folder: &Path) -> Vec<String> {
    let root = archive_root(folder);
    let mut names = Vec::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return names;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            for file in std::fs::read_dir(entry.path()).expect("shard").flatten() {
                names.push(format!("{name}/{}", file.file_name().to_string_lossy()));
            }
        } else {
            names.push(name);
        }
    }
    names.sort();
    names
}

async fn set_archive(harness: &Harness, folder: &Path, enabled: bool) -> Result<(), String> {
    let value = serde_json::json!({ "enabled": enabled, "folder": folder });
    match harness
        .engine
        .handle(EngineCommand::SetSetting {
            key: "archive".to_string(),
            value_json: serde_json::to_string(&value).expect("serialize"),
        })
        .await
    {
        Ok(EngineResponse::SettingSet { .. }) => Ok(()),
        Ok(other) => panic!("unexpected response: {other:?}"),
        Err(err) => Err(err.message),
    }
}

/// The archive is written by a background task: wait for it to finish the jobs it was handed,
/// so "never archived" is an assertion about the writer, not a race with it.
async fn writer_idle(harness: &Harness) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while harness.engine.context().archive.pending() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the archive writer never drained its queue"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_cache_miss_reads_the_archive_with_no_connector_call() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");

    let (media_id, path) = cached_file(&harness, &account.id.0, "msg-arch", "tg:arch1").await;
    writer_idle(&harness).await;
    let names = archive_files(folder.path());
    assert!(
        names.contains(&"key.blob".to_string()),
        "key.blob: {names:?}"
    );
    assert!(
        names.iter().any(|name| name.contains('/')),
        "a sealed chunk was written: {names:?}"
    );

    // The cache entry is gone, as eviction would leave it, and the network is unreachable: only
    // the archive can answer. Any connector call would fail, so success proves there was none.
    std::fs::remove_file(&path).expect("evict the cache file");
    harness
        .connector()
        .fail_media(Some(ConnectorError::Network {
            message: "offline".to_string(),
        }))
        .await;

    let served = get(&harness.engine, &media_id, "file", None)
        .await
        .expect("the archive serves the file");
    assert_eq!(
        Path::new(&served),
        path,
        "the file is restored into the cache"
    );
    assert_eq!(
        std::fs::read(&served).expect("read the restored file"),
        b"fake-media:tg:arch1:image/jpeg"
    );
}

#[tokio::test]
async fn a_failing_archive_folder_never_fails_the_download() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");

    // Replace the archive root with a file: every write and the existence check now fail.
    let root = archive_root(folder.path());
    std::fs::remove_dir_all(&root).expect("remove the archive root");
    std::fs::write(&root, b"not a folder").expect("plant a file");

    let (_, path) = cached_file(&harness, &account.id.0, "msg-broken", "tg:broken1").await;
    writer_idle(&harness).await;
    assert!(path.is_file(), "the download itself succeeded");
    assert_eq!(
        std::fs::read(&path).expect("read"),
        b"fake-media:tg:broken1:image/jpeg"
    );
    assert!(
        !archive_root(folder.path()).is_dir(),
        "nothing was written into a folder that cannot hold it"
    );
}

#[tokio::test]
async fn an_avatar_is_never_archived() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");

    // A chat's avatar is a media row like any other; the writer must recognise it as an avatar
    // from the chat that names it.
    let store = &harness.engine.context().store;
    let avatar_id = store
        .insert_media(NewMedia {
            catalogue_sticker_id: None,
            account_id: account.id.0.clone(),
            remote_ref: "tg:avatar-1".to_string(),
            mime: Some("image/jpeg".to_string()),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: None,
            thumbnail_mime: None,
        })
        .await
        .expect("insert the avatar row");
    let chat = store
        .find_chat(&account.id.0, CHAT)
        .await
        .expect("find the chat")
        .expect("the chat exists");
    store
        .upsert_chat(alloy_store::ChatUpsert {
            stickers_as_photos: false,
            account_id: account.id.0.clone(),
            remote_chat_id: CHAT.to_string(),
            kind: chat.kind,
            title: chat.title.clone(),
            avatar_media_id: Some(avatar_id.clone()),
            last_message_id: None,
            last_activity_at: None,
            parent_remote_chat_id: None,
            is_forum: false,
        })
        .await
        .expect("name the avatar");

    // The writer reads which media are avatars when a job arrives, so naming the avatar before
    // the download is what makes this a real scope check.
    assert!(
        alloy_engine::archive::avatar_ids_for_test(harness.engine.context())
            .await
            .expect("avatar ids")
            .contains(&avatar_id),
        "the chat names this media id as its avatar"
    );
    let path = get(&harness.engine, &avatar_id, "file", None)
        .await
        .expect("download the avatar");
    assert!(Path::new(&path).is_file());
    writer_idle(&harness).await;
    assert_eq!(
        archive_files(folder.path()),
        Vec::<String>::new(),
        "an avatar is never written to the archive"
    );
}

#[tokio::test]
async fn a_thumbnail_fallback_is_never_archived() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");

    // No preview pointer: the thumbnail request falls back to the full file, exactly what a grid
    // tile does, and that path must not write an archive copy.
    let row = receive_media(
        &harness,
        &account.id.0,
        "msg-tile",
        media("tg:video-tile", "video/mp4"),
    )
    .await;
    let path = get(&harness.engine, &row.media_id, "thumbnail", None)
        .await
        .expect("the fallback serves the full file");
    assert!(Path::new(&path).is_file());
    writer_idle(&harness).await;
    assert_eq!(
        archive_files(folder.path()),
        Vec::<String>::new(),
        "a thumbnail fallback writes nothing to the archive"
    );
}

#[tokio::test]
async fn a_truncated_entry_reads_absent_and_is_archived_again() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");

    let (media_id, path) = cached_file(&harness, &account.id.0, "msg-trunc", "tg:trunc1").await;
    writer_idle(&harness).await;
    let names = archive_files(folder.path());
    let manifest = names
        .iter()
        .filter(|name| name.contains('/'))
        .max_by_key(|name| {
            name.rsplit_once('.')
                .and_then(|(_, rest)| rest.strip_suffix(".blob"))
                .and_then(|seq| seq.parse::<u64>().ok())
                .unwrap_or(0)
        })
        .expect("a chunk was written")
        .clone();
    std::fs::remove_file(archive_root(folder.path()).join(&manifest))
        .expect("delete the manifest chunk");

    // The cache entry disappears and the archive no longer holds a complete copy: the request must
    // go to the network and the fresh download must be archived again.
    std::fs::remove_file(&path).expect("evict the cache file");
    let served = get(&harness.engine, &media_id, "file", None)
        .await
        .expect("the network serves it again");
    assert_eq!(
        std::fs::read(&served).expect("read"),
        b"fake-media:tg:trunc1:image/jpeg"
    );
    writer_idle(&harness).await;
    assert!(
        archive_files(folder.path()).contains(&manifest),
        "the manifest chunk was written again"
    );
}

#[tokio::test]
async fn enabling_the_archive_starts_the_writer_without_a_restart() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    assert!(
        !harness.engine.context().archive.running(),
        "the writer is idle while the archive is off"
    );
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");
    assert!(
        harness.engine.context().archive.running(),
        "enabling starts the writer in the running engine"
    );

    let _ = cached_file(&harness, &account.id.0, "msg-live", "tg:live1").await;
    writer_idle(&harness).await;
    assert!(
        archive_files(folder.path()).len() > 1,
        "the writer archives without a restart: {:?}",
        archive_files(folder.path())
    );
}

#[tokio::test]
async fn a_rejected_archive_folder_changes_nothing() {
    let harness = Harness::new();
    let missing = harness.dir.path().join("no-such-folder");
    let error = set_archive(&harness, &missing, true)
        .await
        .expect_err("a missing folder is rejected");
    assert!(error.contains("does not exist"), "{error}");

    let settings = std::fs::read_to_string(harness.dir.path().join("settings.json"))
        .unwrap_or_else(|_| "{}".to_string());
    let settings: serde_json::Value = serde_json::from_str(&settings).expect("settings json");
    assert!(
        settings.get("archive").is_none(),
        "a rejected enable is not saved: {settings}"
    );
    assert!(!harness.engine.context().archive.running());
}

#[tokio::test]
async fn a_voice_note_over_the_network_limit_is_rejected_before_the_connector() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    // The fake advertises 50 MiB; a sparse file is over the limit without writing 50 MiB.
    let clip = harness.dir.path().join("clip.ogg");
    let file = std::fs::File::create(&clip).expect("create the clip");
    file.set_len(50 * 1024 * 1024 + 1).expect("size the clip");
    drop(file);
    harness
        .engine
        .context()
        .allow_attachment_path(&clip)
        .expect("allow the clip");

    let error = harness
        .engine
        .handle(EngineCommand::SendVoice {
            room_id: alloy_protocol::RoomId(chat_id(&harness, &account.id.0).await),
            file_path: clip.to_string_lossy().into_owned(),
            duration_ms: 1_000,
            txn_id: None,
        })
        .await
        .expect_err("a clip over the limit is refused");
    assert_eq!(error.code, "not_supported");
    assert!(error.message.contains("larger than"), "{}", error.message);
    assert!(
        harness
            .engine
            .context()
            .store
            .pending_outbox_for_chat(&chat_id(&harness, &account.id.0).await)
            .await
            .expect("outbox")
            .is_empty(),
        "nothing was queued for the connector"
    );
}

// === Task 14: startup wiring ===

#[tokio::test]
async fn opening_the_engine_purges_the_change_feed_and_spawns_the_reclaim() {
    let dir = tempfile::tempdir().expect("temp dir");
    {
        let store = Store::open(dir.path().join("alloy.db"), KEY).expect("seed the store");
        // The feed's account_id is a foreign key, so the dead row needs a real account behind it.
        let account = store
            .insert_account(alloy_store::NewAccount {
                account_id: None,
                network: alloy_store::Network::Telegram,
                remote_user_id: None,
                display_name: None,
                state: alloy_store::AccountState::Active,
            })
            .await
            .expect("seed an account");
        store
            .append_event(alloy_store::NewEvent {
                account_id: account.account_id,
                chat_id: None,
                kind: "seeded".to_string(),
                payload: serde_json::json!({}),
            })
            .await
            .expect("append an event");
    }

    // The reclaim is held at the gate; `open` returning proves it was spawned, never awaited.
    reclaim_gate::close();
    let opened = tokio::time::timeout(
        Duration::from_secs(5),
        EngineContext::open(
            dir.path().to_path_buf(),
            Arc::new(InMemorySecretStore::new()) as Arc<dyn SecretStore>,
            Arc::new(FakeConnectorFactory::new()),
        ),
    )
    .await;
    let ctx = opened
        .expect("open never waits for the space reclaim")
        .expect("open");
    // The task was only scheduled by then; give it a tick to park on the gate.
    let deadline = tokio::time::Instant::now() + WAIT;
    while reclaim_gate::waiting() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reclaim was never spawned by open"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        ctx.store.latest_event_seq().await.expect("read the feed"),
        0,
        "open purged the dead change feed"
    );
    reclaim_gate::release();
}

#[tokio::test]
async fn logging_out_deletes_this_accounts_archived_files() {
    let harness = Harness::new();
    let account = login(&harness.engine).await;
    let folder = tempfile::tempdir().expect("archive folder");
    set_archive(&harness, folder.path(), true)
        .await
        .expect("enable the archive");
    let _ = cached_file(&harness, &account.id.0, "msg-purge", "tg:purge1").await;
    writer_idle(&harness).await;
    assert!(
        archive_files(folder.path())
            .iter()
            .any(|name| name.contains('/')),
        "the download was archived first"
    );

    harness
        .engine
        .handle(EngineCommand::Logout {
            account_id: account.id.clone(),
        })
        .await
        .expect("log out");

    assert_eq!(
        archive_files(folder.path()),
        vec!["key.blob".to_string()],
        "the account's entries are gone before its rows disappear"
    );
}
