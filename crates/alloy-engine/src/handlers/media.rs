//! Media commands: the local cache and outbound attachments.

use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use alloy_connector::MediaRef;
use alloy_protocol::{EngineCommand, EngineResponse, MediaSource};
use alloy_store::{MediaRecord, MessageKind as StoreMessageKind};

use crate::context::EngineContext;
use crate::error::{EngineError, map_connector, map_store};
use crate::router::{CommandGroup, GroupHandler, command_name};
use crate::support::{self, OutboxAttachment, OutgoingDraft};

/// Handler for media commands (`CommandGroup::Media`).
pub struct MediaHandler;

impl MediaHandler {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MediaHandler {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl GroupHandler for MediaHandler {
    fn group(&self) -> CommandGroup {
        CommandGroup::Media
    }

    async fn handle(
        &self,
        ctx: &EngineContext,
        cmd: EngineCommand,
    ) -> Result<EngineResponse, EngineError> {
        let name = command_name(&cmd);
        match cmd {
            EngineCommand::ListStickers => super::stickers::list(ctx).await,
            EngineCommand::SendSticker {
                room_id,
                sticker_id,
                reply_to,
                txn_id,
            } => super::stickers::send(ctx, room_id, sticker_id, reply_to, txn_id).await,
            EngineCommand::SaveSticker { room_id, event_id } => {
                super::stickers::save(ctx, room_id, event_id).await
            }
            EngineCommand::ImportSticker { file_path } => {
                super::stickers::import(ctx, file_path).await
            }
            EngineCommand::RemoveSticker { sticker_id } => {
                super::stickers::remove(ctx, sticker_id).await
            }
            EngineCommand::ConvertSticker {
                sticker_id,
                frame_paths,
                frame_ms,
            } => super::stickers::convert(ctx, sticker_id, frame_paths, frame_ms).await,
            // `kind` distinguishes thumbnails from full files. A thumbnail is its own cache entry
            // and its own network reference; when neither exists, or the fetch fails (an expired
            // preview URL), it falls back to the full file — never an error.
            EngineCommand::GetMedia {
                source,
                kind,
                mime_type,
            } => get_media(ctx, &source, &kind, mime_type).await,
            EngineCommand::SendAttachment {
                room_id,
                file_path,
                mime_type,
                body,
                txn_id,
            } => send_attachment(ctx, &room_id, file_path, mime_type, body, txn_id).await,
            EngineCommand::SendVoice {
                room_id,
                file_path,
                duration_ms,
                txn_id,
            } => send_voice(ctx, &room_id, file_path, duration_ms, txn_id).await,
            _ => Err(EngineError::invalid_argument(format!(
                "Command '{}' does not belong to the Media group",
                name
            ))),
        }
    }
}

async fn get_media(
    ctx: &EngineContext,
    source: &MediaSource,
    kind: &str,
    mime_type: Option<String>,
) -> Result<EngineResponse, EngineError> {
    let record = ctx
        .store
        .get_media(&source.media_id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found(format!("media '{}'", source.media_id)))?;

    let mime = record.mime.as_deref().or(mime_type.as_deref());
    let thumbnail = kind == "thumbnail";
    if thumbnail && let Some(path) = cached_thumbnail(ctx, &record).await? {
        return Ok(EngineResponse::Media { path });
    }
    let mut path = full_path(ctx, &record, mime, thumbnail).await?;
    if thumbnail
        && let Some(thumb) = bounded_thumbnail(ctx, &record.media_id, PathBuf::from(&path)).await?
    {
        path = thumb;
    }
    Ok(EngineResponse::Media { path })
}

pub(crate) async fn full_path(
    ctx: &EngineContext,
    record: &MediaRecord,
    mime: Option<&str>,
    thumbnail: bool,
) -> Result<String, EngineError> {
    if let Some(path) = record.local_path.as_deref()
        && touch_if_file(PathBuf::from(path)).await
    {
        return Ok(path.to_string());
    }

    // A cache miss for a full file goes to the archive before the network, and only for a full
    // file: the thumbnail fallback path must never reassemble a multi-gigabyte entry.
    if !thumbnail
        && let Some(path) = crate::archive::restore_to_cache(ctx, &record.media_id, mime).await
    {
        return Ok(path);
    }

    let runtime = support::runtime_for(ctx, &record.account_id).await?;
    // The network's own type names the file; the caller's is only a fallback. A video asked for
    // as a picture must not be cached as `.jpg`.
    let media = media_ref(record, mime);
    // Only a genuine full-file download is archived; a thumbnail that fell back to the full file
    // is a grid tile, and a tile never writes a copy into the user's folder.
    download(ctx, &runtime, &record.media_id, media, mime, !thumbnail).await
}

/// Serves the cached thumbnail when the row has one, touching it for the eviction order.
async fn cached_thumbnail(
    ctx: &EngineContext,
    record: &MediaRecord,
) -> Result<Option<String>, EngineError> {
    if let Some(path) = record.thumbnail_path.as_deref()
        && touch_if_file(PathBuf::from(path)).await
    {
        if let Some(thumb) = bounded_thumbnail(ctx, &record.media_id, PathBuf::from(path)).await? {
            if thumb != path && record.local_path.as_deref() != Some(path) {
                // A format change (e.g. WebP to PNG) leaves the old preview under another name.
                let old = PathBuf::from(path);
                if old.parent() == Some(ctx.media_dir().as_path())
                    && old.file_stem()
                        == Some(std::ffi::OsStr::new(&format!("{}.t", record.media_id)))
                {
                    let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(old)).await;
                }
            }
            return Ok(Some(thumb));
        }
        return Ok(Some(path.to_string()));
    }
    let Some(thumbnail_ref) = record.thumbnail_ref.as_deref() else {
        return Ok(None);
    };
    let Some(runtime) = ctx.accounts.get(&record.account_id).await else {
        return Ok(None);
    };
    // The preview's own type names the cached thumbnail; a jpeg preview on a video row is
    // `.jpg`, never `.mp4`.
    let mime = record.thumbnail_mime.as_deref().unwrap_or("image/jpeg");
    let media = MediaRef {
        catalogue_sticker_id: None,
        remote_ref: thumbnail_ref.to_string(),
        mime: mime.to_string(),
        size_bytes: None,
        width: record.width.and_then(|value| u32::try_from(value).ok()),
        height: record.height.and_then(|value| u32::try_from(value).ok()),
        duration_ms: None,
        file_name: None,
        thumbnail: None,
    };
    match download_thumbnail(ctx, &runtime, &record.media_id, media, mime).await {
        Ok(path) => Ok(Some(path)),
        Err(err) => {
            // An expired Messenger preview URL or a dropped connection is not a failure: fall
            // back to the full file.
            tracing::debug!(
                media_id = %record.media_id,
                message = %err.message,
                "thumbnail fetch failed; using the full file"
            );
            Ok(None)
        }
    }
}

/// Downloads `media` into the cache under `<media_id>.<ext>` and records the path.
async fn download(
    ctx: &EngineContext,
    runtime: &std::sync::Arc<crate::accounts::AccountRuntime>,
    media_id: &str,
    media: MediaRef,
    mime: Option<&str>,
    archive: bool,
) -> Result<String, EngineError> {
    let media_dir = ctx.media_dir();
    let media_dir_create = media_dir.clone();
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&media_dir_create).map_err(|err| {
            EngineError::internal_error(format!(
                "cannot create the media cache {}: {err}",
                media_dir_create.display()
            ))
        })
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("media cache dir task failed: {err}")))??;
    let destination = media_dir.join(format!("{media_id}.{}", cache_extension(mime)));
    // Download beside the final name and rename: two requests for the same media (an avatar at
    // two sizes, a tile and its lightbox) must never truncate a file the webview is reading, and
    // a failed download must not leave a partial file under the final name.
    let partial = media_dir.join(format!("{media_id}.{}.part", uuid::Uuid::new_v4()));
    let fetched = runtime.connector.fetch_media(&media, &partial).await;
    if let Err(err) = fetched {
        let partial_remove = partial.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(&partial_remove)).await;
        return Err(map_connector(err));
    }
    let destination_rename = destination.clone();
    tokio::task::spawn_blocking(move || {
        std::fs::rename(&partial, &destination_rename).map_err(|err| {
            EngineError::internal_error(format!(
                "cannot store the media file {}: {err}",
                destination_rename.display()
            ))
        })
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("media rename task failed: {err}")))??;

    let path = destination.to_string_lossy().into_owned();
    ctx.store
        .set_media_local_path(media_id, Some(path.clone()), None, Some(support::now_ms()))
        .await
        .map_err(map_store)?;
    if let Err(err) = crate::cache::enforce_cap(ctx).await {
        tracing::warn!(message = %err.message, "cannot enforce the media cache cap");
    }
    // Handing the file to the background writer is all `GetMedia` does for the archive: the
    // download is complete at this point, and an archive failure never fails it.
    if archive {
        ctx.archive.queue(media_id);
    }
    Ok(path)
}

