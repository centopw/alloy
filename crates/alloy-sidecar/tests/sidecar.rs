//! Behavioural tests for the sidecar host.
//!
//! The sidecar under test is `fake-sidecar`, which serves the deterministic fake connector over
//! the real protocol, so these tests exercise process launch, the handshake, request correlation,
//! event forwarding and supervision end to end.
//!
//! Run with `cargo test -p alloy-sidecar --features fake-sidecar`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use alloy_connector::fake::{FAKE_CHAT_DIRECT, FAKE_CHAT_GROUP, FAKE_CODE, FAKE_USER_ID};
use alloy_connector::{
    ChatKind, ConnectionState, Connector, ConnectorError, ConnectorEvent, LoginInput, LoginStep,
    Network, OutgoingMessage, RemoteMessage,
};
use alloy_sidecar::{SidecarConfig, SidecarConnector, StoredChat};
use tokio::sync::mpsc::{Receiver, channel};

/// Long enough for a restart (1 s backoff plus a fresh handshake) on a loaded machine.
const EVENT_TIMEOUT: Duration = Duration::from_secs(15);

fn config(directory: &Path, env: &[(&str, &str)]) -> SidecarConfig {
    let mut config = SidecarConfig::new(env!("CARGO_BIN_EXE_fake-sidecar"), directory);
    config.env = env
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    config.request_timeout = Duration::from_secs(10);
    config.hello_timeout = Duration::from_secs(10);
    config
}

fn outgoing(txn_id: &str, body: &str) -> OutgoingMessage {
    OutgoingMessage {
        sticker: None,
        txn_id: txn_id.to_string(),
        remote_chat_id: FAKE_CHAT_DIRECT.to_string(),
        body: Some(body.to_string()),
        formatted: None,
        reply_to: None,
        attachment: None,
    }
}

async fn login(connector: &SidecarConnector) {
    assert_eq!(connector.begin_login().await, LoginStep::PhoneNumber);

    let step = connector
        .submit_login(LoginInput::PhoneNumber {
            phone: "+15550100".to_string(),
        })
        .await;
    assert!(
        matches!(
            step,
            LoginStep::Code {
                length: Some(5),
                ..
            }
        ),
        "the phone number is answered with a code step, got {step:?}"
    );

    let step = connector
        .submit_login(LoginInput::Code {
            code: FAKE_CODE.to_string(),
        })
        .await;
    match step {
        LoginStep::Done {
            remote_user_id,
            display_name,
            session,
            ..
        } => {
            assert_eq!(remote_user_id, FAKE_USER_ID);
            assert_eq!(display_name, "Fake User");
            assert!(
                session.byte_len() > 0,
                "a completed login hands back a session"
            );
        }
        other => panic!("expected a completed login, got {other:?}"),
    }
}

async fn next_event(events: &mut Receiver<ConnectorEvent>) -> ConnectorEvent {
    tokio::time::timeout(EVENT_TIMEOUT, events.recv())
        .await
        .expect("a connector event arrives within the timeout")
        .expect("the event channel stays open")
}

async fn wait_for_online(events: &mut Receiver<ConnectorEvent>) {
    loop {
        if let ConnectorEvent::Connection {
            state: ConnectionState::Online,
        } = next_event(events).await
        {
            return;
        }
    }
}

async fn wait_for_message(events: &mut Receiver<ConnectorEvent>, txn_id: &str) -> RemoteMessage {
    loop {
        let wanted = match next_event(events).await {
            ConnectorEvent::Message { message } => {
                (message.txn_id.as_deref() == Some(txn_id)).then_some(message)
            }
            _ => None,
        };
        if let Some(message) = wanted {
            return message;
        }
    }
}

