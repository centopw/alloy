//! Request/response plumbing, event forwarding, and process supervision.
//!
//! One [`Runtime`] owns the current child process. Every request gets a host-chosen id and a
//! oneshot channel; the reader task completes the channel when the matching response arrives, so
//! the writer never blocks on a response and events can interleave freely. When the pipe breaks or
//! the child exits, the pending requests fail, the host reports `Offline`, and a supervised
//! restart replays the session before live updates resume.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use alloy_connector::{
    Capabilities, ConnectionState, ConnectorError, ConnectorEvent, Frame, Network, SessionBlob,
    decode_frame, encode_frame,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{Mutex, mpsc::Sender, oneshot};
use tokio::time::{sleep, timeout};

use crate::config::SidecarConfig;
use crate::process::{self, Launched, LineRead, MAX_LINE_BYTES};

/// Events the sidecar emits before the host calls `start` are kept for the first `start` call.
const MAX_QUEUED_EVENTS: usize = 1024;

/// Restart attempts are counted in this rolling window, so a stable process never runs out of
/// restarts while a crash loop exhausts them quickly.
const RESTART_WINDOW: Duration = Duration::from_secs(10 * 60);

/// How long `stop` waits for the child to exit after stdin closes.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How long the host waits for an exit status before killing a process whose pipes already closed.
const EXIT_STATUS_TIMEOUT: Duration = Duration::from_secs(2);

/// Reported once automatic restarts are exhausted.
const CRASHED_REPEATEDLY: &str = "sidecar crashed repeatedly";

/// The error pending calls get when `stop`, or a replaced generation, takes the transport away.
const STOPPED: &str = "the sidecar was stopped";

/// What the sidecar announces about itself in `hello`. Immutable for the life of the connector:
/// protocol version and network must stay the same, and a restart announcing anything else is a
/// protocol violation.
pub(crate) struct Identity {
    pub(crate) network: Network,
    pub(crate) capabilities: Capabilities,
}

/// A request waiting for its response.
type PendingResponse = oneshot::Sender<Result<Value, ConnectorError>>;

/// Why the transport stopped.
enum Failure {
    /// The pipe closed or the process exited.
    Exited,
    /// The sidecar violated the framing or method contract.
    Protocol(String),
    /// Reading from or writing to the pipe failed.
    Transport(String),
}

/// The host side of one sidecar process.
pub(crate) struct Runtime {
    pub(crate) config: SidecarConfig,
    pub(crate) identity: Identity,
    /// Serialises process launches. `start` and the supervisor can both want a process at the same
    /// time, and two sidecars for one account fight over the same session and E2EE store, so the
    /// second caller waits here and then adopts the process the first one installed.
    launches: Mutex<()>,
    state: Mutex<State>,
}

struct State {
    /// Bumped whenever a process is installed or torn down, so callbacks from an old process are
    /// ignored instead of failing the new one's requests.
    generation: u64,
    child: Option<Child>,
    writer: Option<Arc<Mutex<ChildStdin>>>,
    pending: HashMap<u64, PendingResponse>,
    next_id: u64,
    event_sender: Option<Sender<ConnectorEvent>>,
    queued_events: VecDeque<ConnectorEvent>,
    started: bool,
    auto_restart: bool,
    /// The newest session blob seen from `restore`, a completed login, or `session_updated`.
    session: Option<SessionBlob>,
    /// Set by [`Runtime::logout`]: the account is signed out, so every data call is rejected with
    /// `Unauthorized` instead of relaunching a process with no session to restore.
    logged_out: bool,
    restarts: VecDeque<Instant>,
}

/// Tears the child down when the last handle to the runtime goes, so a connector dropped without
/// [`Runtime::stop`] — a failed login, a replaced account, a cancelled restore — cannot leave a
/// live sidecar behind for the rest of the host process.
///
/// Nothing long-lived holds a strong reference (the reader and the restart loop hold [`Weak`]), so
/// this runs exactly when the last `SidecarConnector` (or engine clone) is dropped. Teardown is
/// immediate, not graceful: stdin is closed by dropping the writer and the child is sent SIGKILL
/// straight away. A child that happens to observe the EOF before the signal lands may exit on its
/// own; one that does not is killed. tokio reaps the orphan on its next driver turn.
impl Drop for Runtime {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        state.writer.take();
        if let Some(mut child) = state.child.take()
            && let Err(error) = child.start_kill()
        {
            tracing::debug!(
                target: "alloy_sidecar",
                "cannot terminate the sidecar as its runtime drops: {error}"
            );
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            generation: 0,
            child: None,
            writer: None,
            pending: HashMap::new(),
            next_id: 0,
            event_sender: None,
            queued_events: VecDeque::new(),
            started: false,
            auto_restart: true,
            session: None,
            logged_out: false,
            restarts: VecDeque::new(),
        }
    }
}