/// Downloads a thumbnail into the cache under `<media_id>.t.<ext>` and records it on the
/// thumbnail columns only.
async fn download_thumbnail(
    ctx: &EngineContext,
    runtime: &std::sync::Arc<crate::accounts::AccountRuntime>,
    media_id: &str,
    media: MediaRef,
    mime: &str,
) -> Result<String, EngineError> {
    let media_dir = ctx.media_dir();
    let media_dir_create = media_dir.clone();
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&media_dir_create).map_err(|err| {
            EngineError::internal_error(format!(
                "cannot create the media cache {}: {err}",
                media_dir_create.display()
            ))
        })
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("media cache dir task failed: {err}")))??;
    let destination = media_dir.join(format!("{media_id}.t.{}", cache_extension(Some(mime))));
    let partial = media_dir.join(format!("{media_id}.t.{}.part", uuid::Uuid::new_v4()));
    let fetched = runtime.connector.fetch_media(&media, &partial).await;
    if let Err(err) = fetched {
        let partial_remove = partial.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(&partial_remove)).await;
        return Err(map_connector(err));
    }
    // Never publish an oversized preview over a concurrent request's finished thumbnail.
    if let Some(result) = bounded_thumbnail(ctx, media_id, partial.clone())
        .await
        .transpose()
    {
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(partial)).await;
        return result;
    }
    let destination_rename = destination.clone();
    tokio::task::spawn_blocking(move || {
        std::fs::rename(&partial, &destination_rename).map_err(|err| {
            EngineError::internal_error(format!(
                "cannot store the thumbnail file {}: {err}",
                destination_rename.display()
            ))
        })
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("thumbnail rename task failed: {err}")))??;

    record_thumbnail(ctx, media_id, destination, mime).await
}

