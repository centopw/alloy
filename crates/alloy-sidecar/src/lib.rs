//! The host side of an out-of-process connector.
//!
//! [`SidecarConnector`] implements [`Connector`] by driving an external executable over the
//! newline-delimited JSON framing defined in [`alloy_connector::rpc`]: one JSON object per line on
//! stdin and stdout, a `hello` handshake first, requests correlated by id, and events interleaved
//! between responses. The Messenger connector (`sidecars/alloy-meta`) is the first user; the same
//! host serves any executable that speaks the protocol.
//!
//! # Supervision
//!
//! The host owns the process. When the child exits or the pipe breaks, every pending call fails
//! with [`ConnectorError::Network`] (`"sidecar exited: <status>"`), the host emits
//! [`ConnectionState::Offline`](alloy_connector::ConnectionState::Offline), and the process is
//! relaunched with exponential backoff (1 s, 2 s, 4 s, ... capped at 60 s). At most
//! [`SidecarConfig::max_restarts`] relaunches happen inside [`SidecarConfig::restart_window`] (ten
//! minutes by default); once that budget is full the supervisor reports `"sidecar crashed
//! repeatedly"` with the remaining cooldown and keeps recovering as slots leave the window. When
//! recovery genuinely stops (a non-retryable replay error or `max_restarts == 0`), the host emits
//! [`ConnectionState::Disconnected`](alloy_connector::ConnectionState::Disconnected) with no
//! countdown. Offline reports carry the failed attempt the emitter
//! counted, whether that is the child's own retry loop or this host's relaunches, so the engine can
//! show real progress; a report with no count arrives as `attempt: None`.
//!
//! Before every wait the restart loop reports the attempt it is about to make and the backoff it
//! will serve, so the UI shows real progress. After a restart the host replays the session it was
//! given (through [`Connector::restore`], a completed login, or
//! [`ConnectorEvent::SessionUpdated`]) and re-sends `start`, so a live account keeps receiving
//! events without the engine repeating the login. A retryable replay failure (`Network` or
//! `RateLimited`) is retried on the same process inside the same backoff loop; a session that
//! needs a re-login reports
//! [`ConnectionState::NeedsRelogin`](alloy_connector::ConnectionState::NeedsRelogin) and stops the
//! loop. [`ConnectionState::Online`](alloy_connector::ConnectionState::Online) is reported only by
//! the sidecar, which is the only end that knows its network stream is live.
//!
//! # Events
//!
//! Events flow to the sender passed to [`Connector::start`] in arrival order. Before `start` is
//! called they are buffered in a 1024-entry queue; when the queue is full the oldest event is
//! dropped with a warning, because a connector that has not been started has no consumer.
//!
//! # Framing limits
//!
//! A line longer than 16 MiB is a protocol violation: the host fails the pending calls with
//! [`ConnectorError::Protocol`] and replaces the process. A line that is not a decodable frame is
//! logged with its escaped, truncated bytes and skipped, so one stray diagnostic on the protocol
//! pipe does not cost the session; an unanswered request still fails on its own timeout. Requests
//! time out after [`SidecarConfig::request_timeout`]; the timeout is reported as a
//! [`ConnectorError::Network`] failure and the process is left running, so a sidecar that is
//! merely slow is not killed. Writing the request shares that same budget: a write that blocks
//! (the child stopped draining stdin) or fails (a broken pipe) leaves the transport unusable, so
//! the host disconnects it and supervises a relaunch instead.

use std::path::Path;
use std::sync::Arc;

use alloy_connector::{
    BackfillAnchor, Capabilities, Connector, ConnectorError, ConnectorEvent, HistoryEnrolment,
    HistoryPin, LoginFailure, LoginInput, LoginStep, MediaRef, Network, OutgoingMessage, Page,
    RemoteChat, RemoteMember, RemoteMessage, RemoteUser, SendAck, SessionBlob,
};
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc::Sender;

mod config;
mod process;
mod runtime;

pub use config::{SidecarConfig, StoredChat};

use runtime::Runtime;

/// A [`Connector`] that supervises an external executable speaking the connector protocol.
pub struct SidecarConnector {
    runtime: Arc<Runtime>,
}

impl SidecarConnector {
    /// Starts the executable and performs the `hello` handshake.
    ///
    /// Fails with [`ConnectorError::Protocol`] when the sidecar announces a different protocol
    /// version or does not send `hello` first; such a process is terminated instead of used. The
    /// network and capabilities reported here back [`Connector::network`] and
    /// [`Connector::capabilities`].
    pub async fn spawn(config: SidecarConfig) -> Result<Self, ConnectorError> {
        Ok(Self {
            runtime: Runtime::spawn(config).await?,
        })
    }
}

#[async_trait]
impl Connector for SidecarConnector {
    fn network(&self) -> Network {
        self.runtime.identity.network
    }

