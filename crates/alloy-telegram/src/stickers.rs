//! Telegram sticker library sync, in-memory cache, and outgoing sticker send planning.

use std::collections::{HashMap, HashSet};
use std::future::Future;

use alloy_connector::{
    ConnectorError, LocalAttachment, OutgoingSticker, RemotePackKind, RemoteSticker,
    RemoteStickerPack, StickerFormat, StickerLibrary,
};
use grammers_mtsender::InvocationError;
use grammers_tl_types as tl;

use crate::error;
use crate::mapping::{self, MediaPointer, StickerSetPointer};

/// In-memory cache of Telegram's sticker library hashes and mapped packs.
#[derive(Debug, Clone, Default)]
pub(crate) struct StickerLibraryCache {
    has_all: bool,
    all_hash: i64,
    set_order: Vec<i64>,
    sets: HashMap<i64, CachedStickerSet>,
    faved_hash: i64,
    faved: Option<RemoteStickerPack>,
    recent_hash: i64,
    recent: Option<RemoteStickerPack>,
}

#[derive(Debug, Clone)]
struct CachedStickerSet {
    hash: i32,
    pack: RemoteStickerPack,
}

/// Sticker library cache guarded by a generation that changes on every sync start and account
/// reset, so a slow sync never overwrites a newer one or repopulates a wiped account.
#[derive(Debug, Default)]
pub(crate) struct StickerCache {
    generation: u64,
    library: StickerLibraryCache,
}

impl StickerCache {
    /// Starts a sync and returns its generation token with the cache snapshot to build on.
    pub(crate) fn begin_sync(&mut self) -> (u64, StickerLibraryCache) {
        self.generation = self.generation.wrapping_add(1);
        (self.generation, self.library.clone())
    }

    /// Commits a sync result only when no newer sync or account change superseded it.
    pub(crate) fn commit_sync(&mut self, generation: u64, library: StickerLibraryCache) -> bool {
        if generation != self.generation {
            return false;
        }
        self.library = library;
        true
    }

    /// Commits a finished sync, failing closed when the account changed or a newer sync won.
    pub(crate) fn finish_sync(
        &mut self,
        generation: u64,
        library: StickerLibraryCache,
        logged_in: bool,
    ) -> Result<(), ConnectorError> {
        if !logged_in {
            return Err(ConnectorError::Unauthorized);
        }
        if !self.commit_sync(generation, library) {
            return Err(ConnectorError::Network {
                message: "sticker library sync was superseded".to_string(),
            });
        }
        Ok(())
    }

    /// Forgets the cache and invalidates any sync still in flight.
    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.library = StickerLibraryCache::default();
    }

    #[cfg(test)]
    pub(crate) fn all_hash_for_test(&self) -> i64 {
        self.library.all_hash
    }
}

impl StickerLibraryCache {
    #[cfg(test)]
    pub(crate) fn with_all_hash_for_test(hash: i64) -> Self {
        Self {
            has_all: true,
            all_hash: hash,
            ..Default::default()
        }
    }
}

/// How an [`OutgoingSticker`] is sent to a Telegram chat.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TelegramStickerSend {
    ByRef {
        document: tl::enums::InputDocument,
        pointer: MediaPointer,
    },
    BySetShortName {
        short_name: String,
        remote_id: String,
        fallback_upload: Option<StickerUpload>,
    },
    Upload(StickerUpload),
}

/// Local image upload parameters for a static sticker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StickerUpload {
    pub attachment: LocalAttachment,
    pub emoji: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// RPC failure from a sticker library or send call, preserving raw [`InvocationError`] so callers
/// can inspect `FILE_REFERENCE_EXPIRED` and `STICKERSET_INVALID` before mapping to
/// [`ConnectorError`].
#[derive(Debug)]
pub(crate) enum StickerRpcError {
    Invocation(InvocationError),
    Connector(ConnectorError),
}

impl StickerRpcError {
    pub(crate) fn is_file_reference_expired(&self) -> bool {
        matches!(self, Self::Invocation(err) if retry_after_reference_error(err))
    }

    pub(crate) fn is_stickerset_invalid(&self) -> bool {
        matches!(self, Self::Invocation(err) if err.is("STICKERSET_INVALID"))
    }

    pub(crate) fn into_connector(self) -> ConnectorError {
        match self {
            Self::Invocation(err) => error::map_invocation(err),
            Self::Connector(err) => err,
        }
    }
}

impl From<InvocationError> for StickerRpcError {
    fn from(error: InvocationError) -> Self {
        Self::Invocation(error)
    }
}

impl From<ConnectorError> for StickerRpcError {
    fn from(error: ConnectorError) -> Self {
        Self::Connector(error)
    }
}

/// RPC seam for [`sync_sticker_library`], allowing deterministic tests without a live socket.
pub(crate) trait StickerLibraryRpc {
    fn get_all_stickers(
        &self,
        hash: i64,
    ) -> impl Future<Output = Result<tl::enums::messages::AllStickers, StickerRpcError>> + Send;

    fn get_sticker_set(
        &self,
        stickerset: tl::enums::InputStickerSet,
        hash: i32,
    ) -> impl Future<Output = Result<tl::enums::messages::StickerSet, StickerRpcError>> + Send;

    fn get_faved_stickers(
        &self,
        hash: i64,
    ) -> impl Future<Output = Result<tl::enums::messages::FavedStickers, StickerRpcError>> + Send;

    fn get_recent_stickers(
        &self,
        attached: bool,
        hash: i64,
    ) -> impl Future<Output = Result<tl::enums::messages::RecentStickers, StickerRpcError>> + Send;
}

/// RPC seam for [`send_sticker_media`], allowing deterministic tests for reference refresh,
/// set-short-name resolution, uploads, and disconnect failures.
pub(crate) trait StickerSendRpc {
    fn send_media(
        &self,
        media: tl::enums::InputMedia,
    ) -> impl Future<Output = Result<(i32, i64), StickerRpcError>> + Send;

    fn get_sticker_set(
        &self,
        stickerset: tl::enums::InputStickerSet,
    ) -> impl Future<Output = Result<tl::enums::messages::StickerSet, StickerRpcError>> + Send;

    fn upload_sticker(
        &self,
        upload: &StickerUpload,
    ) -> impl Future<Output = Result<tl::enums::InputFile, ConnectorError>> + Send;
}

/// Maps a Telegram sticker document's MIME type to a [`StickerFormat`].
pub(crate) fn sticker_format(doc: &tl::types::Document) -> Option<StickerFormat> {
    match doc.mime_type.as_str() {
        "application/x-tgsticker" => Some(StickerFormat::Lottie),
        "video/webm" => Some(StickerFormat::Video),
        "image/webp" => Some(StickerFormat::Static),
        _ => None,
    }
}

/// Whether a failed `messages.sendMedia` invocation should refresh the sticker reference and retry
/// once.
pub(crate) fn retry_after_reference_error(err: &InvocationError) -> bool {
    err.is("FILE_REFERENCE_EXPIRED")
}

fn build_emoji_index(packs: &[tl::enums::StickerPack]) -> HashMap<i64, String> {
    let mut index = HashMap::new();
    for pack in packs {
        let tl::enums::StickerPack::Pack(pack) = pack;
        if pack.emoticon.is_empty() {
            continue;
        }
        for &doc_id in &pack.documents {
            index.entry(doc_id).or_insert_with(|| pack.emoticon.clone());
        }
    }
    index
}

fn map_sticker_documents(
    documents: &[tl::enums::Document],
    packs: &[tl::enums::StickerPack],
    fallback_set: Option<StickerSetPointer>,
) -> Vec<RemoteSticker> {
    let mut emoji_index: Option<HashMap<i64, String>> = None;
    let mut out = Vec::with_capacity(documents.len());
    for doc in documents {
        let tl::enums::Document::Document(document) = doc else {
            continue;
        };
        let meta = mapping::scan_document(document);
        if !meta.is_sticker || meta.is_mask {
            continue;
        }
        let Some(format) = sticker_format(document) else {
            continue;
        };
        let pointer = mapping::pack_sticker_pointer(document, &meta, fallback_set);
        let media = mapping::document_media_ref(document, &meta, &pointer, true);
        let remote_ref = media.remote_ref.clone();
        let emoji = meta.sticker_alt.filter(|alt| !alt.is_empty()).or_else(|| {
            if packs.is_empty() {
                return None;
            }
            let index = emoji_index.get_or_insert_with(|| build_emoji_index(packs));
            index.get(&document.id).cloned()
        });
        out.push(RemoteSticker {
            remote_id: document.id.to_string(),
            remote_ref,
            media,
            emoji,
            format,
        });
    }
    out
}

