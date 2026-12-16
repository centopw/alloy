//! A sidecar test double: it serves [`alloy_connector::fake::FakeConnector`] over the NDJSON
//! connector protocol so the host's process supervision can be tested without Messenger or a
//! network.
//!
//! Requests are dispatched concurrently, exactly like a real sidecar that talks to a network, and
//! every frame is written through one mutex so lines never interleave.
//!
//! Test flags, all optional environment variables:
//!
//! - `ALLOY_FAKE_SIDECAR_BAD_VERSION=1` — announce protocol version 999 in `hello`.
//! - `ALLOY_FAKE_SIDECAR_CRASH_AFTER=<n>` — exit without answering the `n + 1`th request, which
//!   simulates a crash with a call in flight.
//! - `ALLOY_FAKE_SIDECAR_PID_FILE=<path>` — write the process id there at startup.
//! - `ALLOY_FAKE_SIDECAR_PID_LOG=<path>` — append the process id there at startup, so a test can
//!   count how many processes the host spawned.
//! - `ALLOY_FAKE_SIDECAR_GARBAGE_BEFORE=<n>` — write one undecodable line to stdout just before
//!   answering the `n`th request, so the host's tolerance of a stray line can be tested between
//!   two frames.
//! - `ALLOY_FAKE_SIDECAR_OFFLINE_ATTEMPT=<n>` and `ALLOY_FAKE_SIDECAR_OFFLINE_RETRY_MS=<ms>` —
//!   after `start`, emit an offline report carrying attempt `n` and a next-retry delay of `ms`, so
//!   the host's decoding of a counted retry and of the connector's own delay can be tested. Setting
//!   either one injects the report; the unset one stays `null` on the wire.
//! - `ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES=<n>` with `ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND=<kind>`
//!   and `ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE=<path>` — answer the first `n` `restore`
//!   requests with `kind` (`network`, `rate_limited`, `unauthorized`) instead of restoring. The
//!   count lives in the file so it survives the process restart the test is exercising.
//! - `ALLOY_FAKE_SIDECAR_STDIN_MODE=block:<n>` — after the handshake, stop reading requests once
//!   `n` lines have been read, without closing stdin, so a large write fills the pipe and stalls.
//!   Any other value is ignored (today there is no mode that closes stdin: that pipe is the
//!   process's own stdin and the fake cannot close it from inside).

use std::env;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use alloy_connector::fake::{FAKE_USER_ID, FakeConnector};
use alloy_connector::{
    BackfillAnchor, ChatKind, ConnectionState, Connector, ConnectorError, ConnectorEvent, Frame,
    LoginInput, MediaRef, MessageKind, OutgoingMessage, PROTOCOL_VERSION, RemoteChat,
    RemoteMessage, SendAck, SessionBlob, decode_frame, encode_frame,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter, Stdout};
use tokio::sync::{
    Mutex,
    mpsc::{Sender, channel},
};

const BAD_VERSION_ENV: &str = "ALLOY_FAKE_SIDECAR_BAD_VERSION";
const CRASH_AFTER_ENV: &str = "ALLOY_FAKE_SIDECAR_CRASH_AFTER";
const PID_FILE_ENV: &str = "ALLOY_FAKE_SIDECAR_PID_FILE";
const PID_LOG_ENV: &str = "ALLOY_FAKE_SIDECAR_PID_LOG";
const GARBAGE_BEFORE_ENV: &str = "ALLOY_FAKE_SIDECAR_GARBAGE_BEFORE";
const OFFLINE_ATTEMPT_ENV: &str = "ALLOY_FAKE_SIDECAR_OFFLINE_ATTEMPT";
const OFFLINE_RETRY_ENV: &str = "ALLOY_FAKE_SIDECAR_OFFLINE_RETRY_MS";
const RESTORE_FAIL_TIMES_ENV: &str = "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES";
const RESTORE_FAIL_KIND_ENV: &str = "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND";
const RESTORE_FAIL_COUNT_ENV: &str = "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE";
const RESTORE_RETRY_AFTER_ENV: &str = "ALLOY_FAKE_SIDECAR_RESTORE_RETRY_AFTER_MS";
const STDIN_MODE_ENV: &str = "ALLOY_FAKE_SIDECAR_STDIN_MODE";
const HOLD_DIR_ENV: &str = "ALLOY_FAKE_SIDECAR_HOLD_DIR";
const LINGER_EXIT_AFTER_ENV: &str = "ALLOY_FAKE_SIDECAR_LINGER_EXIT_AFTER";
const LINGER_EXIT_MS_ENV: &str = "ALLOY_FAKE_SIDECAR_LINGER_EXIT_MS";
const START_PARAMS_LOG_ENV: &str = "ALLOY_FAKE_SIDECAR_START_PARAMS_LOG";
const REPAIR_CHAT_ENV: &str = "ALLOY_FAKE_SIDECAR_REPAIR_CHAT";
const SEND_PARAMS_LOG_ENV: &str = "ALLOY_FAKE_SIDECAR_SEND_PARAMS_LOG";
const STICKERS_AS_PHOTOS_CHAT_ENV: &str = "ALLOY_FAKE_SIDECAR_STICKERS_AS_PHOTOS_CHAT";