#[tokio::test]
async fn handshake_reports_network_and_capabilities() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(directory.path(), &[]))
        .await
        .expect("the fake sidecar completes the handshake");

    assert_eq!(connector.network(), Network::Fake);

    let capabilities = connector.capabilities();
    assert!(capabilities.edit);
    assert_eq!(capabilities.edit_window_secs, None);
    assert!(capabilities.delete_for_everyone);
    assert!(capabilities.reactions);
    assert_eq!(capabilities.max_reactions_per_user, Some(3));
    assert!(capabilities.typing);
    assert!(capabilities.replies);
    assert!(!capabilities.threads);
    assert!(!capabilities.polls);
    assert_eq!(capabilities.max_upload_bytes, Some(50 * 1024 * 1024));
    assert!(!capabilities.formatted_text);

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn login_runs_through_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(directory.path(), &[]))
        .await
        .expect("spawn");

    login(&connector).await;

    let (sender, mut events) = channel(64);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    let page = connector.list_chats(None, 10).await.expect("list_chats");
    assert_eq!(
        page.items.len(),
        6,
        "the fake seeds three chats, a forum and its two topics"
    );
    assert!(
        page.items
            .iter()
            .any(|chat| chat.remote_chat_id == FAKE_CHAT_DIRECT),
        "the seeded direct chat is listed"
    );
    assert_eq!(page.next_cursor, None, "one page covers the seeded chats");

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn members_and_sender_profiles_cross_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(directory.path(), &[]))
        .await
        .expect("spawn");
    login(&connector).await;

    let members = connector
        .list_members(FAKE_CHAT_GROUP)
        .await
        .expect("list_members");
    let roles: Vec<(&str, Option<&str>)> = members
        .iter()
        .map(|member| (member.user.remote_user_id.as_str(), member.role.as_deref()))
        .collect();
    assert_eq!(
        roles,
        [("fake-user-charles", Some("owner")), (FAKE_USER_ID, None)]
    );
    let unknown = connector.list_members("chat-does-not-exist").await;
    assert!(matches!(unknown, Err(ConnectorError::InvalidInput { .. })));

    let page = connector
        .backfill(FAKE_CHAT_GROUP, None, 1)
        .await
        .expect("backfill");
    let sender = page.items[0].sender.as_ref().expect("a sender profile");
    assert_eq!(sender.display_name, "Charles Babbage");

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn pins_cross_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(directory.path(), &[]))
        .await
        .expect("spawn");
    login(&connector).await;

    let capabilities = connector.capabilities();
    assert!(
        capabilities.pin_chats && capabilities.pin_messages,
        "the hello frame carries the fake's pin capabilities"
    );

    connector
        .set_chat_pinned(FAKE_CHAT_GROUP, true)
        .await
        .expect("set_chat_pinned");
    let page = connector.list_chats(None, 10).await.expect("list_chats");
    let group = page
        .items
        .iter()
        .find(|chat| chat.remote_chat_id == FAKE_CHAT_GROUP)
        .expect("the group chat is listed");
    assert!(group.is_pinned, "the pinned chat is reported pinned");
    assert_eq!(
        group.pin_order,
        Some(0),
        "a newly pinned chat sits at the top"
    );

    connector
        .reorder_pinned_chats(&[FAKE_CHAT_DIRECT.to_string(), FAKE_CHAT_GROUP.to_string()])
        .await
        .expect("reorder_pinned_chats");
    let page = connector.list_chats(None, 10).await.expect("list_chats");
    let order_of = |id: &str| {
        page.items
            .iter()
            .find(|chat| chat.remote_chat_id == id)
            .map(|chat| (chat.is_pinned, chat.pin_order))
            .expect("the chat is listed")
    };
    assert_eq!(order_of(FAKE_CHAT_DIRECT), (true, Some(0)));
    assert_eq!(order_of(FAKE_CHAT_GROUP), (true, Some(1)));

    let page = connector
        .backfill(FAKE_CHAT_GROUP, None, 1)
        .await
        .expect("backfill");
    let first = &page.items[0];
    assert!(!first.pinned, "the seeded message starts unpinned");
    connector
        .set_message_pinned(FAKE_CHAT_GROUP, &first.remote_msg_id, true)
        .await
        .expect("set_message_pinned");
    let page = connector
        .backfill(FAKE_CHAT_GROUP, None, 1)
        .await
        .expect("backfill after the pin");
    assert_eq!(page.items[0].remote_msg_id, first.remote_msg_id);
    assert!(
        page.items[0].pinned,
        "a fresh backfill reports the message pinned"
    );

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn send_returns_ack_and_echo_with_the_same_txn_id() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(directory.path(), &[]))
        .await
        .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(64);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    let ack = connector
        .send(outgoing("txn-sidecar-1", "hello from the host"))
        .await
        .expect("send");
    assert_eq!(ack.txn_id, "txn-sidecar-1");
    assert!(!ack.remote_msg_id.is_empty());
    assert!(ack.sent_at > 0);

    let echo = wait_for_message(&mut events, "txn-sidecar-1").await;
    assert_eq!(echo.remote_chat_id, FAKE_CHAT_DIRECT);
    assert_eq!(echo.remote_msg_id, ack.remote_msg_id);
    assert_eq!(echo.sent_at, ack.sent_at);
    assert_eq!(echo.body.as_deref(), Some("hello from the host"));
    assert!(echo.is_own);

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn upload_progress_crosses_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(directory.path(), &[]))
        .await
        .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(64);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    // The fake connector reports progress for any attachment upload, which is what the real
    // Messenger sidecar's `upload_progress` NDJSON event carries.
    let attachment = directory.path().join("clip.bin");
    std::fs::write(&attachment, vec![3u8; 2_048]).expect("write the attachment");
    let message = OutgoingMessage {
        sticker: None,
        attachment: Some(alloy_connector::LocalAttachment {
            path: attachment.to_string_lossy().into_owned(),
            mime: Some("application/octet-stream".to_string()),
            file_name: Some("clip.bin".to_string()),
            voice: false,
            duration_ms: None,
        }),
        ..outgoing("txn-sidecar-upload", "")
    };

    connector.send(message).await.expect("send the attachment");

    let mut progress = Vec::new();
    loop {
        let event = next_event(&mut events).await;
        match event {
            ConnectorEvent::UploadProgress {
                txn_id,
                sent_bytes,
                total_bytes,
            } => {
                assert_eq!(txn_id, "txn-sidecar-upload");
                assert_eq!(total_bytes, 2_048);
                progress.push(sent_bytes);
                if sent_bytes == total_bytes {
                    break;
                }
            }
            ConnectorEvent::Message { .. } => {
                panic!("the message echo arrived before the final progress event")
            }
            _ => {}
        }
    }
    assert_eq!(
        progress.first().copied(),
        Some(1_024),
        "the half-way event crossed the pipe too"
    );

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn version_mismatch_is_refused() {
    let directory = tempfile::tempdir().expect("temp dir");
    let error = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_BAD_VERSION", "1")],
    ))
    .await
    .err()
    .expect("a sidecar announcing another protocol version is refused");

    match error {
        ConnectorError::Protocol { message } => assert!(
            message.contains("999") && message.contains("version"),
            "the refusal names the announced version, got: {message}"
        ),
        other => panic!("expected a protocol error, got {other:?}"),
    }
}