fn map_sticker_set_pack(
    set: &tl::enums::messages::StickerSet,
) -> Option<(i64, i32, RemoteStickerPack)> {
    let tl::enums::messages::StickerSet::Set(full) = set else {
        return None;
    };
    let tl::enums::StickerSet::Set(info) = &full.set;
    if info.masks || info.emojis {
        return None;
    }
    let fallback_set = Some(StickerSetPointer {
        id: info.id,
        access_hash: info.access_hash,
    });
    let stickers = map_sticker_documents(&full.documents, &full.packs, fallback_set);
    Some((
        info.id,
        info.hash,
        RemoteStickerPack {
            kind: RemotePackKind::Set,
            remote_set_id: Some(info.id.to_string()),
            short_name: Some(info.short_name.clone()),
            title: info.title.clone(),
            hash: Some(info.hash.to_string()),
            stickers,
        },
    ))
}

fn map_faved_pack(faved: &tl::types::messages::FavedStickers) -> Option<RemoteStickerPack> {
    let stickers = map_sticker_documents(&faved.stickers, &faved.packs, None);
    (!stickers.is_empty()).then(|| RemoteStickerPack {
        kind: RemotePackKind::Favourites,
        remote_set_id: None,
        short_name: None,
        title: "Favourites".to_string(),
        hash: Some(faved.hash.to_string()),
        stickers,
    })
}

fn map_recent_pack(recent: &tl::types::messages::RecentStickers) -> Option<RemoteStickerPack> {
    let stickers = map_sticker_documents(&recent.stickers, &recent.packs, None);
    (!stickers.is_empty()).then(|| RemoteStickerPack {
        kind: RemotePackKind::Recent,
        remote_set_id: None,
        short_name: None,
        title: "Recent".to_string(),
        hash: Some(recent.hash.to_string()),
        stickers,
    })
}

fn sticker_upload(sticker: &OutgoingSticker) -> Option<StickerUpload> {
    let attachment = sticker
        .file
        .as_ref()
        .filter(|att| !att.path.is_empty())
        .or_else(|| sticker.still.as_ref().filter(|att| !att.path.is_empty()))?
        .clone();
    Some(StickerUpload {
        attachment,
        emoji: sticker.emoji.clone().unwrap_or_default(),
        width: sticker.width,
        height: sticker.height,
    })
}

/// Chooses the Telegram send form for an [`OutgoingSticker`].
///
/// Order: `native_ref`, then `set_short_name`, then `file`/`still` upload.
pub(crate) fn choose_send(sticker: &OutgoingSticker) -> Option<TelegramStickerSend> {
    if let Some(native_ref) = sticker.native_ref.as_deref().filter(|s| !s.is_empty())
        && let Ok(pointer) = mapping::decode_pointer(native_ref)
        && let Ok(document) = mapping::pointer_input_document(&pointer)
    {
        return Some(TelegramStickerSend::ByRef { document, pointer });
    }

    if let Some(short_name) = sticker
        .set_short_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(remote_id) = sticker
            .remote_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(TelegramStickerSend::BySetShortName {
            short_name: short_name.to_string(),
            remote_id: remote_id.to_string(),
            fallback_upload: sticker_upload(sticker),
        });
    }

    sticker_upload(sticker).map(TelegramStickerSend::Upload)
}

/// Synchronises the Telegram sticker library incrementally against `cached`.
///
/// Returns the full [`StickerLibrary`] together with the next [`StickerLibraryCache`] snapshot.
/// Callers commit the returned cache only on `Ok`, so a mid-sync error never leaves the cache
/// half-updated.
pub(crate) async fn sync_sticker_library<R: StickerLibraryRpc>(
    rpc: &R,
    cached: &StickerLibraryCache,
) -> Result<(StickerLibrary, StickerLibraryCache), ConnectorError> {
    let all = rpc
        .get_all_stickers(cached.all_hash)
        .await
        .map_err(StickerRpcError::into_connector)?;

    let (next_has_all, next_all_hash, next_set_order, next_sets) = match all {
        tl::enums::messages::AllStickers::NotModified => (
            cached.has_all,
            cached.all_hash,
            cached.set_order.clone(),
            cached.sets.clone(),
        ),
        tl::enums::messages::AllStickers::Stickers(all) => {
            let mut set_order = Vec::with_capacity(all.sets.len());
            let mut sets = HashMap::with_capacity(all.sets.len());
            let mut seen = HashSet::with_capacity(all.sets.len());

            for summary in all.sets {
                let tl::enums::StickerSet::Set(info) = summary;
                if info.masks || info.emojis || !seen.insert(info.id) {
                    continue;
                }
                if let Some(existing) = cached.sets.get(&info.id)
                    && existing.hash == info.hash
                {
                    set_order.push(info.id);
                    sets.insert(info.id, existing.clone());
                    continue;
                }
                let input = tl::enums::InputStickerSet::Id(tl::types::InputStickerSetId {
                    id: info.id,
                    access_hash: info.access_hash,
                });
                let response = match rpc.get_sticker_set(input.clone(), 0).await {
                    Ok(tl::enums::messages::StickerSet::NotModified) => {
                        // The hash equality fast path above already ruled out a usable cached
                        // copy, so NotModified here cannot mean the cached pack is current.
                        // Refetch once, and reject a second NotModified.
                        match rpc.get_sticker_set(input, 0).await {
                            Ok(tl::enums::messages::StickerSet::NotModified) => {
                                return Err(ConnectorError::Protocol {
                                    message: format!(
                                        "telegram returned NotModified for sticker set {} twice",
                                        info.id
                                    ),
                                });
                            }
                            Ok(response) => response,
                            Err(err) if err.is_stickerset_invalid() => continue,
                            Err(err) => return Err(err.into_connector()),
                        }
                    }
                    Ok(response) => response,
                    Err(err) if err.is_stickerset_invalid() => {
                        continue;
                    }
                    Err(err) => return Err(err.into_connector()),
                };
                if let Some(entry) = cached_sticker_set_for_response(info.id, info.hash, &response)?
                {
                    set_order.push(info.id);
                    sets.insert(info.id, entry);
                }
            }

            (true, all.hash, set_order, sets)
        }
    };

    let (next_faved_hash, next_faved) = match rpc
        .get_faved_stickers(cached.faved_hash)
        .await
        .map_err(StickerRpcError::into_connector)?
    {
        tl::enums::messages::FavedStickers::NotModified => {
            (cached.faved_hash, cached.faved.clone())
        }
        tl::enums::messages::FavedStickers::Stickers(faved) => (faved.hash, map_faved_pack(&faved)),
    };

    let (next_recent_hash, next_recent) = match rpc
        .get_recent_stickers(false, cached.recent_hash)
        .await
        .map_err(StickerRpcError::into_connector)?
    {
        tl::enums::messages::RecentStickers::NotModified => {
            (cached.recent_hash, cached.recent.clone())
        }
        tl::enums::messages::RecentStickers::Stickers(recent) => {
            (recent.hash, map_recent_pack(&recent))
        }
    };

    let mut packs = Vec::with_capacity(next_set_order.len() + 2);
    for id in &next_set_order {
        if let Some(entry) = next_sets.get(id) {
            packs.push(entry.pack.clone());
        }
    }
    if let Some(pack) = &next_faved {
        packs.push(pack.clone());
    }
    if let Some(pack) = &next_recent {
        packs.push(pack.clone());
    }

    let next_cache = StickerLibraryCache {
        has_all: next_has_all,
        all_hash: next_all_hash,
        set_order: next_set_order,
        sets: next_sets,
        faved_hash: next_faved_hash,
        faved: next_faved,
        recent_hash: next_recent_hash,
        recent: next_recent,
    };

    Ok((StickerLibrary { packs }, next_cache))
}

fn cached_sticker_set_for_response(
    requested_id: i64,
    requested_hash: i32,
    response: &tl::enums::messages::StickerSet,
) -> Result<Option<CachedStickerSet>, ConnectorError> {
    let tl::enums::messages::StickerSet::Set(full) = response else {
        return Ok(None);
    };
    let tl::enums::StickerSet::Set(info) = &full.set;
    if info.id != requested_id {
        return Err(ConnectorError::Protocol {
            message: format!(
                "telegram answered sticker set {requested_id} with set {}",
                info.id
            ),
        });
    }
    Ok(
        map_sticker_set_pack(response).map(|(_id, _hash, pack)| CachedStickerSet {
            hash: requested_hash,
            pack,
        }),
    )
}

fn sticker_set_identity(set: &tl::enums::messages::StickerSet) -> Option<(i64, i64)> {
    let tl::enums::messages::StickerSet::Set(full) = set else {
        return None;
    };
    let tl::enums::StickerSet::Set(info) = &full.set;
    Some((info.id, info.access_hash))
}

fn input_media_document(document: tl::enums::InputDocument) -> tl::enums::InputMedia {
    tl::types::InputMediaDocument {
        spoiler: false,
        id: document,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
        query: None,
    }
    .into()
}

fn find_document_in_set(
    set: &tl::enums::messages::StickerSet,
    doc_id: i64,
) -> Option<tl::enums::InputDocument> {
    let tl::enums::messages::StickerSet::Set(full) = set else {
        return None;
    };
    full.documents.iter().find_map(|doc| {
        let tl::enums::Document::Document(document) = doc else {
            return None;
        };
        (document.id == doc_id).then(|| {
            tl::types::InputDocument {
                id: document.id,
                access_hash: document.access_hash,
                file_reference: document.file_reference.clone(),
            }
            .into()
        })
    })
}

