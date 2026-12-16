//! Engine IPC protocol, version 2.
//!
//! Alloy connects personal Telegram and Messenger accounts from the device and keeps every byte in
//! a local SQLite store, so every id crossing this boundary is local: `AccountId`, `RoomId` and
//! `EventId` name rows in `alloy-store`, never objects on a network. Remote ids stay opaque strings
//! inside `UserId` and media references, exactly as the network produced them.
//!
//! The shell sends one [`EngineCommand`] and receives one [`EngineResponse`]; live updates arrive as
//! [`EngineEvent`]s. Login is a state machine the connector drives: the engine relays each
//! [`LoginStepDto`] to the UI and forwards the user's answer back as a [`LoginInputDto`].

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use specta::{Type, Types};
use specta_typescript::{Number, Typescript};

// === Core Identifiers ===

/// Local account id: the `accounts.account_id` row of the on-device store (UUID v4 string).
///
/// Never produced by a network; the store assigns it when an account is created.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct AccountId(pub String);

/// Local chat id: the `chats.chat_id` row of the on-device store.
///
/// One chat belongs to one account; the network-side chat id stays inside the engine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct RoomId(pub String);

/// Local message id: the `messages.message_id` row of the on-device store.
///
/// Stable across edits and restarts; the network-side message id stays inside the engine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct EventId(pub String);

/// A remote user id, opaque and used verbatim.
///
/// Never parsed or concatenated: the network assigns it and only the connector interprets it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct UserId(pub String);

/// Id of a live subscription created by `SubscribeRoomList` or `SubscribeTimeline`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct SubscriptionId(pub String);

/// Engine-generated id of one in-progress login attempt.
///
/// The engine returns it with every `LoginStep` and the UI passes it back with `SubmitLogin` and
/// `CancelLogin`; it is meaningless once the attempt ended.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct LoginId(pub String);

// === Networks and Accounts ===

/// A network Alloy can connect a personal account to.
///
/// `Fake` exists only for the deterministic test connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Telegram,
    Messenger,
    Fake,
}

/// One network the engine can offer, and whether it is ready for a login right now.
///
/// Telegram is always listed: `ready: false` with a [`NetworkSetupDto`] names what the user still
/// has to enter. Networks this build does not ship (the Messenger sidecar is missing) are absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkInfoDto {
    pub network: Network,
    /// `BeginLogin` can start now; `false` means `setup` explains what is missing.
    pub ready: bool,
    /// The setup block: credentials still missing, and the network's runtime settings.
    ///
    /// Changing a setting never changes `ready`, and it applies to the next connector the engine
    /// creates; a running account keeps the settings it was started with. `None` only when the
    /// network needs no input and declares no settings.
    pub setup: Option<NetworkSetupDto>,
}

/// What a network asks the user for: credentials it cannot work without, and the knobs it lets
/// the person change at runtime.
///
/// The two are deliberately separate. A credential identifies the application and never carries a
/// value on the wire; a setting is a choice that is read back, and each declared setting is the
/// complete list of what `SetNetworkSetting` accepts for that key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkSetupDto {
    pub kind: NetworkSetupKind,
    /// Page where the user registers the credentials, opened in a browser. Empty when the network
    /// registers nothing there.
    pub app_url: String,
    /// Credentials to collect, in display order. Never carries a value: the wire type has none.
    pub credentials: Vec<NetworkSetupFieldDto>,
    /// Runtime settings, in display order, with the value in effect.
    pub settings: Vec<NetworkSettingDto>,
}

/// Which setup a [`NetworkSetupDto`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NetworkSetupKind {
    /// The application `api_id`/`api_hash` pair from <https://my.telegram.org/apps>.
    TelegramApp,
    /// Messenger's own runtime settings; it asks for no credential here.
    Messenger,
}

/// One input a [`NetworkSetupDto`] collects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkSetupFieldDto {
    /// Key the setup command expects, e.g. `"api_id"`.
    pub key: String,
    /// Human-readable input label.
    pub label: String,
    /// The value is a credential: mask it while typing and never echo it back.
    pub secret: bool,
}

/// One runtime knob of a network, with the value in effect.
///
/// `SetNetworkSetting` accepts only the keys the network declares, and an empty value clears the
/// stored one so the default (if any) applies again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkSettingDto {
    /// Key `SetNetworkSetting` and `ClearNetworkSetting` expect, e.g. `"proxy"`.
    pub key: String,
    /// Human-readable label.
    pub label: String,
    /// How the value is edited and validated.
    pub kind: NetworkSettingKind,
    /// Allowed values for [`NetworkSettingKind::Choice`]; empty for the other kinds.
    pub options: Vec<NetworkSettingOptionDto>,
    /// The value in effect: the stored one, else the declared default, else `None`. A
    /// [`NetworkSettingKind::Secret`] setting never carries its value.
    pub value: Option<String>,
}

/// One allowed value of a [`NetworkSettingKind::Choice`] setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NetworkSettingOptionDto {
    /// Value `SetNetworkSetting` stores.
    pub value: String,
    /// Human-readable label.
    pub label: String,
}

/// How a [`NetworkSettingDto`] is edited and stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NetworkSettingKind {
    /// Free text, persisted in the engine's settings file.
    Text,
    /// Free text sealed in the OS keyring; never returned and never written in the clear.
    Secret,
    /// Exactly one of the declared options.
    Choice,
}

/// Where the Telegram application pair in effect came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TelegramAppSource {
    /// Entered in the app and sealed in the OS keyring.
    Runtime,
    /// Exported as `ALLOY_TELEGRAM_API_ID`/`ALLOY_TELEGRAM_API_HASH` (developer override).
    Environment,
    /// Nothing is configured; a Telegram login cannot start.
    None,
}

/// The Telegram application hash (`api_hash` from <https://my.telegram.org/apps>), a credential.
///
/// The wire shape stays a plain string, but [`fmt::Debug`] prints `<redacted>`: no log line, panic
/// message or `{:?}` of [`EngineCommand`] can leak it. Read the value only where the network or the
/// keyring needs it, through [`ApiHash::expose`].
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ApiHash(String);

impl ApiHash {
    /// Wraps a hash as entered; trimming and validation belong to the engine, not the wire type.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The hash itself, for the one place that hands it to the network or the secret store.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// True when nothing was entered.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for ApiHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ApiHash({REDACTED})")
    }
}

/// The six-digit PIN that opens the account's encrypted history archive.
///
/// The wire shape stays a plain string, but [`fmt::Debug`] prints `<redacted>`: no log line, panic
/// message or `{:?}` of [`EngineCommand`] can leak it. The engine hands the digits to the connector
/// once and stores nothing.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct HistoryPin(String);

impl HistoryPin {
    /// Wraps a PIN as entered; validation belongs to the engine, not the wire type.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The digits themselves, for the one call that hands them to the connector.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for HistoryPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HistoryPin({REDACTED})")
    }
}

/// What `EnrolHistory` achieved, including the ways it can fall short.
///
/// These are expected outcomes, not command failures: the UI renders each one as its own message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HistoryEnrolmentOutcome {
    /// This device can now read the archive.
    Enrolled,
    /// The account has no PIN-protected encrypted archive.
    PinBackupUnavailable,
    /// The archive rejected the PIN; `attempts_remaining` tries are left.
    PinRejected { attempts_remaining: u32 },
    /// Too many wrong PINs: the archive is locked until the network unlocks it.
    LockedOut,
    /// The connector cannot enrol at all (an older sidecar, or a network without an archive).
    NotSupported,
}

/// Why paging returned no older messages from the network.
///
/// `Start` is an answer, not a failure: the conversation really begins here. Every other variant
/// says history exists (or may exist) but this device cannot show it, and names the reason so the
/// timeline can say it in one line instead of pretending the conversation began here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HistoryLimit {
    /// The oldest message the network holds was reached.
    Start,
    /// The account has no encrypted archive.
    NoBackup,
    /// The account has an archive but this device is not enrolled with its PIN.
    NotEnrolled,
    /// The archive rejected the PIN; `attempts_remaining` tries are left.
    PinRejected { attempts_remaining: u32 },
    /// The archive is locked after too many wrong PINs.
    LockedOut,
    /// This chat has no entry in the archive.
    NotInArchive,
    /// History could not be read for another reason (transport, unsupported page).
    Unreadable,
}

/// Lifecycle of one locally stored account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    /// Credentials were entered but the connector has not been started yet.
    Pending,
    /// The connector holds a valid session and syncs.
    Active,
    /// The stored session is dead; only a new login helps.
    NeedsRelogin,
    /// The user disabled the account; nothing syncs until it is enabled again.
    Disabled,
}

