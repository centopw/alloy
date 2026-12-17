//! Per-account library refresh and late binding of sticker uploads.

mod convert;
use crate::{
    EngineContext, EngineError,
    accounts::AccountRuntime,
    error::{map_connector, map_store},
    handlers::media,
};
use alloy_connector::{
    LocalAttachment, OutgoingSticker, RemotePackKind, StickerFormat as RemoteFormat,
};
use alloy_protocol::EngineEvent;
use alloy_store::{
    Network, NewPackSticker, NewStickerPack, StickerFormat, StickerPackKind, StickerRecord,
};
pub use convert::{ConvertError, Encoded, encode_sticker};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub fn stickers_dir(ctx: &EngineContext) -> PathBuf {
    ctx.data_dir.join("stickers")
}

pub(crate) async fn remove_files(
    ctx: &EngineContext,
    paths: Vec<String>,
) -> Result<(), EngineError> {
    if paths.is_empty() {
        return Ok(());
    }
    let dir = stickers_dir(ctx);
    tokio::task::spawn_blocking(move || {
        for path in paths {
            if Path::new(&path).parent() != Some(dir.as_path()) {
                continue;
            }
            if let Err(e) = std::fs::remove_file(path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(error=%e,"cannot remove sticker file");
            }
        }
    })
    .await
    .map_err(|e| EngineError::internal_error(e.to_string()))
}

// Notify retains a single pending permit while this account's worker is busy.
pub(crate) async fn run(ctx: EngineContext, runtime: Arc<AccountRuntime>) {
    loop {
        runtime.sticker_sync.notified().await;
        if let Err(e) = sync_library(&ctx, &runtime).await {
            tracing::warn!(account=%runtime.account_id,error=%e.message,"sticker library sync failed");
        }
    }
}

pub async fn sync_library(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
) -> Result<(), EngineError> {
    if runtime.network == Network::Messenger {
        return Ok(());
    }
    let library = runtime
        .connector
        .sticker_library()
        .await
        .map_err(map_connector)?;
    let mut media = HashMap::new();
    let mut packs = Vec::with_capacity(library.packs.len());
    for (position, p) in library.packs.into_iter().enumerate() {
        let mut stickers = Vec::with_capacity(p.stickers.len());
        for s in p.stickers {
            media.entry(s.remote_id.clone()).or_insert_with(|| {
                crate::actor::media_ref_to_new_media(&runtime.account_id, &s.media)
            });
            stickers.push(NewPackSticker {
                remote_id: s.remote_id,
                native_ref: s.remote_ref,
                media_id: None,
                emoji: s.emoji,
                width: s.media.width.map(i64::from),
                height: s.media.height.map(i64::from),
                format: match s.format {
                    RemoteFormat::Static => StickerFormat::Static,
                    RemoteFormat::Lottie => StickerFormat::Lottie,
                    RemoteFormat::Video => StickerFormat::Video,
                },
            });
        }
        packs.push(NewStickerPack {
            kind: match p.kind {
                RemotePackKind::Set => StickerPackKind::TelegramSet,
                RemotePackKind::Favourites => StickerPackKind::TelegramFavourites,
                RemotePackKind::Recent => StickerPackKind::TelegramRecent,
            },
            remote_set_id: p.remote_set_id,
            short_name: p.short_name,
            title: p.title,
            position: position as i64,
            remote_hash: p.hash,
            stickers,
        });
    }
    let stale = ctx
        .store
        .sync_sticker_packs(&runtime.account_id, packs, media)
        .await
        .map_err(map_store)?;
    remove_files(ctx, stale).await?;
    ctx.sink.emit(EngineEvent::StickersChanged);
    Ok(())
}

pub(crate) async fn get(ctx: &EngineContext, id: &str) -> Result<StickerRecord, EngineError> {
    ctx.store
        .get_sticker(id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found("sticker"))
}