// MediaView caps a frame at 400 × 360 CSS pixels. Keep two device pixels per CSS pixel.
const THUMB_EDGE: u32 = 800;
static THUMB_WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn bounded_thumbnail(
    ctx: &EngineContext,
    media_id: &str,
    source: PathBuf,
) -> Result<Option<String>, EngineError> {
    let permit = THUMB_WORKERS
        .acquire()
        .await
        .expect("static semaphore stays open");
    let target = ctx.media_dir().join(format!("{media_id}.t"));
    let resized = tokio::task::spawn_blocking(move || {
        // Keep the permit through completion even if the requesting view disappears.
        let _permit = permit;
        resize_thumbnail(&source, &target)
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("thumbnail task failed: {err}")))?
    .map_err(|err| EngineError::internal_error(format!("cannot resize thumbnail: {err}")))?;
    match resized {
        Some((destination, mime)) => record_thumbnail(ctx, media_id, destination, mime)
            .await
            .map(Some),
        None => Ok(None),
    }
}

fn resize_thumbnail(
    source: &Path,
    target: &Path,
) -> image::ImageResult<Option<(PathBuf, &'static str)>> {
    let mut input = BufReader::new(std::fs::File::open(source)?);
    let header = input.fill_buf()?;
    let Ok(format @ (ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP)) =
        image::guess_format(header)
    else {
        return Ok(None);
    };
    // The JPEG decoder buffers its entire input. Try the first buffer before reading past it.
    if format == ImageFormat::Jpeg
        && let Ok((w, h)) = ImageReader::with_format(Cursor::new(header), format).into_dimensions()
        && w.max(h) <= THUMB_EDGE
    {
        return Ok(None);
    }
    let mut decoder = ImageReader::with_format(input, format).into_decoder()?;
    let (w, h) = decoder.dimensions();
    if w.max(h) <= THUMB_EDGE {
        return Ok(None);
    }
    image::Limits::default().reserve(decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    let mut thumb = DynamicImage::from_decoder(decoder)?.thumbnail(THUMB_EDGE, THUMB_EDGE);
    thumb.apply_orientation(orientation);
    let alpha = thumb.color().has_alpha();
    let mime = if alpha { "image/png" } else { "image/jpeg" };
    let destination = target.with_extension(format!("t.{}", cache_extension(Some(mime))));
    let partial = target.with_extension(format!("t.{}.part", uuid::Uuid::new_v4()));
    let write = || -> image::ImageResult<()> {
        if alpha {
            thumb.save_with_format(&partial, ImageFormat::Png)?;
        } else {
            let file = std::fs::File::create(&partial)?;
            image::codecs::jpeg::JpegEncoder::new_with_quality(file, 80)
                .encode_image(&thumb.into_rgb8())?;
        }
        std::fs::rename(&partial, &destination)?;
        Ok(())
    };
    if let Err(err) = write() {
        let _ = std::fs::remove_file(partial);
        return Err(err);
    }
    Ok(Some((destination, mime)))
}

async fn record_thumbnail(
    ctx: &EngineContext,
    media_id: &str,
    destination: PathBuf,
    mime: &str,
) -> Result<String, EngineError> {
    let path = destination.to_string_lossy().into_owned();
    ctx.store
        .set_media_thumbnail_path(media_id, Some(path.clone()), Some(mime.to_string()))
        .await
        .map_err(map_store)?;
    if let Err(err) = crate::cache::enforce_cap(ctx).await {
        tracing::warn!(message = %err.message, "cannot enforce the media cache cap");
    }
    Ok(path)
}

async fn send_attachment(
    ctx: &EngineContext,
    room_id: &alloy_protocol::RoomId,
    file_path: String,
    mime_type: Option<String>,
    body: Option<String>,
    txn_id: Option<String>,
) -> Result<EngineResponse, EngineError> {
    let (chat, account, runtime) = support::chat_and_runtime(ctx, room_id).await?;
    let (path, size) = checked_file_metadata(ctx, file_path.clone(), true).await?;
    check_upload_limit(&runtime, size)?;

    // Clipboard picks can lack a MIME type. Inspect the signature, never trust a renamed file.
    let mime_type = match mime_type.filter(|mime| !mime.trim().is_empty()) {
        Some(mime) => Some(mime),
        None => {
            let source = path.clone();
            tokio::task::spawn_blocking(move || {
                let mut reader = BufReader::new(std::fs::File::open(source).ok()?);
                let format = image::guess_format(reader.fill_buf().ok()?).ok()?;
                Some(format.to_mime_type().to_owned())
            })
            .await
            .map_err(|err| EngineError::internal_error(format!("image detection failed: {err}")))?
        }
    };
    let kind = support::kind_for_mime(mime_type.as_deref());
    let file_name = support::file_name_of(&file_path);
    // The shell hands the engine a picked path it may prune, and on a desktop the user may move or
    // delete the original while the send waits in the outbox. Copying here, like `send_voice`, is
    // what makes the queue self-contained; a `temporary` copy is deleted once the send is final.
    let stored = copy_into_store(ctx, path, "attachments").await?;
    let txn_id = txn_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // The cache may evict the preview during upload. ACK cleanup only unlinks the queue path.
    let preview = ctx.media_dir().join(format!(
        "{}.{}",
        uuid::Uuid::new_v4(),
        cache_extension(mime_type.as_deref())
    ));
    let queued = async {
        let source = stored.clone();
        let target = preview.clone();
        tokio::task::spawn_blocking(move || {
            std::fs::hard_link(&source, &target)
                .or_else(|_| std::fs::copy(source, target).map(|_| ()))
        })
        .await
        .map_err(|err| EngineError::internal_error(format!("preview task failed: {err}")))?
        .map_err(|err| EngineError::internal_error(format!("cannot cache attachment: {err}")))?;
        let media_id = ctx
            .store
            .insert_media(alloy_store::NewMedia {
                account_id: account.account_id.clone(),
                remote_ref: format!("pending:{txn_id}"),
                mime: mime_type.clone(),
                size_bytes: i64::try_from(size).ok(),
                width: None,
                height: None,
                duration_ms: None,
                file_name: file_name.clone(),
                thumbnail_ref: None,
                thumbnail_mime: None,
                catalogue_sticker_id: None,
            })
            .await
            .map_err(crate::error::map_store)?;
        ctx.store
            .set_media_local_path(
                &media_id,
                Some(preview.to_string_lossy().into_owned()),
                None,
                Some(support::now_ms()),
            )
            .await
            .map_err(crate::error::map_store)?;
        let local_body = match kind {
            StoreMessageKind::Image | StoreMessageKind::Video => body.clone(),
            _ => body.clone().or(file_name.clone()),
        };
        let draft = OutgoingDraft {
            kind,
            body: local_body,
            send_body: body,
            reply_to: None,
            txn_id: Some(txn_id),
            sticker: None,
            media_id: Some(media_id),
            attachment: Some(OutboxAttachment {
                path: stored.to_string_lossy().into_owned(),
                mime: mime_type,
                file_name,
                temporary: true,
                voice: false,
                duration_ms: None,
            }),
        };
        support::queue_message(ctx, &chat, &account, draft).await
    }
    .await;
    if queued.is_err() {
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_file(stored);
            let _ = std::fs::remove_file(preview);
        })
        .await;
    } else if let Err(err) = crate::cache::enforce_cap(ctx).await {
        tracing::warn!(message = %err.message, "cannot enforce the media cache cap");
    }
    let txn_id = queued?;
    Ok(EngineResponse::MessageQueued { txn_id })
}

