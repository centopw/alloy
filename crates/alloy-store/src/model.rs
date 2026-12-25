//! Records and closed vocabularies exchanged by the store and its callers.
//!
//! Every enum mirrors a `CHECK` constraint in the schema and serialises to the same lowercase
//! string used on the wire, so records can be embedded in `event_log` payloads without a second
//! mapping layer.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::StoreError;

macro_rules! text_enum {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl FromStr for $name {
            type Err = StoreError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    $($text => Ok(Self::$variant),)+
                    other => Err(StoreError::InvalidValue {
                        field: stringify!($name),
                        value: other.to_owned(),
                    }),
                }
            }
        }

        impl rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(rusqlite::types::ToSqlOutput::from(self.as_str()))
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(
                value: rusqlite::types::ValueRef<'_>,
            ) -> rusqlite::types::FromSqlResult<Self> {
                let text = value.as_str()?;
                text.parse().map_err(|err: StoreError| {
                    rusqlite::types::FromSqlError::Other(Box::new(err))
                })
            }
        }
    };
}

text_enum!(Network {
    Telegram => "telegram",
    Messenger => "messenger",
    Fake => "fake",
});

text_enum!(AccountState {
    Pending => "pending",
    Active => "active",
    NeedsRelogin => "needs_relogin",
    Disabled => "disabled",
});

text_enum!(ChatKind {
    Direct => "direct",
    Group => "group",
    Channel => "channel",
});

text_enum!(MessageKind {
    Text => "text",
    Image => "image",
    Video => "video",
    Audio => "audio",
    Voice => "voice",
    File => "file",
    Sticker => "sticker",
    Location => "location",
    System => "system",
});

text_enum!(SendState {
    Queued => "queued",
    Sending => "sending",
    Sent => "sent",
    Delivered => "delivered",
    Read => "read",
    Failed => "failed",
});

text_enum!(OutboxOp {
    Send => "send",
    Edit => "edit",
    Delete => "delete",
    React => "react",
    Unreact => "unreact",
    Read => "read",
    Typing => "typing",
});

text_enum!(OutboxState {
    Pending => "pending",
    InFlight => "in_flight",
    Done => "done",
    Failed => "failed",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub account_id: String,
    pub network: Network,
    pub remote_user_id: Option<String>,
    pub display_name: Option<String>,
    pub avatar_media_id: Option<String>,
    pub state: AccountState,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Whether one account has an encrypted history archive, and whether this device is enrolled.
///
/// Messenger reports both flags in the login `done` step only. A launch from the stored session
/// never logs in again, so the host mirrors the flags here to know whether to offer the PIN; the
/// archive device itself stays in the connector's sealed session blob.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCapabilities {
    pub pin_backup: bool,
    pub enrolled: bool,
}

/// Fields a caller supplies when linking a new account. `account_id` is generated unless the
/// caller already allocated one (the engine names the account's directory before login ends).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    pub account_id: Option<String>,
    pub network: Network,
    pub remote_user_id: Option<String>,
    pub display_name: Option<String>,
    pub state: AccountState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatRecord {
    pub chat_id: String,
    pub account_id: String,
    pub remote_chat_id: String,
    pub kind: ChatKind,
    pub title: Option<String>,
    pub avatar_media_id: Option<String>,
    pub last_message_id: Option<String>,
    pub last_activity_at: Option<i64>,
    pub unread_count: i64,
    pub mention_count: i64,
    pub is_pinned: bool,
    /// Position among the account's pinned chats, `0` at the top; `None` when not pinned.
    #[serde(default)]
    pub pin_order: Option<i64>,
    pub is_archived: bool,
    pub is_muted: bool,
    pub muted_until: Option<i64>,
    pub is_marked_unread: bool,
    pub draft: Option<String>,
    pub local_tags: Vec<String>,
    /// When `local_tags` last changed, for last-write-wins merges of a configuration bundle.
    #[serde(default)]
    pub tags_updated_at: i64,
    pub note: Option<String>,
    /// The remote id of the forum this chat is a topic of; `None` for every chat that is not one.
    #[serde(default)]
    pub parent_remote_chat_id: Option<String>,
    /// Whether this chat is a forum container whose topics are its conversations.
    #[serde(default)]
    pub is_forum: bool,
    #[serde(default)]
    pub stickers_as_photos: bool,
}

/// Remote chat fields that sync may refresh. User-owned flags (pin, archive, draft, ...) are never
/// touched by an upsert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatUpsert {
    pub account_id: String,
    pub remote_chat_id: String,
    pub kind: ChatKind,
    pub title: Option<String>,
    pub avatar_media_id: Option<String>,
    pub last_message_id: Option<String>,
    pub last_activity_at: Option<i64>,
    /// The remote id of the forum this chat is a topic of; `None` for a chat that is not one.
    pub parent_remote_chat_id: Option<String>,
    /// Whether this chat is a forum container.
    pub is_forum: bool,
    pub stickers_as_photos: bool,
}