/// What the network behind an account lets Alloy do.
///
/// One flag per connector capability: `true` promises the matching command works, `false` promises
/// it fails with `EngineError::not_supported`. The UI hides an action instead of offering one that
/// fails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CapabilitiesDto {
    /// The network allows editing sent messages.
    pub edit: bool,
    /// How long after sending an edit is still accepted, in seconds. `None` with `edit: true`
    /// means no window the connector is aware of.
    #[specta(type = Option<Number>)]
    pub edit_window_secs: Option<u32>,
    /// The network allows deleting a message for every participant.
    pub delete_for_everyone: bool,
    /// The network supports reactions.
    pub reactions: bool,
    /// Maximum number of distinct reactions one user may add per message.
    pub max_reactions_per_user: Option<u8>,
    /// The network supports replies to a specific message.
    pub replies: bool,
    /// The network exposes message threads.
    pub threads: bool,
    /// The connector can send typing indicators.
    pub typing: bool,
    /// The network reports read receipts from other participants.
    pub read_receipts: bool,
    /// The network reports delivery receipts from other participants.
    pub delivered_receipts: bool,
    /// The connector can send and receive voice notes.
    pub voice: bool,
    /// The network supports polls.
    pub polls: bool,
    /// The network supports shared locations.
    pub location: bool,
    /// Largest attachment the network accepts, in bytes. `None` when unknown.
    #[specta(type = Option<Number>)]
    pub max_upload_bytes: Option<u64>,
    /// The network renders formatted text (`TimelineItemContent::TextMessage::formatted_body`).
    pub formatted_text: bool,
    /// Pinned chats and their order are kept on the network (`SetRoomPinned`,
    /// `ReorderPinnedRooms` reach the official apps). `false`: pins are local to this device.
    #[serde(default)]
    pub pin_chats: bool,
    /// Messages can be pinned for every participant (`SetMessagePinned`). `false`: a pinned
    /// message is local to this device.
    #[serde(default)]
    pub pin_messages: bool,
    /// The network has topics: a forum whose topics are separate conversations (Telegram forum
    /// supergroups). The UI nests the topics of a forum under its row.
    #[serde(default)]
    pub topics: bool,
    /// Whether the account has an encrypted history archive and this device can read it.
    pub history: HistoryCapabilitiesDto,
}

/// Whether an account has an encrypted message archive, and whether this device is enrolled in it.
///
/// Messenger keeps the history of encrypted chats in an archive opened by a six-digit PIN. Having
/// an archive is a property of the account; being enrolled is a property of this device. Neither
/// state is a failure, and the UI offers enrolment only while `pin_backup` is true and `enrolled`
/// is false.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HistoryCapabilitiesDto {
    /// The network holds a PIN-protected encrypted archive for this account.
    pub pin_backup: bool,
    /// This device is enrolled and can read the archive.
    pub enrolled: bool,
}

/// One connected account, as listed by `ListAccounts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Account {
    pub id: AccountId,
    pub network: Network,
    /// The network's id for the signed-in user; `None` until login finished.
    pub remote_user_id: Option<UserId>,
    pub display_name: Option<String>,
    pub avatar: Option<MediaSource>,
    pub state: AccountState,
    pub capabilities: CapabilitiesDto,
}

// === Login ===

/// One cookie the user has to copy for cookie-based login (Messenger).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CookieFieldDto {
    /// Cookie name exactly as the browser shows it, e.g. `"c_user"`.
    pub name: String,
    /// Human-readable description for the input label.
    pub label: String,
    /// The connector cannot log in without this cookie.
    pub required: bool,
}

/// How the network delivered a login code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CodeChannel {
    /// Delivered inside the network's own app or by an already logged-in session.
    App,
    Sms,
    Email,
    Other,
}

/// Which of the network's own challenges is holding the sign-in.
///
/// The network clears a challenge on its own site or app, so the UI names it and points the user
/// there while keeping the attempt open (see [`LoginStepDto::Challenge`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChallengeKind {
    /// The network wants this sign-in confirmed on its own site or app.
    Checkpoint,
    /// The network wants a two-factor code the challenge step asks for.
    TwoFactor,
    /// The network wants a consent screen accepted first.
    Consent,
    /// The account's sign-in can only be completed with a method this client cannot drive: a
    /// passkey, Google OAuth, or an MFA method Meta refuses to route here. Nothing local can clear
    /// it; the user adds a supported method (SMS, authenticator app, password) on Meta's own site,
    /// or imports browser cookies instead.
    UnsupportedMfa,
}

/// Why a login attempt ended. A `Failed` step is terminal for that attempt; the UI restarts with
/// `BeginLogin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoginFailureDto {
    /// The submitted value was missing, malformed or rejected (wrong code, wrong password, bad
    /// cookie). `field` names the input, e.g. `"code"` or `"password"`.
    InvalidInput {
        field: Option<String>,
        message: String,
    },
    /// The step the user was answering is no longer valid (QR code or code expired).
    Expired,
    /// This connector does not implement the requested login method.
    NotSupported,
    /// The network asked us to slow down before another attempt.
    RateLimited {
        #[specta(type = Number)]
        retry_after_ms: u64,
    },
    /// Transport failure while logging in.
    Network { message: String },
    /// The network blocked the account itself; the user has to resolve it on the network's own site
    /// or app, no local retry helps.
    AccountLocked { message: String },
}

/// The next thing the login UI must show.
///
/// Steps are renderer instructions, not UI state: the UI stores nothing about which step came
/// before, it renders whatever the engine returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoginStepDto {
    /// Ask for a phone number in international format.
    PhoneNumber,
    /// Ask for the login code the network sent.
    Code {
        via: CodeChannel,
        /// Number of characters the network expects, when it says so.
        length: Option<u8>,
    },
    /// Ask for the account's two-step verification password.
    Password {
        /// Network-provided hint, when it has one. Never the password itself.
        hint: Option<String>,
    },
    /// Show a QR code the user scans with the network's mobile app. `payload` is the string to
    /// encode; `expires_at` is milliseconds since the Unix epoch, after which the UI sends
    /// `LoginInputDto::QrRefresh`.
    Qr {
        payload: String,
        #[specta(type = Number)]
        expires_at: i64,
    },
    /// Ask the user to copy cookies from a logged-in browser session (Messenger).
    Cookies {
        fields: Vec<CookieFieldDto>,
        /// Page that explains where to find the cookies, when the network has one.
        help_url: Option<String>,
    },
    /// Ask for a username/handle and password.
    Credentials {
        /// Label for the username field as the network names it.
        username_label: String,
        /// Other sign-in methods this account may use instead; the UI offers one link per entry
        /// and answers with [`LoginInputDto::Switch`].
        alternatives: Vec<LoginAlternativeDto>,
    },
    /// The network wants this sign-in cleared on its own site or app. Not terminal: the attempt
    /// stays open, so the user can clear it there and answer with a code (when `kind` is
    /// [`ChallengeKind::TwoFactor`]), switch methods, or cancel.
    Challenge {
        kind: ChallengeKind,
        /// The network's own explanation, shown next to the UI's copy.
        message: String,
    },
    /// The network is waiting for the user to finish the sign-in outside this app (approve the
    /// sign-in on a phone, for example). The UI shows `message` and answers with
    /// [`LoginInputDto::Continue`], which blocks until the network moves on; the answer may be
    /// this same step again while it is still waiting.
    Wait {
        /// The network's own instructions, e.g. where it sent the notification.
        message: String,
    },
    /// Ask the user to pick one of the network's own choices: which MFA method to use, which
    /// phone number or email should receive the code, which of several accounts to sign in as.
    Choice {
        /// The network's own question, when it asks one; otherwise the host's own copy.
        message: String,
        /// The network's input this answer belongs to, e.g. `"mfatype"`.
        field: String,
        /// The network's options for that input, in its own wording; the answer is one of them
        /// verbatim.
        options: Vec<String>,
    },
    /// Login finished; the account is stored and the connector starts.
    Done { account: Account },
    /// The attempt failed. Terminal for this attempt.
    Failed { reason: LoginFailureDto },
}

/// A sign-in method offered next to the one currently asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LoginAlternativeDto {
    /// Copy the cookies of an already signed-in browser session.
    Cookies,
}

/// What the user typed for the step the engine last returned.
///
/// Secrets travel here only. `Debug` redacts codes, passwords and cookie values so a stray log line
/// or panic message cannot leak them; cookie names stay visible for diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoginInputDto {
    /// Answer to [`LoginStepDto::PhoneNumber`], international format (`+15550100`).
    PhoneNumber { phone: String },
    /// Answer to [`LoginStepDto::Code`].
    Code { code: String },
    /// Answer to [`LoginStepDto::Password`].
    Password { password: String },
    /// Answer to [`LoginStepDto::Cookies`]. Keys are [`CookieFieldDto::name`] values.
    Cookies { values: BTreeMap<String, String> },
    /// Answer to [`LoginStepDto::Credentials`].
    Credentials { username: String, password: String },
    /// The user picked one of [`LoginStepDto::Credentials::alternatives`] instead.
    Switch { to: LoginAlternativeDto },
    /// Answer to [`LoginStepDto::Wait`]: the user has done what the network asked.
    Continue,
    /// Answer to [`LoginStepDto::Choice`]: `value` is one of the step's options, verbatim.
    Choice { field: String, value: String },
    /// Ask for a fresh [`LoginStepDto::Qr`] payload (the previous one expired, or the user chose QR
    /// login).
    QrRefresh,
}

const REDACTED: &str = "<redacted>";

impl fmt::Debug for LoginInputDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PhoneNumber { phone } => {
                f.debug_struct("PhoneNumber").field("phone", phone).finish()
            }
            Self::Code { .. } => f.debug_struct("Code").field("code", &REDACTED).finish(),
            Self::Password { .. } => f
                .debug_struct("Password")
                .field("password", &REDACTED)
                .finish(),
            Self::Cookies { values } => {
                let redacted: BTreeMap<&str, &str> = values
                    .keys()
                    .map(|name| (name.as_str(), REDACTED))
                    .collect();
                f.debug_struct("Cookies")
                    .field("values", &redacted)
                    .finish()
            }
            Self::Credentials { username, .. } => f
                .debug_struct("Credentials")
                .field("username", username)
                .field("password", &REDACTED)
                .finish(),
            Self::Switch { to } => f.debug_struct("Switch").field("to", to).finish(),
            Self::Continue => f.write_str("Continue"),
            Self::Choice { field, value } => f
                .debug_struct("Choice")
                .field("field", field)
                .field("value", value)
                .finish(),
            Self::QrRefresh => f.write_str("QrRefresh"),
        }
    }
}

// === Chats ===

/// Kind of a chat, in network-neutral terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ChatKind {
    Direct,
    Group,
    Channel,
}