#[tokio::test]
async fn crash_mid_session_fails_pending_and_resumes_after_respawn() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4")],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    // `begin_login`, both `submit_login` calls and `start` are requests 1 to 4; the sidecar exits
    // on request 5 without answering it, so this send is in flight when the process dies.
    let error = connector
        .send(outgoing("txn-crash", "lost to the crash"))
        .await
        .expect_err("the in-flight send fails");
    match error {
        ConnectorError::Network { message } => assert!(
            message.contains("sidecar exited"),
            "the request fails with the exit status, got: {message}"
        ),
        other => panic!("expected a network error, got {other:?}"),
    }

    let mut saw_offline = false;
    loop {
        match next_event(&mut events).await {
            ConnectorEvent::Connection {
                state: ConnectionState::Offline { .. },
            } => saw_offline = true,
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            } => break,
            _ => {}
        }
    }
    assert!(
        saw_offline,
        "the host reports the sidecar offline before it resumes"
    );

    // The host replayed `restore` and `start` on the new process, so the account is still live.
    let page = connector
        .list_chats(None, 10)
        .await
        .expect("the replayed session lists chats");
    assert_eq!(page.items.len(), 6);

    let ack = connector
        .send(outgoing("txn-after-restart", "still here"))
        .await
        .expect("send after the restart");
    assert_eq!(ack.txn_id, "txn-after-restart");
    let echo = wait_for_message(&mut events, "txn-after-restart").await;
    assert_eq!(echo.remote_msg_id, ack.remote_msg_id);

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn a_stray_line_between_frames_does_not_close_the_transport() {
    let directory = tempfile::tempdir().expect("temp dir");
    // `begin_login` and both `submit_login` calls are requests 1 to 3, so the sidecar writes one
    // undecodable line immediately before answering request 4: between two valid response frames,
    // where a frame belongs.
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_GARBAGE_BEFORE", "4")],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let page = connector
        .list_chats(None, 10)
        .await
        .expect("the response written after the stray line still arrives");
    assert_eq!(page.items.len(), 6);

    // The same process is still serving: skipping the line did not fail the call, tear the
    // transport down, or start a restart.
    let (sender, mut events) = channel(32);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn concurrent_starts_launch_one_process() {
    let directory = tempfile::tempdir().expect("temp dir");
    let pid_log = directory.path().join("pids.log");
    let pid_log_path = pid_log.to_str().expect("a UTF-8 temp path").to_string();

    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_PID_LOG", pid_log_path.as_str())],
    ))
    .await
    .expect("spawn");
    login(&connector).await;
    connector.stop().await.expect("stop");

    // A reconnect and the supervisor can both want a transport at once. Two sidecars for one
    // account would fight over the same session and the same E2EE store, so the second launch
    // waits for the first and adopts the process it installed.
    let (first, _first_events) = channel(32);
    let (second, _second_events) = channel(32);
    let (first_started, second_started) =
        tokio::join!(connector.start(first), connector.start(second));
    first_started.expect("the first start");
    second_started.expect("the second start");

    let pids = std::fs::read_to_string(&pid_log).expect("the sidecars logged their process ids");
    assert_eq!(
        pids.lines().count(),
        2,
        "spawn launched one process and the concurrent starts exactly one more, got: {pids}"
    );

    let page = connector
        .list_chats(None, 10)
        .await
        .expect("the one live process answers");
    assert_eq!(page.items.len(), 6);

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn offline_frames_carry_the_connector_attempt_and_retry_delay() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_OFFLINE_ATTEMPT", "3"),
            ("ALLOY_FAKE_SIDECAR_OFFLINE_RETRY_MS", "8000"),
        ],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(32);
    connector.start(sender).await.expect("start");

    loop {
        if let ConnectorEvent::Connection {
            state:
                ConnectionState::Offline {
                    reason,
                    attempt,
                    next_retry_millis,
                },
        } = next_event(&mut events).await
        {
            assert_eq!(
                attempt,
                Some(3),
                "the attempt the sidecar counted survives the wire"
            );
            assert_eq!(
                next_retry_millis,
                Some(8_000),
                "the delay the connector will wait survives the wire"
            );
            assert_eq!(reason, "simulated outage");
            break;
        }
    }

    connector.stop().await.expect("stop");
}

#[tokio::test]
async fn stop_terminates_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let pid_file = directory.path().join("sidecar.pid");
    let pid_path = pid_file.to_str().expect("a UTF-8 temp path").to_string();

    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_PID_FILE", pid_path.as_str())],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(32);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    #[cfg(unix)]
    {
        assert!(
            process_alive(recorded_pid(&pid_file)),
            "the sidecar process runs before stop"
        );
    }

    connector.stop().await.expect("stop");

    #[cfg(unix)]
    {
        assert!(
            !process_alive(recorded_pid(&pid_file)),
            "stop terminates the sidecar process"
        );
    }

    let error = connector
        .list_chats(None, 10)
        .await
        .expect_err("there is no transport after stop");
    assert!(
        matches!(error, ConnectorError::Network { .. }),
        "unexpected error after stop: {error:?}"
    );

    connector.stop().await.expect("stop is idempotent");
}

/// Signing out cannot be answered by the network: the library refuses to unlink a
/// Messenger-credentialled E2EE client, so the host does the local teardown and never sends the
/// logout request. The fake answers `logout` with `NotSupported`, so a request would fail here.
#[tokio::test]
async fn logout_is_local_teardown_and_never_asks_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let pid_file = directory.path().join("sidecar.pid");
    let pid_path = pid_file.to_str().expect("a UTF-8 temp path").to_string();

    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_PID_FILE", pid_path.as_str())],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(32);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    connector
        .logout()
        .await
        .expect("the sign-out is local teardown, not a refused remote logout");

    #[cfg(unix)]
    assert!(
        !process_alive(recorded_pid(&pid_file)),
        "logout stops the sidecar process"
    );

    let error = connector
        .list_chats(None, 10)
        .await
        .expect_err("a signed-out connector answers nothing");
    assert!(
        matches!(error, ConnectorError::Unauthorized),
        "unexpected error after logout: {error:?}"
    );

    let (sender, _events) = channel(32);
    let error = connector
        .start(sender)
        .await
        .expect_err("a signed-out connector does not relaunch");
    assert!(
        matches!(error, ConnectorError::Unauthorized),
        "unexpected error restarting after logout: {error:?}"
    );
}