async fn send_voice(
    ctx: &EngineContext,
    room_id: &alloy_protocol::RoomId,
    file_path: String,
    duration_ms: u64,
    txn_id: Option<String>,
) -> Result<EngineResponse, EngineError> {
    let (chat, account, runtime) = support::chat_and_runtime(ctx, room_id).await?;
    if !runtime.capabilities.voice {
        return Err(EngineError::not_supported("voice"));
    }
    // The same network limit `SendAttachment` applies: a clip the network would refuse must fail
    // here, before the file is copied and queued, not after a pointless upload attempt.
    let (source, size) = checked_file_metadata(ctx, file_path.clone(), false).await?;
    check_upload_limit(&runtime, size)?;
    let stored = copy_into_store(ctx, source, "voice").await?;
    let file_name = support::file_name_of(&file_path);
    // The MIME comes from the extension the recorder chose, so the connector knows what it has
    // before reading the bytes; the duration is the recorder's own count, which Telegram needs to
    // render a voice note at all.
    let mime = support::voice_mime(&file_path);
    let draft = OutgoingDraft {
        kind: StoreMessageKind::Voice,
        body: file_name.clone(),
        send_body: None,
        reply_to: None,
        txn_id,
        sticker: None,
        media_id: None,
        attachment: Some(OutboxAttachment {
            path: stored.to_string_lossy().into_owned(),
            mime,
            file_name,
            temporary: true,
            voice: true,
            duration_ms: u32::try_from(duration_ms).ok(),
        }),
    };
    let txn_id = support::queue_message(ctx, &chat, &account, draft).await?;
    Ok(EngineResponse::MessageQueued { txn_id })
}