async fn send_uploaded_sticker<R: StickerSendRpc>(
    rpc: &R,
    upload: &StickerUpload,
) -> Result<(i32, i64), ConnectorError> {
    let file = rpc.upload_sticker(upload).await?;
    let media = mapping::sticker_input_media(file, &upload.emoji, upload.width, upload.height);
    rpc.send_media(media)
        .await
        .map_err(StickerRpcError::into_connector)
}

/// Sends one document, refreshing its set once and retrying once when its file reference expired.
async fn send_sticker_document<R: StickerSendRpc>(
    rpc: &R,
    document: tl::enums::InputDocument,
    doc_id: i64,
    refresh_set: Option<(i64, i64)>,
) -> Result<(i32, i64), ConnectorError> {
    match rpc.send_media(input_media_document(document)).await {
        Ok(sent) => Ok(sent),
        Err(err) if err.is_file_reference_expired() => {
            let Some((set_id, set_access_hash)) = refresh_set else {
                return Err(err.into_connector());
            };
            let refreshed_set = rpc
                .get_sticker_set(tl::enums::InputStickerSet::Id(
                    tl::types::InputStickerSetId {
                        id: set_id,
                        access_hash: set_access_hash,
                    },
                ))
                .await
                .map_err(StickerRpcError::into_connector)?;
            let fresh_doc = find_document_in_set(&refreshed_set, doc_id).ok_or_else(|| {
                ConnectorError::InvalidInput {
                    message: "the sticker is no longer in its set".to_string(),
                }
            })?;
            rpc.send_media(input_media_document(fresh_doc))
                .await
                .map_err(StickerRpcError::into_connector)
        }
        Err(err) => Err(err.into_connector()),
    }
}

