//! Pure conversions from grammers/TL values to connector contract values.
//!
//! Nothing here touches the network, the clock or the session: every function takes TL data (or a
//! string) and returns contract data, which is what the unit tests in this module drive. The
//! connector and the update pump call into it.
//!
//! Remote ids use a one-letter type prefix so an id can never be confused with another peer’s:
//! `u123` is user 123, `c456` is small group 456, `ch789` is channel or supergroup 789. The same
//! spelling is stable across sessions, because it only carries ids Telegram assigned.

use std::time::Duration;

use alloy_connector::{
    ChatKind, CodeChannel, ConnectorError, MediaRef, MessageKind, RemoteChat, RemoteMessage,
    RemoteUser,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use grammers_client::media::Downloadable;
use grammers_client::peer::Peer;
use grammers_session::types::{PeerAuth, PeerId, PeerRef};
use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};

/// Which kind of peer an id refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PeerKindTag {
    /// A user account.
    User,
    /// A small group chat.
    Chat,
    /// A broadcast channel, supergroup or megagroup.
    Channel,
}

impl PeerKindTag {
    /// The prefix used in remote ids.
    const fn prefix(self) -> &'static str {
        match self {
            Self::User => "u",
            Self::Chat => "c",
            Self::Channel => "ch",
        }
    }
}

/// Builds the stable remote id for a peer.
pub(crate) fn encode_peer(kind: PeerKindTag, bare_id: i64) -> String {
    format!("{}{bare_id}", kind.prefix())
}

/// Parses a remote id back into a peer kind and bare id.
///
/// Returns `None` for anything that is not exactly `<prefix><positive number>` with an id inside
/// Telegram’s range for that kind, which is how garbage ids are rejected instead of being turned
/// into a plausible-looking peer.
pub(crate) fn decode_peer(id: &str) -> Option<(PeerKindTag, i64)> {
    let (kind, digits) = if let Some(rest) = id.strip_prefix(PeerKindTag::Channel.prefix()) {
        (PeerKindTag::Channel, rest)
    } else if let Some(rest) = id.strip_prefix(PeerKindTag::Chat.prefix()) {
        (PeerKindTag::Chat, rest)
    } else {
        let rest = id.strip_prefix(PeerKindTag::User.prefix())?;
        (PeerKindTag::User, rest)
    };
    let bare_id = digits.parse::<i64>().ok()?;
    peer_id(kind, bare_id)?;
    Some((kind, bare_id))
}

/// The topic every forum message without a topic header belongs to: Telegram’s General topic.
pub(crate) const GENERAL_TOPIC_ID: i32 = 1;

/// The remote id of a forum topic: the forum’s id plus `/t<topic id>`.
///
/// The General topic of a forum is topic `1`, so it has the id `<forum>/t1`.
pub(crate) fn encode_topic(forum_remote_id: &str, topic_id: i32) -> String {
    format!("{forum_remote_id}/t{topic_id}")
}

/// Splits a remote chat id into its peer part and the topic id, when it names a topic.
///
/// `ch123/t45` becomes `("ch123", Some(45))`; a plain id is returned unchanged with `None`. The peer
/// part must still pass [`decode_peer`]; a topic suffix that is not a positive number is rejected.
pub(crate) fn split_topic(id: &str) -> Option<(&str, Option<i32>)> {
    let Some((peer, suffix)) = id.split_once("/t") else {
        decode_peer(id)?;
        return Some((id, None));
    };
    decode_peer(peer)?;
    let topic = suffix.parse::<i32>().ok().filter(|topic| *topic > 0)?;
    Some((peer, Some(topic)))
}

/// The chat id a message is filed under: the topic when it names one, otherwise the forum itself.
pub(crate) fn topic_chat_id(forum_remote_id: &str, topic: Option<i32>) -> String {
    match topic {
        Some(topic) => encode_topic(forum_remote_id, topic),
        None => forum_remote_id.to_string(),
    }
}

/// The peer a media pointer must name: a topic's media lives on its forum, and Telegram's file
/// and message calls take channel-wide ids, so the topic suffix is dropped.
pub(crate) fn media_peer_chat(chat_id: &str) -> &str {
    match split_topic(chat_id) {
        Some((forum, Some(_))) => forum,
        _ => chat_id,
    }
}

/// The grammers identity for a peer, or `None` when the id is outside the range Telegram uses for
/// that kind.
pub(crate) fn peer_id(kind: PeerKindTag, bare_id: i64) -> Option<PeerId> {
    match kind {
        PeerKindTag::User => PeerId::user(bare_id),
        PeerKindTag::Chat => PeerId::chat(bare_id),
        PeerKindTag::Channel => PeerId::channel(bare_id),
    }
}

/// A resolvable reference for a remote id plus the access hash cached with it.
pub(crate) fn peer_ref(id: &str, auth: i64) -> Option<PeerRef> {
    let (kind, bare_id) = decode_peer(id)?;
    Some(PeerRef {
        id: peer_id(kind, bare_id)?,
        auth: PeerAuth::from_hash(auth),
    })
}

/// The connector id of a TL peer.
pub(crate) fn tl_peer(peer: &tl::enums::Peer) -> Option<(PeerKindTag, i64)> {
    match peer {
        tl::enums::Peer::User(user) => Some((PeerKindTag::User, user.user_id)),
        tl::enums::Peer::Chat(chat) => Some((PeerKindTag::Chat, chat.chat_id)),
        tl::enums::Peer::Channel(channel) => Some((PeerKindTag::Channel, channel.channel_id)),
    }
}

/// The peer kind grammers reports, in the connector’s spelling.
pub(crate) fn tag_of(peer: PeerRef) -> Option<(PeerKindTag, i64)> {
    let bare_id = peer.id.bare_id()?;
    let kind = match peer.id.kind() {
        grammers_session::types::PeerKind::User => PeerKindTag::User,
        grammers_session::types::PeerKind::Chat => PeerKindTag::Chat,
        grammers_session::types::PeerKind::Channel => PeerKindTag::Channel,
    };
    Some((kind, bare_id))
}

/// Epoch seconds as the `i64` milliseconds the contract uses.
pub(crate) fn seconds_to_ms(seconds: i32) -> i64 {
    i64::from(seconds) * 1_000
}

/// Current time in milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

/// Parses a `RemoteMessage::remote_msg_id`.
pub(crate) fn parse_msg_id(id: &str) -> Result<i32, ConnectorError> {
    id.parse::<i32>().map_err(|_| ConnectorError::InvalidInput {
        message: format!("invalid message id: {id}"),
    })
}

/// The chat a TL message belongs to, as a peer: a forum’s own id, not one of its topics.
pub(crate) fn message_chat(raw: &tl::enums::Message) -> Option<String> {
    let peer = match raw {
        tl::enums::Message::Empty(message) => message.peer_id.as_ref()?,
        tl::enums::Message::Message(message) => &message.peer_id,
        tl::enums::Message::Service(message) => &message.peer_id,
    };
    let (kind, bare_id) = tl_peer(peer)?;
    Some(encode_peer(kind, bare_id))
}

/// The chat a TL message belongs to, filing a message of a known forum under its topic.
///
/// `is_forum` says whether the message’s channel is a forum; only then does its reply header name
/// a topic. Everything else is filed under its peer, exactly as [`message_chat`] does.
pub(crate) fn message_chat_in(raw: &tl::enums::Message, is_forum: bool) -> Option<String> {
    let forum = message_chat(raw)?;
    if !is_forum {
        return Some(forum);
    }
    Some(topic_chat_id(&forum, Some(message_topic(raw))))
}

/// The topic a message of a forum belongs to.
///
/// A message whose reply header carries `forum_topic` belongs to the topic named by
/// `reply_to_top_id`, or by `reply_to_msg_id` when there is no top id (the topic root itself). A
/// message with no topic header is in the General topic, which is topic `1`.
pub(crate) fn message_topic(raw: &tl::enums::Message) -> i32 {
    let header = match raw {
        tl::enums::Message::Message(message) => message.reply_to.as_ref(),
        tl::enums::Message::Service(message) => message.reply_to.as_ref(),
        tl::enums::Message::Empty(_) => None,
    };
    match header {
        Some(tl::enums::MessageReplyHeader::Header(header)) if header.forum_topic => header
            .reply_to_top_id
            .or(header.reply_to_msg_id)
            .unwrap_or(GENERAL_TOPIC_ID),
        _ => GENERAL_TOPIC_ID,
    }
}

/// The id of a TL message, whichever constructor it uses.
pub(crate) fn message_id(raw: &tl::enums::Message) -> i32 {
    raw.id()
}

/// The date of a TL message, in seconds, whichever constructor it uses.
pub(crate) fn raw_date(raw: &tl::enums::Message) -> Option<i32> {
    match raw {
        tl::enums::Message::Empty(_) => None,
        tl::enums::Message::Message(message) => Some(message.date),
        tl::enums::Message::Service(message) => Some(message.date),
    }
}

pub(crate) fn user_handle(user: &tl::types::User) -> Option<&str> {
    user.username
        .as_deref()
        .filter(|name| !name.is_empty())
        .or_else(|| {
            user.usernames
                .as_ref()?
                .iter()
                .find_map(|tl::enums::Username::Username(name)| {
                    (name.active && !name.username.is_empty()).then_some(name.username.as_str())
                })
        })
}

/// Display name of a TL user: first plus last name, falling back to the username.
fn user_full_name(user: &tl::types::User) -> String {
    let first = user.first_name.as_deref().unwrap_or_default();
    let last = user.last_name.as_deref().unwrap_or_default();
    let full = format!("{first} {last}");
    let full = full.trim();
    if !full.is_empty() {
        return full.to_string();
    }
    match user_handle(user) {
        Some(username) => format!("@{username}"),
        None => "Telegram account".to_string(),
    }
}

/// Converts a TL message into a contract message.
///
/// `self_id` is this account’s bare user id, used to attribute outgoing messages in direct chats
/// that omit `from_id`. `txn_id` is set only for the echo of a local send.
pub(crate) fn message_from_raw(
    raw: &tl::enums::Message,
    chat_id: &str,
    self_id: Option<i64>,
    txn_id: Option<String>,
) -> Option<RemoteMessage> {
    match raw {
        tl::enums::Message::Empty(_) => None,
        tl::enums::Message::Message(message) => {
            Some(chat_message(message, chat_id, self_id, txn_id))
        }
        tl::enums::Message::Service(message) => Some(service_message(message, chat_id, self_id)),
    }
}