/// Refuses a file the network's upload limit cannot take, before any byte is read or queued.
fn check_upload_limit(
    runtime: &crate::accounts::AccountRuntime,
    size: u64,
) -> Result<(), EngineError> {
    let Some(max) = runtime.capabilities.max_upload_bytes else {
        return Ok(());
    };
    if size > max {
        return Err(EngineError::not_supported(format!(
            "attachments larger than {max} bytes"
        )));
    }
    Ok(())
}

/// Copies a picked file into the engine's own directory, so the queue survives the user moving or
/// deleting the original — and, for a shell pick, survives the pick cache pruning it — before the
/// upload happens.
async fn copy_into_store(
    ctx: &EngineContext,
    source: PathBuf,
    subdirectory: &'static str,
) -> Result<PathBuf, EngineError> {
    let directory = ctx.media_dir().join(subdirectory);
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&directory).map_err(|err| {
            EngineError::internal_error(format!(
                "cannot create the attachment directory {}: {err}",
                directory.display()
            ))
        })?;
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| format!(".{extension}"))
            .unwrap_or_default();
        let destination = directory.join(format!("{}{extension}", uuid::Uuid::new_v4()));
        std::fs::copy(&source, &destination).map_err(|err| {
            EngineError::internal_error(format!(
                "cannot copy {} into the store: {err}",
                source.display()
            ))
        })?;
        Ok(destination)
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("attachment copy task failed: {err}")))?
}