/// User-owned chat state. `None` keeps the stored value; `Some(None)` clears a nullable column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatFlagsUpdate {
    pub is_pinned: Option<bool>,
    pub is_archived: Option<bool>,
    /// `Some(None)` unmutes, `Some(Some(ts))` mutes until `ts` (use `i64::MAX` for "forever").
    /// `is_muted` follows this field.
    pub muted_until: Option<Option<i64>>,
    pub is_marked_unread: Option<bool>,
    pub draft: Option<Option<String>>,
    pub tags: Option<Vec<String>>,
    /// Stamp for a `tags` change; `None` stamps the write time. Ignored when `tags` is `None`.
    pub tags_updated_at: Option<i64>,
    pub note: Option<Option<String>>,
}

/// One member of a chat as the network reports them. Identity is `(chat_id, remote_user_id)`;
/// names, avatars and roles are refreshed by sync, never owned by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParticipantRecord {
    pub chat_id: String,
    pub remote_user_id: String,
    pub display_name: Option<String>,
    pub username: Option<String>,
    pub avatar_media_id: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessageRecord {
    pub message_id: String,
    pub chat_id: String,
    pub remote_msg_id: Option<String>,
    pub txn_id: Option<String>,
    pub sender_remote_id: String,
    pub is_own: bool,
    pub sent_at: i64,
    pub edited_at: Option<i64>,
    pub deleted_at: Option<i64>,
    pub kind: MessageKind,
    pub body: Option<String>,
    pub formatted: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub media_id: Option<String>,
    pub send_state: Option<SendState>,
    pub extra: Option<serde_json::Value>,
    /// Whether the message is pinned in its chat.
    #[serde(default)]
    pub is_pinned: bool,
}

/// Message fields for insert-or-update. Identity resolution order: `message_id`, then `txn_id`
/// (reconciles a local queued row with its remote echo), then `(chat_id, remote_msg_id)`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMessage {
    pub chat_id: String,
    /// Local id; generated when absent.
    pub message_id: Option<String>,
    pub remote_msg_id: Option<String>,
    /// Client-generated id shared by the outbox row and the local placeholder.
    pub txn_id: Option<String>,
    pub sender_remote_id: String,
    pub is_own: bool,
    pub sent_at: i64,
    pub edited_at: Option<i64>,
    pub kind: MessageKind,
    pub body: Option<String>,
    pub formatted: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub media_id: Option<String>,
    pub send_state: Option<SendState>,
    pub extra: Option<serde_json::Value>,
}

/// One attachment known to the database. Identity is `(account_id, remote_ref)`: the same network
/// file is one row per account, cached once on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRecord {
    pub media_id: String,
    pub account_id: String,
    pub remote_ref: String,
    pub mime: Option<String>,
    pub size_bytes: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
    pub file_name: Option<String>,
    pub local_path: Option<String>,
    pub sha256: Option<String>,
    pub fetched_at: Option<i64>,
    /// The network's thumbnail reference (opaque, never parsed by the host).
    pub thumbnail_ref: Option<String>,
    /// The preview's own type, which can differ from `mime`.
    pub thumbnail_mime: Option<String>,
    /// The cached thumbnail file, separate from `local_path`.
    pub thumbnail_path: Option<String>,
    pub catalogue_sticker_id: Option<String>,
}