    fn capabilities(&self) -> Capabilities {
        self.runtime.identity.capabilities.clone()
    }

    async fn begin_login(&self) -> LoginStep {
        match self.runtime.call("begin_login", json!({})).await {
            Ok(step) => step,
            Err(error) => LoginStep::Failed {
                reason: login_failure(error),
            },
        }
    }

    async fn submit_login(&self, input: LoginInput) -> LoginStep {
        let params = json!({ "input": input });
        match self.runtime.call("submit_login", params).await {
            Ok(step) => {
                if let LoginStep::Done { session, .. } = &step {
                    self.runtime.remember_session(session.clone()).await;
                }
                step
            }
            Err(error) => LoginStep::Failed {
                reason: login_failure(error),
            },
        }
    }

    async fn restore(&self, session: SessionBlob) -> Result<RemoteUser, ConnectorError> {
        let params = json!({ "session": session.clone() });
        let user = self.runtime.call("restore", params).await?;
        self.runtime.remember_session(session).await;
        Ok(user)
    }

    async fn enrol_history(&self, pin: HistoryPin) -> Result<HistoryEnrolment, ConnectorError> {
        // The method name and the single `pin` parameter are the wire contract with the sidecar;
        // the PIN travels no further than this call and is never stored or logged here.
        let value = self
            .runtime
            .call::<serde_json::Value>("historyPin", json!({ "pin": pin }))
            .await?;
        match value {
            // The sidecar's existing `ok` shape is a bare null.
            serde_json::Value::Null => Ok(HistoryEnrolment {
                pin_backup: true,
                enrolled: true,
            }),
            serde_json::Value::Object(ref map)
                if map.get("enrolled").and_then(serde_json::Value::as_bool) == Some(true) =>
            {
                Ok(HistoryEnrolment {
                    pin_backup: map
                        .get("pin_backup")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                    enrolled: true,
                })
            }
            other => Err(ConnectorError::Protocol {
                message: format!(
                    "`historyPin` returned {other}, which carries no successful enrolment"
                ),
            }),
        }
    }

    async fn start(&self, events: Sender<ConnectorEvent>) -> Result<(), ConnectorError> {
        self.runtime.start(events).await
    }

    async fn stop(&self) -> Result<(), ConnectorError> {
        self.runtime.stop().await
    }