/// Checks if `path` is a regular file and touches its mtime on a blocking thread.
async fn touch_if_file(path: PathBuf) -> bool {
    tokio::task::spawn_blocking(move || {
        if path.is_file() {
            crate::cache::touch(&path);
            true
        } else {
            false
        }
    })
    .await
    .unwrap_or(false)
}

/// Validates allowlist, existence, and file metadata on a blocking thread.
pub(super) async fn checked_file_metadata(
    ctx: &EngineContext,
    file_path: String,
    require_regular_file: bool,
) -> Result<(PathBuf, u64), EngineError> {
    let blocking_ctx = ctx.clone();
    tokio::task::spawn_blocking(move || {
        let path = checked_file(&blocking_ctx, &file_path)?;
        let metadata = std::fs::metadata(&path).map_err(|err| {
            EngineError::invalid_argument(format!("cannot read {}: {err}", path.display()))
        })?;
        if require_regular_file && !metadata.is_file() {
            return Err(EngineError::invalid_argument(format!(
                "{} is not a file",
                path.display()
            )));
        }
        Ok((path, metadata.len()))
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("attachment metadata task failed: {err}")))?
}

/// Rejects a path the shell never handed to the engine, and a path that is not a file.
fn checked_file(ctx: &EngineContext, file_path: &str) -> Result<PathBuf, EngineError> {
    let path = PathBuf::from(file_path);
    if !ctx.attachment_path_allowed(&path) {
        return Err(EngineError::forbidden(
            "the attachment path is not allowed for this command",
        ));
    }
    if !path.exists() {
        return Err(EngineError::invalid_argument(format!(
            "{} does not exist",
            path.display()
        )));
    }
    Ok(path)
}

fn media_ref(record: &MediaRecord, mime: Option<&str>) -> MediaRef {
    MediaRef {
        catalogue_sticker_id: None,
        remote_ref: record.remote_ref.clone(),
        mime: mime.unwrap_or("application/octet-stream").to_string(),
        size_bytes: record
            .size_bytes
            .and_then(|value| u64::try_from(value).ok()),
        width: record.width.and_then(|value| u32::try_from(value).ok()),
        height: record.height.and_then(|value| u32::try_from(value).ok()),
        duration_ms: record
            .duration_ms
            .and_then(|value| u64::try_from(value).ok()),
        file_name: record.file_name.clone(),
        thumbnail: None,
    }
}