static STICKER_SEQ: AtomicU64 = AtomicU64::new(1);

/// How many `restore` calls to answer with an injected failure, with the kind to answer with and
/// the file that counts them across restarts.
struct RestoreFailure {
    remaining: u32,
    kind: ConnectorError,
    count_file: PathBuf,
}

/// Reason the injected offline report carries; the test only pins the attempt and the delay.
const INJECTED_OFFLINE_REASON: &str = "simulated outage";

/// Events the fake connector produces while one request runs. The host drains its own receiver
/// promptly; this only has to be large enough that a burst of `start` events cannot block.
const EVENT_BUFFER: usize = 1024;

/// Exit code used when `ALLOY_FAKE_SIDECAR_CRASH_AFTER` fires.
const CRASH_EXIT_CODE: i32 = 17;

type Writer = Arc<Mutex<BufWriter<Stdout>>>;

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("fake-sidecar: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(path) = env::var(PID_FILE_ENV) {
        std::fs::write(path, std::process::id().to_string())?;
    }
    if let Ok(path) = env::var(PID_LOG_ENV) {
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        writeln!(log, "{}", std::process::id())?;
    }

    let connector = Arc::new(FakeConnector::new());
    let protocol_version = match env::var(BAD_VERSION_ENV).as_deref() {
        Ok("1") => 999,
        _ => PROTOCOL_VERSION,
    };
    let crash_after: Option<u64> = env::var(CRASH_AFTER_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok());
    let offline_attempt: Option<u32> = env::var(OFFLINE_ATTEMPT_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok());
    let offline_retry_millis: Option<u64> = env::var(OFFLINE_RETRY_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok());
    let garbage_before: Option<u64> = env::var(GARBAGE_BEFORE_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok());
    let restore_failure: Option<Arc<Mutex<RestoreFailure>>> = restore_failure();
    let stdin_break: Option<u64> = env::var(STDIN_MODE_ENV)
        .ok()
        .and_then(|value| parse_stdin_break(&value));
    let hold_dir: Option<PathBuf> = env::var(HOLD_DIR_ENV).ok().map(PathBuf::from);
    let linger_exit_after: Option<u64> = env::var(LINGER_EXIT_AFTER_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok());
    let linger_exit_ms: u64 = env::var(LINGER_EXIT_MS_ENV)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(400);

    let writer: Writer = Arc::new(Mutex::new(BufWriter::new(tokio::io::stdout())));
    write_frame(
        &writer,
        &Frame::Hello {
            protocol_version,
            network: connector.network(),
            capabilities: connector.capabilities(),
        },
    )
    .await?;

    let (event_sender, mut event_receiver) = channel::<ConnectorEvent>(EVENT_BUFFER);
    {
        let writer = Arc::clone(&writer);
        tokio::spawn(async move {
            while let Some(event) = event_receiver.recv().await {
                if write_frame(&writer, &Frame::Event { event }).await.is_err() {
                    return;
                }
            }
        });
    }

    let mut requests: u64 = 0;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        if stdin_break.is_some_and(|after| requests >= after) {
            break_stdin().await;
        }
        let Some(line) = lines.next_line().await? else {
            break;
        };
        let frame = match decode_frame(&line) {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("fake-sidecar: {error}");
                continue;
            }
        };
        let Frame::Request { id, method, params } = frame else {
            eprintln!("fake-sidecar: unexpected frame from the host");
            continue;
        };

        requests += 1;
        if crash_after.is_some_and(|limit| requests > limit) {
            eprintln!("fake-sidecar: simulated crash on request {requests}");
            std::process::exit(CRASH_EXIT_CODE);
        }
        if linger_exit_after.is_some_and(|limit| requests > limit) {
            // Trigger `disconnect(Failure::Protocol)` immediately while lingering alive so the
            // host's `describe_exit(child).await` stays parked across a concurrent stop/start.
            let _ = write_frame(
                &writer,
                &Frame::Hello {
                    protocol_version,
                    network: connector.network(),
                    capabilities: connector.capabilities(),
                },
            )
            .await;
            tokio::time::sleep(std::time::Duration::from_millis(linger_exit_ms)).await;
            std::process::exit(CRASH_EXIT_CODE);
        }

        let connector = Arc::clone(&connector);
        let events = event_sender.clone();
        let writer = Arc::clone(&writer);
        let restore_failure = restore_failure.clone();
        let hold_dir = hold_dir.clone();
        tokio::spawn(async move {
            if let Some(dir) = hold_dir.as_deref() {
                maybe_hold_method(dir, &method).await;
            }
            let dispatched = dispatch(
                &connector,
                &method,
                params,
                &events,
                offline_attempt,
                offline_retry_millis,
                restore_failure,
            )
            .await;
            let response = match dispatched {
                Ok(result) => Frame::Response {
                    id,
                    result: Some(result),
                    error: None,
                },
                Err(error) => Frame::Response {
                    id,
                    result: None,
                    error: Some(error),
                },
            };
            // One line the host cannot decode, written where a frame belongs: the response after
            // it must still arrive on the same transport.
            if garbage_before == Some(requests)
                && let Err(error) = write_raw(&writer, "fake-sidecar: not a frame").await
            {
                eprintln!("fake-sidecar: cannot write a stray line: {error}");
            }
            if let Err(error) = write_frame(&writer, &response).await {
                eprintln!("fake-sidecar: cannot write a response: {error}");
            }
        });
    }

    Ok(())
}