pub(crate) async fn forms(
    ctx: &EngineContext,
    s: &StickerRecord,
    account: &str,
    network: Network,
) -> Result<OutgoingSticker, EngineError> {
    let native_ref = s
        .native_ref
        .clone()
        .filter(|r| !r.is_empty() && s.native_account_id.as_deref() == Some(account));
    let set_short_name = ctx
        .store
        .sticker_set_short_name(&s.pack_id)
        .await
        .map_err(map_store)?
        .filter(|name| !name.trim().is_empty());
    if s.format != StickerFormat::Static
        && s.still_path.is_none()
        && s.animated_path.is_none()
        && (network == Network::Messenger || (native_ref.is_none() && set_short_name.is_none()))
    {
        return Err(EngineError {
            code: "invalid_input".into(),
            message: "convert the sticker first".into(),
            reason: Some("sticker_needs_conversion".into()),
        });
    }
    Ok(OutgoingSticker {
        native_ref,
        set_short_name,
        remote_id: s.remote_id.clone(),
        catalogue_id: s.catalogue_id.clone(),
        file: None,
        animated_webp: None,
        still: None,
        emoji: s.emoji.clone(),
        width: s.width.and_then(|v| v.try_into().ok()),
        height: s.height.and_then(|v| v.try_into().ok()),
    })
}

pub(crate) async fn media_path(
    ctx: &EngineContext,
    id: &str,
) -> Result<(alloy_store::MediaRecord, String), EngineError> {
    let record = ctx
        .store
        .get_media(id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found("sticker media"))?;
    let path = media::full_path(ctx, &record, record.mime.as_deref(), false).await?;
    Ok((record, path))
}

async fn copy_sticker_to_cache(
    ctx: &EngineContext,
    source: &str,
    media_id: &str,
    mime: Option<&str>,
) -> Result<String, EngineError> {
    let directory = ctx.media_dir();
    let destination = directory.join(format!("{media_id}.{}", media::cache_extension(mime)));
    let partial = directory.join(format!("{media_id}.{}.part", uuid::Uuid::new_v4()));
    let source = source.to_owned();
    let dest = destination.clone();
    tokio::task::spawn_blocking(move || -> Result<(), EngineError> {
        std::fs::create_dir_all(&directory).map_err(|err| {
            EngineError::internal_error(format!("cannot create the media cache: {err}"))
        })?;
        if let Err(err) = std::fs::copy(&source, &partial) {
            let _ = std::fs::remove_file(&partial);
            return Err(EngineError::internal_error(format!(
                "cannot cache the sticker: {err}"
            )));
        }
        if let Err(err) = std::fs::rename(&partial, &dest) {
            let _ = std::fs::remove_file(&partial);
            return Err(EngineError::internal_error(format!(
                "cannot cache the sticker: {err}"
            )));
        }
        Ok(())
    })
    .await
    .map_err(|err| EngineError::internal_error(err.to_string()))??;
    Ok(destination.to_string_lossy().into_owned())
}
fn attachment(path: String) -> Result<LocalAttachment, EngineError> {
    let input = std::fs::File::open(&path)
        .map_err(|e| EngineError::invalid_argument(format!("cannot read sticker: {e}")))?;
    let format = image::ImageReader::new(std::io::BufReader::new(input))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.format());
    let Some(
        format @ (image::ImageFormat::WebP | image::ImageFormat::Png | image::ImageFormat::Jpeg),
    ) = format
    else {
        return Err(EngineError::invalid_argument("unrecognized sticker image"));
    };
    Ok(LocalAttachment {
        file_name: crate::support::file_name_of(&path),
        path,
        mime: Some(format.to_mime_type().into()),
        voice: false,
        duration_ms: None,
    })
}

pub(crate) async fn outgoing_sticker(
    ctx: &EngineContext,
    s: &StickerRecord,
    account: &str,
) -> Result<OutgoingSticker, EngineError> {
    let network = ctx
        .store
        .get_account(account)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found("account"))?
        .network;
    let mut out = forms(ctx, s, account, network).await?;
    let mut file = None;
    if s.format == StickerFormat::Static {
        file = s.file_path.clone();
        if file.is_none()
            && let Some(id) = &s.media_id
        {
            if network == Network::Telegram && out.native_ref.is_some() {
                file = ctx
                    .store
                    .get_media(id)
                    .await
                    .map_err(map_store)?
                    .and_then(|m| m.local_path);
            } else {
                file = Some(media_path(ctx, id).await?.1);
            }
        }
    }
    let still = s.still_path.clone();
    let animated = s.animated_path.clone();
    tokio::task::spawn_blocking(move || {
        out.file = match file.map(attachment).transpose() {
            Err(_) if network == Network::Telegram && out.native_ref.is_some() => None,
            result => result?,
        };
        out.still = still.map(attachment).transpose()?;
        out.animated_webp = animated.map(attachment).transpose()?;
        Ok(out)
    })
    .await
    .map_err(|e| EngineError::internal_error(e.to_string()))?
}