#[cfg(unix)]
fn recorded_pid(pid_file: &Path) -> u32 {
    std::fs::read_to_string(pid_file)
        .expect("the sidecar recorded its process id")
        .trim()
        .parse()
        .expect("a numeric process id")
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Dropping the last connector handle without `stop` must end the child process. Every connector
/// path that abandons one — a failed restore, an overwritten account entry, a login modal closed
/// without a cancel — relies on this, because a leaked sidecar keeps `<account_dir>/e2ee.db` open
/// and keeps serving the account for the rest of the host process.
#[cfg(unix)]
#[tokio::test]
async fn dropping_the_connector_terminates_the_sidecar() {
    let directory = tempfile::tempdir().expect("temp dir");
    let pid_file = directory.path().join("sidecar.pid");
    let pid_path = pid_file.to_str().expect("a UTF-8 temp path").to_string();

    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_PID_FILE", pid_path.as_str())],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(32);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    let pid = recorded_pid(&pid_file);
    assert!(process_alive(pid), "the sidecar runs before the drop");

    // No `stop`: this is the abandoned-connector path.
    drop(connector);

    #[cfg(unix)]
    wait_for_exit(pid).await;
}

/// Waits until the process is gone. A killed child becomes a zombie until tokio's orphan queue
/// reaps it on the next driver park, and `ps` still lists a zombie, so the wait covers reaping too.
#[cfg(unix)]
async fn wait_for_exit(pid: u32) {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while process_alive(pid) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "dropping the connector left sidecar {pid} running"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A restart whose `replay` fails with a retryable error must stay in the backoff loop: the
/// process is alive, only the session restore failed, so relaunching is not needed and giving up
/// would leave a running sidecar that receives no events.
#[tokio::test]
async fn a_failed_replay_after_a_crash_is_retried_and_reported() {
    let directory = tempfile::tempdir().expect("temp dir");
    let count = directory.path().join("restore-failures");
    let count_path = count.to_str().expect("a UTF-8 temp path").to_string();
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "5"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES", "1"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND", "network"),
            (
                "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE",
                count_path.as_str(),
            ),
        ],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    // Requests 1..=5 on process 1 are login(3), start(1), list_chats(1); request 6 crashes it.
    let _ = connector.list_chats(None, 10).await.expect("list_chats");
    connector
        .send(outgoing("txn-crash", "lost to the crash"))
        .await
        .expect_err("the in-flight send fails");

    // Attempt 1 is the relaunch; attempt 2 is the retry of the failed replay on that process.
    let mut retries = Vec::new();
    let mut checked_unready_send = false;
    loop {
        match next_event(&mut events).await {
            ConnectorEvent::Connection {
                state:
                    ConnectionState::Offline {
                        attempt: Some(attempt),
                        next_retry_millis,
                        ..
                    },
            } => {
                retries.push((attempt, next_retry_millis));
                // While attempt 2 is sleeping after a failed restore, the child process is alive
                // without a restored session: a concurrent data call must fail as retryable
                // `Network`, never reaching the un-restored sidecar and returning `Unauthorized`.
                if attempt == 2 && !checked_unready_send {
                    checked_unready_send = true;
                    let error = connector
                        .send(outgoing("txn-during-replay-backoff", "too early"))
                        .await
                        .expect_err("data call during un-restored replay backoff must fail");
                    assert!(
                        matches!(error, ConnectorError::Network { .. }),
                        "un-restored process must block data calls with Network, got {error:?}"
                    );
                }
            }
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            } => break,
            _ => {}
        }
    }
    assert!(
        checked_unready_send,
        "test must exercise a send while attempt 2 waits to replay restore"
    );
    assert_eq!(
        retries,
        vec![(1, Some(1_000)), (2, Some(2_000))],
        "the restart loop names each attempt and the backoff it waits before making it"
    );
    assert_eq!(
        std::fs::read_to_string(&count_path)
            .expect("the injected failure was recorded")
            .trim(),
        "1",
        "the replay failed exactly once before the retry succeeded"
    );

    let page = connector
        .list_chats(None, 10)
        .await
        .expect("the retried replay restored the session");
    assert_eq!(page.items.len(), 6);
    let ack = connector
        .send(outgoing("txn-after-replay-resumed", "resumed"))
        .await
        .expect("send succeeds once replay restores the session");
    assert_eq!(ack.txn_id, "txn-after-replay-resumed");
    connector.stop().await.expect("stop");
}

/// On manual reconnect (`stop` + `start`), if the fresh process's `restore` fails transiently,
/// data calls must be blocked with retryable `Network` (never reaching the un-restored process and
/// returning `Unauthorized`), and a subsequent `start` must retry `restore` and recover.
#[tokio::test]
async fn manual_reconnect_blocks_data_calls_until_restore_succeeds() {
    let directory = tempfile::tempdir().expect("temp dir");
    let count = directory.path().join("restore-failures");
    let count_path = count.to_str().expect("a UTF-8 temp path").to_string();
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES", "1"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND", "network"),
            (
                "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE",
                count_path.as_str(),
            ),
        ],
    ))
    .await
    .expect("spawn");
    login(&connector).await;
    connector.stop().await.expect("stop");

    // Manual reconnect brings up a new process whose first `restore` fails with `Network`.
    let (sender1, _events1) = channel(64);
    let err = connector
        .start(sender1)
        .await
        .expect_err("first manual reconnect fails restore");
    assert!(
        matches!(err, ConnectorError::Network { .. }),
        "expected Network error from failed restore, got {err:?}"
    );

    // The process is running, but its session is not restored: a send must get `Network`, not
    // `Unauthorized`.
    let send_err = connector
        .send(outgoing("txn-before-manual-restore", "blocked"))
        .await
        .expect_err("send before manual reconnect restore succeeds must fail");
    assert!(
        matches!(send_err, ConnectorError::Network { .. }),
        "expected Network while session is un-restored, got {send_err:?}"
    );

    // A second `start` retries `restore` on the live process, marks it ready, and resumes.
    let (sender2, mut events2) = channel(64);
    connector
        .start(sender2)
        .await
        .expect("second manual reconnect restores and starts");
    wait_for_online(&mut events2).await;

    let ack = connector
        .send(outgoing("txn-after-manual-restore", "delivered"))
        .await
        .expect("send succeeds after manual reconnect restore completes");
    assert_eq!(ack.txn_id, "txn-after-manual-restore");

    connector.stop().await.expect("stop");
}

/// A restore that needs a re-login is not retryable: the host reports it and stops respawning.
#[tokio::test]
async fn a_restore_that_needs_a_relogin_reports_it_and_stops_restarting() {
    let directory = tempfile::tempdir().expect("temp dir");
    let count = directory.path().join("restore-failures");
    let count_path = count.to_str().expect("a UTF-8 temp path").to_string();
    let pids = directory.path().join("pids");
    let pid_path = pids.to_str().expect("a UTF-8 temp path").to_string();
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4"),
            ("ALLOY_FAKE_SIDECAR_PID_LOG", pid_path.as_str()),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES", "10"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND", "unauthorized"),
            (
                "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE",
                count_path.as_str(),
            ),
        ],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    connector
        .send(outgoing("txn-crash", "lost to the crash"))
        .await
        .expect_err("the in-flight send fails");

    loop {
        if let ConnectorEvent::Connection {
            state: ConnectionState::NeedsRelogin,
        } = next_event(&mut events).await
        {
            break;
        }
    }

    // One relaunch happened; nothing may follow it while the session is dead.
    let launched = || {
        std::fs::read_to_string(&pid_path)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    };
    assert_eq!(launched(), 2, "the crashed process was relaunched once");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        launched(),
        2,
        "a session that needs a re-login stops the restart loop"
    );

    connector.stop().await.expect("stop");
}