/// Ends the process `install` replaced, so two sidecars never serve one account.
///
/// The replaced process serves the same account against the same E2EE store, so it must not outlive
/// its handle: its read loop stops at the generation check, so nothing else would end it, and
/// `kill_on_drop` only fires when the handle is finally dropped. Stdin closes, then the child is
/// signalled and promptly reaped instead of waiting for the runtime to drop the handle.
async fn retire_replaced(child: Option<Child>, writer: Option<Arc<Mutex<ChildStdin>>>) {
    drop(writer);
    if let Some(mut replaced) = child
        && let Err(error) = replaced.kill().await
    {
        // A kill that fails because the child already exited is the common case; the handle's
        // `kill_on_drop` covers a child that somehow outlives it.
        tracing::debug!(
            target: "alloy_sidecar",
            "the replaced sidecar had already exited: {error}"
        );
    }
}

impl Runtime {
    /// Launches the sidecar and performs the handshake.
    pub(crate) async fn spawn(config: SidecarConfig) -> Result<Arc<Self>, ConnectorError> {
        let launched = process::launch(&config, None).await?;
        let identity = Identity {
            network: launched.network,
            capabilities: launched.capabilities.clone(),
        };
        let runtime = Arc::new(Self {
            config,
            identity,
            launches: Mutex::new(()),
            state: Mutex::new(State::default()),
        });
        runtime.install(launched).await;
        Ok(runtime)
    }

    /// Starts a fresh process and makes it the current transport.
    ///
    /// Single-flight: when both `start` and the supervisor want a process, the second caller waits
    /// here and adopts the one the first installed. Two sidecars for one account would race over
    /// the same session and the same E2EE store, so a duplicate launch is never an option.
    async fn bring_up(self: &Arc<Self>) -> Result<(), ConnectorError> {
        let _launching = self.launches.lock().await;
        if self.state.lock().await.writer.is_some() {
            return Ok(());
        }
        let launched = process::launch(&self.config, Some(self.identity.network)).await?;
        self.install(launched).await;
        Ok(())
    }

    /// Stores the process, starts its reader and stderr tasks, and terminates the process it
    /// replaces.
    async fn install(self: &Arc<Self>, launched: Launched) {
        let Launched {
            child,
            stdin,
            stdout,
            stderr,
            ..
        } = launched;

        let (generation, replaced_child, replaced_writer) = {
            let mut state = self.state.lock().await;
            state.generation += 1;
            let replaced_child = state.child.replace(child);
            let replaced_writer = state.writer.replace(Arc::new(Mutex::new(stdin)));
            (state.generation, replaced_child, replaced_writer)
        };

        // The replaced process serves the same account against the same E2EE store, so it must not
        // outlive its handle: its read loop stops at the generation check, so nothing else would
        // end it, and `kill_on_drop` only fires when the handle is finally dropped.
        retire_replaced(replaced_child, replaced_writer).await;

        process::forward_stderr(stderr);

        // The reader holds only a weak reference: a strong one would keep the runtime — and with
        // it the child, stdin and `kill_on_drop` — alive for as long as the pipe is open, which is
        // forever when the peer never writes again. Dropping the last connector handle then stops
        // the child instead of orphaning it.
        let runtime = Arc::downgrade(self);
        tokio::spawn(async move {
            Self::read_loop(runtime, generation, stdout).await;
        });
    }