/// Pointer to one media object in the on-device store.
///
/// `media_id` is a local row id. Fetch the bytes with `GetMedia`; the engine downloads them through
/// the owning account's connector and caches the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MediaSource {
    pub media_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NotificationCount {
    #[specta(type = Number)]
    pub highlight_count: u64,
    #[specta(type = Number)]
    pub notification_count: u64,
}

/// Last message of a chat, for the room list row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimelineItemPreview {
    pub sender: UserId,
    #[specta(type = Number)]
    pub timestamp_millis: u64,
    pub body: String,
}

/// One chat in the room list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoomSummary {
    #[serde(default)]
    pub stickers_as_photos: bool,
    pub id: RoomId,
    pub account_id: AccountId,
    pub network: Network,
    pub name: Option<String>,
    pub avatar: Option<MediaSource>,
    pub kind: ChatKind,
    /// `kind == ChatKind::Direct`, kept so a row does not have to branch on the enum.
    pub is_direct: bool,
    pub unread_notifications: NotificationCount,
    pub latest_event: Option<TimelineItemPreview>,
    /// When the chat last saw activity, in milliseconds since the epoch, as the network reports it.
    ///
    /// `latest_event` only exists once `latest_event`'s message is stored on this device; a forum
    /// topic that has never been opened has its network timestamp but no history here, and the rail
    /// still has to place it where it belongs. Sorting uses this, falling back to the preview.
    #[serde(default)]
    #[specta(type = Option<Number>)]
    pub last_activity_millis: Option<u64>,
    pub pinned: bool,
    /// Position among the account's pinned chats, `0` at the top; `None` when not pinned. The
    /// room list is already delivered in this order; the UI uses it to render drag handles and
    /// to compute the list it sends back with `ReorderPinnedRooms`.
    #[serde(default)]
    #[specta(type = Option<Number>)]
    pub pin_order: Option<u32>,
    pub archived: bool,
    /// `None` when not muted, `u64::MAX` when muted forever, otherwise the end of the mute in
    /// milliseconds since the Unix epoch.
    #[specta(type = Option<Number>)]
    pub muted_until: Option<u64>,
    /// Whether the user marked the chat as unread (bold row with accent dot).
    #[serde(default)]
    pub marked_unread: bool,
    /// Ids of the chat's custom tags, sorted.
    pub tags: Vec<String>,
    /// First 80 chars of the chat's draft message, if any.
    #[serde(default)]
    pub draft: Option<String>,
    /// Local id of the forum this chat is a topic of; `None` for every chat that is not a topic.
    /// The UI nests the chat under that forum's row.
    #[serde(default)]
    pub parent_id: Option<RoomId>,
    /// The chat is a forum container whose topics are listed as separate rows beneath it.
    #[serde(default)]
    pub is_forum: bool,
}

/// One member of a chat, as listed by `GetRoomMembers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoomMemberDto {
    pub user_id: UserId,
    pub display_name: Option<String>,
    /// Network handle without the leading @.
    #[serde(default)]
    pub username: Option<String>,
    pub avatar: Option<MediaSource>,
    /// Network role name such as `"admin"` or `"owner"`; `None` for an ordinary member.
    pub role: Option<String>,
}

/// Static details about a chat for the details drawer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoomDetails {
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub network: Network,
    pub name: Option<String>,
    pub avatar: Option<MediaSource>,
    pub kind: ChatKind,
    pub is_direct: bool,
    #[specta(type = Number)]
    pub member_count: u64,
    /// The private note the user keeps about this chat, if any.
    pub note: Option<String>,
    /// What the account may do in this chat.
    pub capabilities: CapabilitiesDto,
}

/// Profile of one user, as the engine knows it locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UserProfileDto {
    pub user_id: UserId,
    pub account_id: AccountId,
    pub display_name: Option<String>,
    pub avatar: Option<MediaSource>,
    pub is_me: bool,
    /// An existing direct chat with this user, when one is known.
    pub dm_room_id: Option<RoomId>,
}

// === Timeline ===

/// The body of one timeline item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "data")]
pub enum TimelineItemContent {
    TextMessage {
        body: String,
        /// Network markup, when the network supplied it and the account renders formatted text.
        formatted_body: Option<String>,
        /// The engine already sanitised `formatted_body` and it is safe to render as HTML.
        html_sanitized: bool,
    },
    Media {
        source: MediaSource,
        mime_type: String,
        #[specta(type = Number)]
        size_bytes: u64,
        /// Caption or file name.
        body: String,
        /// `image`, `video`, `audio`, `voice`, `file` or `sticker`.
        media_kind: String,
        width: Option<u32>,
        height: Option<u32>,
        #[specta(type = Option<Number>)]
        duration_ms: Option<u64>,
        /// A recorded voice note (shown with a player instead of a file row).
        voice: bool,
    },
    Location {
        geo_uri: String,
        description: Option<String>,
    },
    /// The message was deleted, locally or for everyone.
    Deleted,
    /// A network event rendered as a neutral line (`"Ada joined"`), never as a bubble.
    System { text: String },
    /// A date separator the engine inserts between days.
    DayDivider {
        #[specta(type = Number)]
        timestamp_millis: u64,
    },
}

/// Delivery state of one message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", content = "data")]
pub enum EventSendState {
    /// Stored in the outbox, not handed to the connector yet.
    Queued { transaction_id: String },
    /// Handed to the connector and awaiting its ack.
    Sending { transaction_id: String },
    /// The network accepted the message; `event_id` is set once the echo arrives.
    Sent { event_id: Option<EventId> },
    /// The outbox worker gave up; `can_retry` tells the UI whether RetrySend helps.
    Failed { error: String, can_retry: bool },
}

/// Aggregated reactions for one key on a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReactionSummary {
    pub key: String,
    #[specta(type = Number)]
    pub count: usize,
    pub senders: Vec<UserId>,
    /// Whether the signed-in user of the owning account reacted with this key.
    pub by_me: bool,
}

/// One message in a chat timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimelineItemDto {
    /// Stable id of this item within the timeline.
    pub internal_id: String,
    /// Local message id; `None` while the local echo has no stored row yet.
    pub event_id: Option<EventId>,
    pub sender: UserId,
    pub sender_display_name: Option<String>,
    pub sender_avatar: Option<MediaSource>,
    #[specta(type = Number)]
    pub timestamp_millis: u64,
    pub content: TimelineItemContent,
    pub send_state: EventSendState,
    pub is_own: bool,
    pub reply_to: Option<Box<TimelineItemDto>>,
    /// Users the network reported as having read this message (newest first).
    pub read_by: Vec<UserId>,
    pub edited: bool,
    pub reactions: Vec<ReactionSummary>,
    /// Transaction id for local echoes (use with RetrySend/CancelSend).
    pub transaction_id: Option<String>,
    /// Whether the message is pinned in its chat.
    #[serde(default)]
    pub pinned: bool,
}

/// One incremental change to a streamed vector (the room list or one timeline).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "content")]
pub enum VectorDiffDto<T> {
    Append {
        values: Vec<T>,
    },
    Clear,
    PushFront {
        value: T,
    },
    PushBack {
        value: T,
    },
    PopFront,
    PopBack,
    Insert {
        #[specta(type = Number)]
        index: usize,
        value: T,
    },
    Set {
        #[specta(type = Number)]
        index: usize,
        value: T,
    },
    Remove {
        #[specta(type = Number)]
        index: usize,
    },
    Truncate {
        #[specta(type = Number)]
        length: usize,
    },
    Reset {
        values: Vec<T>,
    },
}

// === Search and shared media ===

/// One message matched by `SearchRoomMessages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoomSearchHit {
    pub event_id: EventId,
    pub sender: UserId,
    pub sender_display_name: Option<String>,
    #[specta(type = Number)]
    pub timestamp_millis: u64,
    pub body: String,
}

/// One message matched across chats by `SearchAllMessages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GlobalSearchHit {
    pub room_id: RoomId,
    pub room_name: Option<String>,
    pub event_id: EventId,
    pub sender: UserId,
    pub sender_display_name: Option<String>,
    #[specta(type = Number)]
    pub timestamp_millis: u64,
    pub body: String,
}

/// Which kind of shared content `GetRoomMedia` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum RoomMediaKind {
    /// Images and videos.
    Media,
    /// Other files and audio.
    Files,
    /// Messages containing web links.
    Links,
}

/// One shared item in a chat: a media or file message, or a message with links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoomMediaItem {
    pub event_id: EventId,
    pub sender: UserId,
    pub sender_display_name: Option<String>,
    #[specta(type = Number)]
    pub timestamp_millis: u64,
    /// `image`, `video`, `audio`, `file` or `link`.
    pub kind: String,
    /// Caption or file name, or the message text for links.
    pub body: String,
    /// The stored media object; `None` for link items.
    pub source: Option<MediaSource>,
    pub mime_type: Option<String>,
    #[specta(type = Option<Number>)]
    pub size_bytes: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// `http(s)` links found in the message (only for `link` items).
    #[serde(default)]
    pub urls: Vec<String>,
}

// === Tags, drafts and forwarding ===

/// A user-defined chat tag, as stored in the device-local tag catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoomTagDef {
    pub id: String,
    pub name: String,
    pub colour: TagColour,
}

/// Palette colour of a chat tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum TagColour {
    Grey,
    Red,
    Orange,
    Amber,
    Green,
    Teal,
    Blue,
    Violet,
    Pink,
}

/// A message draft for a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftDto {
    pub text: String,
    pub reply_to: Option<EventId>,
}

/// Summary of a chat's draft for `ListDrafts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftSummary {
    pub room_id: RoomId,
    pub text: String,
}

/// Failure details when forwarding a message to a target chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ForwardFailure {
    pub room_id: RoomId,
    pub error: String,
}