/// A write the sidecar never reads must be bounded by the request timeout, and the unusable pipe
/// must disconnect the transport instead of leaving it installed.
#[tokio::test]
async fn a_write_the_sidecar_never_reads_times_out_and_disconnects() {
    let directory = tempfile::tempdir().expect("temp dir");
    let pids = directory.path().join("pids");
    let pid_path = pids.to_str().expect("a UTF-8 temp path").to_string();
    let mut settings = config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_PID_LOG", pid_path.as_str()),
            ("ALLOY_FAKE_SIDECAR_STDIN_MODE", "block:3"),
        ],
    );
    settings.request_timeout = Duration::from_millis(500);
    let connector = SidecarConnector::spawn(settings).await.expect("spawn");
    login(&connector).await;

    // Larger than any pipe buffer, so the write cannot complete without a reader.
    let body = "x".repeat(1024 * 1024);
    let error = tokio::time::timeout(EVENT_TIMEOUT, connector.send(outgoing("txn-stall", &body)))
        .await
        .expect("a write the sidecar never reads is bounded by the request timeout")
        .expect_err("the stalled write fails instead of hanging");
    assert!(
        matches!(error, ConnectorError::Network { .. }),
        "a stalled write is a network failure, got {error:?}"
    );

    wait_for_relaunch(&pids, 2).await;
    connector.stop().await.expect("stop");
}

/// Proves Suspect 1A: when the rolling restart budget is spent, the supervisor reports the real
/// cooldown retry delay (`next_retry_millis` > normal attempt-1 backoff, with `CRASHED_REPEATEDLY`
/// reason) and recovers once the window frees a slot instead of giving up permanently.
#[tokio::test]
async fn exhausted_restart_budget_schedules_cooldown_retry_instead_of_giving_up() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut settings = config(directory.path(), &[("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4")]);
    settings.max_restarts = 1;
    // Longer than normal attempt-1 backoff (1 s) so the cooldown path is genuinely exercised after
    // crash #1 claims its slot at launch time.
    settings.restart_window = Duration::from_secs(4);
    let connector = SidecarConnector::spawn(settings).await.expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    // Crash #1 (request 5 on process 1): sleeps 1 s, claims the single slot at launch, recovers.
    let _ = connector.send(outgoing("txn-crash-1", "first crash")).await;
    wait_for_online(&mut events).await;

    // Process 2 already handled `restore` (1) and `start` (2). Three more requests trigger crash #2.
    let _ = connector.list_chats(None, 10).await;
    let _ = connector.list_chats(None, 10).await;
    let _ = connector
        .send(outgoing("txn-crash-2", "second crash"))
        .await;

    // After the immediate transport-closed Offline report, the restart loop must report the
    // rolling-window cooldown (`reason == "sidecar crashed repeatedly"`, `next_retry_millis > 1000`)
    // and then recover to Online once the 4 s window frees the slot.
    let mut cooldown_ms = None;
    loop {
        match next_event(&mut events).await {
            ConnectorEvent::Connection {
                state:
                    ConnectionState::Offline {
                        reason,
                        attempt,
                        next_retry_millis,
                    },
            } => {
                if reason == "sidecar crashed repeatedly" {
                    let ms = next_retry_millis.unwrap_or_else(|| {
                        panic!(
                            "restart loop gave up on exhausted budget with no scheduled retry \
                             (attempt={attempt:?}, next_retry_millis=None)"
                        )
                    });
                    cooldown_ms = Some(ms);
                }
            }
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            } => break,
            _ => {}
        }
    }
    let cooldown_ms = cooldown_ms.expect(
        "exhausted restart budget must report 'sidecar crashed repeatedly' with a cooldown delay",
    );
    assert!(
        cooldown_ms > 1_000,
        "cooldown wait ({cooldown_ms} ms) must exceed normal attempt-1 backoff (1000 ms)"
    );

    let page = connector
        .list_chats(None, 10)
        .await
        .expect("the sidecar recovered after the cooldown window");
    assert_eq!(page.items.len(), 6);

    connector.stop().await.expect("stop");
}

/// When automatic restarts are explicitly disabled (`max_restarts == 0`), a crash must report
/// `ConnectionState::Disconnected` without a retry countdown.
#[tokio::test]
async fn max_restarts_zero_reports_disconnected_without_countdown() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut settings = config(directory.path(), &[("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4")]);
    settings.max_restarts = 0;
    let connector = SidecarConnector::spawn(settings).await.expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    let _ = connector.send(outgoing("txn-crash", "no restarts")).await;

    let state = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(ConnectorEvent::Connection { state }) = events.recv().await {
                return state;
            }
        }
    })
    .await
    .expect("crash with max_restarts=0 must emit a connection state");
    assert!(
        matches!(state, ConnectionState::Disconnected { .. }),
        "expected Disconnected without countdown when restarts are disabled, got {state:?}"
    );

    connector.stop().await.expect("stop");
}