/// Reads the restore-failure knobs; the count is shared across the request tasks.
fn restore_failure() -> Option<Arc<Mutex<RestoreFailure>>> {
    let remaining: u32 = env::var(RESTORE_FAIL_TIMES_ENV).ok()?.trim().parse().ok()?;
    let kind = match env::var(RESTORE_FAIL_KIND_ENV).as_deref() {
        Ok("unauthorized") => ConnectorError::Unauthorized,
        Ok("rate_limited") => ConnectorError::RateLimited {
            retry_after_ms: env::var(RESTORE_RETRY_AFTER_ENV)
                .ok()
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(250),
        },
        Ok("protocol") => ConnectorError::Protocol {
            message: "simulated protocol failure".to_string(),
        },
        _ => ConnectorError::Network {
            message: "simulated restore failure".to_string(),
        },
    };
    Some(Arc::new(Mutex::new(RestoreFailure {
        remaining,
        kind,
        count_file: PathBuf::from(env::var(RESTORE_FAIL_COUNT_ENV).ok()?),
    })))
}

/// Reads `block:<n>`: drain stdin for the first `n` requests, then stop reading it so the host's
/// next write fills the pipe and blocks.
fn parse_stdin_break(value: &str) -> Option<u64> {
    let (mode, count) = value.split_once(':')?;
    if mode.trim() != "block" {
        return None;
    }
    count.trim().parse().ok()
}

/// Stops reading requests for the rest of the process's life, without closing stdin.
async fn break_stdin() {
    std::future::pending::<()>().await;
}

