//! How the host launches and supervises one sidecar process.

use std::path::PathBuf;
use std::time::Duration;

use alloy_connector::ChatKind;
use serde::{Deserialize, Serialize};

fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Subset of a host-stored chat passed to the sidecar on `start` so it can revisit chats that the
/// network's initial inbox table omits (such as encrypted direct chats whose stored title is still
/// a placeholder) without clobbering their activity, unread, pin, archive, or mute state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredChat {
    pub remote_chat_id: String,
    pub kind: ChatKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub last_activity_at: i64,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub unread_count: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_order: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_archived: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_muted: bool,
}

/// Launch parameters for a [`crate::SidecarConnector`].
///
/// The sidecar is a plain executable: the host passes the command line, extra environment
/// variables, and the data directory it may write to. Nothing about the protocol is configured
/// here; the executable announces its network and capabilities in the `hello` frame.
#[derive(Debug, Clone)]
pub struct SidecarConfig {
    /// Executable to run, either absolute or resolved through `PATH`.
    pub program: PathBuf,
    /// Arguments passed to the executable, in order.
    pub args: Vec<String>,
    /// Additional environment variables for the child, on top of the host's own.
    pub env: Vec<(String, String)>,
    /// Directory the sidecar may keep credentials and media in. Passed as
    /// `ALLOY_SIDECAR_DATA_DIR`; created if it does not exist.
    pub data_dir: PathBuf,
    /// Host-stored chats sent in `start` params so the sidecar can revisit placeholder titles at
    /// startup. Empty for normal launches, which keeps `start` params `{}`.
    pub stored_chats: Vec<StoredChat>,
    /// How long one request may stay unanswered before it fails. A sidecar that needs longer than
    /// this for a legitimate call is a bug worth surfacing.
    pub request_timeout: Duration,
    /// How long the sidecar may take to send `hello` after the process starts.
    pub hello_timeout: Duration,
    /// How many automatic restarts are allowed inside [`Self::restart_window`].
    ///
    /// Once this budget is full, the supervisor waits for the oldest restart to leave the rolling
    /// window before launching again rather than giving up permanently. Setting `0` disables
    /// automatic restarts altogether.
    pub max_restarts: u32,
    /// Rolling window for [`Self::max_restarts`]. Defaults to ten minutes.
    pub restart_window: Duration,
}

impl SidecarConfig {
    /// A configuration with the documented defaults: a 60 s request timeout, a 10 s handshake
    /// timeout, five restarts per ten minutes, no extra arguments and no extra environment.
    pub fn new(program: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            data_dir: data_dir.into(),
            stored_chats: Vec::new(),
            request_timeout: Duration::from_secs(60),
            hello_timeout: Duration::from_secs(10),
            max_restarts: 5,
            restart_window: Duration::from_secs(10 * 60),
        }
    }
}