/// Proves Suspect 1B: a non-retryable `replay` failure stops the restart loop, so it must clear
/// the previous `Offline { attempt, next_retry_millis }` countdown by emitting `Disconnected`.
#[tokio::test]
async fn non_retryable_replay_error_clears_countdown_instead_of_stopping_silently() {
    let directory = tempfile::tempdir().expect("temp dir");
    let count = directory.path().join("restore-failures");
    let count_path = count.to_str().expect("a UTF-8 temp path").to_string();
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES", "10"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND", "protocol"),
            (
                "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE",
                count_path.as_str(),
            ),
        ],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    let _ = connector
        .send(outgoing("txn-crash", "lost to the crash"))
        .await;

    // Wait for the restart loop's first scheduled attempt report (carries next_retry_millis).
    loop {
        if let ConnectorEvent::Connection {
            state:
                ConnectionState::Offline {
                    attempt: Some(1),
                    next_retry_millis: Some(_),
                    ..
                },
        } = next_event(&mut events).await
        {
            break;
        }
    }

    // Once replay fails non-retryably (after the 1 s backoff), the host must emit `Disconnected`
    // to clear the countdown instead of returning silently.
    let follow_up = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let Some(ConnectorEvent::Connection { state }) = events.recv().await {
                return state;
            }
        }
    })
    .await
    .expect("non-retryable replay failure must emit a follow-up state to clear the countdown");
    assert!(
        matches!(follow_up, ConnectionState::Disconnected { .. }),
        "expected Disconnected after non-retryable replay failure, got {follow_up:?}"
    );

    connector.stop().await.expect("stop");
}

/// Proves Suspect 1C: an explicit stop+start (reconnect) while `restart_loop` is sleeping in
/// backoff must cancel the old `restart_loop` so it does not replay `restore`/`start` onto the
/// already live replacement process.
#[tokio::test]
async fn reconnect_during_restart_backoff_cancels_the_old_restart_loop() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4")],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    // Crash the sidecar and wait until the old restart_loop is sleeping in its 1 s backoff.
    let _ = connector.send(outgoing("txn-crash", "crash")).await;
    loop {
        if let ConnectorEvent::Connection {
            state:
                ConnectionState::Offline {
                    attempt: Some(1),
                    next_retry_millis: Some(_),
                    ..
                },
        } = next_event(&mut events).await
        {
            break;
        }
    }

    // Reconnect immediately (same sequence as AccountRuntime::reconnect: stop + start).
    connector.stop().await.expect("stop");
    let (sender2, mut events2) = channel(128);
    connector.start(sender2).await.expect("restart");
    wait_for_online(&mut events2).await;

    // Wait past the old restart_loop's 1 s backoff: it must NOT wake up and replay start().
    let spurious = tokio::time::timeout(Duration::from_millis(1_600), async {
        while let Some(event) = events2.recv().await {
            if matches!(
                event,
                ConnectorEvent::Connection {
                    state: ConnectionState::Connecting,
                }
            ) {
                return Some(event);
            }
        }
        None
    })
    .await;
    assert!(
        spurious.is_err(),
        "the old restart_loop woke up after reconnect and replayed start: {spurious:?}"
    );

    connector.stop().await.expect("stop");
}

