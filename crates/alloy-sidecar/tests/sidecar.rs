//! Behavioural tests for the sidecar host.
//!
//! The sidecar under test is `fake-sidecar`, which serves the deterministic fake connector over
//! the real protocol, so these tests exercise process launch, the handshake, request correlation,
//! event forwarding and supervision end to end.
//!
//! Run with `cargo test -p alloy-sidecar --features fake-sidecar`.

use std::path::Path;
use std::time::Duration;

use alloy_connector::fake::{FAKE_CHAT_DIRECT, FAKE_CHAT_GROUP, FAKE_CODE, FAKE_USER_ID};
use alloy_connector::{
    ConnectionState, Connector, ConnectorError, ConnectorEvent, LoginInput, LoginStep, Network,
    OutgoingMessage, RemoteMessage,
};
use alloy_sidecar::{SidecarConfig, SidecarConnector};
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
    std::process::Command::new("ps")
        .arg("-p")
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
            ("ALLOY_FAKE_SIDECAR_CRASH_AFTER", "4"),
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

    connector
        .send(outgoing("txn-crash", "lost to the crash"))
        .await
        .expect_err("the in-flight send fails");

    // Attempt 1 is the relaunch; attempt 2 is the retry of the failed replay on that process.
    let mut retries = Vec::new();
    loop {
        match next_event(&mut events).await {
            ConnectorEvent::Connection {
                state:
                    ConnectionState::Offline {
                        attempt: Some(attempt),
                        next_retry_millis,
                        ..
                    },
            } => retries.push((attempt, next_retry_millis)),
            ConnectorEvent::Connection {
                state: ConnectionState::Online,
            } => break,
            _ => {}
        }
    }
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