    /// Reads frames until the pipe closes, then hands control to the supervisor.
    ///
    /// Holds only a [`Weak`] reference between reads: a strong one would outlive the connector and
    /// keep the runtime — and the child it owns — alive. Dropping the last handle makes the next
    /// upgrade fail and the loop returns without touching a runtime that is already gone.
    ///
    /// Only a broken framing contract — a line over the limit, a line that is not UTF-8, or a
    /// decodable frame that breaks the protocol rules — replaces the process. A line that simply
    /// does not decode is skipped, because the sidecar may be emitting its own diagnostics on the
    /// protocol pipe and one stray line must not cost the whole session.
    async fn read_loop(runtime: Weak<Self>, generation: u64, mut stdout: BufReader<ChildStdout>) {
        loop {
            let Some(strong) = runtime.upgrade() else {
                return;
            };
            let current = strong.is_current(generation).await;
            drop(strong);
            if !current {
                return;
            }

            let bytes = match process::read_line_limited(&mut stdout, MAX_LINE_BYTES).await {
                Ok(LineRead::Line(bytes)) => bytes,
                Ok(LineRead::TooLong) => {
                    let Some(runtime) = runtime.upgrade() else {
                        return;
                    };
                    runtime
                        .disconnect(
                            generation,
                            Failure::Protocol(format!(
                                "the sidecar sent a frame longer than {limit} bytes",
                                limit = MAX_LINE_BYTES
                            )),
                        )
                        .await;
                    return;
                }
                Ok(LineRead::Eof) => {
                    let Some(runtime) = runtime.upgrade() else {
                        return;
                    };
                    runtime.disconnect(generation, Failure::Exited).await;
                    return;
                }
                Err(error) => {
                    let Some(runtime) = runtime.upgrade() else {
                        return;
                    };
                    runtime
                        .disconnect(
                            generation,
                            Failure::Transport(format!("cannot read from the sidecar: {error}")),
                        )
                        .await;
                    return;
                }
            };

            let Some(runtime) = runtime.upgrade() else {
                return;
            };
            if !runtime.is_current(generation).await {
                return;
            }

            let text = match std::str::from_utf8(&bytes) {
                Ok(text) => text,
                Err(_) => {
                    runtime
                        .disconnect(
                            generation,
                            Failure::Protocol(format!(
                                "the sidecar sent a frame that is not UTF-8: {line}",
                                line = process::describe_line(&bytes)
                            )),
                        )
                        .await;
                    return;
                }
            };

            let frame = match decode_frame(text) {
                Ok(frame) => frame,
                // A line that is not a frame is not worth the session: a sidecar that lets its
                // own diagnostic output reach stdout would otherwise drop every pending call and
                // restart the process. The escaped, truncated line names the writer, and a
                // genuinely lost response still fails on its own request timeout.
                Err(error) => {
                    let line = process::describe_line(&bytes);
                    tracing::warn!(
                        target: "alloy_sidecar",
                        "discarding an undecodable sidecar line: {error}; line: {line}"
                    );
                    continue;
                }
            };

            if let Err(reason) = runtime.handle_frame(frame).await {
                runtime
                    .disconnect(generation, Failure::Protocol(reason))
                    .await;
                return;
            }
        }
    }

    /// Applies one frame. `Err` means the peer broke the protocol and the process must be replaced.
    async fn handle_frame(&self, frame: Frame) -> Result<(), String> {
        match frame {
            Frame::Hello { .. } => Err("the sidecar sent `hello` twice".to_string()),
            Frame::Request { .. } => Err("the sidecar sent a request to the host".to_string()),
            Frame::Response { id, result, error } => {
                if result.is_some() && error.is_some() {
                    return Err(format!("response {id} carries both a result and an error"));
                }
                let pending = self.state.lock().await.pending.remove(&id);
                match pending {
                    Some(sender) => {
                        let outcome = match error {
                            Some(error) => Err(error),
                            None => Ok(result.unwrap_or(Value::Null)),
                        };
                        let _ = sender.send(outcome);
                    }
                    None => {
                        tracing::debug!(
                            target: "alloy_sidecar",
                            "ignoring a response for unknown request {id}"
                        );
                    }
                }
                Ok(())
            }
            Frame::Event { event } => {
                if let ConnectorEvent::SessionUpdated { session } = &event {
                    self.state.lock().await.session = Some(session.clone());
                }
                self.deliver(event).await;
                Ok(())
            }
        }
    }