// === Devices and sync (ADR 0020) ===

/// Which side of a device-to-device pairing this device plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum PairingRole {
    /// This device already has the configuration: it shows the ticket and the code.
    Offer,
    /// This device is the new one and receives the bundle.
    Accept,
}

/// How far one live pairing has got. Every transition also arrives as `PairingChanged`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PairingPhase {
    /// The offer is listening, or the accepting side is dialling.
    Waiting,
    /// The peer answered and the handshake is running.
    PeerFound,
    /// Both sides show the SAS the people compare.
    SasReady,
    /// Both sides accepted; the bundle is crossing.
    Transferring,
    /// The bundle arrived (accepting side) or left (offering side) and was applied.
    Done,
    /// One of the two people rejected the SAS; nothing crossed.
    Declined,
    /// The code's 90-second window closed with no completed transfer.
    Expired,
    /// The pairing broke; `error` carries the reason the UI shows.
    Failed,
}

/// What a configuration bundle carries, so the UI can say it before the user shares the string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConfigBundleSummary {
    pub settings: bool,
    pub catalogue: bool,
    #[specta(type = Number)]
    pub tags: usize,
    #[specta(type = Number)]
    pub backgrounds: usize,
    /// Id of the selected theme, when the bundle carries one.
    pub theme: Option<String>,
}

/// What an import changed. All-false means the bundle was already covered by local state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConfigImportReport {
    pub settings: bool,
    pub catalogue: bool,
    #[specta(type = Number)]
    pub tags: usize,
    #[specta(type = Number)]
    pub backgrounds: usize,
    pub theme: bool,
}

/// One entry of the local device roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceDto {
    pub device_id: String,
    pub label: String,
    #[specta(type = Number)]
    pub enrolled_ms: i64,
    /// Key epoch this device is enrolled at; revocation advances it.
    pub epoch: u32,
    /// True for the device serving this response.
    pub current: bool,
}

/// State of a sync run, for `SyncStateChanged`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Idle,
    Running,
    Done,
    Failed,
    /// A head-chain violation or a pin mismatch stopped sync; `detail` names the reason code.
    Blocked,
}

/// What the optional sync server holds. `off` keeps every layer local.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    Off,
    /// Encrypted configuration layers only: settings, tags, catalogue, backgrounds, theme.
    Prefs,
    /// The configuration layers plus the opt-in message mirror: chat metadata, read markers
    /// and message bodies. Opt-in per account; media stays on the device.
    Full,
}

/// One store layer as `SyncStatus` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncLayerStatus {
    /// `settings | tags | catalogue | backgrounds | theme | messages`.
    pub key: String,
    pub enabled: bool,
    #[specta(type = Number)]
    pub updated_at_ms: i64,
    /// Set on the `messages` layer in `full` mode: true when the published window omits older
    /// rows to stay inside the server's per-body limit. Absent for every other layer.
    #[specta(optional)]
    pub windowed: Option<bool>,
}