/// The file extension a cache entry gets for `mime`. Every type the connectors emit has one, so
/// a downloaded file never lands as `.bin`: the webview decides how to render by extension first,
/// and a photo named `.bin` opens as a download instead of an image.
pub(crate) fn cache_extension(mime: Option<&str>) -> &'static str {
    match mime.unwrap_or_default() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/heic" | "image/heif" => "heic",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "audio/ogg" | "audio/opus" | "audio/oga" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/m4a" => "m4a",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/flac" => "flac",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "text/plain" => "txt",
        _ => "bin",
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::io::Write as _;

    use std::sync::Arc;

    use alloy_connector::ConnectorError;
    use alloy_storage::InMemorySecretStore;
    use alloy_store::{
        AccountState, ChatKind as StoreChatKind, ChatUpsert, Network, NewAccount, Store,
    };

    use super::*;
    use crate::factory::FakeConnectorFactory;

    const KEY: [u8; 32] = [7; 32];

    /// One case per MIME the connectors emit: Telegram's own upload table (`mime_from_name`,
    /// crates/alloy-telegram/src/mapping.rs) plus the types the Messenger sidecar detects or
    /// hard-codes. A missing case would silently cache a photo as `.bin`.
    macro_rules! extension_case {
        ($($name:ident: $mime:literal => $extension:literal;)*) => {
            $(
                #[test]
                fn $name() {
                    assert_eq!(cache_extension(Some($mime)), $extension);
                }
            )*
        };
    }

    extension_case! {
        image_jpeg_is_jpg: "image/jpeg" => "jpg";
        image_jpg_is_jpg: "image/jpg" => "jpg";
        image_png_is_png: "image/png" => "png";
        image_gif_is_gif: "image/gif" => "gif";
        image_webp_is_webp: "image/webp" => "webp";
        image_heic_is_heic: "image/heic" => "heic";
        image_heif_is_heic: "image/heif" => "heic";
        video_mp4_is_mp4: "video/mp4" => "mp4";
        video_quicktime_is_mov: "video/quicktime" => "mov";
        video_webm_is_webm: "video/webm" => "webm";
        video_matroska_is_mkv: "video/x-matroska" => "mkv";
        audio_ogg_is_ogg: "audio/ogg" => "ogg";
        audio_opus_is_ogg: "audio/opus" => "ogg";
        audio_mpeg_is_mp3: "audio/mpeg" => "mp3";
        audio_mp4_is_m4a: "audio/mp4" => "m4a";
        audio_wav_is_wav: "audio/wav" => "wav";
        audio_flac_is_flac: "audio/flac" => "flac";
        application_pdf_is_pdf: "application/pdf" => "pdf";
        application_zip_is_zip: "application/zip" => "zip";
        text_plain_is_txt: "text/plain" => "txt";
    }

    #[test]
    fn an_unknown_or_generic_type_is_cached_as_bin() {
        assert_eq!(cache_extension(Some("application/octet-stream")), "bin");
        assert_eq!(cache_extension(None), "bin");
        assert_eq!(cache_extension(Some("x/unknown")), "bin");
    }

    /// The queue must own its bytes: the pick cache prunes a picked file after 24 h and the user
    /// may delete an original at any time, while a queued send can wait far longer than both
    /// (MEDIA-8). So `SendAttachment` copies the file at queue time, exactly as `SendVoice` does.
    #[tokio::test]
    async fn a_queued_attachment_survives_its_picked_file_being_deleted() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Store::open_in_memory(KEY).expect("open store");
        let factory = Arc::new(FakeConnectorFactory::new());
        let ctx = EngineContext::with_store(
            store.clone(),
            dir.path().to_path_buf(),
            Arc::new(InMemorySecretStore::new()) as Arc<dyn alloy_storage::SecretStore>,
            factory.clone(),
        );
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
                kind: StoreChatKind::Direct,
                title: Some("Ada".to_string()),
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: Some(1_000),
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("insert chat");

        crate::accounts::start_stored_account(&ctx, account.clone())
            .await
            .expect("start the account");
        // The upload keeps failing, so the row stays queued with its file — what a long delay or
        // a long offline stretch leaves behind.
        let connector = factory.last().expect("the account's connector");
        connector
            .fail_sends(Some(ConnectorError::Network {
                message: "offline".to_string(),
            }))
            .await;

        let picked = dir.path().join("picked.bin");
        let mut file = std::fs::File::create(&picked).expect("create picked file");
        file.write_all(b"the bytes of the picked file")
            .expect("write");
        drop(file);
        ctx.allow_attachment_path(&picked)
            .expect("allow the pick for the engine");

        let queued = send_attachment(
            &ctx,
            &alloy_protocol::RoomId(chat_id.clone()),
            picked.to_string_lossy().into_owned(),
            Some("application/octet-stream".to_string()),
            None,
            None,
        )
        .await
        .expect("queue the attachment");
        let EngineResponse::MessageQueued { txn_id } = queued else {
            panic!("expected a queued message, got {queued:?}");
        };

        let row = store
            .find_message_by_txn(&txn_id)
            .await
            .expect("find the echo")
            .expect("the echo exists");
        let path = store
            .pending_outbox_for_chat(&row.chat_id)
            .await
            .expect("pending queue")
            .iter()
            .find_map(|item| {
                item.payload
                    .get("attachment")
                    .and_then(|attachment| attachment.get("path"))
                    .and_then(|path| path.as_str())
                    .map(str::to_string)
            })
            .expect("the queued attachment path");

        // What the pick cache's 24 h prune does, and what the user does when they move the
        // original: neither may break a queued send.
        std::fs::remove_file(&picked).expect("prune the picked file");
        assert!(
            std::path::Path::new(&path).is_file(),
            "the queued send must still hold its bytes after the pick is gone (path {path})"
        );
        assert_eq!(
            std::fs::read(&path).expect("read the queued copy"),
            b"the bytes of the picked file"
        );
    }
}