    /// Fails the pending calls, reports the transport as offline, and restarts when allowed.
    async fn disconnect(self: &Arc<Self>, generation: u64, failure: Failure) {
        let (child, writer, pending, auto_restart) = {
            let mut state = self.state.lock().await;
            if state.generation != generation {
                return;
            }
            state.generation += 1;
            (
                state.child.take(),
                state.writer.take(),
                std::mem::take(&mut state.pending),
                state.auto_restart,
            )
        };
        drop(writer);

        let status = describe_exit(child).await;
        let (reason, error) = match failure {
            Failure::Exited => {
                let message = format!("sidecar exited: {status}");
                (message.clone(), ConnectorError::Network { message })
            }
            Failure::Protocol(message) => (message.clone(), ConnectorError::Protocol { message }),
            Failure::Transport(message) => (message.clone(), ConnectorError::Network { message }),
        };

        tracing::warn!(target: "alloy_sidecar", "sidecar transport closed: {reason}");

        for (_, sender) in pending {
            let _ = sender.send(Err(error.clone()));
        }

        self.deliver(ConnectorEvent::Connection {
            // The transport just closed. The relaunch loop below counts its own attempts and
            // reports them, and only it knows each backoff step, so this first report names
            // neither.
            state: ConnectionState::Offline {
                reason,
                attempt: None,
                next_retry_millis: None,
            },
        })
        .await;

        if auto_restart {
            tokio::spawn(self.restart_loop());
        }
    }