/// The plain body and the HTML body of a TL text plus its entities.
pub(crate) fn text_and_formatted(
    text: &str,
    entities: Option<&[tl::enums::MessageEntity]>,
) -> (Option<String>, Option<String>) {
    let body = if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    };
    let formatted = match entities {
        Some(entities) if !entities.is_empty() => Some(
            grammers_client::parsers::generate_html_message(text, entities),
        ),
        _ => None,
    };
    (body, formatted)
}

fn chat_message(
    message: &tl::types::Message,
    chat_id: &str,
    self_id: Option<i64>,
    txn_id: Option<String>,
) -> RemoteMessage {
    let (mut body, formatted) = text_and_formatted(&message.message, message.entities.as_deref());
    let mut kind = MessageKind::Text;
    let mut media = None;

    if let Some(raw_media) = &message.media
        && let tl::enums::MessageMedia::Geo(geo) = raw_media
        && let tl::enums::GeoPoint::Point(point) = &geo.geo
    {
        kind = MessageKind::Location;
        body = Some(format!("geo:{},{}", point.lat, point.long));
    } else if let Some(raw_media) = &message.media
        && let Some((classified, reference)) = classify_media(raw_media, chat_id, message.id)
    {
        kind = classified;
        media = Some(reference);
    }

    RemoteMessage {
        remote_chat_id: chat_id.to_string(),
        remote_msg_id: message.id.to_string(),
        txn_id,
        sender_remote_id: sender_of(
            message.from_id.as_ref(),
            &message.peer_id,
            message.out,
            self_id,
            chat_id,
        ),
        sender: None,
        is_own: message.out,
        sent_at: seconds_to_ms(message.date),
        edited_at: message.edit_date.map(seconds_to_ms),
        kind,
        body,
        formatted,
        reply_to_remote_msg_id: reply_id_of(message.reply_to.as_ref()),
        media,
        pinned: message.pinned,
    }
}

fn service_message(
    message: &tl::types::MessageService,
    chat_id: &str,
    self_id: Option<i64>,
) -> RemoteMessage {
    RemoteMessage {
        remote_chat_id: chat_id.to_string(),
        remote_msg_id: message.id.to_string(),
        txn_id: None,
        sender_remote_id: sender_of(
            message.from_id.as_ref(),
            &message.peer_id,
            message.out,
            self_id,
            chat_id,
        ),
        sender: None,
        is_own: message.out,
        sent_at: seconds_to_ms(message.date),
        edited_at: None,
        kind: MessageKind::System,
        body: Some(service_body(&message.action)),
        formatted: None,
        reply_to_remote_msg_id: reply_id_of(message.reply_to.as_ref()),
        media: None,
        // A service message is never pinned; `messageService` carries no pinned flag.
        pinned: false,
    }
}

/// Who sent a message.
///
/// Direct chats omit `from_id` since layer 119, so the peer is the sender there; for an outgoing
/// message without `from_id` it is this account. Anything unattributable falls back to the chat id,
/// which keeps the field non-empty for the host’s sender index.
fn sender_of(
    from_id: Option<&tl::enums::Peer>,
    peer_id: &tl::enums::Peer,
    out: bool,
    self_id: Option<i64>,
    chat_id: &str,
) -> String {
    if let Some((kind, bare_id)) = from_id.and_then(tl_peer) {
        return encode_peer(kind, bare_id);
    }
    if let Some((kind, bare_id)) = tl_peer(peer_id)
        && kind == PeerKindTag::User
    {
        return if out {
            self_id.map_or_else(
                || encode_peer(kind, bare_id),
                |id| encode_peer(PeerKindTag::User, id),
            )
        } else {
            encode_peer(kind, bare_id)
        };
    }
    chat_id.to_string()
}

fn reply_id_of(header: Option<&tl::enums::MessageReplyHeader>) -> Option<String> {
    let tl::enums::MessageReplyHeader::Header(header) = header? else {
        return None;
    };
    // In a forum, `reply_to_msg_id` without `reply_to_top_id` names the topic root, not a quoted
    // message: a topic’s own messages are not replies to its root.
    if header.forum_topic && header.reply_to_top_id.is_none() {
        return None;
    }
    header.reply_to_msg_id.map(|id| id.to_string())
}

/// Classifies attached media and builds its opaque pointer.
fn classify_media(
    media: &tl::enums::MessageMedia,
    chat_id: &str,
    msg_id: i32,
) -> Option<(MessageKind, MediaRef)> {
    if let tl::enums::MessageMedia::Photo(photo) = media {
        return photo_ref(photo, chat_id, msg_id).map(|reference| (MessageKind::Image, reference));
    }
    if let tl::enums::MessageMedia::Document(document) = media {
        return document_ref(document, chat_id, msg_id);
    }
    None
}