pub(crate) async fn list(
    ctx: &EngineContext,
) -> Result<alloy_protocol::EngineResponse, EngineError> {
    use alloy_protocol::{
        EngineResponse, StickerDto, StickerFormatDto, StickerPackDto, StickerPackKindDto,
    };
    let packs = ctx.store.sticker_library().await.map_err(map_store)?;
    let recent = ctx.store.recent_stickers(20).await.map_err(map_store)?;
    let dto = |s: &StickerRecord| StickerDto {
        id: s.sticker_id.clone(),
        pack_id: s.pack_id.clone(),
        emoji: s.emoji.clone(),
        format: match s.format {
            StickerFormat::Static => StickerFormatDto::Static,
            StickerFormat::Lottie => StickerFormatDto::Lottie,
            StickerFormat::Video => StickerFormatDto::Video,
        },
        width: s.width.and_then(|v| u32::try_from(v).ok()),
        height: s.height.and_then(|v| u32::try_from(v).ok()),
        media_id: s.media_id.clone(),
        file_path: s.file_path.clone().or_else(|| s.still_path.clone()),
        converted: s.animated_path.is_some() || s.still_path.is_some(),
    };
    let accounts = ctx.store.list_accounts().await.map_err(map_store)?;
    let account_order = accounts
        .iter()
        .enumerate()
        .map(|(i, a)| (a.account_id.clone(), i))
        .collect::<std::collections::HashMap<_, _>>();
    let kind_rank = |kind: StickerPackKind| match kind {
        StickerPackKind::Saved => 0,
        StickerPackKind::TelegramFavourites => 1,
        StickerPackKind::TelegramSet => 2,
        StickerPackKind::TelegramRecent => 3,
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut indices = (0..packs.len()).collect::<Vec<_>>();
    indices.sort_by_key(|&i| {
        let p = &packs[i];
        (
            kind_rank(p.kind),
            p.account_id
                .as_deref()
                .and_then(|id| account_order.get(id).copied())
                .unwrap_or(0),
            p.position,
            i,
        )
    });
    for i in indices {
        let p = &packs[i];
        if p.kind == StickerPackKind::TelegramRecent {
            continue;
        }
        if p.kind == StickerPackKind::TelegramSet
            && let Some(set_id) = p.remote_set_id.as_ref()
            && !seen.insert(set_id.clone())
        {
            continue;
        }
        out.push(StickerPackDto {
            id: p.pack_id.clone(),
            kind: match p.kind {
                StickerPackKind::Saved => StickerPackKindDto::Saved,
                StickerPackKind::TelegramFavourites => StickerPackKindDto::TelegramFavourites,
                StickerPackKind::TelegramSet => StickerPackKindDto::TelegramSet,
                StickerPackKind::TelegramRecent => continue,
            },
            title: p.title.clone(),
            stickers: p.stickers.iter().map(dto).collect(),
        });
    }
    Ok(EngineResponse::StickersListed {
        packs: out,
        recent: recent.iter().map(dto).collect(),
    })
}

pub(crate) async fn send(
    ctx: &EngineContext,
    room: alloy_protocol::RoomId,
    id: String,
    reply: Option<alloy_protocol::EventId>,
    txn: Option<String>,
) -> Result<alloy_protocol::EngineResponse, EngineError> {
    let (chat, account, _) = crate::support::chat_and_runtime(ctx, &room).await?;
    let s = get(ctx, &id).await?;
    let _ = forms(ctx, &s, &account.account_id, account.network).await?;
    let media_id = if let Some(path) = s.file_path.clone().or_else(|| s.still_path.clone()) {
        let inspect = path.clone();
        let attachment = tokio::task::spawn_blocking(move || attachment(inspect))
            .await
            .map_err(|e| EngineError::internal_error(e.to_string()))??;
        let media_id = ctx
            .store
            .insert_media(alloy_store::NewMedia {
                account_id: account.account_id.clone(),
                remote_ref: format!("sticker-local:{}", s.sticker_id),
                mime: attachment.mime.clone(),
                size_bytes: std::fs::metadata(&path)
                    .ok()
                    .and_then(|m| i64::try_from(m.len()).ok()),
                width: s.width,
                height: s.height,
                duration_ms: None,
                file_name: crate::support::file_name_of(&path),
                thumbnail_ref: None,
                thumbnail_mime: None,
                catalogue_sticker_id: s.catalogue_id.clone(),
            })
            .await
            .map_err(map_store)?;
        // The echo reads from the evictable media cache; the sticker's own file stays in
        // `stickers_dir`, so clearing or evicting the cache never deletes user data.
        let cached =
            copy_sticker_to_cache(ctx, &path, &media_id, attachment.mime.as_deref()).await?;
        ctx.store
            .set_media_local_path(
                &media_id,
                Some(cached),
                None,
                Some(crate::support::now_ms()),
            )
            .await
            .map_err(map_store)?;
        Some(media_id)
    } else {
        s.media_id.clone()
    };
    let txn = crate::support::queue_message(
        ctx,
        &chat,
        &account,
        crate::support::OutgoingDraft {
            kind: alloy_store::MessageKind::Sticker,
            body: s.emoji.clone(),
            send_body: None,
            reply_to: reply,
            txn_id: txn,
            attachment: None,
            sticker: Some(crate::support::OutboxSticker { sticker_id: id }),
            media_id,
        },
    )
    .await?;
    ctx.store
        .touch_recent_sticker(&s.sticker_id, crate::support::now_ms())
        .await
        .map_err(map_store)?;
    Ok(alloy_protocol::EngineResponse::MessageQueued { txn_id: txn })
}

pub(crate) async fn convert(
    ctx: &EngineContext,
    sticker_id: String,
    frame_paths: Vec<String>,
    frame_ms: u32,
) -> Result<alloy_protocol::EngineResponse, EngineError> {
    let allowed_root = ctx
        .data_dir
        .join("temp_voice")
        .canonicalize()
        .map_err(|_| EngineError::forbidden("sticker frames are not in temp_voice"))?;
    let paths: Vec<PathBuf> = frame_paths.into_iter().map(PathBuf::from).collect();
    for path in &paths {
        let canonical = match path.canonicalize() {
            Ok(path) => path,
            Err(_) => {
                cleanup_frames(&paths, &allowed_root).await;
                return Err(EngineError::invalid_argument("sticker frame is missing"));
            }
        };
        if !canonical.starts_with(&allowed_root)
            || canonical.extension().is_none_or(|ext| ext != "png")
        {
            cleanup_frames(&paths, &allowed_root).await;
            return Err(EngineError::forbidden("sticker frame path is not allowed"));
        }
    }
    let result = async {
        if uuid::Uuid::parse_str(&sticker_id).is_err() {
            return Err(EngineError::forbidden("invalid sticker id"));
        }
        get(ctx, &sticker_id).await?;
        let input = paths.clone();
        let encoded =
            tokio::task::spawn_blocking(move || convert::encode_sticker(&input, frame_ms, 500_000))
                .await
                .map_err(|e| EngineError::internal_error(e.to_string()))?
                .map_err(|e| EngineError::invalid_argument(e.to_string()))?;
        // Encodes can run concurrently, but publish each pair and its row together.
        let _guard = ctx.sticker_write.lock().await;
        let dir = stickers_dir(ctx);
        tokio::fs::create_dir_all(&dir).await.map_err(|e| {
            EngineError::internal_error(format!("cannot create stickers folder: {e}"))
        })?;
        publish_conversion(&ctx.store, &dir, &sticker_id, &encoded).await?;
        Ok(alloy_protocol::EngineResponse::StickerConverted {
            sticker_id,
            animated: encoded.animated.is_some(),
        })
    }
    .await;
    cleanup_frames(&paths, &allowed_root).await;
    result
}

async fn publish_conversion(
    store: &alloy_store::Store,
    dir: &Path,
    id: &str,
    encoded: &Encoded,
) -> Result<(), EngineError> {
    use tokio::fs;
    let still = dir.join(format!("{id}.still.webp"));
    let anim = dir.join(format!("{id}.anim.webp"));
    let outputs = [
        (&still, Some(&encoded.still)),
        (&anim, encoded.animated.as_ref()),
    ];
    let mut staged = Vec::new();
    let mut backups = Vec::new();
    let mut replaced = Vec::new();
    let io_error = |e| EngineError::internal_error(format!("cannot write sticker: {e}"));
    let result = async {
        for (path, bytes) in outputs {
            if let Some(bytes) = bytes {
                use tokio::io::AsyncWriteExt;
                let part = path.with_extension("webp.part");
                let mut file = fs::File::create_new(&part).await.map_err(io_error)?;
                staged.push(part);
                file.write_all(bytes).await.map_err(io_error)?;
                file.flush().await.map_err(io_error)?;
            }
        }
        // Keep the previous files readable until replacement and available for rollback.
        for (path, _) in outputs {
            let backup = path.with_extension("old.part");
            match fs::hard_link(path, &backup).await {
                Ok(()) => backups.push((path, backup)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_error(e)),
            }
        }
        for (path, bytes) in outputs {
            if bytes.is_some() {
                fs::rename(path.with_extension("webp.part"), path)
                    .await
                    .map_err(io_error)?;
            } else if backups.iter().any(|(p, _)| *p == path) {
                fs::remove_file(path).await.map_err(io_error)?;
            } else {
                continue;
            }
            replaced.push(path);
        }
        let animated = encoded.animated.as_ref().map(|_| anim.to_string_lossy());
        store
            .set_sticker_conversion(id, animated.as_deref(), &still.to_string_lossy())
            .await
            .map_err(map_store)
    }
    .await;
    if result.is_err() {
        for path in replaced {
            let rollback = if let Some(index) = backups.iter().position(|(p, _)| *p == path) {
                fs::rename(backups.swap_remove(index).1, path).await
            } else {
                fs::remove_file(path).await
            };
            if let Err(e) = rollback {
                tracing::error!(error=%e,"cannot restore sticker file");
            }
        }
    }
    for temp in staged
        .into_iter()
        .chain(backups.into_iter().map(|(_, p)| p))
    {
        if let Err(e) = fs::remove_file(temp).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error=%e,"cannot clean sticker temporary file");
        }
    }
    result
}