/// Waits until a test-gate marker file appears.
async fn wait_for_file(path: &Path) {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Proves Finding 2: data calls (`send` and unit calls like `mark_read`) are blocked with
/// `ConnectorError::Network` throughout both startup (even after `restore` succeeded while `start`
/// is still initializing E2EE) and teardown (`stop` in flight), while `stop` itself still works.
#[tokio::test]
async fn data_calls_are_blocked_during_paused_startup_and_teardown() {
    let directory = tempfile::tempdir().expect("temp dir");
    let hold_dir = directory.path().join("hold");
    std::fs::create_dir_all(&hold_dir).expect("create hold dir");
    let hold_path = hold_dir.to_str().expect("UTF-8 temp path").to_string();

    let connector = Arc::new(
        SidecarConnector::spawn(config(
            directory.path(),
            &[("ALLOY_FAKE_SIDECAR_HOLD_DIR", hold_path.as_str())],
        ))
        .await
        .expect("spawn"),
    );
    login(connector.as_ref()).await;
    connector.stop().await.expect("initial stop");

    // Pause `start` (after `restore` has already completed on the fresh process).
    std::fs::write(hold_dir.join("start.hold"), "1").expect("arm start hold");
    let (sender, mut events) = channel(128);
    let start_conn = Arc::clone(&connector);
    let start_task = tokio::spawn(async move { start_conn.start(sender).await });
    wait_for_file(&hold_dir.join("start.entered")).await;

    let send_err = connector
        .send(outgoing("txn-during-start", "blocked"))
        .await
        .expect_err("send during paused start must fail");
    assert!(
        matches!(send_err, ConnectorError::Network { .. }),
        "expected Network during paused startup, got {send_err:?}"
    );
    let unit_err = connector
        .mark_read(FAKE_CHAT_DIRECT, "msg-1")
        .await
        .expect_err("unit call during paused start must fail");
    assert!(
        matches!(unit_err, ConnectorError::Network { .. }),
        "expected Network for mark_read during paused startup, got {unit_err:?}"
    );

    // Release `start`: data calls resume once startup finishes.
    std::fs::write(hold_dir.join("start.release"), "1").expect("release start");
    start_task
        .await
        .expect("join start")
        .expect("start succeeds after release");
    wait_for_online(&mut events).await;

    let ack = connector
        .send(outgoing("txn-after-start", "delivered"))
        .await
        .expect("send succeeds after start finishes");
    assert_eq!(ack.txn_id, "txn-after-start");
    connector
        .mark_read(FAKE_CHAT_DIRECT, &ack.remote_msg_id)
        .await
        .expect("mark_read succeeds after start finishes");

    // Pause `stop`: data calls must be blocked immediately while `stop` itself completes.
    std::fs::write(hold_dir.join("stop.hold"), "1").expect("arm stop hold");
    let stop_conn = Arc::clone(&connector);
    let stop_task = tokio::spawn(async move { stop_conn.stop().await });
    wait_for_file(&hold_dir.join("stop.entered")).await;

    let send_err = connector
        .send(outgoing("txn-during-stop", "blocked"))
        .await
        .expect_err("send during paused stop must fail");
    assert!(
        matches!(send_err, ConnectorError::Network { .. }),
        "expected Network during paused teardown, got {send_err:?}"
    );
    let unit_err = connector
        .mark_read(FAKE_CHAT_DIRECT, &ack.remote_msg_id)
        .await
        .expect_err("unit call during paused stop must fail");
    assert!(
        matches!(unit_err, ConnectorError::Network { .. }),
        "expected Network for mark_read during paused teardown, got {unit_err:?}"
    );

    std::fs::write(hold_dir.join("stop.release"), "1").expect("release stop");
    stop_task
        .await
        .expect("join stop")
        .expect("stop itself succeeds");
}

/// Proves Finding 2 (stale epoch across delayed `describe_exit`): when a dying sidecar lingers
/// inside `describe_exit(child).await` while `stop` + `start` installs a fresh channel and
/// reaches `Online`, the stale `disconnect()` must not deliver `Offline`/`Disconnected` to the
/// new channel.
#[tokio::test]
async fn delayed_disconnect_exit_does_not_deliver_stale_state_to_new_channel() {
    let directory = tempfile::tempdir().expect("temp dir");
    let connector = Arc::new(
        SidecarConnector::spawn(config(
            directory.path(),
            &[
                ("ALLOY_FAKE_SIDECAR_LINGER_EXIT_AFTER", "4"),
                ("ALLOY_FAKE_SIDECAR_LINGER_EXIT_MS", "500"),
            ],
        ))
        .await
        .expect("spawn"),
    );
    login(connector.as_ref()).await;

    let (sender1, mut events1) = channel(128);
    connector.start(sender1).await.expect("start 1");
    wait_for_online(&mut events1).await;

    // Trigger request 5: sidecar emits a duplicate `hello` (so `read_loop` enters `disconnect()`
    // and parks in `describe_exit(child).await`) and lingers 500 ms before exiting.
    let trigger_conn = Arc::clone(&connector);
    let trigger =
        tokio::spawn(async move { trigger_conn.send(outgoing("txn-linger", "trigger")).await });
    // Give the sidecar + read_loop a moment to enter `describe_exit(child).await`.
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Stop and restart onto a fresh event channel while the old child is still exiting.
    connector.stop().await.expect("stop");
    let (sender2, mut events2) = channel(128);
    connector.start(sender2).await.expect("start 2");
    wait_for_online(&mut events2).await;

    // Wait past the old child's 500 ms linger: no stale Offline/Disconnected may appear on events2.
    let stale = tokio::time::timeout(Duration::from_millis(800), async {
        while let Some(event) = events2.recv().await {
            if matches!(
                event,
                ConnectorEvent::Connection {
                    state: ConnectionState::Offline { .. } | ConnectionState::Disconnected { .. }
                }
            ) {
                return Some(event);
            }
        }
        None
    })
    .await;
    assert!(
        stale.is_err(),
        "delayed describe_exit delivered stale connection state to the new channel: {stale:?}"
    );

    let _ = trigger.await;
    connector.stop().await.expect("final stop");
}

/// Proves Finding 7: when `replay()` fails with `ConnectorError::RateLimited { retry_after_ms }`,
/// `restart_loop` reports and actually serves `max(backoff, retry_after_ms)` instead of ignoring
/// `retry_after_ms`.
#[tokio::test]
async fn rate_limited_replay_honors_retry_after_ms_floor() {
    let directory = tempfile::tempdir().expect("temp dir");
    let count = directory.path().join("restore-failures");
    let count_path = count.to_str().expect("UTF-8 temp path").to_string();
    let connector = SidecarConnector::spawn(config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_TIMES", "1"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_FAIL_KIND", "rate_limited"),
            ("ALLOY_FAKE_SIDECAR_RESTORE_RETRY_AFTER_MS", "3200"),
            (
                "ALLOY_FAKE_SIDECAR_RESTORE_FAIL_COUNT_FILE",
                count_path.as_str(),
            ),
        ],
    ))
    .await
    .expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(128);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    let _ = connector
        .send(outgoing("txn-crash-rate-limit", "trigger"))
        .await;

    // Wait for attempt 2 Offline (scheduled right after attempt 1's `restore` returned
    // RateLimited { retry_after_ms: 3200 }, which exceeds attempt 2's normal 2000 ms backoff).
    let (attempt2_ms, attempt2_at) = loop {
        if let ConnectorEvent::Connection {
            state:
                ConnectionState::Offline {
                    attempt: Some(2),
                    next_retry_millis: Some(ms),
                    ..
                },
        } = next_event(&mut events).await
        {
            break (ms, tokio::time::Instant::now());
        }
    };
    assert!(
        attempt2_ms >= 3_200,
        "attempt 2 must honor RateLimited.retry_after_ms (3200 ms), got {attempt2_ms} ms"
    );

    wait_for_online(&mut events).await;
    let served = attempt2_at.elapsed();
    assert!(
        served >= Duration::from_millis(3_000),
        "restart_loop must actually serve the rate-limit delay (>=3000 ms), served {served:?}"
    );

    connector.stop().await.expect("stop");
}