/// The largest downloadable rendition of a photo, as `(type, width, height, bytes)`.
fn largest_photo_size(
    sizes: &[tl::enums::PhotoSize],
) -> (String, Option<u32>, Option<u32>, Option<usize>) {
    let mut best: Option<(String, i32, i32, i64)> = None;
    for size in sizes {
        let candidate = match size {
            tl::enums::PhotoSize::Size(size) => {
                Some((size.r#type.clone(), size.w, size.h, i64::from(size.size)))
            }
            tl::enums::PhotoSize::Progressive(size) => size
                .sizes
                .last()
                .map(|bytes| (size.r#type.clone(), size.w, size.h, i64::from(*bytes))),
            _ => None,
        };
        if let Some(candidate) = candidate
            && best.as_ref().is_none_or(|current| candidate.3 > current.3)
        {
            best = Some(candidate);
        }
    }
    match best {
        Some((thumb, width, height, bytes)) => (
            thumb,
            u32::try_from(width).ok(),
            u32::try_from(height).ok(),
            usize::try_from(bytes).ok(),
        ),
        // Telegram always ships at least a stripped preview; `w` is the type official clients fall
        // back to when no downloadable rendition is listed.
        None => ("w".to_string(), None, None, None),
    }
}

/// The smallest downloadable rendition of a photo, as `(type, bytes)`, when one is strictly
/// smaller than the full-size rendition.
///
/// Telegram embeds the smallest sizes as `PhotoStrippedSize`/`PhotoCachedSize` bytes inside the
/// message: those are previews, not fetchable, so only listed renditions count. A photo whose
/// list holds a single downloadable size has no smaller rendition and no thumbnail.
fn thumbnail_photo_size(
    sizes: &[tl::enums::PhotoSize],
    full_bytes: Option<usize>,
) -> Option<(String, usize)> {
    let mut best: Option<(String, i64)> = None;
    for size in sizes {
        let candidate = match size {
            tl::enums::PhotoSize::Size(size) => Some((size.r#type.clone(), i64::from(size.size))),
            tl::enums::PhotoSize::Progressive(size) => size
                .sizes
                .last()
                .map(|bytes| (size.r#type.clone(), i64::from(*bytes))),
            _ => None,
        };
        if let Some(candidate) = candidate
            && candidate.1 > 0
            && best.as_ref().is_none_or(|current| candidate.1 < current.1)
        {
            best = Some(candidate);
        }
    }
    let (thumb, bytes) = best?;
    let bytes = usize::try_from(bytes).ok()?;
    (full_bytes.is_none_or(|full| bytes < full)).then_some((thumb, bytes))
}

fn thumbnail_ref(
    pointer: &MediaPointer,
    sizes: &[tl::enums::PhotoSize],
    full_bytes: Option<usize>,
) -> Option<Box<MediaRef>> {
    let (thumb, bytes) = thumbnail_photo_size(sizes, full_bytes)?;
    // Empty thumb_size requests the original document.
    if thumb.is_empty() {
        return None;
    }
    let preview = MediaPointer {
        thumb,
        size: Some(bytes as u64),
        ..pointer.clone()
    };
    // PhotoSize has no MIME field. Telegram uses WebP for sticker previews.
    let (mime, file_name) = match pointer.kind {
        PointerKind::Photo => ("image/jpeg", format!("photo-{}-thumb.jpg", pointer.id)),
        PointerKind::Document | PointerKind::Sticker => {
            ("image/webp", format!("sticker-{}-thumb.webp", pointer.id))
        }
        PointerKind::Avatar => return None,
    };
    Some(Box::new(MediaRef {
        catalogue_sticker_id: None,
        remote_ref: encode_pointer(&preview),
        mime: mime.to_string(),
        size_bytes: preview.size,
        width: None,
        height: None,
        duration_ms: None,
        file_name: Some(file_name),
        thumbnail: None,
    }))
}

fn photo_ref(media: &tl::types::MessageMediaPhoto, chat_id: &str, msg_id: i32) -> Option<MediaRef> {
    let tl::enums::Photo::Photo(photo) = media.photo.as_ref()? else {
        return None;
    };
    let (thumb, width, height, size) = largest_photo_size(&photo.sizes);
    let pointer = MediaPointer {
        kind: PointerKind::Photo,
        chat: media_peer_chat(chat_id).to_string(),
        msg: msg_id,
        id: photo.id,
        access_hash: photo.access_hash,
        file_reference: BASE64.encode(&photo.file_reference),
        dc_id: Some(photo.dc_id),
        thumb,
        size: size.map(|bytes| bytes as u64),
        set: None,
    };
    let thumbnail = thumbnail_ref(&pointer, &photo.sizes, size);
    Some(MediaRef {
        catalogue_sticker_id: None,
        remote_ref: encode_pointer(&pointer),
        mime: "image/jpeg".to_string(),
        size_bytes: size.map(|bytes| bytes as u64),
        width,
        height,
        duration_ms: None,
        file_name: Some(format!("photo-{}.jpg", photo.id)),
        thumbnail,
    })
}

/// Metadata extracted once from a Telegram document's attributes and fields.
pub(crate) struct DocumentMeta {
    pub is_sticker: bool,
    pub is_mask: bool,
    pub sticker_alt: Option<String>,
    pub sticker_set: Option<StickerSetPointer>,
    pub is_audio: bool,
    pub is_voice: bool,
    pub is_video: bool,
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub file_name: Option<String>,
    pub mime: String,
    pub size: Option<u64>,
}

/// Scans a Telegram document once for the attributes shared by received messages and pack stickers.
pub(crate) fn scan_document(document: &tl::types::Document) -> DocumentMeta {
    let mut is_sticker = false;
    let mut is_mask = false;
    let mut sticker_alt = None;
    let mut sticker_set = None;
    let mut is_audio = false;
    let mut is_voice = false;
    let mut is_video = false;
    let mut duration_ms = None;
    let mut width = None;
    let mut height = None;
    let mut file_name = None;

    for attribute in &document.attributes {
        match attribute {
            tl::enums::DocumentAttribute::Sticker(attribute) => {
                is_sticker = true;
                is_mask = attribute.mask;
                sticker_alt = Some(attribute.alt.clone());
                if let tl::enums::InputStickerSet::Id(set) = &attribute.stickerset {
                    sticker_set = Some(StickerSetPointer {
                        id: set.id,
                        access_hash: set.access_hash,
                    });
                }
            }
            tl::enums::DocumentAttribute::Audio(attribute) => {
                is_audio = true;
                is_voice = is_voice || attribute.voice;
                duration_ms = u64::try_from(attribute.duration)
                    .ok()
                    .map(|seconds| seconds * 1_000);
            }
            tl::enums::DocumentAttribute::Video(attribute) => {
                is_video = true;
                if attribute.duration > 0.0 {
                    duration_ms = Some((attribute.duration * 1_000.0).round() as u64);
                }
                width = u32::try_from(attribute.w).ok();
                height = u32::try_from(attribute.h).ok();
            }
            tl::enums::DocumentAttribute::ImageSize(attribute) => {
                width = u32::try_from(attribute.w).ok();
                height = u32::try_from(attribute.h).ok();
            }
            tl::enums::DocumentAttribute::Filename(attribute) => {
                file_name = Some(attribute.file_name.clone());
            }
            _ => {}
        }
    }

    let mime = if document.mime_type.is_empty() {
        "application/octet-stream".to_string()
    } else {
        document.mime_type.clone()
    };
    let size = u64::try_from(document.size).ok();

    DocumentMeta {
        is_sticker,
        is_mask,
        sticker_alt,
        sticker_set,
        is_audio,
        is_voice,
        is_video,
        duration_ms,
        width,
        height,
        file_name,
        mime,
        size,
    }
}

/// Builds a [`MediaRef`] from a scanned Telegram document and its encoded pointer.
pub(crate) fn document_media_ref(
    document: &tl::types::Document,
    meta: &DocumentMeta,
    pointer: &MediaPointer,
    include_thumbnail: bool,
) -> MediaRef {
    MediaRef {
        catalogue_sticker_id: None,
        remote_ref: encode_pointer(pointer),
        file_name: meta.file_name.clone(),
        mime: meta.mime.clone(),
        size_bytes: meta.size,
        width: meta.width,
        height: meta.height,
        duration_ms: meta.duration_ms,
        // A sticker preview can be larger than the compressed animation.
        thumbnail: if include_thumbnail {
            document
                .thumbs
                .as_deref()
                .and_then(|sizes| thumbnail_ref(pointer, sizes, None))
        } else {
            None
        },
    }
}

/// Builds a message-less [`MediaPointer`] for a sticker inside a Telegram pack, favourites, or
/// recents list.
pub(crate) fn pack_sticker_pointer(
    document: &tl::types::Document,
    meta: &DocumentMeta,
    fallback_set: Option<StickerSetPointer>,
) -> MediaPointer {
    MediaPointer {
        kind: PointerKind::Sticker,
        chat: String::new(),
        msg: 0,
        id: document.id,
        access_hash: document.access_hash,
        file_reference: BASE64.encode(&document.file_reference),
        dc_id: Some(document.dc_id),
        thumb: String::new(),
        size: meta.size,
        set: meta.sticker_set.or(fallback_set),
    }
}

fn document_ref(
    media: &tl::types::MessageMediaDocument,
    chat_id: &str,
    msg_id: i32,
) -> Option<(MessageKind, MediaRef)> {
    let tl::enums::Document::Document(document) = media.document.as_ref()? else {
        return None;
    };

    let meta = scan_document(document);
    let voice = media.voice || meta.is_voice;
    let video = media.video || meta.is_video;

    let kind = if meta.is_sticker {
        MessageKind::Sticker
    } else if voice {
        MessageKind::Voice
    } else if video || meta.mime.starts_with("video/") {
        MessageKind::Video
    } else if meta.is_audio || meta.mime.starts_with("audio/") {
        MessageKind::Audio
    } else {
        MessageKind::File
    };

    let pointer = MediaPointer {
        kind: PointerKind::Document,
        chat: media_peer_chat(chat_id).to_string(),
        msg: msg_id,
        id: document.id,
        access_hash: document.access_hash,
        file_reference: BASE64.encode(&document.file_reference),
        dc_id: Some(document.dc_id),
        thumb: String::new(),
        size: meta.size,
        set: meta.sticker_set,
    };
    let reference = document_media_ref(document, &meta, &pointer, meta.is_sticker);
    Some((kind, reference))
}

/// A peer as the dialog list describes it, ready to become a [`RemoteChat`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PeerEntry {
    /// Connector id (`u123`).
    pub id: String,
    /// Telegram’s bare id.
    pub bare_id: i64,
    /// Which kind of peer this is.
    pub kind: PeerKindTag,
    /// Access hash to resolve the peer later; `0` when Telegram did not give us one.
    pub auth: i64,
    /// Chat kind for the contract.
    pub chat_kind: ChatKind,
    /// Display title.
    pub title: String,
    /// Username without @.
    pub username: Option<String>,
    /// Avatar pointer, when the peer has a picture.
    pub avatar: Option<MediaRef>,
    /// Whether this peer is a forum: its topics are chats of their own.
    pub is_forum: bool,
}

impl From<PeerEntry> for RemoteUser {
    fn from(entry: PeerEntry) -> Self {
        Self {
            remote_user_id: entry.id,
            display_name: entry.title,
            username: entry.username,
            avatar: entry.avatar,
        }
    }
}

/// The peer Telegram returned alongside a message as its sender, as an entry.
pub(crate) fn entry_from_peer(peer: &Peer) -> Option<PeerEntry> {
    match peer {
        Peer::User(user) => entry_from_user(&user.raw),
        Peer::Group(group) => entry_from_chat(&group.raw),
        Peer::Channel(channel) => entry_from_chat(&channel.raw.clone().into()),
        Peer::Community(_) => None,
    }
}

/// The profile to deliver with `message`, given the entry of its sender.
///
/// A sender that is the chat itself (the other side of a direct chat, a channel's own post) has
/// no profile of its own: the chat already carries that name and picture.
pub(crate) fn sender_profile(
    entry: Option<PeerEntry>,
    message: &RemoteMessage,
) -> Option<RemoteUser> {
    let entry = entry?;
    (entry.id == message.sender_remote_id && entry.id != message.remote_chat_id)
        .then(|| entry.into())
}

/// Builds a peer entry from a TL user.
pub(crate) fn entry_from_user(user: &tl::enums::User) -> Option<PeerEntry> {
    let tl::enums::User::User(user) = user else {
        return None;
    };
    let kind = PeerKindTag::User;
    let id = encode_peer(kind, user.id);
    let auth = if user.min {
        0
    } else {
        user.access_hash.unwrap_or_default()
    };
    Some(PeerEntry {
        avatar: user_avatar(&id, user.photo.as_ref()),
        bare_id: user.id,
        chat_kind: ChatKind::Direct,
        id,
        kind,
        auth,
        title: user_full_name(user),
        username: user_handle(user).map(str::to_owned),
        is_forum: false,
    })
}

/// Builds a peer entry from a TL chat, group or channel.
///
/// Communities and malformed entries are not chats a user can open here, so they are dropped;
/// the caller simply does not list them.
pub(crate) fn entry_from_chat(chat: &tl::enums::Chat) -> Option<PeerEntry> {
    match chat {
        tl::enums::Chat::Chat(group) => {
            let id = encode_peer(PeerKindTag::Chat, group.id);
            Some(PeerEntry {
                avatar: chat_avatar(&id, &group.photo),
                bare_id: group.id,
                chat_kind: ChatKind::Group,
                id,
                kind: PeerKindTag::Chat,
                auth: 0,
                title: group.title.clone(),
                username: None,
                is_forum: false,
            })
        }
        tl::enums::Chat::Forbidden(group) => {
            let id = encode_peer(PeerKindTag::Chat, group.id);
            Some(PeerEntry {
                avatar: None,
                bare_id: group.id,
                chat_kind: ChatKind::Group,
                id,
                kind: PeerKindTag::Chat,
                auth: 0,
                title: group.title.clone(),
                username: None,
                is_forum: false,
            })
        }
        tl::enums::Chat::Channel(channel) => {
            let id = encode_peer(PeerKindTag::Channel, channel.id);
            Some(PeerEntry {
                avatar: chat_avatar(&id, &channel.photo),
                bare_id: channel.id,
                chat_kind: if channel.megagroup {
                    ChatKind::Group
                } else {
                    ChatKind::Channel
                },
                id,
                kind: PeerKindTag::Channel,
                auth: if channel.min {
                    0
                } else {
                    channel.access_hash.unwrap_or_default()
                },
                title: channel.title.clone(),
                username: None,
                is_forum: channel.forum,
            })
        }
        tl::enums::Chat::ChannelForbidden(channel) => {
            let id = encode_peer(PeerKindTag::Channel, channel.id);
            Some(PeerEntry {
                avatar: None,
                bare_id: channel.id,
                chat_kind: if channel.megagroup {
                    ChatKind::Group
                } else {
                    ChatKind::Channel
                },
                id,
                kind: PeerKindTag::Channel,
                auth: channel.access_hash,
                title: channel.title.clone(),
                username: None,
                is_forum: false,
            })
        }
        _ => None,
    }
}

/// The id of a dialog’s newest message, used as the offset for the next page.
pub(crate) fn dialog_top_message(dialog: &tl::enums::Dialog) -> i32 {
    match dialog {
        tl::enums::Dialog::Dialog(dialog) => dialog.top_message,
        _ => 0,
    }
}

/// Whether a dialog is pinned in its folder; the archive pseudo-dialog never is.
pub(crate) fn dialog_pinned(dialog: &tl::enums::Dialog) -> bool {
    match dialog {
        tl::enums::Dialog::Dialog(dialog) => dialog.pinned,
        _ => false,
    }
}

/// The peer a dialog entry belongs to, or `None` for the archive-folder pseudo-dialogs.
pub(crate) fn dialog_peer(dialog: &tl::enums::Dialog) -> Option<(PeerKindTag, i64)> {
    match dialog {
        tl::enums::Dialog::Dialog(dialog) => tl_peer(&dialog.peer),
        _ => None,
    }
}

/// The newest activity of a dialog’s top message, in milliseconds, given the message dates in the
/// same response.
pub(crate) fn dialog_activity(
    dialog: &tl::enums::Dialog,
    dates: &std::collections::HashMap<(String, i32), i32>,
) -> i64 {
    let tl::enums::Dialog::Dialog(dialog) = dialog else {
        return 0;
    };
    let Some((kind, bare_id)) = tl_peer(&dialog.peer) else {
        return 0;
    };
    dates
        .get(&(encode_peer(kind, bare_id), dialog.top_message))
        .map_or(0, |seconds| seconds_to_ms(*seconds))
}

/// Converts a dialog plus its peer entry into a [`RemoteChat`].
///
/// `pin_order` is the dialog's position among the pinned dialogs of its folder, which only the
/// caller knows: `messages.getDialogs` lists pinned dialogs first in pin order but the dialog
/// itself carries no index. It is ignored for an unpinned dialog.
pub(crate) fn chat_from_dialog(
    dialog: &tl::enums::Dialog,
    entry: &PeerEntry,
    activity_ms: i64,
    now_seconds: i64,
    pin_order: Option<u32>,
) -> Option<RemoteChat> {
    let tl::enums::Dialog::Dialog(dialog) = dialog else {
        return None;
    };
    let settings: tl::types::PeerNotifySettings = dialog.notify_settings.clone().into();
    let muted_until = settings.mute_until.unwrap_or_default();
    // The archive folder keeps its own pin flags, but the host shows no pinned block inside it,
    // so archived dialogs are never pinned and never take a main-folder pin order.
    let is_archived = dialog.folder_id == Some(1);
    let pinned = dialog.pinned && !is_archived;
    Some(RemoteChat {
        stickers_as_photos: false,
        remote_chat_id: entry.id.clone(),
        kind: entry.chat_kind,
        title: entry.title.clone(),
        avatar: entry.avatar.clone(),
        last_activity_at: activity_ms,
        unread_count: u32::try_from(dialog.unread_count).unwrap_or_default(),
        is_pinned: pinned,
        pin_order: if pinned { pin_order } else { None },
        is_archived,
        is_muted: i64::from(muted_until) > now_seconds,
        parent_remote_chat_id: None,
        is_forum: entry.is_forum,
    })
}

/// Converts one forum topic into the [`RemoteChat`] of its own conversation.
///
/// A topic inherits its forum’s id as `parent_remote_chat_id`. Its activity comes from the date of
/// its top message, which the caller looked up in the same response.
pub(crate) fn chat_from_topic(
    topic: &tl::types::ForumTopic,
    forum_id: &str,
    activity_ms: i64,
) -> RemoteChat {
    let settings: tl::types::PeerNotifySettings = topic.notify_settings.clone().into();
    let muted_until = settings.mute_until.unwrap_or_default();
    let now_seconds = now_ms() / 1_000;
    RemoteChat {
        stickers_as_photos: false,
        remote_chat_id: encode_topic(forum_id, topic.id),
        kind: ChatKind::Group,
        title: topic.title.clone(),
        avatar: None,
        last_activity_at: activity_ms,
        unread_count: u32::try_from(topic.unread_count).unwrap_or_default(),
        is_pinned: false,
        pin_order: None,
        is_archived: false,
        is_muted: i64::from(muted_until) > now_seconds,
        parent_remote_chat_id: Some(forum_id.to_string()),
        is_forum: false,
    }
}

/// A resume position inside the dialog list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ChatCursor {
    /// 0 for the main folder, 1 for the archive folder.
    pub folder: i32,
    /// `offset_date` for `messages.getDialogs`, in seconds.
    pub date: i32,
    /// `offset_id` for `messages.getDialogs`.
    pub id: i32,
    /// Connector id of the last dialog’s peer, if any.
    pub peer: Option<String>,
}

/// Renders the opaque cursor handed to the host.
pub(crate) fn encode_cursor(cursor: &ChatCursor) -> String {
    serde_json::to_string(cursor).expect("a chat cursor is always serializable")
}

/// Parses an opaque cursor handed back by the host.
pub(crate) fn decode_cursor(cursor: &str) -> Result<ChatCursor, ConnectorError> {
    serde_json::from_str(cursor).map_err(|error| ConnectorError::InvalidInput {
        message: format!("invalid chat cursor: {error}"),
    })
}

/// How a login code was delivered, from TL’s `auth.SentCodeType`.
pub(crate) fn code_channel(kind: &tl::enums::auth::SentCodeType) -> (CodeChannel, Option<u8>) {
    fn length(value: i32) -> Option<u8> {
        u8::try_from(value).ok().filter(|length| *length > 0)
    }

    match kind {
        tl::enums::auth::SentCodeType::App(sent) => (CodeChannel::App, length(sent.length)),
        tl::enums::auth::SentCodeType::Sms(sent) => (CodeChannel::Sms, length(sent.length)),
        tl::enums::auth::SentCodeType::Call(sent) => (CodeChannel::Sms, length(sent.length)),
        tl::enums::auth::SentCodeType::EmailCode(sent) => (CodeChannel::Email, length(sent.length)),
        tl::enums::auth::SentCodeType::SetUpEmailRequired(_) => (CodeChannel::Email, None),
        tl::enums::auth::SentCodeType::MissedCall(sent) => (CodeChannel::Sms, length(sent.length)),
        _ => (CodeChannel::Sms, None),
    }
}

/// Short English description of a service message, for [`MessageKind::System`].
pub(crate) fn service_body(action: &tl::enums::MessageAction) -> String {
    match action {
        tl::enums::MessageAction::ChatCreate(action) => {
            format!("created the group \"{}\"", action.title)
        }
        tl::enums::MessageAction::ChatEditTitle(action) => {
            format!("changed the group name to \"{}\"", action.title)
        }
        tl::enums::MessageAction::ChatAddUser(_) => "added members to the group".to_string(),
        tl::enums::MessageAction::ChatDeleteUser(_) => {
            "removed a member from the group".to_string()
        }
        tl::enums::MessageAction::ChatJoinedByLink(_) => "joined via an invite link".to_string(),
        tl::enums::MessageAction::ChannelCreate(action) => {
            format!("created the channel \"{}\"", action.title)
        }
        tl::enums::MessageAction::ChatMigrateTo(_) => {
            "moved this group to a supergroup".to_string()
        }
        tl::enums::MessageAction::ChannelMigrateFrom(action) => {
            format!("moved the group \"{}\" here", action.title)
        }
        tl::enums::MessageAction::ChatEditPhoto(_) => "changed the chat photo".to_string(),
        tl::enums::MessageAction::ChatDeletePhoto => "removed the chat photo".to_string(),
        tl::enums::MessageAction::PinMessage => "pinned a message".to_string(),
        tl::enums::MessageAction::ScreenshotTaken => "took a screenshot".to_string(),
        tl::enums::MessageAction::SetMessagesTtl(_) => {
            "changed the message auto-delete timer".to_string()
        }
        _ => "service message".to_string(),
    }
}

fn user_avatar(chat: &str, photo: Option<&tl::enums::UserProfilePhoto>) -> Option<MediaRef> {
    let tl::enums::UserProfilePhoto::Photo(photo) = photo? else {
        return None;
    };
    Some(avatar_ref(chat, photo.photo_id))
}

fn chat_avatar(chat: &str, photo: &tl::enums::ChatPhoto) -> Option<MediaRef> {
    let tl::enums::ChatPhoto::Photo(photo) = photo else {
        return None;
    };
    Some(avatar_ref(chat, photo.photo_id))
}

fn avatar_ref(chat: &str, photo_id: i64) -> MediaRef {
    let pointer = MediaPointer {
        kind: PointerKind::Avatar,
        chat: chat.to_string(),
        msg: 0,
        id: photo_id,
        access_hash: 0,
        file_reference: String::new(),
        dc_id: None,
        thumb: String::new(),
        size: None,
        set: None,
    };
    MediaRef {
        catalogue_sticker_id: None,
        remote_ref: encode_pointer(&pointer),
        mime: "image/jpeg".to_string(),
        size_bytes: None,
        width: None,
        height: None,
        duration_ms: None,
        file_name: Some(format!("avatar-{photo_id}.jpg")),
        thumbnail: None,
    }
}

/// What a [`MediaPointer`] points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PointerKind {
    /// A photo message.
    Photo,
    /// A document message (video, audio, voice, sticker, file).
    Document,
    /// A sticker from a Telegram sticker set.
    Sticker,
    /// A chat or user profile picture.
    Avatar,
}

/// The decoded form of `MediaRef::remote_ref`.
///
/// It carries everything needed to rebuild a file location, plus the message it came from so an
/// expired `file_reference` can be refreshed by re-fetching that message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MediaPointer {
    /// What is being downloaded.
    pub kind: PointerKind,
    /// Connector id of the chat the media lives in.
    pub chat: String,
    /// Message id, or `0` for avatars.
    pub msg: i32,
    /// Photo or document id.
    pub id: i64,
    /// Access hash of the photo or document.
    pub access_hash: i64,
    /// Base64 (standard, padded) `file_reference`.
    pub file_reference: String,
    /// Datacenter hosting the file, when known.
    pub dc_id: Option<i32>,
    /// Photo rendition or document thumbnail type. Empty for full documents.
    pub thumb: String,
    /// Size in bytes when the network reported it.
    pub size: Option<u64>,
    /// Sticker set identity for pack stickers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<StickerSetPointer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StickerSetPointer {
    pub id: i64,
    pub access_hash: i64,
}

/// Renders a media pointer as the opaque `remote_ref` the host stores.
pub(crate) fn encode_pointer(pointer: &MediaPointer) -> String {
    serde_json::to_string(pointer).expect("a media pointer is always serializable")
}

/// Parses a `remote_ref` produced by [`encode_pointer`].
pub(crate) fn decode_pointer(reference: &str) -> Result<MediaPointer, ConnectorError> {
    serde_json::from_str(reference).map_err(|error| ConnectorError::InvalidInput {
        message: format!("invalid media reference: {error}"),
    })
}

/// A file location ready for `Client::iter_download`.
#[derive(Debug, Clone)]
pub(crate) struct MediaLocation {
    /// Where Telegram stores the file.
    pub location: tl::enums::InputFileLocation,
    /// Size in bytes, when known.
    pub size: Option<usize>,
    /// Datacenter hosting the file.
    pub dc_id: Option<i32>,
}

impl Downloadable for MediaLocation {
    fn to_raw_input_location(&self) -> Option<tl::enums::InputFileLocation> {
        Some(self.location.clone())
    }

    fn size(&self) -> Option<usize> {
        self.size
    }

    fn dc_id(&self) -> Option<i32> {
        self.dc_id
    }
}

/// Refreshes a document or sticker pointer from a fresh TL document, preserving the requested
/// rendition and byte count.
pub(crate) fn refreshed_document_pointer(
    document: &tl::types::Document,
    pointer: &MediaPointer,
) -> Option<MediaPointer> {
    (document.id == pointer.id).then(|| MediaPointer {
        file_reference: BASE64.encode(&document.file_reference),
        ..pointer.clone()
    })
}

/// Refreshes a sticker pointer from a `messages.getStickerSet` response.
pub(crate) fn refreshed_sticker_pointer(
    set: &tl::enums::messages::StickerSet,
    pointer: &MediaPointer,
) -> Option<MediaPointer> {
    let tl::enums::messages::StickerSet::Set(full) = set else {
        return None;
    };
    full.documents.iter().find_map(|doc| {
        let tl::enums::Document::Document(document) = doc else {
            return None;
        };
        refreshed_document_pointer(document, pointer)
    })
}

/// Refresh only the file reference, preserving the requested rendition and byte count.
/// An edited message may now point to a different file.
pub(crate) fn refreshed_pointer(
    media: &tl::enums::MessageMedia,
    pointer: &MediaPointer,
) -> Option<MediaPointer> {
    match (pointer.kind, media) {
        (PointerKind::Photo, tl::enums::MessageMedia::Photo(media)) => {
            let tl::enums::Photo::Photo(photo) = media.photo.as_ref()? else {
                return None;
            };
            (photo.id == pointer.id).then(|| MediaPointer {
                file_reference: BASE64.encode(&photo.file_reference),
                ..pointer.clone()
            })
        }
        (
            PointerKind::Document | PointerKind::Sticker,
            tl::enums::MessageMedia::Document(media),
        ) => {
            let tl::enums::Document::Document(document) = media.document.as_ref()? else {
                return None;
            };
            refreshed_document_pointer(document, pointer)
        }
        _ => None,
    }
}

/// Decodes a document or sticker [`MediaPointer`] into a Telegram [`tl::enums::InputDocument`].
pub(crate) fn pointer_input_document(
    pointer: &MediaPointer,
) -> Result<tl::enums::InputDocument, ConnectorError> {
    if !matches!(pointer.kind, PointerKind::Document | PointerKind::Sticker) {
        return Err(ConnectorError::InvalidInput {
            message: "sticker reference does not point to a document".to_string(),
        });
    }
    let file_reference =
        BASE64
            .decode(&pointer.file_reference)
            .map_err(|error| ConnectorError::InvalidInput {
                message: format!("invalid media reference: {error}"),
            })?;
    Ok(tl::types::InputDocument {
        id: pointer.id,
        access_hash: pointer.access_hash,
        file_reference,
    }
    .into())
}

/// The location of a stored [`MediaPointer`], without touching the network.
///
/// Only [`PointerKind::Avatar`] requires a resolved `peer`; photos, documents and pack stickers
/// build their file location directly from the pointer.
pub(crate) fn pointer_location(
    pointer: &MediaPointer,
    peer: Option<PeerRef>,
) -> Result<MediaLocation, ConnectorError> {
    if pointer.kind == PointerKind::Avatar {
        let peer = peer.ok_or_else(|| ConnectorError::InvalidInput {
            message: "avatar reference requires a peer".to_string(),
        })?;
        return Ok(MediaLocation {
            location: tl::types::InputPeerPhotoFileLocation {
                big: false,
                peer: peer.into(),
                photo_id: pointer.id,
            }
            .into(),
            size: None,
            dc_id: None,
        });
    }

    let file_reference =
        BASE64
            .decode(&pointer.file_reference)
            .map_err(|error| ConnectorError::InvalidInput {
                message: format!("invalid media reference: {error}"),
            })?;
    let size = pointer.size.and_then(|bytes| usize::try_from(bytes).ok());
    let location = if pointer.kind == PointerKind::Photo {
        tl::types::InputPhotoFileLocation {
            id: pointer.id,
            access_hash: pointer.access_hash,
            file_reference,
            thumb_size: pointer.thumb.clone(),
        }
        .into()
    } else {
        tl::types::InputDocumentFileLocation {
            id: pointer.id,
            access_hash: pointer.access_hash,
            file_reference,
            thumb_size: pointer.thumb.clone(),
        }
        .into()
    };
    Ok(MediaLocation {
        location,
        size,
        dc_id: pointer.dc_id,
    })
}

/// MIME type guessed from a file name, for uploads that arrive without one.
pub(crate) fn mime_from_name(name: &str) -> String {
    let extension = name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    };
    mime.to_string()
}

/// Whether an upload of this mime type is sent as a photo. GIFs stay documents so they keep
/// animating, and every other image is sent as a photo, which Telegram compresses.
pub(crate) fn is_photo_mime(mime: &str) -> bool {
    mime.starts_with("image/") && mime != "image/gif"
}

/// How Telegram presents the audio an uploaded document carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioTag {
    /// An ordinary audio track: the music player with its length.
    Track(Duration),
    /// A voice note: the round bubble with a play button.
    Voice(Duration),
}

impl AudioTag {
    /// The length both kinds attach; Telegram renders neither without it.
    pub(crate) fn duration(self) -> Duration {
        match self {
            Self::Track(duration) | Self::Voice(duration) => duration,
        }
    }

    pub(crate) fn is_voice(self) -> bool {
        matches!(self, Self::Voice(_))
    }
}

fn uploaded_document(
    file: tl::enums::InputFile,
    mime: &str,
    attributes: Vec<tl::enums::DocumentAttribute>,
) -> tl::enums::InputMedia {
    tl::types::InputMediaUploadedDocument {
        nosound_video: false,
        force_file: false,
        spoiler: false,
        file,
        thumb: None,
        mime_type: mime.to_string(),
        attributes,
        stickers: None,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
    }
    .into()
}

/// The media of an uploaded file for a raw `messages.sendMedia`, mirroring what grammers' photo
/// and document builders send: a photo for photo mimes, otherwise a document with its file name,
/// plus the audio attribute that tells Telegram whether the clip is a track or a voice note.
pub(crate) fn input_media(
    file: tl::enums::InputFile,
    name: &str,
    mime: &str,
    audio: Option<AudioTag>,
) -> tl::enums::InputMedia {
    if is_photo_mime(mime) {
        return tl::types::InputMediaUploadedPhoto {
            spoiler: false,
            live_photo: false,
            file,
            stickers: None,
            ttl_seconds: None,
            video: None,
        }
        .into();
    }
    let mut attributes: Vec<tl::enums::DocumentAttribute> = vec![
        tl::types::DocumentAttributeFilename {
            file_name: name.to_string(),
        }
        .into(),
    ];
    if let Some(audio) = audio {
        // Telegram only renders an audio track or a voice note when the document carries its
        // length, and only the voice flag puts it in a voice bubble.
        attributes.push(
            tl::types::DocumentAttributeAudio {
                voice: audio.is_voice(),
                duration: i32::try_from(audio.duration().as_secs()).unwrap_or(i32::MAX),
                title: None,
                performer: None,
                waveform: None,
            }
            .into(),
        );
    }
    uploaded_document(file, mime, attributes)
}

/// The media of an uploaded static WebP sticker for a raw `messages.sendMedia`.
pub(crate) fn sticker_input_media(
    file: tl::enums::InputFile,
    emoji: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> tl::enums::InputMedia {
    let w = width
        .filter(|&value| value > 0)
        .map_or(512, |value| i32::try_from(value).unwrap_or(i32::MAX));
    let h = height
        .filter(|&value| value > 0)
        .map_or(512, |value| i32::try_from(value).unwrap_or(i32::MAX));
    let attributes = vec![
        tl::types::DocumentAttributeSticker {
            mask: false,
            alt: emoji.to_string(),
            stickerset: tl::enums::InputStickerSet::Empty,
            mask_coords: None,
        }
        .into(),
        tl::types::DocumentAttributeImageSize { w, h }.into(),
    ];
    uploaded_document(file, "image/webp", attributes)
}

/// Duration of an Ogg file, read from the granule position of its last page.
///
/// Telegram’s audio attribute needs a whole number of seconds and an Ogg voice note does not
/// announce one anywhere else. Opus in Ogg always counts granules at 48 kHz. Returns `None` when
/// the data does not look like Ogg, so the caller can send the file without audio metadata instead
/// of lying about its length.
pub(crate) fn ogg_duration(data: &[u8]) -> Option<Duration> {
    const MAX_TAIL: usize = 64 * 1024;
    const PAGE_HEADER: usize = 14;

    let window = &data[data.len().saturating_sub(MAX_TAIL)..];
    let mut last_granule = None;
    let mut index = 0;
    while index + PAGE_HEADER <= window.len() {
        if &window[index..index + 4] != b"OggS" {
            index += 1;
            continue;
        }
        let mut granule = [0u8; 8];
        granule.copy_from_slice(&window[index + 6..index + PAGE_HEADER]);
        let granule = u64::from_le_bytes(granule);
        // `-1` marks a page whose granule position is not set (e.g. a continued header page).
        if granule != u64::MAX {
            last_granule = Some(granule);
        }
        index += PAGE_HEADER;
    }
    let granule = last_granule?;
    Some(Duration::from_millis(
        granule.saturating_mul(1_000) / 48_000,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_peer(id: i64) -> tl::enums::Peer {
        tl::types::PeerUser { user_id: id }.into()
    }

    fn base_message(id: i32, out: bool) -> tl::types::Message {
        tl::types::Message {
            out,
            mentioned: false,
            media_unread: false,
            silent: false,
            post: false,
            from_scheduled: false,
            legacy: false,
            edit_hide: false,
            pinned: false,
            noforwards: false,
            video_processing_pending: false,
            paid_suggested_post_stars: false,
            invert_media: false,
            id,
            from_id: Some(user_peer(7)),
            from_boosts_applied: None,
            from_rank: None,
            peer_id: user_peer(7),
            saved_peer_id: None,
            fwd_from: None,
            via_bot_id: None,
            via_business_bot_id: None,
            guestchat_via_from: None,
            reply_to: None,
            date: 1_700_000_000,
            message: String::new(),
            media: None,
            reply_markup: None,
            entities: None,
            views: None,
            forwards: None,
            replies: None,
            edit_date: None,
            post_author: None,
            grouped_id: None,
            reactions: None,
            restriction_reason: None,
            ttl_period: None,
            quick_reply_shortcut_id: None,
            effect: None,
            factcheck: None,
            report_delivery_until_date: None,
            paid_message_stars: None,
            paid_suggested_post_ton: false,
            suggested_post: None,
            schedule_repeat_period: None,
            summary_from_language: None,
            rich_message: None,
            offline: false,
        }
    }

    fn text_message(id: i32, text: &str) -> tl::enums::Message {
        tl::enums::Message::Message(tl::types::Message {
            message: text.to_string(),
            ..base_message(id, false)
        })
    }

    fn pinned_message(id: i32, text: &str) -> tl::enums::Message {
        tl::enums::Message::Message(tl::types::Message {
            message: text.to_string(),
            pinned: true,
            ..base_message(id, false)
        })
    }

    fn user_entry(id: i64) -> PeerEntry {
        PeerEntry {
            id: encode_peer(PeerKindTag::User, id),
            bare_id: id,
            kind: PeerKindTag::User,
            auth: 1,
            chat_kind: ChatKind::Direct,
            title: "Ada Lovelace".to_string(),
            username: None,
            avatar: None,
            is_forum: false,
        }
    }

    fn dialog(peer_id: i64, pinned: bool) -> tl::enums::Dialog {
        tl::enums::Dialog::Dialog(tl::types::Dialog {
            pinned,
            unread_mark: false,
            view_forum_as_messages: false,
            peer: user_peer(peer_id),
            top_message: 31,
            read_inbox_max_id: 31,
            read_outbox_max_id: 31,
            unread_count: 2,
            unread_mentions_count: 0,
            unread_reactions_count: 0,
            unread_poll_votes_count: 0,
            notify_settings: tl::types::PeerNotifySettings {
                show_previews: None,
                silent: None,
                mute_until: None,
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            }
            .into(),
            pts: None,
            draft: None,
            folder_id: None,
            ttl_period: None,
        })
    }

    fn photo(id: i64) -> tl::enums::Photo {
        tl::enums::Photo::Photo(tl::types::Photo {
            has_stickers: false,
            id,
            access_hash: 9_001,
            file_reference: vec![1, 2, 3],
            date: 1_700_000_000,
            sizes: vec![
                tl::enums::PhotoSize::PhotoStrippedSize(tl::types::PhotoStrippedSize {
                    r#type: "i".to_string(),
                    bytes: vec![0; 8],
                }),
                tl::enums::PhotoSize::Size(tl::types::PhotoSize {
                    r#type: "m".to_string(),
                    w: 320,
                    h: 180,
                    size: 20_000,
                }),
                tl::enums::PhotoSize::Size(tl::types::PhotoSize {
                    r#type: "y".to_string(),
                    w: 1280,
                    h: 720,
                    size: 424_242,
                }),
            ],
            video_sizes: None,
            dc_id: 2,
        })
    }

    fn photo_media(id: i64) -> tl::enums::MessageMedia {
        tl::types::MessageMediaPhoto {
            spoiler: false,
            live_photo: false,
            photo: Some(photo(id)),
            ttl_seconds: None,
            video: None,
        }
        .into()
    }

    fn document(
        attributes: Vec<tl::enums::DocumentAttribute>,
        mime_type: &str,
    ) -> tl::enums::Document {
        tl::enums::Document::Document(tl::types::Document {
            id: 777,
            access_hash: 4242,
            file_reference: vec![4, 5, 6],
            date: 1_700_000_000,
            mime_type: mime_type.to_string(),
            size: 55_000,
            thumbs: None,
            video_thumbs: None,
            dc_id: 4,
            attributes,
        })
    }

    fn document_media(
        document: tl::enums::Document,
        voice: bool,
        video: bool,
    ) -> tl::enums::MessageMedia {
        tl::types::MessageMediaDocument {
            nopremium: false,
            spoiler: false,
            video,
            round: false,
            voice,
            document: Some(document),
            alt_documents: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        }
        .into()
    }

    fn with_media(id: i32, media: tl::enums::MessageMedia) -> tl::enums::Message {
        tl::enums::Message::Message(tl::types::Message {
            media: Some(media),
            ..base_message(id, false)
        })
    }

    #[test]
    fn peer_ids_round_trip() {
        for (kind, bare_id) in [
            (PeerKindTag::User, 12_345),
            (PeerKindTag::Chat, 987),
            (PeerKindTag::Channel, 1_234_567_890),
        ] {
            let encoded = encode_peer(kind, bare_id);
            assert_eq!(decode_peer(&encoded), Some((kind, bare_id)), "{encoded}");
        }
        assert_eq!(encode_peer(PeerKindTag::Channel, 5), "ch5");
        assert_eq!(encode_peer(PeerKindTag::Chat, 5), "c5");
    }

    #[test]
    fn garbage_peer_ids_are_rejected() {
        for garbage in [
            "",
            "u",
            "c",
            "ch",
            "x1",
            "u-1",
            "u0",
            "u1.5",
            "uabc",
            "u 1",
            "U1",
            "c99999999999999",
        ] {
            assert_eq!(decode_peer(garbage), None, "{garbage:?} should not decode");
        }
    }

    #[test]
    fn topic_ids_round_trip_and_keep_the_peer_valid() {
        assert_eq!(encode_topic("ch123", 45), "ch123/t45");
        assert_eq!(encode_topic("ch123", 1), "ch123/t1");
        assert_eq!(split_topic("ch123/t45"), Some(("ch123", Some(45))));
        assert_eq!(split_topic("ch123"), Some(("ch123", None)));
        assert_eq!(split_topic("ch123/t1"), Some(("ch123", Some(1))));
    }

    #[test]
    fn media_in_a_topic_is_addressed_on_its_forum() {
        // Telegram files a topic message's media on the channel, and its message ids are
        // channel-wide, so a pointer that carried the topic id could not be downloaded at all.
        assert_eq!(media_peer_chat("ch123/t45"), "ch123");
        assert_eq!(media_peer_chat("ch123"), "ch123");
        assert_eq!(media_peer_chat("u7"), "u7");
    }

    #[test]
    fn garbage_topic_ids_are_rejected() {
        assert_eq!(split_topic("ch123/t0"), None);
        assert_eq!(split_topic("ch123/tx"), None);
        assert_eq!(split_topic("ch123/t"), None);
        assert_eq!(split_topic("x123/t45"), None);
        assert_eq!(split_topic("ch0/t45"), None);
        assert_eq!(split_topic("garbage"), None);
        assert_eq!(decode_peer("ch123/t45"), None);
    }

    #[test]
    fn peer_refs_carry_the_access_hash() {
        let reference = peer_ref("ch42", -99).expect("valid id");

        assert_eq!(reference.id, PeerId::channel_unchecked(42));
        assert_eq!(reference.auth.hash(), -99);
        assert!(peer_ref("nonsense", 0).is_none());
    }

    #[test]
    fn text_messages_carry_body_sender_and_timestamp() {
        let raw = text_message(31, "hello there");

        let message = message_from_raw(&raw, "u7", None, None).expect("text messages map");

        assert_eq!(message.remote_msg_id, "31");
        assert_eq!(message.remote_chat_id, "u7");
        assert_eq!(message.sender_remote_id, "u7");
        assert_eq!(message.kind, MessageKind::Text);
        assert_eq!(message.body.as_deref(), Some("hello there"));
        assert_eq!(message.formatted, None);
        assert_eq!(message.sent_at, 1_700_000_000_000);
        assert!(!message.is_own);
        assert_eq!(message.txn_id, None);
        assert!(!message.pinned);
    }

    #[test]
    fn pinned_messages_keep_the_flag_and_service_messages_never_have_it() {
        let pinned = message_from_raw(&pinned_message(32, "keep"), "u7", None, None)
            .expect("pinned messages map");
        assert!(pinned.pinned);

        let service = tl::enums::Message::Service(tl::types::MessageService {
            out: false,
            mentioned: false,
            media_unread: false,
            reactions_are_possible: false,
            silent: false,
            post: false,
            legacy: false,
            id: 33,
            from_id: Some(user_peer(7)),
            peer_id: user_peer(7),
            saved_peer_id: None,
            reply_to: None,
            date: 1_700_000_000,
            action: tl::enums::MessageAction::PinMessage,
            reactions: None,
            ttl_period: None,
        });
        let service = message_from_raw(&service, "u7", None, None).expect("service messages map");
        assert!(!service.pinned);
    }

    #[test]
    fn pinned_dialogs_take_the_callers_pin_order() {
        let entry = user_entry(7);

        let pinned = chat_from_dialog(&dialog(7, true), &entry, 5, 1_700_000_000, Some(2))
            .expect("dialogs map");
        assert!(pinned.is_pinned);
        assert_eq!(pinned.pin_order, Some(2));

        // A pinned dialog on a resumed page has no known position.
        let unknown = chat_from_dialog(&dialog(7, true), &entry, 5, 1_700_000_000, None)
            .expect("dialogs map");
        assert!(unknown.is_pinned);
        assert_eq!(unknown.pin_order, None);

        // An unpinned dialog never carries an order, whatever the caller counted.
        let unpinned = chat_from_dialog(&dialog(7, false), &entry, 5, 1_700_000_000, Some(0))
            .expect("dialogs map");
        assert!(!unpinned.is_pinned);
        assert_eq!(unpinned.pin_order, None);
        assert_eq!(unpinned.remote_chat_id, "u7");
        assert_eq!(unpinned.unread_count, 2);
    }

    #[test]
    fn archived_dialogs_are_never_pinned_or_ordered() {
        let entry = user_entry(7);

        // The archive keeps its own pinned flag; the host shows no pinned block there.
        let mut archived = dialog(7, true);
        let tl::enums::Dialog::Dialog(raw) = &mut archived else {
            panic!("test dialog is a plain dialog");
        };
        raw.folder_id = Some(1);

        let chat =
            chat_from_dialog(&archived, &entry, 5, 1_700_000_000, Some(0)).expect("dialogs map");
        assert!(chat.is_archived);
        assert!(!chat.is_pinned);
        assert_eq!(chat.pin_order, None);
    }

    #[test]
    fn group_messages_carry_the_sender_profile_and_direct_ones_do_not() {
        let ada = PeerEntry {
            id: "u7".to_string(),
            bare_id: 7,
            kind: PeerKindTag::User,
            auth: 1,
            chat_kind: ChatKind::Direct,
            title: "Ada Lovelace".to_string(),
            username: None,
            avatar: Some(avatar_ref("u7", 5)),
            is_forum: false,
        };
        let raw = text_message(10, "hello");

        let in_group = message_from_raw(&raw, "c55", None, None).expect("mapped");
        let profile = sender_profile(Some(ada.clone()), &in_group).expect("a profile");
        assert_eq!(profile.remote_user_id, in_group.sender_remote_id);
        assert_eq!(profile.display_name, "Ada Lovelace");
        assert_eq!(profile.avatar, ada.avatar);

        // In the direct chat the sender is the chat; someone else's entry never names a sender.
        let direct = message_from_raw(&raw, "u7", None, None).expect("mapped");
        assert_eq!(sender_profile(Some(ada.clone()), &direct), None);
        let other = PeerEntry {
            id: "u8".to_string(),
            bare_id: 8,
            ..ada
        };
        assert_eq!(sender_profile(Some(other), &in_group), None);
        assert_eq!(sender_profile(None, &in_group), None);
    }

    #[test]
    fn outgoing_messages_without_a_sender_use_the_account_id() {
        let raw = tl::enums::Message::Message(tl::types::Message {
            out: true,
            from_id: None,
            message: "mine".to_string(),
            ..base_message(5, true)
        });

        let message = message_from_raw(&raw, "u7", Some(99), None).expect("mapped");

        assert_eq!(message.sender_remote_id, "u99");
        assert!(message.is_own);
    }

    #[test]
    fn formatted_bodies_appear_only_with_entities() {
        let (body, formatted) = text_and_formatted("no markup", None);
        assert_eq!(body.as_deref(), Some("no markup"));
        assert_eq!(formatted, None);

        let entities = vec![tl::enums::MessageEntity::Bold(
            tl::types::MessageEntityBold {
                offset: 0,
                length: 4,
            },
        )];
        let (body, formatted) = text_and_formatted("bold rest", Some(&entities));
        assert_eq!(body.as_deref(), Some("bold rest"));
        assert_eq!(formatted.as_deref(), Some("<b>bold</b> rest"));
    }

    #[test]
    fn photo_messages_expose_the_largest_rendition() {
        let raw = with_media(8, photo_media(555));

        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
        let media = message.media.expect("photo has media");

        assert_eq!(message.kind, MessageKind::Image);
        assert_eq!(media.mime, "image/jpeg");
        assert_eq!(media.size_bytes, Some(424_242));
        assert_eq!(media.width, Some(1280));
        assert_eq!(media.height, Some(720));

        let pointer = decode_pointer(&media.remote_ref).expect("pointer decodes");
        assert_eq!(pointer.kind, PointerKind::Photo);
        assert_eq!(pointer.chat, "u7");
        assert_eq!(pointer.msg, 8);
        assert_eq!(pointer.id, 555);
        assert_eq!(pointer.thumb, "y");
        assert_eq!(pointer.dc_id, Some(2));
        assert_eq!(
            BASE64.decode(pointer.file_reference).unwrap(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn photo_messages_carry_a_small_preview_pointer() {
        let raw = with_media(8, photo_media(555));
        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
        let media = message.media.expect("photo has media");

        let thumbnail = media.thumbnail.expect("a photo carries a thumbnail");
        assert_eq!(thumbnail.mime, "image/jpeg");
        assert_eq!(thumbnail.size_bytes, Some(20_000));
        assert_eq!(thumbnail.file_name.as_deref(), Some("photo-555-thumb.jpg"));
        assert!(thumbnail.size_bytes < media.size_bytes);

        let pointer = decode_pointer(&thumbnail.remote_ref).expect("pointer decodes");
        assert_eq!(pointer.kind, PointerKind::Photo);
        assert_eq!(pointer.thumb, "m");
        assert_eq!(pointer.size, Some(20_000));
        assert_eq!(pointer.chat, "u7");
        assert_eq!(pointer.msg, 8);
        assert_eq!(pointer.id, 555);
        assert_eq!(pointer.access_hash, 9_001);
        assert_eq!(pointer.dc_id, Some(2));

        // The same pointer reaches Telegram as a request for the small rendition only.
        let peer = peer_ref("u7", 1).expect("user peer resolves");
        let location = pointer_location(&pointer, Some(peer)).expect("location");
        match location.location {
            tl::enums::InputFileLocation::InputPhotoFileLocation(found) => {
                assert_eq!(found.thumb_size, "m");
                assert_eq!(found.id, 555);
            }
            other => panic!("expected a photo location, got {other:?}"),
        }
    }

    #[test]
    fn non_sticker_documents_and_avatars_have_no_thumbnail_pointer() {
        let document = with_thumb(document(vec![], "video/mp4"));
        let raw = with_media(10, document_media(document, false, true));
        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
        let media = message.media.expect("video has media");

        assert_eq!(message.kind, MessageKind::Video);
        assert_eq!(media.thumbnail, None);

        // Avatars are already small; no preview pointer is built for them.
        assert_eq!(avatar_ref("u7", 5).thumbnail, None);
    }

    #[test]
    fn avatar_location_requests_the_small_photo() {
        let pointer = decode_pointer(&avatar_ref("u7", 5).remote_ref).unwrap();
        let location = pointer_location(&pointer, Some(peer_ref("u7", 1).unwrap())).unwrap();
        let tl::enums::InputFileLocation::InputPeerPhotoFileLocation(photo) = location.location
        else {
            panic!("expected a peer photo");
        };
        assert!(!photo.big);
        assert_eq!(photo.photo_id, 5);
    }

    #[test]
    fn voice_notes_are_classified_from_the_audio_attribute() {
        let audio = tl::enums::DocumentAttribute::Audio(tl::types::DocumentAttributeAudio {
            voice: true,
            duration: 12,
            title: None,
            performer: None,
            waveform: None,
        });
        let document = document(vec![audio], "audio/ogg");
        let raw = with_media(9, document_media(document, true, false));

        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
        let media = message.media.expect("voice note has media");

        assert_eq!(message.kind, MessageKind::Voice);
        assert_eq!(media.mime, "audio/ogg");
        assert_eq!(media.duration_ms, Some(12_000));
        assert_eq!(media.size_bytes, Some(55_000));
    }

    #[test]
    fn video_documents_are_classified_from_the_mime_type() {
        let video = tl::enums::DocumentAttribute::Video(tl::types::DocumentAttributeVideo {
            round_message: false,
            supports_streaming: true,
            nosound: false,
            duration: 4.5,
            w: 640,
            h: 360,
            preload_prefix_size: None,
            video_start_ts: None,
            video_codec: None,
        });
        let document = document(vec![video], "video/mp4");
        let raw = with_media(10, document_media(document, false, true));

        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
        let media = message.media.expect("video has media");

        assert_eq!(message.kind, MessageKind::Video);
        assert_eq!(media.width, Some(640));
        assert_eq!(media.height, Some(360));
        assert_eq!(media.duration_ms, Some(4_500));
    }

    fn with_thumb(mut document: tl::enums::Document) -> tl::enums::Document {
        let tl::enums::Document::Document(doc) = &mut document else {
            panic!("expected document")
        };
        doc.thumbs = Some(vec![tl::enums::PhotoSize::Size(tl::types::PhotoSize {
            r#type: "m".to_string(),
            w: 128,
            h: 128,
            size: 4096,
        })]);
        document
    }

    fn sticker_document(mime: &str) -> tl::enums::Document {
        let sticker = tl::enums::DocumentAttribute::Sticker(tl::types::DocumentAttributeSticker {
            mask: false,
            alt: "🙂".to_string(),
            stickerset: tl::enums::InputStickerSet::Empty,
            mask_coords: None,
        });
        document(vec![sticker], mime)
    }

    #[test]
    fn sticker_previews_request_the_document_thumbnail_even_after_refresh() {
        for mime in ["application/x-tgsticker", "video/webm", "image/webp"] {
            let doc = with_thumb(sticker_document(mime));
            let source = document_media(doc, false, mime == "video/webm");
            let raw = with_media(11, source.clone());
            let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
            assert_eq!(message.kind, MessageKind::Sticker);
            let media = message.media.unwrap();
            assert_eq!(media.mime, mime);
            let preview = media.thumbnail.unwrap();
            assert_eq!(preview.mime, "image/webp");
            assert_eq!(preview.size_bytes, Some(4096));
            for (reference, thumb, bytes) in [
                (&preview.remote_ref, "m", 4096),
                (&media.remote_ref, "", 55_000),
            ] {
                let pointer = decode_pointer(reference).unwrap();
                let mut expired = pointer.clone();
                expired.file_reference.clear();
                assert_eq!(refreshed_pointer(&source, &expired).unwrap(), pointer);
                let location =
                    pointer_location(&pointer, Some(peer_ref("u7", 1).unwrap())).unwrap();
                assert_eq!(location.size, Some(bytes));
                let tl::enums::InputFileLocation::InputDocumentFileLocation(found) =
                    location.location
                else {
                    panic!("expected document location")
                };
                assert_eq!(found.thumb_size, thumb);
                assert_eq!(found.id, 777);
                assert_eq!(found.file_reference, [4, 5, 6]);
            }
        }
    }

    #[test]
    fn stickers_without_thumbs_keep_the_original_only() {
        let document = sticker_document("application/x-tgsticker");
        let raw = with_media(11, document_media(document, false, false));

        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");

        assert_eq!(message.kind, MessageKind::Sticker);
        assert!(message.media.unwrap().thumbnail.is_none());
    }

    #[test]
    fn other_documents_are_files_with_their_name() {
        let filename =
            tl::enums::DocumentAttribute::Filename(tl::types::DocumentAttributeFilename {
                file_name: "report.pdf".to_string(),
            });
        let document = document(vec![filename], "application/pdf");
        let raw = with_media(12, document_media(document, false, false));

        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");
        let media = message.media.expect("file has media");

        assert_eq!(message.kind, MessageKind::File);
        assert_eq!(media.file_name.as_deref(), Some("report.pdf"));
    }

    #[test]
    fn locations_become_a_geo_body_without_media() {
        let geo = tl::enums::MessageMedia::Geo(tl::types::MessageMediaGeo {
            geo: tl::enums::GeoPoint::Point(tl::types::GeoPoint {
                long: 13.405,
                lat: 52.52,
                access_hash: 0,
                accuracy_radius: None,
            }),
        });
        let raw = with_media(13, geo);

        let message = message_from_raw(&raw, "u7", None, None).expect("mapped");

        assert_eq!(message.kind, MessageKind::Location);
        assert_eq!(message.body.as_deref(), Some("geo:52.52,13.405"));
        assert!(message.media.is_none());
    }

    #[test]
    fn service_messages_describe_the_action() {
        let service = tl::enums::Message::Service(tl::types::MessageService {
            out: false,
            mentioned: false,
            media_unread: false,
            reactions_are_possible: false,
            silent: false,
            post: false,
            legacy: false,
            id: 44,
            from_id: Some(user_peer(7)),
            peer_id: tl::types::PeerChat { chat_id: 55 }.into(),
            saved_peer_id: None,
            reply_to: None,
            date: 1_700_000_100,
            action: tl::types::MessageActionChatCreate {
                title: "Studio".to_string(),
                users: vec![7, 8],
            }
            .into(),
            reactions: None,
            ttl_period: None,
        });

        let message = message_from_raw(&service, "c55", None, None).expect("service messages map");

        assert_eq!(message.kind, MessageKind::System);
        assert_eq!(
            message.body.as_deref(),
            Some("created the group \"Studio\"")
        );
        assert_eq!(message.sender_remote_id, "u7");
        assert_eq!(message.sent_at, 1_700_000_100_000);
    }

    #[test]
    fn channel_service_messages_use_the_pinned_phrasing() {
        let action = tl::enums::MessageAction::PinMessage;

        assert_eq!(service_body(&action), "pinned a message");
    }

    #[test]
    fn cursors_round_trip_and_reject_garbage() {
        let cursor = ChatCursor {
            folder: 1,
            date: 1_700_000_000,
            id: 4242,
            peer: Some("ch77".to_string()),
        };

        let encoded = encode_cursor(&cursor);

        assert_eq!(decode_cursor(&encoded).expect("decodes"), cursor);
        assert!(matches!(
            decode_cursor("not a cursor"),
            Err(ConnectorError::InvalidInput { .. })
        ));
    }

    #[test]
    fn login_code_channels_carry_the_expected_length() {
        let app =
            tl::enums::auth::SentCodeType::App(tl::types::auth::SentCodeTypeApp { length: 5 });
        let sms =
            tl::enums::auth::SentCodeType::Sms(tl::types::auth::SentCodeTypeSms { length: 6 });
        let email =
            tl::enums::auth::SentCodeType::EmailCode(tl::types::auth::SentCodeTypeEmailCode {
                apple_signin_allowed: false,
                google_signin_allowed: false,
                email_pattern: "a***@example.org".to_string(),
                length: 6,
                reset_available_period: None,
                reset_pending_date: None,
            });

        assert_eq!(code_channel(&app), (CodeChannel::App, Some(5)));
        assert_eq!(code_channel(&sms), (CodeChannel::Sms, Some(6)));
        assert_eq!(code_channel(&email), (CodeChannel::Email, Some(6)));
    }

    #[test]
    fn mime_types_come_from_known_extensions() {
        assert_eq!(mime_from_name("photo.PNG"), "image/png");
        assert_eq!(mime_from_name("clip.mp4"), "video/mp4");
        assert_eq!(mime_from_name("note.opus"), "audio/ogg");
        assert_eq!(mime_from_name("README"), "application/octet-stream");
        assert_eq!(mime_from_name("x.unknown"), "application/octet-stream");
    }

    fn ogg_page(granule: u64) -> Vec<u8> {
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0); // version
        page.push(0); // header type
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&[0u8; 8]); // serial, sequence, checksum, segments
        page
    }

    #[test]
    fn ogg_duration_uses_the_last_granule_at_48_khz() {
        let mut data = ogg_page(u64::MAX);
        data.extend_from_slice(&ogg_page(48_000 * 3));

        assert_eq!(ogg_duration(&data), Some(Duration::from_secs(3)));
    }

    #[test]
    fn ogg_duration_is_absent_for_other_data() {
        assert_eq!(ogg_duration(b"not an ogg file"), None);
        assert_eq!(ogg_duration(&[]), None);
    }

    #[test]
    fn message_ids_must_be_numbers() {
        assert_eq!(parse_msg_id("42").unwrap(), 42);
        assert!(matches!(
            parse_msg_id("abc"),
            Err(ConnectorError::InvalidInput { .. })
        ));
        assert!(matches!(
            parse_msg_id(""),
            Err(ConnectorError::InvalidInput { .. })
        ));
    }

    #[test]
    fn photo_mimes_are_sent_as_photos_except_gifs() {
        assert!(is_photo_mime("image/jpeg"));
        assert!(is_photo_mime("image/png"));
        assert!(!is_photo_mime("image/gif"));
        assert!(!is_photo_mime("application/pdf"));
    }

    #[test]
    fn input_media_picks_photo_or_document_by_mime() {
        let file = || {
            tl::enums::InputFile::File(tl::types::InputFile {
                id: 1,
                parts: 1,
                name: "a".to_string(),
                md5_checksum: String::new(),
            })
        };
        assert!(matches!(
            input_media(file(), "a.jpg", "image/jpeg", None),
            tl::enums::InputMedia::UploadedPhoto(_)
        ));
        let tl::enums::InputMedia::UploadedDocument(document) =
            input_media(file(), "a.gif", "image/gif", None)
        else {
            panic!("a gif must be sent as a document");
        };
        assert_eq!(document.mime_type, "image/gif");
        assert_eq!(document.attributes.len(), 1);
    }

    #[test]
    fn audio_clips_carry_their_length_and_whether_they_are_voice_notes() {
        let file = || {
            tl::enums::InputFile::File(tl::types::InputFile {
                id: 1,
                parts: 1,
                name: "v.ogg".to_string(),
                md5_checksum: String::new(),
            })
        };

        let tl::enums::InputMedia::UploadedDocument(document) = input_media(
            file(),
            "v.ogg",
            "audio/ogg",
            Some(AudioTag::Track(Duration::from_secs(7))),
        ) else {
            panic!("an ogg must be sent as a document");
        };
        assert_eq!(document.attributes.len(), 2);
        assert!(matches!(
            &document.attributes[1],
            tl::enums::DocumentAttribute::Audio(audio) if audio.duration == 7 && !audio.voice
        ));

        // MEDIA-4: a recorded clip must go out as a voice note, not as a music track.
        let tl::enums::InputMedia::UploadedDocument(document) = input_media(
            file(),
            "clip.ogg",
            "audio/ogg",
            Some(AudioTag::Voice(Duration::from_secs(3))),
        ) else {
            panic!("a voice note must be sent as a document");
        };
        assert!(matches!(
            &document.attributes[1],
            tl::enums::DocumentAttribute::Audio(audio) if audio.duration == 3 && audio.voice
        ));
    }

    #[test]
    fn old_pointer_without_set_decodes() {
        let old_json = r#"{"kind":"document","chat":"u7","msg":11,"id":777,"access_hash":8001,"file_reference":"BAUG","dc_id":2,"thumb":"","size":55000}"#;

        let pointer = decode_pointer(old_json).expect("old pointer without `set` decodes");

        assert_eq!(pointer.kind, PointerKind::Document);
        assert_eq!(pointer.chat, "u7");
        assert_eq!(pointer.msg, 11);
        assert_eq!(pointer.id, 777);
        assert_eq!(pointer.access_hash, 8001);
        assert_eq!(pointer.file_reference, "BAUG");
        assert_eq!(pointer.dc_id, Some(2));
        assert_eq!(pointer.thumb, "");
        assert_eq!(pointer.size, Some(55_000));
        assert_eq!(pointer.set, None);
    }

    #[test]
    fn sticker_pointer_round_trips() {
        let pointer = MediaPointer {
            kind: PointerKind::Sticker,
            chat: String::new(),
            msg: 0,
            id: 9_901,
            access_hash: 42_002,
            file_reference: BASE64.encode([9, 8, 7]),
            dc_id: Some(4),
            thumb: "m".to_string(),
            size: Some(12_345),
            set: Some(StickerSetPointer {
                id: 500,
                access_hash: 600,
            }),
        };

        let encoded = encode_pointer(&pointer);
        let decoded = decode_pointer(&encoded).expect("sticker pointer decodes");
        assert_eq!(decoded, pointer);

        // Pack sticker locations need no resolved peer.
        let location = pointer_location(&decoded, None).expect("sticker location needs no peer");
        assert_eq!(location.dc_id, Some(4));
        assert_eq!(location.size, Some(12_345));
        let tl::enums::InputFileLocation::InputDocumentFileLocation(found) = location.location
        else {
            panic!("expected InputDocumentFileLocation");
        };
        assert_eq!(found.id, 9_901);
        assert_eq!(found.access_hash, 42_002);
        assert_eq!(found.file_reference, vec![9, 8, 7]);
        assert_eq!(found.thumb_size, "m");

        let input_doc = pointer_input_document(&decoded).expect("input document");
        let tl::enums::InputDocument::Document(doc) = input_doc else {
            panic!("expected InputDocument::Document");
        };
        assert_eq!(doc.id, 9_901);
        assert_eq!(doc.access_hash, 42_002);
        assert_eq!(doc.file_reference, vec![9, 8, 7]);

        // Refreshing from `messages.getStickerSet` updates `file_reference` and preserves `thumb`.
        let mut expired = decoded.clone();
        expired.file_reference = BASE64.encode([0, 0, 0]);
        let set_response = tl::enums::messages::StickerSet::Set(tl::types::messages::StickerSet {
            set: tl::enums::StickerSet::Set(tl::types::StickerSet {
                archived: false,
                official: false,
                masks: false,
                emojis: false,
                text_color: false,
                channel_emoji_status: false,
                creator: false,
                installed_date: None,
                id: 500,
                access_hash: 600,
                title: "Demo".to_string(),
                short_name: "demo".to_string(),
                thumbs: None,
                thumb_dc_id: None,
                thumb_version: None,
                thumb_document_id: None,
                count: 1,
                hash: 1,
            }),
            packs: Vec::new(),
            keywords: Vec::new(),
            documents: vec![tl::enums::Document::Document(tl::types::Document {
                id: 9_901,
                access_hash: 42_002,
                file_reference: vec![9, 8, 7],
                date: 1_700_000_000,
                mime_type: "image/webp".to_string(),
                size: 12_345,
                thumbs: None,
                video_thumbs: None,
                dc_id: 4,
                attributes: Vec::new(),
            })],
        });
        let refreshed =
            refreshed_sticker_pointer(&set_response, &expired).expect("refreshes from set");
        assert_eq!(refreshed, decoded);
        assert_eq!(refreshed.thumb, "m");
    }
}
