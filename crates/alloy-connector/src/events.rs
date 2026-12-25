//! Events a connector pushes to its host after [`crate::Connector::start`].
//!
//! The event stream is the only way remote state changes reach the client; there is no polling.
//! The host applies each event to the local store, in order, and re-derives what the UI shows.

use serde::{Deserialize, Serialize};

use crate::types::{RemoteChat, RemoteMessage, SessionBlob};

/// Live connection state of a connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectionState {
    /// Connector is establishing the session.
    Connecting,
    /// Updates are flowing.
    Online,
    /// Live updates stopped; this connector is actively retrying on its own. `reason` is shown to
    /// the user.
    ///
    /// A connector must only emit `Offline` while it is actively retrying (or immediately starting
    /// a retry). It must never report `next_retry_millis` for a wait it does not actually serve.
    /// When [`crate::Connector::start`] returns `Err(..)`, the caller owns retrying and reporting
    /// status, so the connector must not emit a retry schedule it will not execute. When a running
    /// connector stops retrying without needing a fresh login, emit
    /// [`ConnectionState::Disconnected`] instead.
    ///
    /// `attempt` is the 1-based count of failed attempts in the connector's own retry loop, so a
    /// host can report real progress instead of a constant "retrying". It is `None` when the
    /// connector does not count its attempts; hosts then assume the first one.
    ///
    /// `next_retry_millis` is how long *this connector* will wait before that attempt, in
    /// milliseconds. Only the connector knows its own backoff, so a number here is authoritative
    /// and the host never guesses over it. It is `None` when the connector cannot say, and the
    /// host then estimates from `attempt`.
    Offline {
        reason: String,
        #[serde(default)]
        attempt: Option<u32>,
        #[serde(default)]
        next_retry_millis: Option<u64>,
    },
    /// Live updates stopped and this connector is not retrying automatically. `reason` is shown to
    /// the user; recovery requires an explicit reconnect ([`crate::Connector::start`]).
    Disconnected { reason: String },
    /// The stored session is dead. No automatic retry happens; the host must run login again.
    NeedsRelogin,
}

/// One remote change, in the order the connector observed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// Events are sent whole through the channel and across the sidecar wire; boxing the large
// variants would only add pointer chasing to the consumer.
#[allow(clippy::large_enum_variant)]
pub enum ConnectorEvent {
    /// Connection state changed.
    Connection {
        state: ConnectionState,
    },
    /// A chat appeared or its metadata changed (title, avatar, unread count, pin, mute, archive).
    ChatUpserted {
        chat: RemoteChat,
    },
    /// A chat disappeared (left, deleted, or no longer visible to the account).
    ChatRemoved {
        remote_chat_id: String,
    },
    /// A new message. Echoes of locally sent messages carry the same `txn_id` as the
    /// [`crate::OutgoingMessage`] they answer.
    Message {
        message: RemoteMessage,
    },
    /// A known message was edited. The full body replaces the stored one; `edited_at` moves.
    MessageEdited {
        remote_chat_id: String,
        remote_msg_id: String,
        body: Option<String>,
        formatted: Option<String>,
        edited_at: i64,
    },
    /// A message was deleted, locally or for everyone.
    MessageDeleted {
        remote_chat_id: String,
        remote_msg_id: String,
    },
    /// A chat was pinned or unpinned on the network. A newly pinned chat goes to the top of the
    /// pinned list, as every network does it; the order of the others is unchanged.
    ChatPinned {
        remote_chat_id: String,
        pinned: bool,
    },
    /// The network reported the full pinned list, top to bottom. Every chat named is pinned in
    /// that order; a chat the host had pinned on this network and is not named here is unpinned.
    PinnedChatsReordered {
        remote_chat_ids: Vec<String>,
    },
    /// A message was pinned or unpinned in its chat.
    MessagePinned {
        remote_chat_id: String,
        remote_msg_id: String,
        pinned: bool,
    },
    /// A participant added or removed a reaction.
    Reaction {
        remote_chat_id: String,
        remote_msg_id: String,
        sender_remote_id: String,
        emoji: String,
        added: bool,
    },
    /// A participant read the chat up to a given message.
    ReadMarker {
        remote_chat_id: String,
        remote_user_id: String,
        up_to_remote_msg_id: String,
    },
    /// Bytes of an outgoing attachment the network has taken so far, keyed by the
    /// [`crate::OutgoingMessage::txn_id`] it belongs to.
    ///
    /// Progress is best-effort and droppable: a connector emits it at its own pace, the last event
    /// carries `sent_bytes == total_bytes`, and a host that is not showing a progress bar may
    /// discard it. A host must not treat a missing event as a stalled upload.
    UploadProgress {
        txn_id: String,
        sent_bytes: u64,
        total_bytes: u64,
    },
    /// A participant started or stopped typing.
    Typing {
        remote_chat_id: String,
        remote_user_id: String,
        typing: bool,
    },
    /// The connector rotated its own credentials. The host must persist this blob, replacing the
    /// previous one, or the next launch will need a fresh login.
    SessionUpdated {
        session: SessionBlob,
    },
    StickersChanged,
}