/// Metadata a connector reports for a `MediaRef`. `insert_media` dedupes on
/// `(account_id, remote_ref)` and refreshes these fields without touching the cache columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMedia {
    pub account_id: String,
    pub remote_ref: String,
    pub mime: Option<String>,
    pub size_bytes: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
    pub file_name: Option<String>,
    pub thumbnail_ref: Option<String>,
    pub thumbnail_mime: Option<String>,
    pub catalogue_sticker_id: Option<String>,
}

/// One chat whose archived media is still stored behind a plain HTTP(S) reference.
///
/// Rows written before the archive kept its `e2ee:` reference name the archive's CDN URL as
/// `remote_ref`, so the cached file is the network's ciphertext rather than the attachment. The
/// repair pass re-applies those messages from the network; nothing is rewritten in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveMediaRepairChat {
    pub chat_id: String,
    pub remote_chat_id: String,
    /// `sent_at` of the oldest message whose media still carries a plain reference: paging to
    /// repair the chat can stop once it reaches that point.
    pub oldest_sent_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionRecord {
    pub message_id: String,
    pub sender_remote_id: String,
    pub emoji: String,
    pub reacted_at: i64,
}

/// How far one participant has read in a chat. The store keeps the newest marker per
/// `(chat_id, remote_user_id)`, so an out-of-order older update never rewinds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadMarkerRecord {
    pub chat_id: String,
    pub remote_user_id: String,
    pub up_to_message_id: String,
    pub read_at: i64,
}

/// Which messages a media browser wants: attachments, documents, or text carrying a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomMediaQuery {
    Media,
    Files,
    Links,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboxItem {
    pub txn_id: String,
    pub account_id: String,
    pub chat_id: String,
    pub op: OutboxOp,
    pub payload: serde_json::Value,
    pub state: OutboxState,
    pub attempts: i64,
    pub next_attempt_at: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewOutboxItem {
    /// Client-generated UUID; generated when absent.
    pub txn_id: Option<String>,
    pub account_id: String,
    pub chat_id: String,
    pub op: OutboxOp,
    pub payload: serde_json::Value,
    pub next_attempt_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRecord {
    pub seq: i64,
    pub account_id: String,
    pub chat_id: Option<String>,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub account_id: String,
    pub chat_id: Option<String>,
    pub kind: String,
    pub payload: serde_json::Value,
}

/// Sender profile attached to a message in [`BatchMessageItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchSender {
    pub username: Option<String>,
    pub remote_user_id: String,
    pub display_name: String,
    pub avatar: Option<NewMedia>,
}

/// One message to ingest as part of a [`BatchMessageIngest`] transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchMessageItem {
    pub remote_chat_id: String,
    pub remote_msg_id: String,
    pub txn_id: Option<String>,
    pub sender_remote_id: String,
    pub sender: Option<BatchSender>,
    pub is_own: bool,
    pub sent_at: i64,
    pub edited_at: Option<i64>,
    pub kind: MessageKind,
    pub body: Option<String>,
    pub formatted: Option<String>,
    pub reply_to_remote_msg_id: Option<String>,
    pub media: Option<NewMedia>,
    pub pinned: bool,
}

/// Store-owned batch payload for bulk message ingestion (backfill, initial sync, archive repair).
#[derive(Debug, Clone, PartialEq)]
pub struct BatchMessageIngest {
    pub account_id: String,
    /// When true, the network is authoritative for pin state in both directions; when false,
    /// local pins are preserved and only `pinned == true` updates the row.
    pub network_pins: bool,
    /// When true, newly arrived messages from other senders increment the chat's unread counter.
    pub count_unread: bool,
    pub items: Vec<BatchMessageItem>,
}

/// Result of a committed [`Store::ingest_messages_batch`](crate::Store::ingest_messages_batch) call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchIngestOutcome {
    /// Deduplicated local `chat_id`s touched by the batch, in first-seen order.
    pub affected_chat_ids: Vec<String>,
    /// Number of messages processed in the batch.
    pub messages_processed: usize,
}