    async fn list_chats(
        &self,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<Page<RemoteChat>, ConnectorError> {
        let params = json!({ "cursor": cursor, "limit": limit });
        self.runtime.call("list_chats", params).await
    }

    async fn list_members(
        &self,
        remote_chat_id: &str,
    ) -> Result<Vec<RemoteMember>, ConnectorError> {
        let params = json!({ "remote_chat_id": remote_chat_id });
        self.runtime.call("list_members", params).await
    }

    async fn backfill(
        &self,
        remote_chat_id: &str,
        before: Option<BackfillAnchor>,
        limit: usize,
    ) -> Result<Page<RemoteMessage>, ConnectorError> {
        let params = backfill_params(remote_chat_id, before, limit);
        self.runtime.call("backfill", params).await
    }

    async fn send(&self, message: OutgoingMessage) -> Result<SendAck, ConnectorError> {
        let params = json!({ "message": message });
        self.runtime.call("send", params).await
    }

    async fn edit(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        body: String,
        formatted: Option<String>,
    ) -> Result<(), ConnectorError> {
        let params = json!({
            "remote_chat_id": remote_chat_id,
            "remote_msg_id": remote_msg_id,
            "body": body,
            "formatted": formatted,
        });
        self.runtime.call_unit("edit", params).await
    }

    async fn delete(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        for_everyone: bool,
    ) -> Result<(), ConnectorError> {
        let params = json!({
            "remote_chat_id": remote_chat_id,
            "remote_msg_id": remote_msg_id,
            "for_everyone": for_everyone,
        });
        self.runtime.call_unit("delete", params).await
    }

    async fn react(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        emoji: &str,
    ) -> Result<(), ConnectorError> {
        let params = json!({
            "remote_chat_id": remote_chat_id,
            "remote_msg_id": remote_msg_id,
            "emoji": emoji,
        });
        self.runtime.call_unit("react", params).await
    }

    async fn unreact(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        emoji: &str,
    ) -> Result<(), ConnectorError> {
        let params = json!({
            "remote_chat_id": remote_chat_id,
            "remote_msg_id": remote_msg_id,
            "emoji": emoji,
        });
        self.runtime.call_unit("unreact", params).await
    }

    async fn mark_read(
        &self,
        remote_chat_id: &str,
        up_to_remote_msg_id: &str,
    ) -> Result<(), ConnectorError> {
        let params = json!({
            "remote_chat_id": remote_chat_id,
            "up_to_remote_msg_id": up_to_remote_msg_id,
        });
        self.runtime.call_unit("mark_read", params).await
    }

    async fn set_typing(&self, remote_chat_id: &str, typing: bool) -> Result<(), ConnectorError> {
        let params = json!({ "remote_chat_id": remote_chat_id, "typing": typing });
        self.runtime.call_unit("set_typing", params).await
    }

    async fn set_chat_pinned(
        &self,
        remote_chat_id: &str,
        pinned: bool,
    ) -> Result<(), ConnectorError> {
        let params = json!({ "remote_chat_id": remote_chat_id, "pinned": pinned });
        self.runtime.call_unit("set_chat_pinned", params).await
    }

    async fn reorder_pinned_chats(&self, remote_chat_ids: &[String]) -> Result<(), ConnectorError> {
        let params = json!({ "remote_chat_ids": remote_chat_ids });
        self.runtime.call_unit("reorder_pinned_chats", params).await
    }

    async fn set_message_pinned(
        &self,
        remote_chat_id: &str,
        remote_msg_id: &str,
        pinned: bool,
    ) -> Result<(), ConnectorError> {
        let params = json!({
            "remote_chat_id": remote_chat_id,
            "remote_msg_id": remote_msg_id,
            "pinned": pinned,
        });
        self.runtime.call_unit("set_message_pinned", params).await
    }

    async fn fetch_media(&self, media: &MediaRef, dest_path: &Path) -> Result<u64, ConnectorError> {
        let dest_path = dest_path
            .to_str()
            .ok_or_else(|| ConnectorError::InvalidInput {
                message: format!(
                    "the media destination is not a UTF-8 path: {}",
                    dest_path.display()
                ),
            })?;
        let params = json!({ "media": media, "dest_path": dest_path });
        self.runtime.call("fetch_media", params).await
    }

    async fn logout(&self) -> Result<(), ConnectorError> {
        // A Messenger account cannot be unlinked from this device: the library the sidecar bundles
        // refuses the call for a Messenger-credentialled E2EE client and changes nothing when it
        // does, so asking would be a guaranteed failure the sidecar reports at warn on every
        // sign-out. There is no remote state to revoke here, only local state to drop, and stopping
        // the process does that: the socket disconnects, the E2EE device store closes, and the
        // engine removes the account directory. Data calls then answer `Unauthorized`.
        self.runtime.logout().await
    }
}

/// Turns a host-side transport failure into the `Failed` step login callers expect.
///
/// Login never returns `Err`: the trait's contract is a total state machine, so a sidecar that
/// cannot be reached becomes a failure the UI can render and retry.
fn login_failure(error: ConnectorError) -> LoginFailure {
    match error {
        ConnectorError::Unauthorized => LoginFailure::Network {
            message: "the connector reported an unauthorized session".to_string(),
        },
        ConnectorError::RateLimited { retry_after_ms } => {
            LoginFailure::RateLimited { retry_after_ms }
        }
        ConnectorError::NotSupported { .. } => LoginFailure::NotSupported,
        ConnectorError::Network { message } => LoginFailure::Network { message },
        ConnectorError::Protocol { message } => LoginFailure::Network {
            message: format!("connector protocol error: {message}"),
        },
        ConnectorError::InvalidInput { message } => LoginFailure::InvalidInput {
            field: None,
            message,
        },
        // The archive is not part of login; none of these can come from a login step.
        ConnectorError::PinBackupUnavailable
        | ConnectorError::PinRejected { .. }
        | ConnectorError::PinLockedOut => LoginFailure::NotSupported,
    }
}

fn backfill_params(
    remote_chat_id: &str,
    before: Option<BackfillAnchor>,
    limit: usize,
) -> serde_json::Value {
    let mut params = json!({
        "remote_chat_id": remote_chat_id,
        "before": before.as_ref().map(|anchor| &anchor.remote_msg_id),
        "limit": limit,
    });
    if let Some(sent_at) = before.and_then(|anchor| anchor.sent_at) {
        params["before_sent_at"] = json!(sent_at);
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backfill_only_sends_known_anchor_time() {
        let anchor = |sent_at| {
            Some(BackfillAnchor {
                remote_msg_id: "7537762911767253070".into(),
                sent_at,
            })
        };
        assert_eq!(
            backfill_params("e2ee:1", anchor(Some(1700000000123)), 10),
            json!({"remote_chat_id":"e2ee:1","before":"7537762911767253070","before_sent_at":1700000000123_i64,"limit":10})
        );
        assert_eq!(
            backfill_params("chat", anchor(None), 10),
            json!({"remote_chat_id":"chat","before":"7537762911767253070","limit":10})
        );
        assert_eq!(
            backfill_params("chat", None, 10),
            json!({"remote_chat_id":"chat","before":null,"limit":10})
        );
    }
}