/// If `<dir>/<method>.hold` exists, signals entry via `<dir>/<method>.entered` and waits until
/// `<dir>/<method>.release` appears so tests can deterministically run calls mid-RPC.
async fn maybe_hold_method(dir: &std::path::Path, method: &str) {
    if !dir.join(format!("{method}.hold")).exists() {
        return;
    }
    let _ = std::fs::write(dir.join(format!("{method}.entered")), "1");
    let release = dir.join(format!("{method}.release"));
    while !release.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Writes one frame under the shared writer lock.
async fn write_frame(writer: &Writer, frame: &Frame) -> std::io::Result<()> {
    let line = encode_frame(frame);
    let mut writer = writer.lock().await;
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

/// Writes one raw line under the shared writer lock, for bytes that are not a frame.
async fn write_raw(writer: &Writer, line: &str) -> std::io::Result<()> {
    let mut writer = writer.lock().await;
    writer.write_all(line.as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

/// Runs one connector call and returns its JSON result.
async fn dispatch(
    connector: &FakeConnector,
    method: &str,
    params: Value,
    events: &Sender<ConnectorEvent>,
    offline_attempt: Option<u32>,
    offline_retry_millis: Option<u64>,
    restore_failure: Option<Arc<Mutex<RestoreFailure>>>,
) -> Result<Value, ConnectorError> {
    match method {
        "network" => encode_result(connector.network()),
        "capabilities" => encode_result(connector.capabilities()),
        "begin_login" => encode_result(connector.begin_login().await),
        "submit_login" => {
            let params = read_params::<SubmitLoginParams>(params)?;
            encode_result(connector.submit_login(params.input).await)
        }
        "restore" => {
            let params = read_params::<RestoreParams>(params)?;
            if let Some(failure) = restore_failure {
                let mut failure = failure.lock().await;
                if failure.remaining > 0 {
                    failure.remaining -= 1;
                    let count = std::fs::read_to_string(&failure.count_file)
                        .ok()
                        .and_then(|text| text.trim().parse::<u32>().ok())
                        .unwrap_or(0)
                        + 1;
                    let _ = std::fs::write(&failure.count_file, count.to_string());
                    return Err(failure.kind.clone());
                }
            }
            encode_result(connector.restore(params.session).await?)
        }
        "start" => {
            if let Ok(path) = env::var(START_PARAMS_LOG_ENV)
                && let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
            {
                let _ = writeln!(log, "{params}");
            }
            connector.start(events.clone()).await?;
            if let Ok(spec) = env::var(REPAIR_CHAT_ENV)
                && let Some((target_id, resolved_title)) = spec.split_once('=')
                && params
                    .get("stored_chats")
                    .and_then(Value::as_array)
                    .is_some_and(|chats| {
                        chats.iter().any(|chat| {
                            chat.get("remote_chat_id").and_then(Value::as_str) == Some(target_id)
                        })
                    })
            {
                events
                    .send(ConnectorEvent::ChatUpserted {
                        chat: RemoteChat {
                            stickers_as_photos: false,
                            remote_chat_id: target_id.to_string(),
                            kind: ChatKind::Direct,
                            title: resolved_title.to_string(),
                            avatar: None,
                            last_activity_at: 0,
                            unread_count: 0,
                            is_pinned: false,
                            pin_order: None,
                            is_archived: false,
                            is_muted: false,
                            parent_remote_chat_id: None,
                            is_forum: false,
                        },
                    })
                    .await
                    .map_err(|_| ConnectorError::Network {
                        message: "the host stopped reading events".to_string(),
                    })?;
            }
            if let Ok(chat_id) = env::var(STICKERS_AS_PHOTOS_CHAT_ENV)
                && !chat_id.trim().is_empty()
            {
                events
                    .send(ConnectorEvent::ChatUpserted {
                        chat: RemoteChat {
                            remote_chat_id: chat_id,
                            kind: ChatKind::Direct,
                            title: "Plain Demo Chat".to_string(),
                            avatar: None,
                            last_activity_at: 0,
                            unread_count: 0,
                            is_pinned: false,
                            pin_order: None,
                            is_archived: false,
                            is_muted: false,
                            parent_remote_chat_id: None,
                            is_forum: false,
                            stickers_as_photos: true,
                        },
                    })
                    .await
                    .map_err(|_| ConnectorError::Network {
                        message: "the host stopped reading events".to_string(),
                    })?;
            }
            if offline_attempt.is_some() || offline_retry_millis.is_some() {
                // Injected only when the test asks for it: it exercises the host's path for an
                // offline report that names its retry attempt and the delay it will wait.
                events
                    .send(ConnectorEvent::Connection {
                        state: ConnectionState::Offline {
                            reason: INJECTED_OFFLINE_REASON.to_string(),
                            attempt: offline_attempt,
                            next_retry_millis: offline_retry_millis,
                        },
                    })
                    .await
                    .map_err(|_| ConnectorError::Network {
                        message: "the host stopped reading events".to_string(),
                    })?;
            }
            Ok(Value::Null)
        }
        "stop" => {
            connector.stop().await?;
            Ok(Value::Null)
        }
        "list_chats" => {
            let params = read_params::<ListChatsParams>(params)?;
            encode_result(connector.list_chats(params.cursor, params.limit).await?)
        }
        "list_members" => {
            let params = read_params::<ListMembersParams>(params)?;
            encode_result(connector.list_members(&params.remote_chat_id).await?)
        }
        "backfill" => {
            let params = read_params::<BackfillParams>(params)?;
            encode_result(
                connector
                    .backfill(
                        &params.remote_chat_id,
                        params.before.map(|remote_msg_id| BackfillAnchor {
                            remote_msg_id,
                            sent_at: params.before_sent_at,
                        }),
                        params.limit,
                    )
                    .await?,
            )
        }
        "send" => {
            if let Ok(path) = env::var(SEND_PARAMS_LOG_ENV)
                && let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
            {
                let _ = writeln!(log, "{params}");
            }
            let params = read_params::<SendParams>(params)?;
            if let Some(sticker) = params.message.sticker {
                if params.message.txn_id.trim().is_empty() {
                    return Err(ConnectorError::InvalidInput {
                        message: "txn_id must not be empty".to_string(),
                    });
                }
                // Verify the session is logged in and the chat exists on the fake connector.
                let chats = connector.list_chats(None, 100).await?;
                if !chats
                    .items
                    .iter()
                    .any(|chat| chat.remote_chat_id == params.message.remote_chat_id)
                {
                    return Err(ConnectorError::InvalidInput {
                        message: format!("unknown chat: {}", params.message.remote_chat_id),
                    });
                }
                let seq = STICKER_SEQ.fetch_add(1, Ordering::Relaxed);
                let remote_msg_id = format!("fake-sticker-msg-{seq}");
                let sent_at = 1_700_000_000_000 + (seq as i64) * 1_000;
                let echo = RemoteMessage {
                    remote_chat_id: params.message.remote_chat_id,
                    remote_msg_id: remote_msg_id.clone(),
                    txn_id: Some(params.message.txn_id.clone()),
                    sender_remote_id: FAKE_USER_ID.to_string(),
                    sender: None,
                    is_own: true,
                    sent_at,
                    edited_at: None,
                    kind: MessageKind::Sticker,
                    body: None,
                    formatted: None,
                    reply_to_remote_msg_id: params.message.reply_to,
                    media: Some(MediaRef {
                        remote_ref: format!("fake-sticker:{remote_msg_id}"),
                        mime: "image/webp".to_string(),
                        size_bytes: None,
                        width: sticker.width,
                        height: sticker.height,
                        duration_ms: None,
                        file_name: None,
                        thumbnail: None,
                        catalogue_sticker_id: sticker.catalogue_id,
                    }),
                    pinned: false,
                };
                let _ = events.send(ConnectorEvent::Message { message: echo }).await;
                encode_result(SendAck {
                    txn_id: params.message.txn_id,
                    remote_msg_id,
                    sent_at,
                })
            } else {
                encode_result(connector.send(params.message).await?)
            }
        }
        "edit" => {
            let params = read_params::<EditParams>(params)?;
            connector
                .edit(
                    &params.remote_chat_id,
                    &params.remote_msg_id,
                    params.body,
                    params.formatted,
                )
                .await?;
            Ok(Value::Null)
        }
        "delete" => {
            let params = read_params::<DeleteParams>(params)?;
            connector
                .delete(
                    &params.remote_chat_id,
                    &params.remote_msg_id,
                    params.for_everyone,
                )
                .await?;
            Ok(Value::Null)
        }
        "react" => {
            let params = read_params::<ReactionParams>(params)?;
            connector
                .react(&params.remote_chat_id, &params.remote_msg_id, &params.emoji)
                .await?;
            Ok(Value::Null)
        }
        "unreact" => {
            let params = read_params::<ReactionParams>(params)?;
            connector
                .unreact(&params.remote_chat_id, &params.remote_msg_id, &params.emoji)
                .await?;
            Ok(Value::Null)
        }
        "mark_read" => {
            let params = read_params::<MarkReadParams>(params)?;
            connector
                .mark_read(&params.remote_chat_id, &params.up_to_remote_msg_id)
                .await?;
            Ok(Value::Null)
        }
        "set_typing" => {
            let params = read_params::<TypingParams>(params)?;
            connector
                .set_typing(&params.remote_chat_id, params.typing)
                .await?;
            Ok(Value::Null)
        }
        "set_chat_pinned" => {
            let params = read_params::<ChatPinnedParams>(params)?;
            connector
                .set_chat_pinned(&params.remote_chat_id, params.pinned)
                .await?;
            Ok(Value::Null)
        }
        "reorder_pinned_chats" => {
            let params = read_params::<ReorderPinnedChatsParams>(params)?;
            connector
                .reorder_pinned_chats(&params.remote_chat_ids)
                .await?;
            Ok(Value::Null)
        }
        "set_message_pinned" => {
            let params = read_params::<MessagePinnedParams>(params)?;
            connector
                .set_message_pinned(&params.remote_chat_id, &params.remote_msg_id, params.pinned)
                .await?;
            Ok(Value::Null)
        }
        "fetch_media" => {
            let params = read_params::<FetchMediaParams>(params)?;
            let dest_path = PathBuf::from(&params.dest_path);
            encode_result(connector.fetch_media(&params.media, &dest_path).await?)
        }
        other => Err(ConnectorError::NotSupported {
            feature: other.to_string(),
        }),
    }
}

fn encode_result<T: Serialize>(result: T) -> Result<Value, ConnectorError> {
    serde_json::to_value(result).map_err(|error| ConnectorError::Protocol {
        message: format!("cannot encode the result: {error}"),
    })
}

fn read_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, ConnectorError> {
    serde_json::from_value(params).map_err(|error| ConnectorError::InvalidInput {
        message: format!("invalid method parameters: {error}"),
    })
}

#[derive(Deserialize)]
struct SubmitLoginParams {
    input: LoginInput,
}

#[derive(Deserialize)]
struct RestoreParams {
    session: SessionBlob,
}

#[derive(Deserialize)]
struct ListChatsParams {
    cursor: Option<String>,
    limit: usize,
}

#[derive(Deserialize)]
struct ListMembersParams {
    remote_chat_id: String,
}

#[derive(Deserialize)]
struct BackfillParams {
    remote_chat_id: String,
    before: Option<String>,
    before_sent_at: Option<i64>,
    limit: usize,
}

#[derive(Deserialize)]
struct SendParams {
    message: OutgoingMessage,
}

#[derive(Deserialize)]
struct EditParams {
    remote_chat_id: String,
    remote_msg_id: String,
    body: String,
    formatted: Option<String>,
}

#[derive(Deserialize)]
struct DeleteParams {
    remote_chat_id: String,
    remote_msg_id: String,
    for_everyone: bool,
}

#[derive(Deserialize)]
struct ReactionParams {
    remote_chat_id: String,
    remote_msg_id: String,
    emoji: String,
}

#[derive(Deserialize)]
struct MarkReadParams {
    remote_chat_id: String,
    up_to_remote_msg_id: String,
}

#[derive(Deserialize)]
struct TypingParams {
    remote_chat_id: String,
    typing: bool,
}

#[derive(Deserialize)]
struct ChatPinnedParams {
    remote_chat_id: String,
    pinned: bool,
}

#[derive(Deserialize)]
struct ReorderPinnedChatsParams {
    remote_chat_ids: Vec<String>,
}

#[derive(Deserialize)]
struct MessagePinnedParams {
    remote_chat_id: String,
    remote_msg_id: String,
    pinned: bool,
}

#[derive(Deserialize)]
struct FetchMediaParams {
    media: MediaRef,
    dest_path: String,
}