    /// Respawns the sidecar with exponential backoff while the restart budget allows it.
    ///
    /// The future keeps only a [`Weak`] reference between backoff steps, so a connector dropped
    /// while the loop waits ends the runtime (and its child) instead of being held alive until the
    /// loop gives up.
    ///
    /// The future is boxed deliberately: `install` → `read_loop` → `disconnect` → `restart_loop`
    /// → `bring_up` → `install` is a cycle in the async fn types, so proving the spawned futures
    /// `Send` would recurse forever. A boxed `dyn Future + Send` ends the auto-trait computation
    /// at this edge.
    fn restart_loop(self: &Arc<Self>) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let runtime = Arc::downgrade(self);
        Box::pin(async move {
            let mut attempt: u32 = 0;
            // `false` once a relaunch produced a live process whose session could not be resumed:
            // the retry then replays against the process already running instead of replacing it.
            let mut relaunch = true;
            loop {
                let Some(self_) = runtime.upgrade() else {
                    return;
                };
                if !self_.restart_allowed().await {
                    return;
                }
                if relaunch && !self_.claim_restart().await {
                    self_
                        .deliver(ConnectorEvent::Connection {
                            state: ConnectionState::Offline {
                                reason: CRASHED_REPEATEDLY.to_string(),
                                // How many relaunches were spent, which is the retry count the user
                                // waited through; zero means nothing was retried. Nothing follows
                                // this report, so there is no next delay to name.
                                attempt: (attempt > 0).then_some(attempt),
                                next_retry_millis: None,
                            },
                        })
                        .await;
                    return;
                }

                attempt += 1;
                let delay = backoff(attempt);
                // Reported before every wait, so the UI shows the real attempt count and the
                // delay this loop is about to serve instead of a constant "reconnecting".
                self_
                    .deliver(ConnectorEvent::Connection {
                        state: ConnectionState::Offline {
                            reason: if relaunch {
                                "the sidecar is restarting".to_string()
                            } else {
                                "the session could not be resumed".to_string()
                            },
                            attempt: Some(attempt),
                            next_retry_millis: Some(delay.as_millis() as u64),
                        },
                    })
                    .await;
                // The backoff must not pin the process: if the connector goes away meanwhile the
                // runtime is dropped, the child is torn down, and the upgrade below fails.
                drop(self_);
                sleep(delay).await;

                let Some(self_) = runtime.upgrade() else {
                    return;
                };
                if !self_.restart_allowed().await {
                    return;
                }

                if relaunch && let Err(error) = self_.bring_up().await {
                    tracing::warn!(
                        target: "alloy_sidecar",
                        "cannot restart the sidecar: {error}"
                    );
                    continue;
                }

                // `install` bumps the generation, so a `stop` landing between it and the replay
                // fails the pending request with the stop sentinel. That is a `Network` error like
                // any other: it is retried in the loop, which exits at the top as soon as `stop`
                // cleared `auto_restart`.
                match self_.replay().await {
                    Ok(()) => return,
                    Err(ConnectorError::Unauthorized) => {
                        // No automatic retry can revive a dead session: say so once and stay down.
                        self_
                            .deliver(ConnectorEvent::Connection {
                                state: ConnectionState::NeedsRelogin,
                            })
                            .await;
                        return;
                    }
                    Err(error) if self_.retry_replay(&error) => {
                        tracing::warn!(
                            target: "alloy_sidecar",
                            "the sidecar restarted but the session could not be resumed: {error}"
                        );
                        // Replay on the live process when it is still there; when it has gone too,
                        // the next attempt needs a fresh one.
                        relaunch = self_.state.lock().await.writer.is_none();
                    }
                    Err(error) => {
                        let network = self_.identity.network;
                        tracing::warn!(
                            target: "alloy_sidecar",
                            "the sidecar restarted but the {network} session could not be resumed \
                             and cannot be retried: {error}"
                        );
                        return;
                    }
                }
            }
        })
    }

    /// Whether a failed `replay` is worth another attempt on the running process.
    fn retry_replay(&self, error: &ConnectorError) -> bool {
        matches!(
            error,
            ConnectorError::Network { .. } | ConnectorError::RateLimited { .. }
        )
    }

    /// Re-establishes the session and live updates on a freshly launched process.
    ///
    /// `Online` is not reported here: only the sidecar knows when its network stream is live, and
    /// it reports that itself once `start` connects.
    async fn replay(self: &Arc<Self>) -> Result<(), ConnectorError> {
        let (started, session) = {
            let state = self.state.lock().await;
            (state.started, state.session.clone())
        };
        if !started {
            return Ok(());
        }
        let Some(session) = session else {
            return Ok(());
        };

        self.request("restore", json!({ "session": session }))
            .await?;
        self.request("start", json!({})).await?;
        Ok(())
    }

    /// Starts live updates: remembers the sender, flushes pre-start events, then starts the
    /// sidecar.
    pub(crate) async fn start(
        self: &Arc<Self>,
        events: Sender<ConnectorEvent>,
    ) -> Result<(), ConnectorError> {
        let (running, session) = {
            let mut state = self.state.lock().await;
            if state.logged_out {
                return Err(ConnectorError::Unauthorized);
            }
            // An explicit start is the user asking for a fresh attempt, so it re-opens the restart
            // budget a crash loop spent; the rolling window still caps the rate.
            state.restarts.clear();
            (state.writer.is_some(), state.session.clone())
        };
        if !running {
            self.bring_up().await?;
            if let Some(session) = session {
                self.request("restore", json!({ "session": session }))
                    .await?;
            }
        }

        let queued = {
            let mut state = self.state.lock().await;
            state.event_sender = Some(events.clone());
            state.started = true;
            state.auto_restart = true;
            std::mem::take(&mut state.queued_events)
        };
        for event in queued {
            if events.send(event).await.is_err() {
                break;
            }
        }

        if let Err(error) = self.request("start", json!({})).await {
            let mut state = self.state.lock().await;
            state.started = false;
            state.event_sender = None;
            return Err(error);
        }
        Ok(())
    }

    /// Stops live updates and terminates the child process.
    pub(crate) async fn stop(self: &Arc<Self>) -> Result<(), ConnectorError> {
        let has_transport = {
            let mut state = self.state.lock().await;
            state.started = false;
            state.auto_restart = false;
            state.event_sender = None;
            state.writer.is_some()
        };

        if has_transport && let Err(error) = self.request("stop", json!({})).await {
            tracing::debug!(
                target: "alloy_sidecar",
                "the sidecar did not acknowledge `stop`: {error}"
            );
        }

        let (child, writer, pending) = {
            let mut state = self.state.lock().await;
            state.generation += 1;
            (
                state.child.take(),
                state.writer.take(),
                std::mem::take(&mut state.pending),
            )
        };
        for (_, sender) in pending {
            let _ = sender.send(Err(ConnectorError::Network {
                message: STOPPED.to_string(),
            }));
        }
        drop(writer);

        let Some(mut child) = child else {
            return Ok(());
        };
        match timeout(SHUTDOWN_GRACE, child.wait()).await {
            Ok(Ok(_status)) => Ok(()),
            Ok(Err(error)) => Err(ConnectorError::Network {
                message: format!("cannot wait for the sidecar to exit: {error}"),
            }),
            Err(_) => child.kill().await.map_err(|error| ConnectorError::Network {
                message: format!("cannot terminate the sidecar: {error}"),
            }),
        }
    }

    /// Signs the account out: the process is stopped (which disconnects the session and closes the
    /// E2EE device store), and every later data call is rejected with `Unauthorized`.
    ///
    /// No logout request is sent: this host serves Messenger, and the library refuses to unlink a
    /// Messenger-credentialled E2EE client ("can't logout with Messenger credentials"), deleting
    /// nothing when it does. There is no remote state to revoke, so the sign-out is local teardown.
    pub(crate) async fn logout(self: &Arc<Self>) -> Result<(), ConnectorError> {
        let result = self.stop().await;
        self.state.lock().await.logged_out = true;
        result
    }

    /// Sends one request and waits for its response.
    ///
    /// Writing the frame and waiting for the answer share one `request_timeout` budget. A write
    /// that blocks (a sidecar that stopped draining stdin) is therefore bounded too, and both a
    /// write timeout and a write error such as `EPIPE` leave the pipe unusable, so the transport is
    /// disconnected instead of kept with a wedged stdin. A response timeout alone still leaves the
    /// process running: a sidecar that is merely slow is not killed.
    async fn request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<Value, ConnectorError> {
        let (id, generation, writer, receiver) = {
            let mut state = self.state.lock().await;
            let writer = state
                .writer
                .clone()
                .ok_or_else(|| ConnectorError::Network {
                    message: "the sidecar is not running; call start to relaunch it".to_string(),
                })?;
            let id = state.next_id;
            state.next_id += 1;
            let generation = state.generation;
            let (sender, receiver) = oneshot::channel();
            state.pending.insert(id, sender);
            (id, generation, writer, receiver)
        };

        let frame = Frame::Request {
            id,
            method: method.to_string(),
            params,
        };
        let write = timeout(self.config.request_timeout, write_frame(&writer, &frame)).await;
        let write_failure = match write {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("cannot write to the sidecar: {error}")),
            Err(_) => Some(format!(
                "the sidecar did not accept `{method}` within {:?}",
                self.config.request_timeout
            )),
        };
        if let Some(message) = write_failure {
            self.state.lock().await.pending.remove(&id);
            drop(writer);
            self.disconnect(generation, Failure::Transport(message.clone()))
                .await;
            return Err(ConnectorError::Network { message });
        }

        match timeout(self.config.request_timeout, receiver).await {
            Ok(response) => response.unwrap_or_else(|_| {
                Err(ConnectorError::Network {
                    message: format!("the sidecar dropped the response to `{method}`"),
                })
            }),
            Err(_) => {
                self.state.lock().await.pending.remove(&id);
                Err(ConnectorError::Network {
                    message: format!(
                        "the sidecar did not answer `{method}` within {:?}",
                        self.config.request_timeout
                    ),
                })
            }
        }
    }

    /// Sends a request and decodes its result.
    pub(crate) async fn call<T: DeserializeOwned>(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<T, ConnectorError> {
        if self.state.lock().await.logged_out {
            return Err(ConnectorError::Unauthorized);
        }
        let value = self.request(method, params).await?;
        serde_json::from_value(value).map_err(|error| ConnectorError::Protocol {
            message: format!("the sidecar returned an invalid `{method}` result: {error}"),
        })
    }

    /// Sends a request whose method returns nothing.
    pub(crate) async fn call_unit(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<(), ConnectorError> {
        if self.state.lock().await.logged_out {
            return Err(ConnectorError::Unauthorized);
        }
        match self.request(method, params).await? {
            Value::Null => Ok(()),
            other => Err(ConnectorError::Protocol {
                message: format!("`{method}` returned a value where none was expected: {other}"),
            }),
        }
    }

    /// Remembers the newest session blob so a restart can restore it.
    pub(crate) async fn remember_session(&self, session: SessionBlob) {
        self.state.lock().await.session = Some(session);
    }

    /// Hands one event to `start`'s sender, or queues it until `start` is called.
    async fn deliver(&self, event: ConnectorEvent) {
        let sender = {
            let mut state = self.state.lock().await;
            match state.event_sender.clone() {
                Some(sender) => sender,
                None => {
                    if state.queued_events.len() >= MAX_QUEUED_EVENTS {
                        state.queued_events.pop_front();
                        tracing::warn!(
                            target: "alloy_sidecar",
                            "dropping the oldest queued connector event: {limit} buffered",
                            limit = MAX_QUEUED_EVENTS
                        );
                    }
                    state.queued_events.push_back(event);
                    return;
                }
            }
        };

        if sender.send(event).await.is_err() {
            let mut state = self.state.lock().await;
            if state
                .event_sender
                .as_ref()
                .is_some_and(|current| current.same_channel(&sender))
            {
                state.event_sender = None;
            }
        }
    }

    async fn is_current(&self, generation: u64) -> bool {
        self.state.lock().await.generation == generation
    }

    async fn restart_allowed(&self) -> bool {
        self.state.lock().await.auto_restart
    }

    /// Counts one restart against the rolling budget; `false` means the sidecar must stay down.
    async fn claim_restart(&self) -> bool {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        while let Some(first) = state.restarts.front() {
            if now.duration_since(*first) < RESTART_WINDOW {
                break;
            }
            state.restarts.pop_front();
        }
        if state.restarts.len() >= self.config.max_restarts as usize {
            return false;
        }
        state.restarts.push_back(now);
        true
    }
}

/// Writes one frame, serialised with every other writer through the stdin mutex.
async fn write_frame(writer: &Mutex<ChildStdin>, frame: &Frame) -> std::io::Result<()> {
    let line = encode_frame(frame);
    let mut writer = writer.lock().await;
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

/// Backoff before restart attempt `attempt`: 1 s, 2 s, 4 s, ... capped at 60 s.
fn backoff(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(6);
    Duration::from_secs((1_u64 << exponent).min(60))
}

/// Waits for the child's exit status, killing it when the pipe closed but the process lingers.
async fn describe_exit(child: Option<Child>) -> String {
    let Some(mut child) = child else {
        return "no process handle".to_string();
    };
    match timeout(EXIT_STATUS_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => status.to_string(),
        Ok(Err(error)) => format!("wait failed: {error}"),
        Err(_) => {
            let _ = child.kill().await;
            "killed after the pipe closed".to_string()
        }
    }
}

/// Process expiry is asserted through `ps`, so these tests are unix-only.
///
/// They do not launch the fake sidecar binary: `cargo test --lib` builds no `[[bin]]` target, so a
/// unit test that needed that binary failed on every clean target directory (CI included). A plain
/// `sh` child stands in for the sidecar; `retire_replaced` never speaks to it.
#[cfg(all(test, unix))]
mod tests {
    use std::process::Stdio;
    use std::time::Duration;

    use super::*;

    /// A stand-in sidecar process, with the pipes the runtime would hold.
    fn stand_in(script: &str) -> (Child, ChildStdin) {
        let mut child = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn a stand-in process");
        let stdin = child.stdin.take().expect("stdin");
        (child, stdin)
    }

    #[tokio::test]
    async fn the_replaced_process_is_killed_and_the_replacement_is_not() {
        // It ignores the EOF a closed stdin sends, so only the kill can end it.
        let (first, first_stdin) = stand_in("exec sleep 30");
        let first_pid = first.id().expect("a live process has a pid");

        let (second, second_stdin) = stand_in("exec sleep 30");
        let second_pid = second.id().expect("a live process has a pid");

        retire_replaced(Some(first), Some(Arc::new(Mutex::new(first_stdin)))).await;

        // Two sidecars on one account fight over the same session and the same E2EE store, so the
        // replaced process must be gone rather than orphaned behind a dropped handle.
        wait_until_gone(first_pid).await;
        assert!(
            process_alive(second_pid),
            "the replacement is the live process"
        );

        // Closing the replacement's stdin is not what ends it, so the assertion above holds for a
        // sidecar that ignores EOF as much as for one that does; dropping it kills it here.
        drop(second_stdin);
        drop(second);
    }

    /// Waits until the process is reaped. A killed child lingers as a zombie until the runtime's
    /// reaper collects it, which is not the same instant as the kill.
    async fn wait_until_gone(pid: u32) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while process_alive(pid) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the replaced sidecar kept running"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn process_alive(pid: u32) -> bool {
        std::process::Command::new("ps")
            .arg("-p")
            .arg(pid.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}