/// One read marker carried inside a [`MirrorChatImport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorReadMarkerImport {
    pub remote_user_id: String,
    pub up_to_message_id: String,
    pub read_at: i64,
}

/// One mirrored chat to import as part of [`MirrorImportBatch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorChatImport {
    pub account_id: String,
    pub remote_chat_id: String,
    pub kind: ChatKind,
    pub title: Option<String>,
    pub last_activity_at: Option<i64>,
    pub unread_count: i64,
    pub mention_count: i64,
    pub read_markers: Vec<MirrorReadMarkerImport>,
}

/// One mirrored message to import as part of [`MirrorImportBatch`].
#[derive(Debug, Clone, PartialEq)]
pub struct MirrorMessageImport {
    pub chat_remote_id: String,
    pub message_id: String,
    pub remote_msg_id: Option<String>,
    pub sender_remote_id: String,
    pub is_own: bool,
    pub sent_at: i64,
    pub edited_at: Option<i64>,
    pub deleted_at: Option<i64>,
    pub kind: MessageKind,
    pub body: Option<String>,
    pub formatted: Option<String>,
    pub reply_to_message_id: Option<String>,
}

/// Store-owned payload for [`Store::import_mirror_batch`](crate::Store::import_mirror_batch).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MirrorImportBatch {
    pub chats: Vec<MirrorChatImport>,
    pub messages: Vec<MirrorMessageImport>,
}

/// Result of a committed [`Store::import_mirror_batch`](crate::Store::import_mirror_batch) call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MirrorImportOutcome {
    /// Deduplicated local `chat_id`s touched by the import, in first-seen order.
    pub affected_chat_ids: Vec<String>,
    /// Number of SQLite transactions committed to apply the mirror.
    pub transactions: usize,
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

text_enum!(StickerFormat { Static => "static", Lottie => "lottie", Video => "video" });
text_enum!(StickerPackKind { TelegramSet => "telegram_set", TelegramFavourites => "telegram_favourites", TelegramRecent => "telegram_recent", Saved => "saved" });
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerRecord {
    pub sticker_id: String,
    pub pack_id: String,
    pub position: i64,
    pub remote_id: Option<String>,
    pub emoji: Option<String>,
    pub format: StickerFormat,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub native_ref: Option<String>,
    pub native_account_id: Option<String>,
    pub catalogue_id: Option<String>,
    pub media_id: Option<String>,
    pub file_path: Option<String>,
    pub animated_path: Option<String>,
    pub still_path: Option<String>,
    pub created_at: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackRecord {
    pub pack_id: String,
    pub account_id: Option<String>,
    pub kind: StickerPackKind,
    pub remote_set_id: Option<String>,
    pub short_name: Option<String>,
    pub title: String,
    pub position: i64,
    pub remote_hash: Option<String>,
    pub stickers: Vec<StickerRecord>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPackSticker {
    pub remote_id: String,
    pub native_ref: String,
    pub media_id: Option<String>,
    pub emoji: Option<String>,
    pub format: StickerFormat,
    pub width: Option<i64>,
    pub height: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStickerPack {
    pub kind: StickerPackKind,
    pub remote_set_id: Option<String>,
    pub short_name: Option<String>,
    pub title: String,
    pub position: i64,
    pub remote_hash: Option<String>,
    pub stickers: Vec<NewPackSticker>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSavedSticker {
    pub native_ref: Option<String>,
    pub native_account_id: Option<String>,
    pub catalogue_id: Option<String>,
    pub file_path: String,
    pub emoji: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub format: StickerFormat,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_round_trip() {
        for network in [Network::Telegram, Network::Messenger, Network::Fake] {
            assert_eq!(network.as_str().parse::<Network>().unwrap(), network);
        }
        assert_eq!(
            "needs_relogin".parse::<AccountState>().unwrap(),
            AccountState::NeedsRelogin
        );
        assert_eq!(
            "in_flight".parse::<OutboxState>().unwrap(),
            OutboxState::InFlight
        );
        assert!(matches!(
            "unknown".parse::<MessageKind>(),
            Err(StoreError::InvalidValue { .. })
        ));
    }
}