/// Everything `SyncStatus` reports, and the body of `SyncConfigured`.
///
/// The token is reported as `token_configured` only: its value never crosses the IPC boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncStatusReport {
    pub mode: SyncMode,
    pub url: Option<String>,
    /// Lower-case hex SPKI SHA-256 of the pinned endpoint, when one is configured.
    pub pin: Option<String>,
    pub token_configured: bool,
    pub state: SyncState,
    #[specta(type = Option<Number>)]
    pub last_sync_ms: Option<i64>,
    pub last_error: Option<String>,
    /// A recovery phrase was created before a key rotation and no longer opens the account's
    /// current data. `CreateRecoveryPhrase` is the remedy; absent means no phrase is on record.
    #[specta(optional)]
    pub recovery_stale: Option<bool>,
    pub layers: Vec<SyncLayerStatus>,
    pub devices: Vec<DeviceDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StickerFormatDto {
    Static,
    Lottie,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StickerPackKindDto {
    Saved,
    TelegramFavourites,
    TelegramSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StickerDto {
    pub id: String,
    pub pack_id: String,
    pub emoji: Option<String>,
    pub format: StickerFormatDto,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub media_id: Option<String>,
    pub file_path: Option<String>,
    pub converted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StickerPackDto {
    pub id: String,
    pub kind: StickerPackKindDto,
    pub title: String,
    pub stickers: Vec<StickerDto>,
}

// === Commands ===

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "action", content = "params")]
pub enum EngineCommand {
    ListStickers,
    SendSticker {
        room_id: RoomId,
        sticker_id: String,
        reply_to: Option<EventId>,
        txn_id: Option<String>,
    },
    SaveSticker {
        room_id: RoomId,
        event_id: EventId,
    },
    ImportSticker {
        file_path: String,
    },
    RemoveSticker {
        sticker_id: String,
    },
    ConvertSticker {
        sticker_id: String,
        frame_paths: Vec<String>,
        frame_ms: u32,
    },
    // Accounts
    /// Lists every locally stored account, with its state and capabilities.
    ListAccounts,
    /// Lists the networks this build can connect (a build without the Messenger sidecar omits it).
    ListNetworks,
    /// Starts a login attempt for `network` and returns the first step.
    BeginLogin {
        network: Network,
    },
    /// Answers the last `LoginStepDto` of the attempt `login_id`.
    SubmitLogin {
        login_id: LoginId,
        input: LoginInputDto,
    },
    /// Abandons the attempt `login_id`; nothing is stored.
    CancelLogin {
        login_id: LoginId,
    },
    /// Removes the account and its local data after revoking the session on the network.
    Logout {
        account_id: AccountId,
    },
    /// Restarts one account's connector.
    ///
    /// A connector retries transient failures on its own, but one that has given up — a sidecar
    /// out of restarts, a socket that never came back — only comes back when it is started again.
    /// The account's chats and history stay in place; only the network session is rebuilt.
    ReconnectAccount {
        account_id: AccountId,
    },
    /// Stores the Telegram application pair, sealed in the OS keyring, so a login can start.
    ///
    /// `api_id` must be positive and `api_hash` a 32-character hex string. The hash is never
    /// echoed back by any response, and [`ApiHash`] never prints it.
    SetTelegramApp {
        api_id: i32,
        api_hash: ApiHash,
    },
    /// Deletes the stored Telegram application pair; Telegram returns to `ready: false`.
    ClearTelegramApp,
    /// Reports whether a Telegram application pair is configured, and where it came from.
    GetTelegramApp,
    /// Stores one runtime setting of `network`; an empty `value` clears it.
    ///
    /// Only the settings `ListNetworks` declares for that network are accepted: an unknown `key`
    /// is `invalid_argument`, as is a `choice` value outside its options or a text setting whose
    /// declaration asks for a proxy URL that does not parse. The change applies to the next
    /// connector the engine creates; a running account is not restarted.
    SetNetworkSetting {
        network: Network,
        key: String,
        value: String,
    },
    /// Removes the stored value of one runtime setting; its declared default applies again.
    ClearNetworkSetting {
        network: Network,
        key: String,
    },
    /// Enrols this device in the account's encrypted history archive with its PIN.
    ///
    /// The PIN is used once and discarded: it is never stored, echoed or logged, and [`HistoryPin`]
    /// redacts it in `Debug`. `pin` must be exactly six digits; anything else is `invalid_argument`
    /// before the connector is called. Outcomes other than success are reported in
    /// [`EngineResponse::HistoryEnrolment`], not as command failures.
    EnrolHistory {
        account_id: AccountId,
        pin: HistoryPin,
    },
    // Chats
    /// Starts the room list stream; `filter` narrows the projection by chat name.
    SubscribeRoomList {
        filter: Option<String>,
    },
    /// Aborts any subscription (room list or timeline).
    Unsubscribe {
        subscription_id: SubscriptionId,
    },
    /// Lists the known members of a chat.
    GetRoomMembers {
        room_id: RoomId,
    },
    GetRoomDetails {
        room_id: RoomId,
    },
    /// Reads one user's profile inside the account that knows them.
    GetUserProfile {
        account_id: AccountId,
        user_id: UserId,
    },
    /// Reads the private note the user keeps about a chat (local, never sent to the network).
    GetRoomNote {
        room_id: RoomId,
    },
    /// Stores the private note; an empty note deletes it.
    SetRoomNote {
        room_id: RoomId,
        note: String,
    },
    // Tag catalogue (device-local, shared by every account)
    /// Reads the tag catalogue in display order.
    GetTagCatalog,
    /// Adds one tag to the catalogue; the engine assigns its id and returns the stored definition.
    CreateRoomTag {
        name: String,
        colour: TagColour,
    },
    /// Renames and/or recolours one tag. At least one of `name`/`colour` must be set.
    RenameRoomTag {
        id: String,
        name: Option<String>,
        colour: Option<TagColour>,
    },
    /// Sets the catalogue's display order. `ids` must list every tag exactly once; a stale list is
    /// refused rather than dropping the entries it omits.
    ReorderRoomTags {
        ids: Vec<String>,
    },
    /// Assigns (`enabled: true`) or removes the tag `tag_id` on a chat.
    SetRoomTag {
        room_id: RoomId,
        tag_id: String,
        enabled: bool,
    },
    /// Removes a tag from the catalogue and from every chat that carries it.
    DeleteRoomTag {
        tag_id: String,
    },
    // Devices and sync (ADR 0020)
    /// Assembles this device's configuration bundle for enrolment (`docs/plan/11-sync-ipc.md`).
    ///
    /// `include_backgrounds` is off by default in the UI because background images dominate the
    /// bundle size; `include_themes` carries the active user theme's file. Nothing is uploaded.
    ExportConfigBundle {
        include_backgrounds: bool,
        include_themes: bool,
    },
    /// Validates a bundle and, when `apply` is false, reports exactly what applying it would do.
    ///
    /// The bundle's schema must equal this build's: anything else is refused with
    /// `bundle_rejected` naming both versions, before a single byte is written.
    ImportConfigBundle {
        bundle_json: String,
        apply: bool,
    },
    /// Starts a device-to-device pairing with no server in the path.
    ///
    /// Only the offering side starts here; the new device answers the ticket it was shown with
    /// [`Self::AcceptPairingTicket`].
    BeginPairing {
        role: PairingRole,
    },
    /// Joins a pairing from the new device, using the ticket the offering device shows and the
    /// 8-character code beside it. A wrong code fails the SAS comparison, not a string check.
    AcceptPairingTicket {
        ticket: String,
        code: String,
    },
    /// Reads the live state of one pairing; transitions also arrive as `PairingChanged`.
    PairingStatus {
        pairing_id: String,
    },
    /// Answers the SAS comparison. Accepting on both sides is the only way the bundle crosses;
    /// declining on either side cancels the transfer.
    ConfirmPairing {
        pairing_id: String,
        accept: bool,
    },
    /// Creates a 24-word recovery phrase and keeps the wrapped escrow blob it produces. The words
    /// exist only in the response and are never stored; a configured sync server receives the
    /// blob, never the phrase.
    CreateRecoveryPhrase,
    /// Checks that `words` is the recovery phrase this device holds. A wrong word fails with
    /// `recovery_rejected` and no hint of which word it was.
    VerifyRecoveryPhrase {
        words: Vec<String>,
    },
    /// Rebuilds a fresh device from the phrase alone: opens the server's escrow blob with the
    /// phrase, adopts the master key it holds, and pulls every enabled layer.
    ///
    /// Pinning follows `ConfigureSync`: an `https` endpoint is pinned on first success and a
    /// later certificate change fails with `pin_mismatch` unless `accept_new_pin` is true. Plain
    /// `http` is accepted only for a loopback host. A phrase that does not open the escrow fails
    /// with `recovery_rejected` and writes nothing.
    RecoverFromPhrase {
        words: Vec<String>,
        url: String,
        token: String,
        accept_new_pin: bool,
    },
    /// Lists the local device roster. `current` marks this device.
    ListDevices,
    /// Removes one device from the local roster and advances the local key epoch.
    RevokeDevice {
        device_id: String,
    },
    /// Points this device at the optional sync server (ADR 0020).
    ///
    /// A `https` endpoint is pinned to the SPKI of its TLS leaf on first success; a later
    /// certificate change fails with `pin_mismatch` unless `accept_new_pin` is true. Plain `http`
    /// is accepted only for a loopback host. The token is stored in the secret store, never in
    /// `settings.json`. With `mode: off` nothing is uploaded and no network call is made.
    ConfigureSync {
        url: String,
        token: String,
        mode: SyncMode,
        accept_new_pin: bool,
    },
    /// Reports the configured endpoint, the pin, the last run and the layer timestamps.
    SyncStatus,
    /// Publishes this device's enabled layers and pulls the server head, once.
    ///
    /// A conflicting head is re-read and rebased; a fork, branch or signature failure stops with
    /// `sync_blocked` and leaves local state untouched.
    SyncNow,
    // Chat flags
    /// Marks the whole chat as read and clears its unread notifications.
    MarkRoomRead {
        room_id: RoomId,
    },
    /// Pins or unpins the chat in the room list. A newly pinned chat goes to the top of its
    /// account's pinned chats. When the account's network keeps pins (`CapabilitiesDto::pin_chats`)
    /// the change is sent there too and the official apps follow.
    SetRoomPinned {
        room_id: RoomId,
        pinned: bool,
    },
    /// Sets the order of one account's pinned chats, top to bottom. `room_ids` must name every
    /// pinned chat of the account exactly once and nothing else; a stale list is refused rather
    /// than unpinning what it omits. Sent to the network when it keeps pins.
    ReorderPinnedRooms {
        account_id: AccountId,
        room_ids: Vec<RoomId>,
    },
    /// Lists the pinned messages of a chat, newest first, for the pinned-message bar.
    GetPinnedMessages {
        room_id: RoomId,
    },
    /// Pins or unpins a message. Sent to the network when it pins messages
    /// (`CapabilitiesDto::pin_messages`); local to this device otherwise.
    SetMessagePinned {
        room_id: RoomId,
        event_id: EventId,
        pinned: bool,
    },
    /// Archives or unarchives the chat.
    SetRoomArchived {
        room_id: RoomId,
        archived: bool,
    },
    /// Sets the chat's marked-as-unread flag.
    SetRoomMarkedUnread {
        room_id: RoomId,
        unread: bool,
    },
    /// Mutes the chat until `muted_until` (milliseconds since the Unix epoch), `None` to unmute.
    SetRoomMuted {
        room_id: RoomId,
        #[specta(type = Option<Number>)]
        muted_until: Option<u64>,
    },
    // Local search and shared media
    /// Lists shared media, files or links of a chat, newest first. `before` is the `next` cursor of
    /// the previous page.
    GetRoomMedia {
        room_id: RoomId,
        kind: RoomMediaKind,
        before: Option<String>,
        limit: u32,
    },
    /// Searches the text messages of one chat in the local full-text index, newest first.
    SearchRoomMessages {
        room_id: RoomId,
        query: String,
        limit: u32,
    },
    /// Searches the text messages of every chat in the local full-text index, newest first.
    SearchAllMessages {
        query: String,
        limit: Option<u32>,
    },
    /// Deletes cached downloaded media; it is fetched again when needed.
    ClearMediaCache,
    /// Reconnects every account's connector; live updates resume as they catch up.
    RefreshSync,
    // Timeline
    /// Starts the timeline stream of one chat.
    SubscribeTimeline {
        room_id: RoomId,
        /// Oldest cached event to include in the initial window.
        oldest_event_id: Option<EventId>,
    },
    /// Aborts the timeline subscription of one chat and drops its cached timeline. Best-effort: the
    /// next subscription replays a full `Reset`.
    CloseTimeline {
        room_id: RoomId,
    },
    /// Loads older messages into the timeline of one chat.
    PaginateBackwards {
        room_id: RoomId,
        #[specta(type = Number)]
        count: usize,
    },
    SendText {
        room_id: RoomId,
        body: String,
        reply_to: Option<EventId>,
        /// Client-generated id that reconciles the outbox row with the remote echo.
        txn_id: Option<String>,
    },
    EditMessage {
        room_id: RoomId,
        event_id: EventId,
        body: String,
    },
    DeleteMessage {
        room_id: RoomId,
        event_id: EventId,
        for_everyone: bool,
    },
    /// Adds the reaction `key`, or removes it when the user already reacted with it.
    ToggleReaction {
        room_id: RoomId,
        event_id: EventId,
        key: String,
    },
    /// Forwards messages to one or more target chats, dropping replies and reactions.
    ForwardEvents {
        room_id: RoomId,
        event_ids: Vec<EventId>,
        targets: Vec<RoomId>,
    },
    /// Saves a draft for a chat; empty text clears it.
    SaveDraft {
        room_id: RoomId,
        text: String,
        reply_to: Option<EventId>,
    },
    GetDraft {
        room_id: RoomId,
    },
    /// Lists every chat with a non-empty draft (first 80 chars of each).
    ListDrafts,
    RetrySend {
        room_id: RoomId,
        txn_id: String,
    },
    CancelSend {
        room_id: RoomId,
        txn_id: String,
    },
    SendAttachment {
        room_id: RoomId,
        file_path: String,
        mime_type: Option<String>,
        /// Optional caption, sent as the media message body.
        body: Option<String>,
        txn_id: Option<String>,
    },
    /// Sends a voice note; the file stays the user's, the engine copies it into the store.
    SendVoice {
        room_id: RoomId,
        file_path: String,
        #[specta(type = Number)]
        duration_ms: u64,
        txn_id: Option<String>,
    },
    /// Reports that the user read the chat up to `event_id`.
    MarkRead {
        room_id: RoomId,
        event_id: EventId,
    },
    SetTyping {
        room_id: RoomId,
        typing: bool,
    },
    // Media
    /// Fetches a stored media object into the local file cache and returns its path.
    GetMedia {
        source: MediaSource,
        /// `"thumbnail"` or `"file"`.
        kind: String,
        /// Used to pick the cache file extension.
        mime_type: Option<String>,
    },
    // Settings / Theme
    ListThemes,
    GetTheme {
        id: String,
    },
    SetActiveTheme {
        id: String,
    },
    GetSettings,
    SetSetting {
        key: String,
        value_json: String,
    },
}

// === Responses ===

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "payload")]
pub enum EngineResponse {
    Done,
    StickersListed {
        packs: Vec<StickerPackDto>,
        recent: Vec<StickerDto>,
    },
    StickerSaved {
        sticker: StickerDto,
    },
    StickerConverted {
        sticker_id: String,
        animated: bool,
    },
    // Accounts
    AccountsList {
        accounts: Vec<Account>,
    },
    /// The networks this build can offer, with readiness and any setup they still need.
    Networks {
        networks: Vec<NetworkInfoDto>,
    },
    /// The account's connector was restarted.
    AccountReconnected,
    /// The application pair is sealed; the hash is never returned.
    TelegramAppSet {
        configured: bool,
    },
    /// The stored application pair is gone.
    TelegramAppCleared,
    /// The pair in effect: `api_id` only, never `api_hash`.
    TelegramApp {
        configured: bool,
        api_id: Option<i32>,
        source: TelegramAppSource,
    },
    /// The setting after the write, with the value now in effect (never a secret's value).
    NetworkSettingSet {
        setting: NetworkSettingDto,
    },
    /// The stored value is gone; the declared default applies again.
    NetworkSettingCleared,
    /// What enrolling this device in the encrypted history archive achieved.
    HistoryEnrolment {
        outcome: HistoryEnrolmentOutcome,
    },
    /// The next login step of `login_id`; answers both `BeginLogin` and `SubmitLogin`.
    LoginStep {
        login_id: LoginId,
        step: LoginStepDto,
    },
    LoginCancelled,
    LoggedOut {
        account_id: AccountId,
    },
    // Room list
    RoomListSubscribed {
        subscription_id: SubscriptionId,
    },
    Unsubscribed,
    RoomMembers {
        members: Vec<RoomMemberDto>,
    },
    RoomDetailsRetrieved {
        details: RoomDetails,
    },
    UserProfile {
        profile: UserProfileDto,
    },
    /// The private note of a chat, `None` when none is set.
    RoomNote {
        note: Option<String>,
    },
    RoomNoteSet,
    /// The tag catalogue, in display order.
    TagCatalog {
        tags: Vec<RoomTagDef>,
    },
    /// The tag `CreateRoomTag` added, with the id the engine assigned.
    RoomTagCreated {
        tag: RoomTagDef,
    },
    /// A tag was renamed, recoloured, reordered or removed.
    RoomTagsUpdated,
    /// A chat flag changed (pinned, archived, marked unread, muted or read); the room list diff
    /// carries the new values.
    RoomFlagsUpdated,
    /// The pinned chats of the account, in their new order; the room list diff follows.
    PinnedRoomsReordered {
        room_ids: Vec<RoomId>,
    },
    /// The pinned messages of a chat, newest first.
    PinnedMessages {
        items: Vec<TimelineItemDto>,
    },
    /// The message's pin state after the change; the timeline diff carries it too.
    MessagePinSet {
        pinned: bool,
    },
    RoomMedia {
        items: Vec<RoomMediaItem>,
        /// Cursor for the next page, `None` when this was the last one.
        next: Option<String>,
    },
    RoomSearchResults {
        hits: Vec<RoomSearchHit>,
    },
    AllMessagesFound {
        hits: Vec<GlobalSearchHit>,
    },
    MediaCacheCleared,
    SyncRefreshed,
    // Timeline
    TimelineSubscribed {
        subscription_id: SubscriptionId,
    },
    TimelineClosed,
    Paginated {
        /// True when no older messages can be added; paging stops here.
        reached_start: bool,
        /// Why paging stopped, when it did: the start of what exists, an archive this device
        /// cannot read, or a chat missing from the archive. `None` when older rows were added.
        #[specta(optional)]
        #[serde(default)]
        history: Option<HistoryLimit>,
    },
    /// The message was queued; the local echo arrives through `TimelineDiff` and the final state
    /// through the item's `send_state`.
    MessageQueued {
        txn_id: String,
    },
    MessageEdited,
    MessageDeleted,
    ReactionToggled,
    /// Events forwarded; one entry per target chat that failed.
    EventsForwarded {
        failures: Vec<ForwardFailure>,
    },
    DraftSaved,
    /// The chat's draft, `None` when it has none.
    Draft {
        draft: Option<DraftDto>,
    },
    /// Every chat with a non-empty draft.
    Drafts {
        drafts: Vec<DraftSummary>,
    },
    SendRetried,
    SendCancelled,
    ReadMarked,
    Typing,
    // Media
    Media {
        /// Local file path of the cached media.
        path: String,
    },
    // Settings / Theme
    ThemesList {
        themes: Vec<(String, String)>, // (id, name)
    },
    ThemeCss {
        css: String,
    },
    ThemeSetActive,
    SettingsRetrieved {
        settings_json: String,
    },
    SettingSet {
        key: String,
    },
    // Devices and sync
    /// The bundle as the string the user shares, with what it carries.
    ConfigBundleExported {
        bundle_json: String,
        #[specta(type = Number)]
        bytes: u64,
        summary: ConfigBundleSummary,
    },
    /// What the import changed; `applied` is false for a dry run and when nothing was newer.
    ConfigBundleImported {
        report: ConfigImportReport,
        applied: bool,
    },
    /// The offer is listening, or the accepting side dialled. `ticket` is the QR payload string,
    /// `code` the 8-character rendezvous code shown beside it.
    PairingStarted {
        pairing_id: String,
        ticket: String,
        code: String,
        endpoint: String,
        #[specta(type = Number)]
        expires_at_ms: i64,
    },
    /// The live state of one pairing.
    PairingState {
        state: PairingPhase,
        sas: Option<String>,
        peer_label: Option<String>,
        /// Bytes of bundle that crossed; 0 until the transfer started.
        #[specta(type = Number)]
        transferred: u64,
        error: Option<String>,
    },
    DevicesList {
        devices: Vec<DeviceDto>,
    },
    /// The roster change landed; `epoch` is the new local key epoch.
    ///
    /// The epoch is the security boundary: a revoked device keeps the old master key and can no
    /// longer open anything sealed under the new one. The remaining fields say how much of the
    /// server work followed, so the UI never claims a clean sweep it did not get.
    DeviceRevoked {
        epoch: u32,
        /// Every enabled layer was re-published under the new epoch.
        #[specta(optional)]
        re_sealed: Option<bool>,
        /// Previous-epoch blobs the server confirmed deleted (already-absent ones included).
        #[specta(type = Option<Number>, optional)]
        blobs_deleted: Option<u32>,
        /// Previous-epoch blobs the server still holds; the revocation is valid regardless.
        #[specta(type = Option<Number>, optional)]
        blobs_remaining: Option<u32>,
        /// The master key rotated, so a recovery phrase created earlier no longer opens new data.
        #[specta(optional)]
        recovery_stale: Option<bool>,
        /// Why the server half was incomplete, when it was.
        #[specta(optional)]
        error: Option<String>,
    },
    /// The endpoint answered and the configuration was stored; `pin` is the endpoint identity now
    /// enforced, absent for a loopback `http` endpoint.
    SyncConfigured {
        pin: Option<String>,
        status: SyncStatusReport,
    },
    /// The current configuration, pin and last run, without touching the network.
    SyncStatus {
        status: SyncStatusReport,
    },
    /// One completed run: ciphertext bytes moved and the head this device now holds.
    SyncCompleted {
        #[specta(type = Number)]
        uploaded: u64,
        #[specta(type = Number)]
        downloaded: u64,
        head_hex: String,
        epoch: u32,
    },
    /// The words exist only here: they are never stored, and the engine keeps the wrapped blob.
    RecoveryPhraseCreated {
        words: Vec<String>,
    },
    RecoveryVerified,
    /// What the phrase rebuilt: the layer timestamps now on this device and the roster, which
    /// names the recovering device and the one whose signed head it followed.
    Recovered {
        layers: Vec<SyncLayerStatus>,
        devices: Vec<DeviceDto>,
    },
}