async fn cleanup_frames(paths: &[PathBuf], allowed_root: &Path) {
    for path in paths {
        if let Ok(canonical) = path.canonicalize()
            && canonical.starts_with(allowed_root)
            && canonical.extension().is_some_and(|ext| ext == "png")
        {
            let _ = tokio::fs::remove_file(canonical).await;
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod cleanup_tests {
    use super::cleanup_frames;
    use std::fs;

    #[tokio::test]
    async fn rejected_store_update_restores_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = alloy_store::Store::open_in_memory([7; 32]).unwrap();
        let still = dir.path().join("removed.still.webp");
        let anim = dir.path().join("removed.anim.webp");
        fs::write(&still, b"old still").unwrap();
        fs::write(&anim, b"old animation").unwrap();
        let encoded = super::Encoded {
            still: b"new still".to_vec(),
            animated: Some(b"new animation".to_vec()),
        };
        let error = super::publish_conversion(&store, dir.path(), "removed", &encoded)
            .await
            .unwrap_err();
        assert!(error.message.starts_with("store:"), "{error:?}");
        assert_eq!(fs::read(still).unwrap(), b"old still");
        assert_eq!(fs::read(anim).unwrap(), b"old animation");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn removes_allowed_frames_and_preserves_outside_file() {
        let dir = tempfile::tempdir().unwrap();
        let allowed = dir.path().join("temp_voice");
        fs::create_dir(&allowed).unwrap();
        let inside = allowed.join("frame.png");
        let outside = dir.path().join("outside.png");
        fs::write(&inside, b"x").unwrap();
        fs::write(&outside, b"x").unwrap();
        cleanup_frames(
            &[inside.clone(), outside.clone()],
            &allowed.canonicalize().unwrap(),
        )
        .await;
        assert!(!inside.exists());
        assert!(outside.exists());
    }
}

pub(crate) async fn remove(
    ctx: &EngineContext,
    id: String,
) -> Result<alloy_protocol::EngineResponse, EngineError> {
    let s = ctx
        .store
        .delete_sticker(&id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found("sticker"))?;
    remove_files(
        ctx,
        [s.file_path, s.animated_path, s.still_path]
            .into_iter()
            .flatten()
            .collect(),
    )
    .await?;
    ctx.sink.emit(EngineEvent::StickersChanged);
    Ok(alloy_protocol::EngineResponse::Done)
}
enum PreparedImport {
    Animated {
        width: u32,
        height: u32,
        animated_webp: Vec<u8>,
        still_webp: Vec<u8>,
    },
    Still {
        width: u32,
        height: u32,
        png: Vec<u8>,
    },
}

pub(crate) async fn import(
    ctx: &EngineContext,
    path: String,
) -> Result<alloy_protocol::EngineResponse, EngineError> {
    let allowed = ctx.attachment_path_allowed(Path::new(&path));
    if !allowed {
        return Err(EngineError::forbidden("the import path is not allowed"));
    }
    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|e| EngineError::invalid_argument(format!("cannot read import: {e}")))?;
    if !metadata.is_file() || metadata.len() > 20 * 1024 * 1024 || metadata.len() == 0 {
        return Err(EngineError::invalid_argument("sticker must be 1..20 MB"));
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| EngineError::invalid_argument(format!("cannot read import: {e}")))?;
    let format = image::guess_format(&bytes)
        .map_err(|_| EngineError::invalid_argument("sticker is not PNG, WebP or JPEG"))?;
    if !matches!(
        format,
        image::ImageFormat::Png | image::ImageFormat::WebP | image::ImageFormat::Jpeg
    ) {
        return Err(EngineError::invalid_argument(
            "sticker is not PNG, WebP or JPEG",
        ));
    }
    let prepared = tokio::task::spawn_blocking(move || -> Result<PreparedImport, EngineError> {
        use image::ImageEncoder as _;
        let image = image::load_from_memory(&bytes)
            .map_err(|_| EngineError::invalid_argument("sticker image is corrupt"))?;
        let (width, height) = (image.width(), image.height());
        let animated = format == image::ImageFormat::WebP
            && image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
                .map(|decoder| decoder.has_animation())
                .unwrap_or(false);
        if animated && bytes.len() <= 500_000 && width <= 512 && height <= 512 {
            let rgba = image.to_rgba8();
            let mut still_webp = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut still_webp)
                .write_image(
                    rgba.as_raw(),
                    width,
                    height,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| EngineError::internal_error(format!("cannot encode sticker: {e}")))?;
            Ok(PreparedImport::Animated {
                width,
                height,
                animated_webp: bytes,
                still_webp,
            })
        } else {
            let scaled = image.thumbnail(512, 512);
            let (width, height) = (scaled.width(), scaled.height());
            let mut png = Vec::new();
            scaled
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| EngineError::internal_error(format!("cannot encode sticker: {e}")))?;
            Ok(PreparedImport::Still { width, height, png })
        }
    })
    .await
    .map_err(|e| EngineError::internal_error(e.to_string()))??;
    let dir = stickers_dir(ctx);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| EngineError::internal_error(format!("cannot create stickers folder: {e}")))?;
    let stem = uuid::Uuid::new_v4().to_string();
    match prepared {
        PreparedImport::Animated {
            width,
            height,
            animated_webp,
            still_webp,
        } => {
            let still = dir.join(format!("{stem}.webp"));
            let animated = dir.join(format!("{stem}.animation.webp"));
            let write = async {
                write_atomic(&still, &still_webp).await?;
                write_atomic(&animated, &animated_webp).await
            }
            .await;
            if let Err(e) = write {
                let _ = tokio::fs::remove_file(&still).await;
                let _ = tokio::fs::remove_file(&animated).await;
                return Err(e);
            }
            let still_str = still.to_string_lossy().into_owned();
            let animated_str = animated.to_string_lossy().into_owned();
            let id = ctx
                .store
                .insert_saved_sticker(alloy_store::NewSavedSticker {
                    native_ref: None,
                    native_account_id: None,
                    catalogue_id: None,
                    file_path: still_str.clone(),
                    emoji: None,
                    width: Some(i64::from(width)),
                    height: Some(i64::from(height)),
                    format: StickerFormat::Static,
                })
                .await
                .map_err(|e| {
                    let _ = std::fs::remove_file(&still);
                    let _ = std::fs::remove_file(&animated);
                    map_store(e)
                })?;
            if let Err(e) = ctx
                .store
                .set_sticker_conversion(&id, Some(&animated_str), &still_str)
                .await
            {
                let _ = ctx.store.delete_sticker(&id).await;
                let _ = std::fs::remove_file(&still);
                let _ = std::fs::remove_file(&animated);
                return Err(map_store(e));
            }
            let s = get(ctx, &id).await?;
            ctx.sink.emit(EngineEvent::StickersChanged);
            Ok(alloy_protocol::EngineResponse::StickerSaved { sticker: dto(s) })
        }
        PreparedImport::Still { width, height, png } => {
            let out = dir.join(format!("{stem}.png"));
            if let Err(e) = write_atomic(&out, &png).await {
                let _ = tokio::fs::remove_file(&out).await;
                return Err(e);
            }
            let out_str = out.to_string_lossy().into_owned();
            let id = ctx
                .store
                .insert_saved_sticker(alloy_store::NewSavedSticker {
                    native_ref: None,
                    native_account_id: None,
                    catalogue_id: None,
                    file_path: out_str,
                    emoji: None,
                    width: Some(i64::from(width)),
                    height: Some(i64::from(height)),
                    format: StickerFormat::Static,
                })
                .await
                .map_err(|e| {
                    let _ = std::fs::remove_file(&out);
                    map_store(e)
                })?;
            let s = get(ctx, &id).await?;
            ctx.sink.emit(EngineEvent::StickersChanged);
            Ok(alloy_protocol::EngineResponse::StickerSaved { sticker: dto(s) })
        }
    }
}