/// Executes a chosen [`TelegramStickerSend`] plan against `rpc`.
pub(crate) async fn send_sticker_media<R: StickerSendRpc>(
    rpc: &R,
    plan: TelegramStickerSend,
) -> Result<(i32, i64), ConnectorError> {
    match plan {
        TelegramStickerSend::ByRef { document, pointer } => {
            let refresh_set = pointer.set.map(|set| (set.id, set.access_hash));
            send_sticker_document(rpc, document, pointer.id, refresh_set).await
        }
        TelegramStickerSend::BySetShortName {
            short_name,
            remote_id,
            fallback_upload,
        } => {
            let input_set =
                tl::enums::InputStickerSet::ShortName(tl::types::InputStickerSetShortName {
                    short_name,
                });
            let set = match rpc.get_sticker_set(input_set).await {
                Ok(set) => set,
                Err(err) if err.is_stickerset_invalid() => {
                    if let Some(upload) = fallback_upload {
                        return send_uploaded_sticker(rpc, &upload).await;
                    }
                    return Err(err.into_connector());
                }
                Err(err) => return Err(err.into_connector()),
            };
            let doc_id = remote_id.parse::<i64>().ok();
            let found = doc_id.and_then(|id| find_document_in_set(&set, id));
            if let (Some(doc), Some(id)) = (found, doc_id) {
                let refresh_set = sticker_set_identity(&set);
                send_sticker_document(rpc, doc, id, refresh_set).await
            } else if let Some(upload) = fallback_upload {
                send_uploaded_sticker(rpc, &upload).await
            } else {
                Err(ConnectorError::InvalidInput {
                    message: "the sticker was not found in its Telegram set".to_string(),
                })
            }
        }
        TelegramStickerSend::Upload(upload) => send_uploaded_sticker(rpc, &upload).await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use grammers_mtsender::RpcError;

    use super::*;
    use crate::mapping::PointerKind;

    fn rpc_err(code: i32, name: &str, value: Option<u32>) -> InvocationError {
        InvocationError::Rpc(RpcError {
            code,
            name: name.to_string(),
            value,
            caused_by: None,
        })
    }

    fn sticker_doc(
        id: i64,
        access_hash: i64,
        file_reference: Vec<u8>,
        mime: &str,
        alt: &str,
        set: Option<(i64, i64)>,
        with_thumb: bool,
    ) -> tl::enums::Document {
        let stickerset = match set {
            Some((set_id, set_hash)) => {
                tl::enums::InputStickerSet::Id(tl::types::InputStickerSetId {
                    id: set_id,
                    access_hash: set_hash,
                })
            }
            None => tl::enums::InputStickerSet::Empty,
        };
        tl::enums::Document::Document(tl::types::Document {
            id,
            access_hash,
            file_reference,
            date: 1_700_000_000,
            mime_type: mime.to_string(),
            size: 16_384,
            thumbs: with_thumb.then(|| {
                vec![tl::enums::PhotoSize::Size(tl::types::PhotoSize {
                    r#type: "m".to_string(),
                    w: 128,
                    h: 128,
                    size: 2_048,
                })]
            }),
            video_thumbs: None,
            dc_id: 2,
            attributes: vec![
                tl::enums::DocumentAttribute::Sticker(tl::types::DocumentAttributeSticker {
                    mask: false,
                    alt: alt.to_string(),
                    stickerset,
                    mask_coords: None,
                }),
                tl::enums::DocumentAttribute::ImageSize(tl::types::DocumentAttributeImageSize {
                    w: 512,
                    h: 512,
                }),
            ],
        })
    }

    fn set_summary(
        id: i64,
        access_hash: i64,
        short_name: &str,
        title: &str,
        hash: i32,
    ) -> tl::enums::StickerSet {
        tl::enums::StickerSet::Set(tl::types::StickerSet {
            archived: false,
            official: false,
            masks: false,
            emojis: false,
            text_color: false,
            channel_emoji_status: false,
            creator: false,
            installed_date: Some(1_700_000_000),
            id,
            access_hash,
            title: title.to_string(),
            short_name: short_name.to_string(),
            thumbs: None,
            thumb_dc_id: None,
            thumb_version: None,
            thumb_document_id: None,
            count: 1,
            hash,
        })
    }

    fn full_set(
        summary: tl::enums::StickerSet,
        documents: Vec<tl::enums::Document>,
        packs: Vec<tl::enums::StickerPack>,
    ) -> tl::enums::messages::StickerSet {
        tl::enums::messages::StickerSet::Set(tl::types::messages::StickerSet {
            set: summary,
            packs,
            keywords: Vec::new(),
            documents,
        })
    }

    fn local_attachment(path: &str, mime: Option<&str>) -> LocalAttachment {
        LocalAttachment {
            path: path.to_string(),
            mime: mime.map(str::to_string),
            file_name: None,
            voice: false,
            duration_ms: None,
        }
    }

    fn empty_outgoing() -> OutgoingSticker {
        OutgoingSticker {
            native_ref: None,
            set_short_name: None,
            remote_id: None,
            catalogue_id: None,
            file: None,
            animated_webp: None,
            still: None,
            emoji: None,
            width: None,
            height: None,
        }
    }

    fn sample_sticker_ref(doc_id: i64, file_ref: &[u8], set: Option<StickerSetPointer>) -> String {
        use base64::Engine as _;
        mapping::encode_pointer(&MediaPointer {
            kind: PointerKind::Sticker,
            chat: String::new(),
            msg: 0,
            id: doc_id,
            access_hash: 9_001,
            file_reference: base64::engine::general_purpose::STANDARD.encode(file_ref),
            dc_id: Some(2),
            thumb: String::new(),
            size: Some(4_096),
            set,
        })
    }

    #[tokio::test]
    async fn sync_maps_sets_favourites_and_recent_through_production_path() {
        let s1 = set_summary(10, 101, "copper_pack", "Copper Pack", 77);
        let d_static = sticker_doc(
            1001,
            2001,
            vec![1, 2],
            "image/webp",
            "⭐",
            Some((10, 101)),
            true,
        );
        let d_lottie = sticker_doc(
            1002,
            2002,
            vec![3, 4],
            "application/x-tgsticker",
            "🔥",
            Some((10, 101)),
            true,
        );
        let d_video = sticker_doc(
            1003,
            2003,
            vec![5, 6],
            "video/webm",
            "",
            Some((10, 101)),
            false,
        );

        let all = tl::enums::messages::AllStickers::Stickers(tl::types::messages::AllStickers {
            hash: 9_999,
            sets: vec![s1.clone()],
        });
        let sets = vec![full_set(
            s1,
            vec![d_static.clone(), d_lottie.clone(), d_video.clone()],
            vec![tl::enums::StickerPack::Pack(tl::types::StickerPack {
                emoticon: "🎬".to_string(),
                documents: vec![1003],
            })],
        )];
        let faved =
            tl::enums::messages::FavedStickers::Stickers(tl::types::messages::FavedStickers {
                hash: 111,
                packs: Vec::new(),
                stickers: vec![d_static.clone()],
            });
        let recent =
            tl::enums::messages::RecentStickers::Stickers(tl::types::messages::RecentStickers {
                hash: 222,
                packs: Vec::new(),
                stickers: vec![d_lottie],
                dates: vec![1_700_000_010],
            });

        let full = sets.into_iter().next().expect("one full set");
        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| Ok(all.clone())),
            set_fn: Box::new(move |_, _| Ok(full.clone())),
            faved_fn: Box::new(move |_| Ok(faved.clone())),
            recent_fn: Box::new(move |_, _| Ok(recent.clone())),
            set_calls: Mutex::new(Vec::new()),
        };
        let (lib, _) = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect("library sync succeeds");
        assert_eq!(lib.packs.len(), 3);

        let pack = &lib.packs[0];
        assert_eq!(pack.kind, RemotePackKind::Set);
        assert_eq!(pack.remote_set_id.as_deref(), Some("10"));
        assert_eq!(pack.short_name.as_deref(), Some("copper_pack"));
        assert_eq!(pack.title, "Copper Pack");
        assert_eq!(pack.hash.as_deref(), Some("77"));
        assert_eq!(pack.stickers.len(), 3);

        assert_eq!(pack.stickers[0].remote_id, "1001");
        assert_eq!(
            pack.stickers[0].remote_ref,
            pack.stickers[0].media.remote_ref
        );
        assert_eq!(pack.stickers[0].emoji.as_deref(), Some("⭐"));
        assert_eq!(pack.stickers[0].format, StickerFormat::Static);
        assert_eq!(pack.stickers[0].media.width, Some(512));
        assert_eq!(pack.stickers[0].media.height, Some(512));
        assert!(pack.stickers[0].media.thumbnail.is_some());

        let ptr = mapping::decode_pointer(&pack.stickers[0].remote_ref).unwrap();
        assert_eq!(ptr.kind, PointerKind::Sticker);
        assert_eq!(ptr.chat, "");
        assert_eq!(ptr.msg, 0);
        assert_eq!(
            ptr.set,
            Some(StickerSetPointer {
                id: 10,
                access_hash: 101
            })
        );

        assert_eq!(pack.stickers[1].format, StickerFormat::Lottie);
        assert_eq!(pack.stickers[1].emoji.as_deref(), Some("🔥"));

        assert_eq!(pack.stickers[2].format, StickerFormat::Video);
        assert_eq!(pack.stickers[2].emoji.as_deref(), Some("🎬"));

        assert_eq!(lib.packs[1].kind, RemotePackKind::Favourites);
        assert_eq!(lib.packs[1].stickers.len(), 1);
        assert_eq!(lib.packs[1].stickers[0].remote_id, "1001");

        assert_eq!(lib.packs[2].kind, RemotePackKind::Recent);
        assert_eq!(lib.packs[2].stickers.len(), 1);
        assert_eq!(lib.packs[2].stickers[0].remote_id, "1002");
    }

    #[test]
    fn choose_send_prefers_native_ref_then_short_name_then_upload() {
        let native_ref = sample_sticker_ref(
            777,
            &[1, 2, 3],
            Some(StickerSetPointer {
                id: 10,
                access_hash: 20,
            }),
        );
        let full = OutgoingSticker {
            native_ref: Some(native_ref.clone()),
            set_short_name: Some("copper_pack".to_string()),
            remote_id: Some("777".to_string()),
            file: Some(local_attachment("/tmp/a.webp", Some("image/webp"))),
            still: Some(local_attachment("/tmp/b.webp", Some("image/webp"))),
            emoji: Some("⭐".to_string()),
            width: Some(512),
            height: Some(512),
            ..empty_outgoing()
        };
        assert!(matches!(
            choose_send(&full),
            Some(TelegramStickerSend::ByRef { .. })
        ));

        let by_short_name = OutgoingSticker {
            native_ref: None,
            ..full.clone()
        };
        assert!(matches!(
            choose_send(&by_short_name),
            Some(TelegramStickerSend::BySetShortName { ref short_name, .. })
            if short_name == "copper_pack"
        ));

        let by_file = OutgoingSticker {
            native_ref: None,
            set_short_name: None,
            remote_id: None,
            ..full.clone()
        };
        assert!(matches!(
            choose_send(&by_file),
            Some(TelegramStickerSend::Upload(ref upload))
            if upload.attachment.path == "/tmp/a.webp" && upload.emoji == "⭐"
        ));

        let by_still = OutgoingSticker {
            native_ref: None,
            set_short_name: None,
            remote_id: None,
            file: None,
            ..full
        };
        assert!(matches!(
            choose_send(&by_still),
            Some(TelegramStickerSend::Upload(ref upload))
            if upload.attachment.path == "/tmp/b.webp"
        ));

        assert_eq!(choose_send(&empty_outgoing()), None);
    }

    #[test]
    fn upload_without_emoji_uses_empty_alt() {
        let sticker = OutgoingSticker {
            file: Some(local_attachment("/tmp/plain.webp", Some("image/webp"))),
            emoji: None,
            width: Some(256),
            height: Some(384),
            ..empty_outgoing()
        };
        let Some(TelegramStickerSend::Upload(upload)) = choose_send(&sticker) else {
            panic!("expected Upload");
        };
        assert_eq!(upload.emoji, "");

        let input_file = tl::enums::InputFile::File(tl::types::InputFile {
            id: 1,
            parts: 1,
            name: "plain.webp".to_string(),
            md5_checksum: String::new(),
        });
        let media =
            mapping::sticker_input_media(input_file, &upload.emoji, upload.width, upload.height);
        let tl::enums::InputMedia::UploadedDocument(doc) = media else {
            panic!("expected InputMediaUploadedDocument");
        };
        assert_eq!(doc.mime_type, "image/webp");
        assert!(doc.attributes.iter().any(|attr| matches!(
            attr,
            tl::enums::DocumentAttribute::Sticker(sticker)
                if sticker.alt.is_empty()
                    && matches!(sticker.stickerset, tl::enums::InputStickerSet::Empty)
        )));
        assert!(doc.attributes.iter().any(|attr| matches!(
            attr,
            tl::enums::DocumentAttribute::ImageSize(size) if size.w == 256 && size.h == 384
        )));
    }

    #[tokio::test]
    async fn emoji_alt_empty_and_300_plus_rtl_zwj_preserved() {
        let long_rtl_zwj = format!(
            "{}{}{}",
            "مرحبا\u{200D}שלום\u{200B}e\u{0301}👨‍👩‍👧‍👦".repeat(25),
            "\u{200E}",
            "⭐"
        );
        assert!(long_rtl_zwj.chars().count() > 300);

        let s1 = set_summary(20, 201, "hostile_alt", "Hostile Alt", 1);
        let d_empty = sticker_doc(2001, 1, vec![1], "image/webp", "", Some((20, 201)), false);
        let d_long = sticker_doc(
            2002,
            2,
            vec![2],
            "image/webp",
            &long_rtl_zwj,
            Some((20, 201)),
            false,
        );
        let all_sets = vec![s1.clone()];
        let full = full_set(s1, vec![d_empty, d_long], Vec::new());
        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 1,
                        sets: all_sets.clone(),
                    },
                ))
            }),
            set_fn: Box::new(move |_, _| Ok(full.clone())),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };
        let (lib, _) = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect("sync succeeds");
        assert_eq!(lib.packs[0].stickers[0].emoji, None);
        assert_eq!(
            lib.packs[0].stickers[1].emoji.as_deref(),
            Some(long_rtl_zwj.as_str())
        );

        let upload_sticker = OutgoingSticker {
            file: Some(local_attachment("/tmp/rtl.webp", Some("image/webp"))),
            emoji: Some(long_rtl_zwj.clone()),
            ..empty_outgoing()
        };
        let Some(TelegramStickerSend::Upload(upload)) = choose_send(&upload_sticker) else {
            panic!("expected Upload");
        };
        assert_eq!(upload.emoji, long_rtl_zwj);
        let input_file = tl::enums::InputFile::File(tl::types::InputFile {
            id: 2,
            parts: 1,
            name: "rtl.webp".to_string(),
            md5_checksum: String::new(),
        });
        let tl::enums::InputMedia::UploadedDocument(doc) =
            mapping::sticker_input_media(input_file, &upload.emoji, upload.width, upload.height)
        else {
            panic!("expected UploadedDocument");
        };
        assert!(doc.attributes.iter().any(|attr| matches!(
            attr,
            tl::enums::DocumentAttribute::Sticker(s) if s.alt == long_rtl_zwj
        )));
    }

    struct FakeSendRpc {
        send_results: Mutex<Vec<Result<(i32, i64), InvocationError>>>,
        sent_media: Mutex<Vec<tl::enums::InputMedia>>,
        get_set_results: Mutex<Vec<Result<tl::enums::messages::StickerSet, InvocationError>>>,
        get_set_calls: Mutex<Vec<tl::enums::InputStickerSet>>,
        uploaded_paths: Mutex<Vec<String>>,
    }

    impl FakeSendRpc {
        fn new(
            send_results: Vec<Result<(i32, i64), InvocationError>>,
            get_set_results: Vec<Result<tl::enums::messages::StickerSet, InvocationError>>,
        ) -> Self {
            Self {
                send_results: Mutex::new(send_results),
                sent_media: Mutex::new(Vec::new()),
                get_set_results: Mutex::new(get_set_results),
                get_set_calls: Mutex::new(Vec::new()),
                uploaded_paths: Mutex::new(Vec::new()),
            }
        }
    }

    impl StickerSendRpc for FakeSendRpc {
        async fn send_media(
            &self,
            media: tl::enums::InputMedia,
        ) -> Result<(i32, i64), StickerRpcError> {
            self.sent_media.lock().unwrap().push(media);
            self.send_results
                .lock()
                .unwrap()
                .remove(0)
                .map_err(StickerRpcError::from)
        }

        async fn get_sticker_set(
            &self,
            stickerset: tl::enums::InputStickerSet,
        ) -> Result<tl::enums::messages::StickerSet, StickerRpcError> {
            self.get_set_calls.lock().unwrap().push(stickerset);
            self.get_set_results
                .lock()
                .unwrap()
                .remove(0)
                .map_err(StickerRpcError::from)
        }

        async fn upload_sticker(
            &self,
            upload: &StickerUpload,
        ) -> Result<tl::enums::InputFile, ConnectorError> {
            self.uploaded_paths
                .lock()
                .unwrap()
                .push(upload.attachment.path.clone());
            Ok(tl::enums::InputFile::File(tl::types::InputFile {
                id: 99,
                parts: 1,
                name: "sticker.webp".to_string(),
                md5_checksum: String::new(),
            }))
        }
    }

    #[tokio::test]
    async fn expired_reference_refreshes_once() {
        assert!(retry_after_reference_error(&rpc_err(
            400,
            "FILE_REFERENCE_EXPIRED",
            None
        )));
        assert!(!retry_after_reference_error(&rpc_err(
            400,
            "CHAT_WRITE_FORBIDDEN",
            None
        )));

        let set_ptr = StickerSetPointer {
            id: 50,
            access_hash: 505,
        };
        let native_ref = sample_sticker_ref(777, &[1, 2, 3], Some(set_ptr));
        let plan = choose_send(&OutgoingSticker {
            native_ref: Some(native_ref),
            ..empty_outgoing()
        })
        .expect("ByRef plan");

        let refreshed_doc = sticker_doc(
            777,
            9_001,
            vec![9, 9, 9],
            "image/webp",
            "⭐",
            Some((50, 505)),
            false,
        );
        let refreshed_set = full_set(
            set_summary(50, 505, "ref_pack", "Ref Pack", 2),
            vec![refreshed_doc],
            Vec::new(),
        );
        let rpc = FakeSendRpc::new(
            vec![
                Err(rpc_err(400, "FILE_REFERENCE_EXPIRED", None)),
                Ok((42, 1_700_000_000_000)),
            ],
            vec![Ok(refreshed_set)],
        );

        let sent = send_sticker_media(&rpc, plan)
            .await
            .expect("retry succeeds");
        assert_eq!(sent, (42, 1_700_000_000_000));
        assert_eq!(rpc.get_set_calls.lock().unwrap().len(), 1);
        let sent_media = rpc.sent_media.lock().unwrap();
        assert_eq!(sent_media.len(), 2);
        let tl::enums::InputMedia::Document(second) = &sent_media[1] else {
            panic!("expected InputMediaDocument");
        };
        let tl::enums::InputDocument::Document(doc) = &second.id else {
            panic!("expected InputDocument::Document");
        };
        assert_eq!(doc.file_reference, vec![9, 9, 9]);
    }

    #[tokio::test]
    async fn send_expired_reference_twice_fails_without_looping() {
        let set_ptr = StickerSetPointer {
            id: 50,
            access_hash: 505,
        };
        let native_ref = sample_sticker_ref(777, &[1, 2, 3], Some(set_ptr));
        let plan = choose_send(&OutgoingSticker {
            native_ref: Some(native_ref),
            ..empty_outgoing()
        })
        .expect("ByRef plan");

        let refreshed_doc = sticker_doc(
            777,
            9_001,
            vec![8, 8, 8],
            "image/webp",
            "⭐",
            Some((50, 505)),
            false,
        );
        let refreshed_set = full_set(
            set_summary(50, 505, "ref_pack", "Ref Pack", 2),
            vec![refreshed_doc],
            Vec::new(),
        );
        let rpc = FakeSendRpc::new(
            vec![
                Err(rpc_err(400, "FILE_REFERENCE_EXPIRED", None)),
                Err(rpc_err(400, "FILE_REFERENCE_EXPIRED", None)),
            ],
            vec![Ok(refreshed_set)],
        );

        let err = send_sticker_media(&rpc, plan)
            .await
            .expect_err("second expiry must error");
        assert!(matches!(err, ConnectorError::InvalidInput { .. }));
        assert_eq!(rpc.get_set_calls.lock().unwrap().len(), 1);
        assert_eq!(rpc.sent_media.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn send_while_disconnected_returns_network_error() {
        let native_ref = sample_sticker_ref(777, &[1, 2, 3], None);
        let plan = choose_send(&OutgoingSticker {
            native_ref: Some(native_ref),
            ..empty_outgoing()
        })
        .expect("ByRef plan");
        let rpc = FakeSendRpc::new(vec![Err(InvocationError::Dropped("offline"))], Vec::new());

        let err = send_sticker_media(&rpc, plan)
            .await
            .expect_err("disconnected send must fail");
        assert!(matches!(err, ConnectorError::Network { .. }));
        assert!(err.is_retryable());
        assert!(rpc.get_set_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn by_set_short_name_sends_exact_remote_id_not_emoji() {
        // Two stickers share the same emoji: the explicit remote id must win, never the emoji.
        let plan = choose_send(&OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: Some("1002".to_string()),
            emoji: Some("⭐".to_string()),
            ..empty_outgoing()
        })
        .expect("BySetShortName plan");

        let s1 = set_summary(10, 101, "copper_pack", "Copper Pack", 77);
        let d1 = sticker_doc(
            1001,
            2001,
            vec![1],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let d2 = sticker_doc(
            1002,
            2002,
            vec![2, 3],
            "application/x-tgsticker",
            "⭐",
            Some((10, 101)),
            false,
        );
        let rpc = FakeSendRpc::new(
            vec![Ok((88, 1_700_000_000_000))],
            vec![Ok(full_set(s1, vec![d1, d2], Vec::new()))],
        );

        let sent = send_sticker_media(&rpc, plan)
            .await
            .expect("sends by short name");
        assert_eq!(sent, (88, 1_700_000_000_000));
        assert!(matches!(
            &rpc.get_set_calls.lock().unwrap()[0],
            tl::enums::InputStickerSet::ShortName(sn) if sn.short_name == "copper_pack"
        ));
        let sent_media = rpc.sent_media.lock().unwrap();
        let tl::enums::InputMedia::Document(media_doc) = &sent_media[0] else {
            panic!("expected InputMediaDocument");
        };
        let tl::enums::InputDocument::Document(doc) = &media_doc.id else {
            panic!("expected InputDocument::Document");
        };
        assert_eq!(doc.id, 1002);
        assert_eq!(doc.access_hash, 2002);
        assert_eq!(doc.file_reference, vec![2, 3]);
    }

    #[test]
    fn by_set_short_name_missing_remote_id_falls_through_to_upload_or_invalid() {
        // Missing remote id with a file: upload, never pick by emoji.
        let with_file = OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: None,
            emoji: Some("⭐".to_string()),
            file: Some(local_attachment("/tmp/saved.webp", Some("image/webp"))),
            ..empty_outgoing()
        };
        assert!(matches!(
            choose_send(&with_file),
            Some(TelegramStickerSend::Upload(upload))
            if upload.attachment.path == "/tmp/saved.webp"
        ));

        // Missing remote id and no file: nothing sendable (the connector maps this to
        // ConnectorError::InvalidInput).
        let without_file = OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: None,
            emoji: Some("⭐".to_string()),
            ..empty_outgoing()
        };
        assert_eq!(choose_send(&without_file), None);
    }

    #[tokio::test]
    async fn by_set_short_name_id_not_in_set_falls_back_to_upload() {
        let plan = choose_send(&OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: Some("9999".to_string()),
            emoji: Some("⭐".to_string()),
            file: Some(local_attachment("/tmp/saved.webp", Some("image/webp"))),
            ..empty_outgoing()
        })
        .expect("BySetShortName plan");
        let s1 = set_summary(10, 101, "copper_pack", "Copper Pack", 77);
        let d1 = sticker_doc(
            1001,
            2001,
            vec![1],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let rpc = FakeSendRpc::new(
            vec![Ok((95, 1_700_000_000_000))],
            vec![Ok(full_set(s1, vec![d1], Vec::new()))],
        );

        let sent = send_sticker_media(&rpc, plan)
            .await
            .expect("falls back to uploaded sticker");
        assert_eq!(sent, (95, 1_700_000_000_000));
        assert_eq!(
            *rpc.uploaded_paths.lock().unwrap(),
            vec!["/tmp/saved.webp".to_string()]
        );
        let sent_media = rpc.sent_media.lock().unwrap();
        assert!(matches!(
            &sent_media[0],
            tl::enums::InputMedia::UploadedDocument(_)
        ));
    }

    #[tokio::test]
    async fn by_set_short_name_id_not_in_set_without_file_is_invalid_input() {
        let plan = choose_send(&OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: Some("9999".to_string()),
            emoji: Some("⭐".to_string()),
            ..empty_outgoing()
        })
        .expect("BySetShortName plan");
        let s1 = set_summary(10, 101, "copper_pack", "Copper Pack", 77);
        let d1 = sticker_doc(
            1001,
            2001,
            vec![1],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let rpc = FakeSendRpc::new(Vec::new(), vec![Ok(full_set(s1, vec![d1], Vec::new()))]);

        let err = send_sticker_media(&rpc, plan)
            .await
            .expect_err("missing id without a file must fail");
        assert!(matches!(err, ConnectorError::InvalidInput { .. }));
        assert!(rpc.sent_media.lock().unwrap().is_empty());
        assert!(rpc.uploaded_paths.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn short_name_send_refreshes_once_on_expired_reference() {
        let plan = choose_send(&OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: Some("1002".to_string()),
            ..empty_outgoing()
        })
        .expect("BySetShortName plan");
        let s1 = set_summary(10, 101, "copper_pack", "Copper Pack", 77);
        let stale = sticker_doc(
            1002,
            2002,
            vec![2, 3],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let fresh = sticker_doc(
            1002,
            2002,
            vec![9, 9],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let rpc = FakeSendRpc::new(
            vec![
                Err(rpc_err(400, "FILE_REFERENCE_EXPIRED", None)),
                Ok((89, 1_700_000_000_000)),
            ],
            vec![
                Ok(full_set(s1.clone(), vec![stale], Vec::new())),
                Ok(full_set(s1, vec![fresh], Vec::new())),
            ],
        );

        let sent = send_sticker_media(&rpc, plan)
            .await
            .expect("refreshes reference and retries once");
        assert_eq!(sent, (89, 1_700_000_000_000));
        let set_calls = rpc.get_set_calls.lock().unwrap().clone();
        assert_eq!(set_calls.len(), 2);
        assert!(matches!(
            &set_calls[0],
            tl::enums::InputStickerSet::ShortName(sn) if sn.short_name == "copper_pack"
        ));
        assert!(matches!(
            &set_calls[1],
            tl::enums::InputStickerSet::Id(id) if id.id == 10 && id.access_hash == 101
        ));
        let sent_media = rpc.sent_media.lock().unwrap();
        assert_eq!(sent_media.len(), 2);
        for media in sent_media.iter() {
            let tl::enums::InputMedia::Document(media_doc) = media else {
                panic!("expected InputMediaDocument");
            };
            let tl::enums::InputDocument::Document(doc) = &media_doc.id else {
                panic!("expected InputDocument::Document");
            };
            assert_eq!(doc.id, 1002);
        }
        let tl::enums::InputMedia::Document(second) = &sent_media[1] else {
            unreachable!();
        };
        let tl::enums::InputDocument::Document(second_doc) = &second.id else {
            unreachable!();
        };
        assert_eq!(second_doc.file_reference, vec![9, 9]);
    }

    #[tokio::test]
    async fn short_name_send_second_expiry_fails_without_looping() {
        let plan = choose_send(&OutgoingSticker {
            set_short_name: Some("copper_pack".to_string()),
            remote_id: Some("1002".to_string()),
            ..empty_outgoing()
        })
        .expect("BySetShortName plan");
        let s1 = set_summary(10, 101, "copper_pack", "Copper Pack", 77);
        let stale = sticker_doc(
            1002,
            2002,
            vec![2, 3],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let fresh = sticker_doc(
            1002,
            2002,
            vec![9, 9],
            "image/webp",
            "⭐",
            Some((10, 101)),
            false,
        );
        let rpc = FakeSendRpc::new(
            vec![
                Err(rpc_err(400, "FILE_REFERENCE_EXPIRED", None)),
                Err(rpc_err(400, "FILE_REFERENCE_EXPIRED", None)),
            ],
            vec![
                Ok(full_set(s1.clone(), vec![stale], Vec::new())),
                Ok(full_set(s1, vec![fresh], Vec::new())),
            ],
        );

        let err = send_sticker_media(&rpc, plan)
            .await
            .expect_err("second expiry must fail");
        assert!(matches!(err, ConnectorError::InvalidInput { .. }));
        assert_eq!(rpc.get_set_calls.lock().unwrap().len(), 2);
        assert_eq!(rpc.sent_media.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn upload_send_uploads_attachment_and_sends_sticker_document() {
        let plan = choose_send(&OutgoingSticker {
            file: Some(local_attachment("/tmp/saved.webp", Some("image/webp"))),
            emoji: Some("⭐".to_string()),
            width: Some(512),
            height: Some(512),
            ..empty_outgoing()
        })
        .expect("Upload plan");
        let rpc = FakeSendRpc::new(vec![Ok((91, 1_700_000_000_000))], Vec::new());

        let sent = send_sticker_media(&rpc, plan)
            .await
            .expect("upload send succeeds");
        assert_eq!(sent, (91, 1_700_000_000_000));
        assert_eq!(
            *rpc.uploaded_paths.lock().unwrap(),
            vec!["/tmp/saved.webp".to_string()]
        );
        let sent_media = rpc.sent_media.lock().unwrap();
        let tl::enums::InputMedia::UploadedDocument(doc) = &sent_media[0] else {
            panic!("expected InputMediaUploadedDocument");
        };
        assert_eq!(doc.mime_type, "image/webp");
        assert!(doc.attributes.iter().any(|attr| matches!(
            attr,
            tl::enums::DocumentAttribute::Sticker(s)
                if s.alt == "⭐" && matches!(s.stickerset, tl::enums::InputStickerSet::Empty)
        )));
        assert!(doc.attributes.iter().any(|attr| matches!(
            attr,
            tl::enums::DocumentAttribute::ImageSize(size) if size.w == 512 && size.h == 512
        )));
    }

    struct FakeLibraryRpc {
        all_fn: Box<
            dyn Fn(i64) -> Result<tl::enums::messages::AllStickers, InvocationError> + Send + Sync,
        >,
        set_fn: Box<
            dyn Fn(i64, usize) -> Result<tl::enums::messages::StickerSet, InvocationError>
                + Send
                + Sync,
        >,
        faved_fn: Box<
            dyn Fn(i64) -> Result<tl::enums::messages::FavedStickers, InvocationError>
                + Send
                + Sync,
        >,
        recent_fn: Box<
            dyn Fn(bool, i64) -> Result<tl::enums::messages::RecentStickers, InvocationError>
                + Send
                + Sync,
        >,
        set_calls: Mutex<Vec<i64>>,
    }

    impl FakeLibraryRpc {
        fn set_call_count(&self) -> usize {
            self.set_calls.lock().unwrap().len()
        }
    }

    impl StickerLibraryRpc for FakeLibraryRpc {
        async fn get_all_stickers(
            &self,
            hash: i64,
        ) -> Result<tl::enums::messages::AllStickers, StickerRpcError> {
            (self.all_fn)(hash).map_err(StickerRpcError::from)
        }

        async fn get_sticker_set(
            &self,
            stickerset: tl::enums::InputStickerSet,
            _hash: i32,
        ) -> Result<tl::enums::messages::StickerSet, StickerRpcError> {
            let id = match stickerset {
                tl::enums::InputStickerSet::Id(id) => id.id,
                other => panic!("unexpected stickerset input: {other:?}"),
            };
            let call_index = {
                let mut calls = self.set_calls.lock().unwrap();
                calls.push(id);
                calls.len()
            };
            (self.set_fn)(id, call_index).map_err(StickerRpcError::from)
        }

        async fn get_faved_stickers(
            &self,
            hash: i64,
        ) -> Result<tl::enums::messages::FavedStickers, StickerRpcError> {
            (self.faved_fn)(hash).map_err(StickerRpcError::from)
        }

        async fn get_recent_stickers(
            &self,
            attached: bool,
            hash: i64,
        ) -> Result<tl::enums::messages::RecentStickers, StickerRpcError> {
            (self.recent_fn)(attached, hash).map_err(StickerRpcError::from)
        }
    }

    #[test]
    fn stale_sync_completion_does_not_overwrite_newer_cache_or_wiped_account() {
        let stale = StickerLibraryCache {
            has_all: true,
            all_hash: 1,
            ..Default::default()
        };
        let newer = StickerLibraryCache {
            has_all: true,
            all_hash: 2,
            ..Default::default()
        };

        let mut slot = StickerCache::default();
        let (slow_generation, snapshot) = slot.begin_sync();
        assert_eq!(snapshot.all_hash, 0);
        let (fast_generation, _) = slot.begin_sync();
        assert!(slot.commit_sync(fast_generation, newer));
        // The slow sync finishes later and must not overwrite the newer snapshot.
        assert!(!slot.commit_sync(slow_generation, stale.clone()));
        assert_eq!(slot.library.all_hash, 2);

        // A sync in flight across logout or an account change cannot repopulate the cache.
        let (in_flight_generation, _) = slot.begin_sync();
        slot.invalidate();
        assert!(!slot.commit_sync(in_flight_generation, stale));
        assert_eq!(slot.library.all_hash, 0);
        assert!(!slot.library.has_all);
    }

    #[tokio::test]
    async fn sync_connection_drop_midway_leaves_cache_unmodified() {
        let summaries = vec![
            set_summary(1, 10, "s1", "Set 1", 11),
            set_summary(2, 20, "s2", "Set 2", 22),
            set_summary(3, 30, "s3", "Set 3", 33),
        ];
        let fail_second = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let fail_flag = std::sync::Arc::clone(&fail_second);
        let summaries_for_all = summaries.clone();
        let summaries_for_set = summaries.clone();

        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |hash| {
                if hash == 555 {
                    Ok(tl::enums::messages::AllStickers::NotModified)
                } else {
                    Ok(tl::enums::messages::AllStickers::Stickers(
                        tl::types::messages::AllStickers {
                            hash: 555,
                            sets: summaries_for_all.clone(),
                        },
                    ))
                }
            }),
            set_fn: Box::new(move |id, _call| {
                if id == 2 && fail_flag.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(InvocationError::Dropped("socket dropped"));
                }
                let summary = summaries_for_set[(id - 1) as usize].clone();
                let doc = sticker_doc(
                    id * 100,
                    id * 1000,
                    vec![id as u8],
                    "image/webp",
                    "⭐",
                    Some((id, id * 10)),
                    false,
                );
                Ok(full_set(summary, vec![doc], Vec::new()))
            }),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };

        let mut cache = StickerLibraryCache::default();
        let err = sync_sticker_library(&rpc, &cache)
            .await
            .expect_err("mid-sync drop must return error");
        assert!(matches!(err, ConnectorError::Network { .. }));
        assert_eq!(cache.all_hash, 0);
        assert!(cache.sets.is_empty());

        // Reconnect: next call fetches all 3 missing sets and commits the full cache.
        fail_second.store(false, std::sync::atomic::Ordering::SeqCst);
        rpc.set_calls.lock().unwrap().clear();
        let (lib, next_cache) = sync_sticker_library(&rpc, &cache)
            .await
            .expect("retry after reconnect succeeds");
        cache = next_cache;
        assert_eq!(lib.packs.len(), 3);
        assert_eq!(*rpc.set_calls.lock().unwrap(), vec![1, 2, 3]);
        assert_eq!(cache.all_hash, 555);
    }

    #[tokio::test]
    async fn sync_flood_wait_on_50th_set_returns_rate_limited_without_sleeping() {
        let summaries: Vec<_> = (1..=60)
            .map(|i| {
                set_summary(
                    i,
                    i * 10,
                    &format!("set_{i}"),
                    &format!("Set {i}"),
                    i as i32,
                )
            })
            .collect();
        let summaries_for_all = summaries.clone();
        let summaries_for_set = summaries.clone();

        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 600,
                        sets: summaries_for_all.clone(),
                    },
                ))
            }),
            set_fn: Box::new(move |id, call_index| {
                if call_index == 50 {
                    return Err(rpc_err(420, "FLOOD_WAIT", Some(42)));
                }
                let summary = summaries_for_set[(id - 1) as usize].clone();
                let doc = sticker_doc(
                    id * 100,
                    id * 1000,
                    vec![1],
                    "image/webp",
                    "⭐",
                    Some((id, id * 10)),
                    false,
                );
                Ok(full_set(summary, vec![doc], Vec::new()))
            }),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };

        let started = Instant::now();
        let err = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect_err("flood wait must fail immediately");
        assert_eq!(
            err,
            ConnectorError::RateLimited {
                retry_after_ms: 42_000
            }
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "connector must not sleep on FLOOD_WAIT (elapsed {:?})",
            started.elapsed()
        );
        assert_eq!(rpc.set_call_count(), 50);
    }

    #[tokio::test]
    async fn sync_rejects_mismatched_response_set_id_without_caching() {
        let summary = set_summary(1, 10, "s1", "Set 1", 11);
        let wrong_summary = set_summary(2, 20, "s2", "Set 2", 22);
        let doc = sticker_doc(
            100,
            1_000,
            vec![1],
            "image/webp",
            "⭐",
            Some((2, 20)),
            false,
        );
        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 400,
                        sets: vec![summary.clone()],
                    },
                ))
            }),
            set_fn: Box::new(move |_, _| {
                Ok(full_set(
                    wrong_summary.clone(),
                    vec![doc.clone()],
                    Vec::new(),
                ))
            }),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };

        let err = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect_err("mismatched set id must be rejected");
        assert!(
            matches!(err, ConnectorError::Protocol { .. }),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn sync_not_modified_refetches_uncached_and_stale_cached_sets() {
        let summary = set_summary(1, 10, "s1", "Set 1", 11);
        let full_summary = summary.clone();
        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 500,
                        sets: vec![summary.clone()],
                    },
                ))
            }),
            set_fn: Box::new(move |_, call| {
                if call == 1 {
                    return Ok(tl::enums::messages::StickerSet::NotModified);
                }
                let doc = sticker_doc(
                    100,
                    1_000,
                    vec![1],
                    "image/webp",
                    "⭐",
                    Some((1, 10)),
                    false,
                );
                Ok(full_set(full_summary.clone(), vec![doc], Vec::new()))
            }),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };

        let (lib, mut cache) = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect("refetch after NotModified succeeds");
        assert_eq!(rpc.set_call_count(), 2);
        assert_eq!(lib.packs.len(), 1);
        assert_eq!(lib.packs[0].remote_set_id.as_deref(), Some("1"));
        assert_eq!(cache.sets.len(), 1);

        // A cached set whose hash differs from the summary (so the equality fast path already
        // failed) must also refetch on NotModified rather than freeze the stale cached pack.
        cache.sets.get_mut(&1).unwrap().hash = 10;
        rpc.set_calls.lock().unwrap().clear();
        let (lib2, cache2) = sync_sticker_library(&rpc, &cache)
            .await
            .expect("stale cached set refetches after NotModified");
        assert_eq!(rpc.set_call_count(), 2);
        assert_eq!(lib2.packs.len(), 1);
        assert_eq!(cache2.sets.get(&1).unwrap().hash, 11);
    }

    #[tokio::test]
    async fn sync_rejects_double_not_modified_for_uncached_and_stale_cached_set() {
        let summary = set_summary(1, 10, "s1", "Set 1", 11);
        let doc = sticker_doc(
            100,
            1_000,
            vec![1],
            "image/webp",
            "⭐",
            Some((1, 10)),
            false,
        );
        let full = full_set(summary.clone(), vec![doc], Vec::new());
        let (_id, _hash, pack) = map_sticker_set_pack(&full).expect("valid pack");
        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 600,
                        sets: vec![summary.clone()],
                    },
                ))
            }),
            set_fn: Box::new(|_, _| Ok(tl::enums::messages::StickerSet::NotModified)),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };

        let err = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect_err("double NotModified for an uncached set must be rejected");
        assert!(
            matches!(err, ConnectorError::Protocol { .. }),
            "got {err:?}"
        );
        assert_eq!(rpc.set_call_count(), 2);

        rpc.set_calls.lock().unwrap().clear();
        let mut cached = StickerLibraryCache {
            has_all: true,
            all_hash: 500,
            ..Default::default()
        };
        cached.sets.insert(1, CachedStickerSet { hash: 10, pack });
        let err = sync_sticker_library(&rpc, &cached)
            .await
            .expect_err("double NotModified for a stale cached set must be rejected");
        assert!(
            matches!(err, ConnectorError::Protocol { .. }),
            "got {err:?}"
        );
        assert_eq!(rpc.set_call_count(), 2);
    }

    #[tokio::test]
    async fn sync_skips_removed_set_stickerset_invalid() {
        let summaries = vec![
            set_summary(1, 10, "s1", "Set 1", 11),
            set_summary(2, 20, "removed", "Removed Set", 22),
            set_summary(3, 30, "s3", "Set 3", 33),
        ];
        let summaries_for_all = summaries.clone();
        let summaries_for_set = summaries.clone();

        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 300,
                        sets: summaries_for_all.clone(),
                    },
                ))
            }),
            set_fn: Box::new(move |id, _| {
                if id == 2 {
                    return Err(rpc_err(400, "STICKERSET_INVALID", None));
                }
                let summary = summaries_for_set[(id - 1) as usize].clone();
                let doc = sticker_doc(
                    id * 100,
                    id * 1000,
                    vec![1],
                    "image/webp",
                    "⭐",
                    Some((id, id * 10)),
                    false,
                );
                Ok(full_set(summary, vec![doc], Vec::new()))
            }),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|_, _| Ok(tl::enums::messages::RecentStickers::NotModified)),
            set_calls: Mutex::new(Vec::new()),
        };

        let (lib, _) = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect("removed set is skipped");
        let ids: Vec<_> = lib
            .packs
            .iter()
            .filter_map(|p| p.remote_set_id.as_deref())
            .collect();
        assert_eq!(ids, vec!["1", "3"]);
    }

    #[tokio::test]
    async fn sync_skips_deleted_and_non_sticker_docs_in_favourites_and_recents() {
        let valid = sticker_doc(100, 1, vec![1], "image/webp", "⭐", Some((1, 1)), false);
        let deleted = tl::enums::Document::Empty(tl::types::DocumentEmpty { id: 101 });
        let plain_file = tl::enums::Document::Document(tl::types::Document {
            id: 102,
            access_hash: 2,
            file_reference: vec![2],
            date: 1_700_000_000,
            mime_type: "application/pdf".to_string(),
            size: 1000,
            thumbs: None,
            video_thumbs: None,
            dc_id: 2,
            attributes: vec![tl::enums::DocumentAttribute::Filename(
                tl::types::DocumentAttributeFilename {
                    file_name: "notes.pdf".to_string(),
                },
            )],
        });
        let custom_emoji = tl::enums::Document::Document(tl::types::Document {
            id: 103,
            access_hash: 3,
            file_reference: vec![3],
            date: 1_700_000_000,
            mime_type: "application/x-tgsticker".to_string(),
            size: 1000,
            thumbs: None,
            video_thumbs: None,
            dc_id: 2,
            attributes: vec![tl::enums::DocumentAttribute::CustomEmoji(
                tl::types::DocumentAttributeCustomEmoji {
                    free: true,
                    text_color: false,
                    alt: "😀".to_string(),
                    stickerset: tl::enums::InputStickerSet::Empty,
                },
            )],
        });
        let mask_sticker = tl::enums::Document::Document(tl::types::Document {
            id: 104,
            access_hash: 4,
            file_reference: vec![4],
            date: 1_700_000_000,
            mime_type: "image/webp".to_string(),
            size: 1000,
            thumbs: None,
            video_thumbs: None,
            dc_id: 2,
            attributes: vec![tl::enums::DocumentAttribute::Sticker(
                tl::types::DocumentAttributeSticker {
                    mask: true,
                    alt: "🎭".to_string(),
                    stickerset: tl::enums::InputStickerSet::Empty,
                    mask_coords: None,
                },
            )],
        });

        let faved =
            tl::enums::messages::FavedStickers::Stickers(tl::types::messages::FavedStickers {
                hash: 10,
                packs: Vec::new(),
                stickers: vec![
                    deleted.clone(),
                    plain_file.clone(),
                    custom_emoji.clone(),
                    mask_sticker.clone(),
                    valid.clone(),
                ],
            });
        let recent =
            tl::enums::messages::RecentStickers::Stickers(tl::types::messages::RecentStickers {
                hash: 20,
                packs: Vec::new(),
                stickers: vec![deleted, plain_file, custom_emoji, mask_sticker, valid],
                dates: vec![1, 2, 3, 4, 5],
            });
        let rpc = FakeLibraryRpc {
            all_fn: Box::new(|_| {
                Ok(tl::enums::messages::AllStickers::Stickers(
                    tl::types::messages::AllStickers {
                        hash: 1,
                        sets: Vec::new(),
                    },
                ))
            }),
            set_fn: Box::new(|_, _| panic!("no sets to fetch")),
            faved_fn: Box::new(move |_| Ok(faved.clone())),
            recent_fn: Box::new(move |_, _| Ok(recent.clone())),
            set_calls: Mutex::new(Vec::new()),
        };
        let (lib, _) = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect("favourites/recent sync succeeds");

        assert_eq!(lib.packs.len(), 2);
        assert_eq!(lib.packs[0].kind, RemotePackKind::Favourites);
        assert_eq!(lib.packs[0].stickers.len(), 1);
        assert_eq!(lib.packs[0].stickers[0].remote_id, "100");
        assert_eq!(lib.packs[1].kind, RemotePackKind::Recent);
        assert_eq!(lib.packs[1].stickers.len(), 1);
        assert_eq!(lib.packs[1].stickers[0].remote_id, "100");
    }

    #[tokio::test]
    async fn sync_200_sets_by_120_stickers_is_fast_and_repeat_refetches_nothing() {
        const SETS: usize = 200;
        const STICKERS_PER_SET: usize = 120;

        let mut summaries = Vec::with_capacity(SETS);
        let mut full_sets = HashMap::with_capacity(SETS);
        for s in 1..=SETS as i64 {
            let summary = set_summary(
                s,
                s * 10,
                &format!("pack_{s}"),
                &format!("Pack {s}"),
                s as i32,
            );
            let mut docs = Vec::with_capacity(STICKERS_PER_SET);
            for k in 1..=STICKERS_PER_SET as i64 {
                docs.push(sticker_doc(
                    s * 1_000 + k,
                    s * 10_000 + k,
                    vec![1, 2, 3],
                    "image/webp",
                    "⭐",
                    Some((s, s * 10)),
                    false,
                ));
            }
            full_sets.insert(s, full_set(summary.clone(), docs, Vec::new()));
            summaries.push(summary);
        }

        let summaries_for_all = summaries.clone();
        let mode = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let mode_all = std::sync::Arc::clone(&mode);

        let rpc = FakeLibraryRpc {
            all_fn: Box::new(move |hash| {
                match mode_all.load(std::sync::atomic::Ordering::SeqCst) {
                    0 => Ok(tl::enums::messages::AllStickers::Stickers(
                        tl::types::messages::AllStickers {
                            hash: 200_120,
                            sets: summaries_for_all.clone(),
                        },
                    )),
                    1 => {
                        assert_eq!(hash, 200_120);
                        Ok(tl::enums::messages::AllStickers::NotModified)
                    }
                    2 => Ok(tl::enums::messages::AllStickers::Stickers(
                        tl::types::messages::AllStickers {
                            hash: 200_121,
                            sets: summaries_for_all.clone(),
                        },
                    )),
                    _ => {
                        let mut changed = summaries_for_all.clone();
                        let tl::enums::StickerSet::Set(set42) = &mut changed[41];
                        set42.hash += 1;
                        Ok(tl::enums::messages::AllStickers::Stickers(
                            tl::types::messages::AllStickers {
                                hash: 200_122,
                                sets: changed,
                            },
                        ))
                    }
                }
            }),
            set_fn: Box::new(move |id, _| Ok(full_sets.get(&id).unwrap().clone())),
            faved_fn: Box::new(|_| Ok(tl::enums::messages::FavedStickers::NotModified)),
            recent_fn: Box::new(|attached, _| {
                assert!(!attached, "getRecentStickers must pass attached: false");
                Ok(tl::enums::messages::RecentStickers::NotModified)
            }),
            set_calls: Mutex::new(Vec::new()),
        };

        let started = Instant::now();
        let (lib, cache) = sync_sticker_library(&rpc, &StickerLibraryCache::default())
            .await
            .expect("200x120 sync succeeds");
        let elapsed = started.elapsed();
        assert_eq!(lib.packs.len(), SETS);
        assert_eq!(
            lib.packs.iter().map(|p| p.stickers.len()).sum::<usize>(),
            SETS * STICKERS_PER_SET
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "200x120 mapping took {elapsed:?} (limit 1s)"
        );
        assert_eq!(rpc.set_call_count(), SETS);

        // Repeat call with NotModified refetches 0 sets.
        rpc.set_calls.lock().unwrap().clear();
        mode.store(1, std::sync::atomic::Ordering::SeqCst);
        let (lib2, cache2) = sync_sticker_library(&rpc, &cache)
            .await
            .expect("NotModified repeat succeeds");
        assert_eq!(rpc.set_call_count(), 0);
        assert_eq!(lib2.packs.len(), SETS);

        // Repeat call with AllStickers::Stickers carrying unchanged per-set hashes also refetches 0 sets.
        mode.store(2, std::sync::atomic::Ordering::SeqCst);
        let (lib3, cache3) = sync_sticker_library(&rpc, &cache2)
            .await
            .expect("unchanged hashes repeat succeeds");
        assert_eq!(rpc.set_call_count(), 0);
        assert_eq!(lib3.packs.len(), SETS);

        // When only set #42's hash changes, only set #42 is refetched.
        mode.store(3, std::sync::atomic::Ordering::SeqCst);
        let (lib4, _) = sync_sticker_library(&rpc, &cache3)
            .await
            .expect("single-set change succeeds");
        assert_eq!(*rpc.set_calls.lock().unwrap(), vec![42]);
        assert_eq!(lib4.packs.len(), SETS);
    }
}