// === Errors ===

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EngineError {
    pub code: String,
    pub message: String,
    /// Stable machine-readable detail for a coarse `code`, for example why a login attempt
    /// failed. The UI branches on this; `message` is for humans and may change.
    pub reason: Option<String>,
}

impl EngineError {
    pub fn not_implemented(command: &str) -> Self {
        Self {
            code: "not_implemented".to_string(),
            message: format!("Command '{}' not yet implemented", command),
            reason: None,
        }
    }

    /// The network behind the account cannot do `feature`; the UI should have hidden the action.
    pub fn not_supported(feature: impl Into<String>) -> Self {
        let feature = feature.into();
        Self {
            code: "not_supported".to_string(),
            message: format!("Feature '{feature}' is not supported by this network"),
            reason: Some(feature),
        }
    }

    /// The request is valid but cannot run now (no such account, disabled account, no cached data).
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self {
            code: "unavailable".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    pub fn auth_failed(msg: impl Into<String>) -> Self {
        Self {
            code: "auth_failed".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    /// An auth failure with a stable machine-readable reason for the UI to branch on.
    pub fn auth_failed_with(reason: impl Into<String>, msg: impl Into<String>) -> Self {
        Self {
            code: "auth_failed".to_string(),
            message: msg.into(),
            reason: Some(reason.into()),
        }
    }

    pub fn network_error(msg: impl Into<String>) -> Self {
        Self {
            code: "network_error".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            code: "not_found".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    pub fn invalid_argument(msg: impl Into<String>) -> Self {
        Self {
            code: "invalid_argument".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            code: "forbidden".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    pub fn internal_error(msg: impl Into<String>) -> Self {
        Self {
            code: "internal_error".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    /// A configuration bundle came from another schema. Both versions are named so the UI can
    /// tell the user which device needs updating; nothing was written.
    pub fn bundle_rejected(found: u32, supported: u32) -> Self {
        Self {
            code: "bundle_rejected".to_string(),
            message: format!(
                "bundle schema {found} is not supported; this build reads and writes schema {supported}"
            ),
            reason: Some(format!("schema:{found}")),
        }
    }

    /// A device-to-device pairing broke; the message carries the storage crate's error.
    pub fn pairing_failed(msg: impl Into<String>) -> Self {
        Self {
            code: "pairing_failed".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    /// A recovery phrase check failed. The message never names the word, or the position, that
    /// did not match: a verifier that leaked either would narrow a brute-force search.
    pub fn recovery_rejected(msg: impl Into<String>) -> Self {
        Self {
            code: "recovery_rejected".to_string(),
            message: msg.into(),
            reason: None,
        }
    }

    /// The endpoint's TLS certificate is not the pinned one. Both fingerprints cross, because
    /// they are public; no token, key or ciphertext does.
    pub fn pin_mismatch(stored: &str, presented: &str) -> Self {
        Self {
            code: "pin_mismatch".to_string(),
            message: format!(
                "the sync endpoint certificate changed: pinned {stored}, presented {presented}"
            ),
            reason: Some("pin_mismatch".to_string()),
        }
    }

    /// The head chain refused the server's data: a fork, branch or bad signature. Sync stops and
    /// local state is kept; the reason code is one of `fork | branch | signature | chain`.
    pub fn sync_blocked(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            code: "sync_blocked".to_string(),
            message: format!("sync is blocked: {reason}"),
            reason: Some(reason),
        }
    }

    /// The server refused a body over its size cap.
    pub fn payload_too_large() -> Self {
        Self {
            code: "payload_too_large".to_string(),
            message: "the sync server refused the body: over its size limit".to_string(),
            reason: Some("too_large".to_string()),
        }
    }

    /// The server's quota for this device's token is exhausted.
    pub fn rate_limited() -> Self {
        Self {
            code: "rate_limited".to_string(),
            message: "the sync server asked this device to slow down".to_string(),
            reason: Some("quota".to_string()),
        }
    }
}

// === Events ===

/// Connection state of one account's connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Syncing,
    Connected,
    Reconnecting {
        attempt: u32,
        #[specta(type = Number)]
        next_retry_millis: u64,
    },
    Terminated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "payload")]
pub enum EngineEvent {
    StickersChanged,
    ConnectionStatus {
        account_id: AccountId,
        status: ConnectionStatus,
    },
    /// The stored account list changed (login finished, logout, state transition).
    AccountsChanged {
        accounts: Vec<Account>,
    },
    RoomListDiff {
        subscription_id: SubscriptionId,
        diff: Box<VectorDiffDto<RoomSummary>>,
    },
    TimelineDiff {
        subscription_id: SubscriptionId,
        room_id: RoomId,
        diff: Box<VectorDiffDto<TimelineItemDto>>,
    },
    TypingNotice {
        room_id: RoomId,
        users: Vec<UserId>,
    },
    /// Attachment upload progress, keyed by the `txn_id` passed to `SendAttachment`/`SendVoice`.
    UploadProgress {
        room_id: RoomId,
        txn_id: String,
        #[specta(type = Number)]
        sent_bytes: u64,
        #[specta(type = Number)]
        total_bytes: u64,
    },
    ToastNotice {
        message: String,
        level: String, // "info" | "warning" | "error"
    },
    /// Any transition of a live pairing, including expiry decline and failure.
    PairingChanged {
        pairing_id: String,
        state: PairingPhase,
        sas: Option<String>,
    },
    /// Sync moved between idle, running, done, failed and blocked, so the UI never polls for it.
    /// A head-chain violation or a pin mismatch is `blocked` with a reason code in `detail`.
    SyncStateChanged {
        state: SyncState,
        detail: Option<String>,
    },
}

pub fn register_types() -> Types {
    Types::default()
        .register::<AccountId>()
        .register::<RoomId>()
        .register::<EventId>()
        .register::<UserId>()
        .register::<SubscriptionId>()
        .register::<LoginId>()
        .register::<ApiHash>()
        .register::<HistoryPin>()
        .register::<Network>()
        .register::<AccountState>()
        .register::<CapabilitiesDto>()
        .register::<Account>()
        .register::<CookieFieldDto>()
        .register::<CodeChannel>()
        .register::<ChallengeKind>()
        .register::<LoginFailureDto>()
        .register::<LoginStepDto>()
        .register::<LoginInputDto>()
        .register::<ChatKind>()
        .register::<MediaSource>()
        .register::<NotificationCount>()
        .register::<TimelineItemPreview>()
        .register::<RoomSummary>()
        .register::<RoomMemberDto>()
        .register::<RoomDetails>()
        .register::<UserProfileDto>()
        .register::<TimelineItemContent>()
        .register::<EventSendState>()
        .register::<ReactionSummary>()
        .register::<TimelineItemDto>()
        .register::<RoomSearchHit>()
        .register::<GlobalSearchHit>()
        .register::<RoomMediaKind>()
        .register::<RoomMediaItem>()
        .register::<RoomTagDef>()
        .register::<TagColour>()
        .register::<DraftDto>()
        .register::<DraftSummary>()
        .register::<ForwardFailure>()
        .register::<PairingRole>()
        .register::<PairingPhase>()
        .register::<ConfigBundleSummary>()
        .register::<ConfigImportReport>()
        .register::<DeviceDto>()
        .register::<SyncState>()
        .register::<SyncMode>()
        .register::<SyncLayerStatus>()
        .register::<SyncStatusReport>()
        .register::<VectorDiffDto<RoomSummary>>()
        .register::<VectorDiffDto<TimelineItemDto>>()
        .register::<ConnectionStatus>()
        .register::<EngineCommand>()
        .register::<EngineResponse>()
        .register::<EngineError>()
        .register::<EngineEvent>()
}

/// Characters a pairing code is drawn from. No look-alikes (`0`, `O`, `1`, `I`, `L`, `U`), so a
/// code read aloud cannot be mistyped into another. The storage layer draws codes from exactly
/// these characters and the UI accepts exactly these, so both read this one value.
pub const PAIRING_CODE_ALPHABET: &str = "23456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The generated TypeScript declaration of [`PAIRING_CODE_ALPHABET`], written next to the protocol
/// types so the UI cannot drift from the alphabet the engine draws codes from.
pub fn pairing_typescript() -> String {
    format!(
        "// This file has been generated by `cargo run -p alloy-protocol --bin generate-types`. \
Do not edit it manually.\n\
/** Characters a pairing code is drawn from; no 0/O, 1/I/L/U look-alikes. */\n\
export const PAIRING_CODE_ALPHABET = \"{PAIRING_CODE_ALPHABET}\";\n"
    )
}

pub fn export_typescript() -> Result<String, specta_typescript::Error> {
    let types = register_types();
    Typescript::default().export(&types, specta_serde::Format)
}

pub fn export_typescript_to_file(
    path: impl AsRef<std::path::Path>,
) -> Result<(), specta_typescript::Error> {
    let types = register_types();
    Typescript::default().export_to(path, &types, specta_serde::Format)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_api_hash_is_redacted_in_debug_and_plain_on_the_wire() {
        const HASH: &str = "deadbeef0123456789abcdef01234567";
        let command = EngineCommand::SetTelegramApp {
            api_id: 1,
            api_hash: ApiHash::new(HASH),
        };

        assert_eq!(
            format!("{:?}", ApiHash::new(HASH)),
            "ApiHash(<redacted>)",
            "the hash itself must never reach Debug output"
        );
        let rendered = format!("{command:?}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(
            !rendered.contains(HASH),
            "Debug of the command leaked the hash: {rendered}"
        );

        // The wire shape is unchanged: the hash is still a plain string.
        let wire = serde_json::to_value(&command).expect("serialize the command");
        assert_eq!(
            wire,
            json!({
                "action": "SetTelegramApp",
                "params": { "api_id": 1, "api_hash": HASH },
            })
        );
        assert_eq!(
            serde_json::from_value::<EngineCommand>(wire).expect("deserialize the command"),
            command
        );

        // TypeScript sees the newtype as an alias of `string`, so the UI sends a plain string.
        let ts = export_typescript().expect("export typescript should succeed");
        assert!(ts.contains("export type ApiHash = string"), "{ts}");
    }

    #[test]
    fn test_history_pin_is_redacted_in_debug_and_plain_on_the_wire() {
        const PIN: &str = "481516";
        let command = EngineCommand::EnrolHistory {
            account_id: AccountId("acc-1".into()),
            pin: HistoryPin::new(PIN),
        };

        assert_eq!(
            format!("{:?}", HistoryPin::new(PIN)),
            "HistoryPin(<redacted>)",
            "the PIN itself must never reach Debug output"
        );
        let rendered = format!("{command:?}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(
            !rendered.contains(PIN),
            "Debug of the command leaked the PIN: {rendered}"
        );

        let wire = serde_json::to_value(&command).expect("serialize the command");
        assert_eq!(
            wire,
            json!({
                "action": "EnrolHistory",
                "params": { "account_id": "acc-1", "pin": PIN },
            })
        );
        assert_eq!(
            serde_json::from_value::<EngineCommand>(wire).expect("deserialize the command"),
            command
        );
    }

    #[test]
    fn test_paginated_history_field_round_trips_and_stays_additive() {
        let answer = EngineResponse::Paginated {
            reached_start: true,
            history: Some(HistoryLimit::PinRejected {
                attempts_remaining: 2,
            }),
        };
        let wire = serde_json::to_value(&answer).expect("serialize the answer");
        assert_eq!(
            wire,
            json!({
                "type": "Paginated",
                "payload": {
                    "reached_start": true,
                    "history": { "pin_rejected": { "attempts_remaining": 2 } },
                },
            })
        );
        assert_eq!(
            serde_json::from_value::<EngineResponse>(wire).expect("deserialize the answer"),
            answer
        );

        // A payload written before the field existed still decodes, with no reason attached.
        let older = json!({
            "type": "Paginated",
            "payload": { "reached_start": true },
        });
        assert_eq!(
            serde_json::from_value::<EngineResponse>(older).expect("decode an older payload"),
            EngineResponse::Paginated {
                reached_start: true,
                history: None,
            }
        );
    }

    #[test]
    fn test_pairing_typescript_declares_the_one_alphabet() {
        let ts = pairing_typescript();
        assert!(
            ts.contains(&format!(
                "export const PAIRING_CODE_ALPHABET = \"{PAIRING_CODE_ALPHABET}\";"
            )),
            "{ts}"
        );
        // No look-alike may sneak in: `U` is the one a copied alphabet usually keeps.
        assert!(
            !PAIRING_CODE_ALPHABET.contains('U'),
            "{PAIRING_CODE_ALPHABET}"
        );
        assert_eq!(PAIRING_CODE_ALPHABET.len(), 30, "{PAIRING_CODE_ALPHABET}");
    }

    #[test]
    fn test_export_typescript() {
        let ts = export_typescript().expect("export typescript should succeed");
        assert!(ts.contains("export type Account"));
        assert!(ts.contains("export type CapabilitiesDto"));
        assert!(ts.contains("export type LoginStepDto"));
        assert!(ts.contains("export type LoginInputDto"));
        assert!(ts.contains("export type MediaSource"));
        assert!(ts.contains("export type RoomSummary"));
        assert!(ts.contains("export type TimelineItemDto"));
        assert!(ts.contains("export type EngineCommand"));
        assert!(ts.contains("export type EngineResponse"));
        assert!(ts.contains("export type EngineError"));
        assert!(ts.contains("export type EngineEvent"));
        assert!(ts.contains("export type VectorDiffDto"));
    }

    fn sample_summary() -> RoomSummary {
        RoomSummary {
            stickers_as_photos: false,
            id: RoomId("chat-1".into()),
            account_id: AccountId("acc-1".into()),
            network: Network::Telegram,
            name: Some("Ada".into()),
            avatar: Some(MediaSource {
                media_id: "media-1".into(),
            }),
            kind: ChatKind::Direct,
            is_direct: true,
            unread_notifications: NotificationCount {
                highlight_count: 1,
                notification_count: 2,
            },
            last_activity_millis: Some(1_700_000_000_000),
            latest_event: Some(TimelineItemPreview {
                sender: UserId("u-1".into()),
                timestamp_millis: 1_700_000_000_000,
                body: "Hello world".into(),
            }),
            pinned: false,
            pin_order: None,
            archived: false,
            muted_until: None,
            marked_unread: true,
            tags: vec!["work".into()],
            draft: Some("draft".into()),
            parent_id: Some(RoomId("chat-0".into())),
            is_forum: false,
        }
    }

    #[test]
    fn test_serde_roundtrip() {
        let summary = sample_summary();
        let encoded = serde_json::to_string(&summary).unwrap();
        let decoded: RoomSummary = serde_json::from_str(&encoded).unwrap();
        assert_eq!(summary, decoded);

        let diff = VectorDiffDto::PushBack { value: summary };
        let diff_json = serde_json::to_string(&diff).unwrap();
        let decoded_diff: VectorDiffDto<RoomSummary> = serde_json::from_str(&diff_json).unwrap();
        assert_eq!(diff, decoded_diff);
    }

    #[test]
    fn test_qr_step_roundtrip() {
        let step = LoginStepDto::Qr {
            payload: "tg://login?token=abc".into(),
            expires_at: 1_700_000_060_000,
        };
        let value = serde_json::to_value(&step).unwrap();
        assert_eq!(
            value,
            json!({
                "type": "qr",
                "payload": "tg://login?token=abc",
                "expires_at": 1_700_000_060_000u64,
            })
        );
        let decoded: LoginStepDto = serde_json::from_value(value).unwrap();
        assert_eq!(step, decoded);
    }

    #[test]
    fn test_cookies_input_roundtrip() {
        let input = LoginInputDto::Cookies {
            values: BTreeMap::from([(String::from("c_user"), String::from("1000"))]),
        };
        let value = serde_json::to_value(&input).unwrap();
        assert_eq!(
            value,
            json!({"type": "cookies", "values": {"c_user": "1000"}})
        );
        let decoded: LoginInputDto = serde_json::from_value(value).unwrap();
        assert_eq!(input, decoded);
    }

    #[test]
    fn test_credentials_step_wire_shape() {
        let step = LoginStepDto::Credentials {
            username_label: "Email".into(),
            alternatives: vec![LoginAlternativeDto::Cookies],
        };
        let value = serde_json::to_value(&step).unwrap();
        assert_eq!(
            value,
            json!({
                "type": "credentials",
                "username_label": "Email",
                "alternatives": ["cookies"],
            })
        );
        let decoded: LoginStepDto = serde_json::from_value(value).unwrap();
        assert_eq!(step, decoded);
    }

    #[test]
    fn test_switch_input_wire_shape() {
        let input = LoginInputDto::Switch {
            to: LoginAlternativeDto::Cookies,
        };
        let value = serde_json::to_value(&input).unwrap();
        assert_eq!(value, json!({"type": "switch", "to": "cookies"}));
        let decoded: LoginInputDto = serde_json::from_value(value).unwrap();
        assert_eq!(input, decoded);
    }

    #[test]
    fn test_begin_login_wire_shape() {
        let command = EngineCommand::BeginLogin {
            network: Network::Telegram,
        };
        assert_eq!(
            serde_json::to_value(&command).unwrap(),
            json!({"action": "BeginLogin", "params": {"network": "telegram"}})
        );

        let command = EngineCommand::BeginLogin {
            network: Network::Messenger,
        };
        assert_eq!(
            serde_json::to_value(&command).unwrap(),
            json!({"action": "BeginLogin", "params": {"network": "messenger"}})
        );
    }

    #[test]
    fn test_login_input_debug_redacts_secrets() {
        let secrets = ["123456", "hunter2", "cookie-secret"];
        let inputs = [
            LoginInputDto::Code {
                code: secrets[0].into(),
            },
            LoginInputDto::Password {
                password: secrets[1].into(),
            },
            LoginInputDto::Credentials {
                username: "ada".into(),
                password: secrets[1].into(),
            },
            LoginInputDto::Cookies {
                values: BTreeMap::from([(String::from("sessionid"), String::from(secrets[2]))]),
            },
        ];
        for input in &inputs {
            let rendered = format!("{input:?}");
            for secret in secrets {
                assert!(
                    !rendered.contains(secret),
                    "Debug output leaked a secret: {rendered}"
                );
            }
        }

        // Usernames, phone numbers and cookie names stay visible for diagnostics.
        assert!(format!("{:?}", inputs[2]).contains("ada"));
        assert!(format!("{:?}", inputs[3]).contains("sessionid"));
        assert!(
            format!(
                "{:?}",
                LoginInputDto::PhoneNumber {
                    phone: "+15550100".into()
                }
            )
            .contains("+15550100")
        );
    }

    #[test]
    fn test_engine_error_constructors() {
        let err = EngineError::not_implemented("SendMessage");
        assert_eq!(err.code, "not_implemented");
        assert!(err.message.contains("SendMessage"));

        let err = EngineError::auth_failed("Invalid credentials");
        assert_eq!(err.code, "auth_failed");

        let err = EngineError::not_supported("polls");
        assert_eq!(err.code, "not_supported");
        assert!(err.message.contains("polls"));
        assert_eq!(err.reason.as_deref(), Some("polls"));

        let err = EngineError::unavailable("account is disabled");
        assert_eq!(err.code, "unavailable");
        assert_eq!(err.message, "account is disabled");
    }

    #[test]
    fn test_export_to_ui_generated() {
        let out_dir = std::path::Path::new("../../apps/alloy/ui/src/lib/generated");
        if !out_dir.exists() {
            let _ = std::fs::create_dir_all(out_dir);
        }
        let target = out_dir.join("protocol.ts");
        let _ = export_typescript_to_file(&target);
        let _ = std::fs::write(out_dir.join("pairing.ts"), pairing_typescript());
    }

    #[test]
    fn send_sticker_round_trips() {
        let wire = serde_json::json!({"action":"SendSticker","params":{
            "room_id":"1","sticker_id":"2","reply_to":null,"txn_id":null
        }});
        let command: EngineCommand = serde_json::from_value(wire.clone()).unwrap();
        assert!(matches!(
            command,
            EngineCommand::SendSticker { txn_id: None, .. }
        ));
        assert_eq!(serde_json::to_value(command).unwrap(), wire);
    }

    #[test]
    fn old_room_defaults_to_native_stickers() {
        let room:RoomSummary=serde_json::from_value(serde_json::json!({"id":"1","account_id":"2","network":"telegram","kind":"direct","is_direct":true,"unread_notifications":{"highlight_count":0,"notification_count":0},"pinned":false,"archived":false,"tags":[]})).unwrap();
        assert!(!room.stickers_as_photos);
    }

    #[test]
    fn sticker_wire_shapes() {
        use serde_json::json;
        fn check<T: serde::de::DeserializeOwned + serde::Serialize>(wire: serde_json::Value) {
            let value = serde_json::from_value::<T>(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(value).unwrap(), wire);
        }
        for wire in [
            json!({"action":"ListStickers"}),
            json!({"action":"SaveSticker","params":{"room_id":"1","event_id":"2"}}),
            json!({"action":"ImportSticker","params":{"file_path":"demo.webp"}}),
            json!({"action":"RemoveSticker","params":{"sticker_id":"1"}}),
            json!({"action":"ConvertSticker","params":{"sticker_id":"1","frame_paths":["1.png"],"frame_ms":50}}),
            json!({"action":"SendSticker","params":{"room_id":"1","sticker_id":"2","reply_to":"3","txn_id":"4"}}),
        ] {
            check::<EngineCommand>(wire);
        }
        let sticker = json!({"id":"1","pack_id":"2","emoji":null,"format":"static","width":null,"height":null,"media_id":null,"file_path":"demo.webp","converted":false});
        check::<EngineResponse>(
            json!({"type":"StickersListed","payload":{"packs":[{"id":"2","kind":"saved","title":"Saved","stickers":[sticker]}],"recent":[sticker]}}),
        );
        check::<EngineResponse>(json!({"type":"StickerSaved","payload":{"sticker":sticker}}));
        for animated in [false, true] {
            check::<EngineResponse>(
                json!({"type":"StickerConverted","payload":{"sticker_id":"1","animated":animated}}),
            );
        }
        check::<EngineEvent>(json!({"type":"StickersChanged"}));
    }
}