async fn write_atomic(destination: &Path, bytes: &[u8]) -> Result<(), EngineError> {
    let destination = destination.to_owned();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || -> Result<(), EngineError> {
        let extension = destination
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("tmp")
            .to_owned();
        let partial =
            destination.with_extension(format!("{extension}.{}.part", uuid::Uuid::new_v4()));
        if let Err(e) = std::fs::write(&partial, &bytes) {
            let _ = std::fs::remove_file(&partial);
            return Err(EngineError::internal_error(format!(
                "cannot write sticker: {e}"
            )));
        }
        if let Err(e) = std::fs::rename(&partial, &destination) {
            let _ = std::fs::remove_file(&partial);
            return Err(EngineError::internal_error(format!(
                "cannot write sticker: {e}"
            )));
        }
        Ok(())
    })
    .await
    .map_err(|e| EngineError::internal_error(e.to_string()))?
}
fn dto(s: StickerRecord) -> alloy_protocol::StickerDto {
    let converted = s.animated_path.is_some() || s.still_path.is_some();
    let file_path = s.file_path.or(s.still_path);
    alloy_protocol::StickerDto {
        id: s.sticker_id,
        pack_id: s.pack_id,
        emoji: s.emoji,
        format: match s.format {
            StickerFormat::Static => alloy_protocol::StickerFormatDto::Static,
            StickerFormat::Lottie => alloy_protocol::StickerFormatDto::Lottie,
            StickerFormat::Video => alloy_protocol::StickerFormatDto::Video,
        },
        width: s.width.and_then(|v| u32::try_from(v).ok()),
        height: s.height.and_then(|v| u32::try_from(v).ok()),
        media_id: s.media_id,
        file_path,
        converted,
    }
}
/// Detects the real sticker kind from the file header, never from a network's label.
///
/// A Messenger catalogue sticker arrives labelled `image/webp` whatever the bytes are, so the
/// header decides: PNG/JPEG/WebP are a static image, WebM is a video sticker, gzip is a Lottie
/// `.tgs`. Anything else is not a sticker. Returns the stored format and the file extension.
fn detect_sticker_file(path: &Path) -> Result<(StickerFormat, &'static str), EngineError> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)
        .map_err(|e| EngineError::invalid_argument(format!("cannot read sticker: {e}")))?;
    let mut head = [0u8; 16];
    let read = file
        .read(&mut head)
        .map_err(|e| EngineError::invalid_argument(format!("cannot read sticker: {e}")))?;
    let head = &head[..read];
    if let Ok(format) = image::guess_format(head) {
        return match format {
            image::ImageFormat::Png => Ok((StickerFormat::Static, "png")),
            image::ImageFormat::Jpeg => Ok((StickerFormat::Static, "jpg")),
            image::ImageFormat::WebP => Ok((StickerFormat::Static, "webp")),
            _ => Err(EngineError::invalid_argument(
                "sticker is not PNG, WebP or JPEG",
            )),
        };
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Ok((StickerFormat::Video, "webm"));
    }
    if head.starts_with(&[0x1F, 0x8B]) {
        return Ok((StickerFormat::Lottie, "tgs"));
    }
    Err(EngineError::invalid_argument("unrecognized sticker file"))
}