/// Waits until the sidecar recorded at least `count` launches, which proves the host replaced a
/// transport it could not use.
async fn wait_for_relaunch(pids: &Path, count: usize) {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let launched = std::fs::read_to_string(pids)
            .map(|text| text.lines().count())
            .unwrap_or(0);
        if launched >= count {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the host did not relaunch the sidecar within the timeout"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn start_forwards_stored_chats_and_drops_repaired_entries_on_restart() {
    let directory = tempfile::tempdir().expect("temp dir");
    let start_log = directory.path().join("start-params.log");
    let start_log_str = start_log.to_str().expect("UTF-8 temp path").to_string();

    let mut cfg = config(
        directory.path(),
        &[
            (
                "ALLOY_FAKE_SIDECAR_START_PARAMS_LOG",
                start_log_str.as_str(),
            ),
            (
                "ALLOY_FAKE_SIDECAR_REPAIR_CHAT",
                "e2ee:1001@msgr=Bùi Huỳnh Như",
            ),
        ],
    );
    cfg.stored_chats = vec![
        StoredChat {
            remote_chat_id: "e2ee:1001@msgr".to_string(),
            kind: ChatKind::Direct,
            title: "username".to_string(),
            last_activity_at: 1_765_742_880_000,
            unread_count: 1,
            is_pinned: false,
            pin_order: None,
            is_archived: false,
            is_muted: false,
        },
        StoredChat {
            remote_chat_id: "e2ee:1002@msgr".to_string(),
            kind: ChatKind::Direct,
            title: "username".to_string(),
            last_activity_at: 1_765_742_800_000,
            unread_count: 0,
            is_pinned: false,
            pin_order: None,
            is_archived: true,
            is_muted: false,
        },
    ];

    let connector = SidecarConnector::spawn(cfg).await.expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(64);
    connector.start(sender).await.expect("first start");

    // Wait for the repaired chat_upserted event to reach the host before restarting.
    loop {
        if let ConnectorEvent::ChatUpserted { chat } = next_event(&mut events).await
            && chat.remote_chat_id == "e2ee:1001@msgr"
        {
            assert_eq!(chat.title, "Bùi Huỳnh Như");
            break;
        }
    }

    // Restart the sidecar: e2ee:1001@msgr was already repaired, so only e2ee:1002@msgr should be
    // sent on the second start.
    connector.stop().await.expect("stop");
    let (sender2, mut events2) = channel(64);
    connector.start(sender2).await.expect("second start");
    wait_for_online(&mut events2).await;
    connector.stop().await.expect("final stop");

    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&start_log)
        .expect("read start params log")
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid start params JSON"))
        .collect();
    assert_eq!(lines.len(), 2, "expected two start calls, got {lines:?}");

    let first_ids: Vec<&str> = lines[0]["stored_chats"]
        .as_array()
        .expect("first start carries stored_chats")
        .iter()
        .filter_map(|item| item["remote_chat_id"].as_str())
        .collect();
    assert_eq!(first_ids, vec!["e2ee:1001@msgr", "e2ee:1002@msgr"]);

    let second_ids: Vec<&str> = lines[1]["stored_chats"]
        .as_array()
        .expect("second start carries remaining stored_chats")
        .iter()
        .filter_map(|item| item["remote_chat_id"].as_str())
        .collect();
    assert_eq!(second_ids, vec!["e2ee:1002@msgr"]);
}

#[tokio::test]
async fn sticker_send_params_round_trip() {
    let directory = tempfile::tempdir().expect("temp dir");
    let send_log = directory.path().join("send-params.log");
    let send_log_str = send_log.to_str().expect("UTF-8 temp path").to_string();

    let cfg = config(
        directory.path(),
        &[
            ("ALLOY_FAKE_SIDECAR_SEND_PARAMS_LOG", send_log_str.as_str()),
            ("ALLOY_FAKE_SIDECAR_STICKERS_AS_PHOTOS_CHAT", "plain-chat-1"),
        ],
    );
    let connector = SidecarConnector::spawn(cfg).await.expect("spawn");
    login(&connector).await;

    let (sender, mut events) = channel(64);
    connector.start(sender).await.expect("start");
    wait_for_online(&mut events).await;

    // Verify `RemoteChat.stickers_as_photos` crosses the NDJSON wire.
    loop {
        if let ConnectorEvent::ChatUpserted { chat } = next_event(&mut events).await
            && chat.remote_chat_id == "plain-chat-1"
        {
            assert!(
                chat.stickers_as_photos,
                "plain chat should report stickers_as_photos == true"
            );
            break;
        }
    }

    let sticker_msg = OutgoingMessage {
        txn_id: "txn-sticker-roundtrip".to_string(),
        remote_chat_id: FAKE_CHAT_DIRECT.to_string(),
        body: None,
        formatted: None,
        reply_to: None,
        attachment: None,
        sticker: Some(alloy_connector::OutgoingSticker {
            native_ref: Some("tg-doc-ref-1".to_string()),
            set_short_name: Some("demo_pack".to_string()),
            remote_id: Some("777000111".to_string()),
            catalogue_id: Some("9223372036854775807".to_string()),
            file: Some(alloy_connector::LocalAttachment {
                path: "/tmp/demo-file.webp".to_string(),
                mime: Some("image/webp".to_string()),
                file_name: Some("demo-file.webp".to_string()),
                voice: false,
                duration_ms: None,
            }),
            animated_webp: Some(alloy_connector::LocalAttachment {
                path: "/tmp/demo-anim.webp".to_string(),
                mime: Some("image/webp".to_string()),
                file_name: None,
                voice: false,
                duration_ms: None,
            }),
            still: Some(alloy_connector::LocalAttachment {
                path: "/tmp/demo-still.png".to_string(),
                mime: Some("image/png".to_string()),
                file_name: None,
                voice: false,
                duration_ms: None,
            }),
            emoji: Some("⭐".to_string()),
            width: Some(512),
            height: Some(512),
        }),
    };

    let ack = connector
        .send(sticker_msg)
        .await
        .expect("send sticker through sidecar");
    assert_eq!(ack.txn_id, "txn-sticker-roundtrip");
    assert!(!ack.remote_msg_id.is_empty());

    let echo = wait_for_message(&mut events, "txn-sticker-roundtrip").await;
    assert_eq!(echo.kind, alloy_connector::MessageKind::Sticker);
    assert_eq!(echo.remote_msg_id, ack.remote_msg_id);
    assert!(echo.is_own);
    let media = echo.media.expect("sticker echo carries MediaRef");
    assert_eq!(
        media.catalogue_sticker_id.as_deref(),
        Some("9223372036854775807")
    );
    assert_eq!(media.width, Some(512));
    assert_eq!(media.height, Some(512));

    connector.stop().await.expect("stop");

    // Verify every OutgoingSticker field crossed the NDJSON wire verbatim.
    let logged = std::fs::read_to_string(&send_log).expect("read send params log");
    let frame: serde_json::Value =
        serde_json::from_str(logged.trim()).expect("valid send params JSON");
    let sticker = &frame["message"]["sticker"];
    assert_eq!(sticker["native_ref"], "tg-doc-ref-1");
    assert_eq!(sticker["set_short_name"], "demo_pack");
    assert_eq!(sticker["remote_id"], "777000111");
    assert_eq!(sticker["catalogue_id"], "9223372036854775807");
    assert_eq!(sticker["file"]["path"], "/tmp/demo-file.webp");
    assert_eq!(sticker["animated_webp"]["path"], "/tmp/demo-anim.webp");
    assert_eq!(sticker["still"]["path"], "/tmp/demo-still.png");
    assert_eq!(sticker["emoji"], "⭐");
    assert_eq!(sticker["width"], 512);
    assert_eq!(sticker["height"], 512);
}