pub(crate) async fn save(
    ctx: &EngineContext,
    room: alloy_protocol::RoomId,
    event: alloy_protocol::EventId,
) -> Result<alloy_protocol::EngineResponse, EngineError> {
    let message = crate::support::message_in_chat(ctx, &room.0, &event).await?;
    if message.kind != alloy_store::MessageKind::Sticker {
        return Err(EngineError::invalid_argument(
            "the message is not a sticker",
        ));
    }
    let media_id = message
        .media_id
        .ok_or_else(|| EngineError::not_found("sticker media"))?;
    let media = ctx
        .store
        .get_media(&media_id)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found("sticker media"))?;
    let source = media::full_path(ctx, &media, media.mime.as_deref(), false).await?;
    let source_path = PathBuf::from(&source);
    let (format, extension) =
        tokio::task::spawn_blocking(move || detect_sticker_file(&source_path))
            .await
            .map_err(|e| EngineError::internal_error(e.to_string()))??;
    let network = ctx
        .store
        .get_account(&media.account_id)
        .await
        .map_err(map_store)?
        .map(|account| account.network);
    let (native_ref, native_account_id) = if network == Some(Network::Telegram) {
        (
            Some(media.remote_ref.clone()),
            Some(media.account_id.clone()),
        )
    } else {
        (None, None)
    };
    let dir = stickers_dir(ctx);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| EngineError::internal_error(format!("cannot create stickers folder: {e}")))?;
    let out = dir.join(format!("{}.{extension}", uuid::Uuid::new_v4()));
    let partial = dir.join(format!("{}.part", uuid::Uuid::new_v4()));
    if let Err(e) = tokio::fs::copy(&source, &partial).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(EngineError::network_error(format!(
            "cannot save sticker: {e}"
        )));
    }
    if let Err(e) = tokio::fs::rename(&partial, &out).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(EngineError::internal_error(format!(
            "cannot save sticker: {e}"
        )));
    }
    let emoji = message.body.filter(|body| !body.trim().is_empty());
    let id = ctx
        .store
        .insert_saved_sticker(alloy_store::NewSavedSticker {
            native_ref,
            native_account_id,
            catalogue_id: media.catalogue_sticker_id.clone(),
            file_path: out.to_string_lossy().into_owned(),
            emoji,
            width: media.width,
            height: media.height,
            format,
        })
        .await
        .map_err(|e| {
            let _ = std::fs::remove_file(&out);
            map_store(e)
        })?;
    let sticker = get(ctx, &id).await?;
    ctx.sink.emit(EngineEvent::StickersChanged);
    Ok(alloy_protocol::EngineResponse::StickerSaved {
        sticker: dto(sticker),
    })
}
