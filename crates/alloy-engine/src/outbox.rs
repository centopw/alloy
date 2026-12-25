//! The per-account outbox worker: durable, ordered, retried with backoff.
//!
//! Every user action that changes network state is first written to the store's `outbox` table by
//! the command handler; this worker claims due rows, performs them through the account's connector
//! and records the outcome. A retryable failure keeps the row pending with an exponential delay; a
//! permanent one marks the local message failed so the UI can offer RetrySend.

use std::sync::Arc;
use std::time::Duration;

use alloy_connector::{ConnectorError, LocalAttachment, OutgoingMessage};
use alloy_protocol::ConnectionStatus;
use alloy_store::{MessageRecord, OutboxItem, OutboxOp, SendState, StoreError};
use serde::Deserialize;
use tokio::time::Instant;

use crate::accounts::{AccountRuntime, retry_delay};
use crate::context::EngineContext;
use crate::error::map_store;
use crate::support::{OutboxAttachment, mark_message_failed, now_ms};

/// How many due rows one batch claims.
const CLAIM_BATCH: u32 = 32;
/// Upper bound for a network-requested retry delay (a `FLOOD_WAIT` measured in hours is honoured
/// as one hour, not as an unclaimable row).
const MAX_RETRY_DELAY_MS: i64 = 3_600_000;
/// How long an idle worker sleeps before looking for rows whose retry time arrived while it waited.
///
/// The store has no "next due row" query, so the worker cannot know a future retry exists until it
/// looks; the tick bounds that blindness to one interval instead of polling per row.
const OUTBOX_IDLE_RECHECK: Duration = Duration::from_secs(30);
/// First retry delay for the account's recovery pass; doubles up to [`MAX_RECOVERY_RETRY`].
const RECOVERY_RETRY: Duration = Duration::from_secs(5);
/// Upper bound for the recovery retry: a store that stays broken is retried once a minute, not
/// per tick, and the loop ends at the first success.
const MAX_RECOVERY_RETRY: Duration = Duration::from_secs(60);

/// What a failed outbox row does next.
enum PerformError {
    /// The same call may succeed later; the row returns to `pending` at the given time.
    Retry {
        message: String,
        next_attempt_at: i64,
    },
    /// Retrying cannot help; the row is parked and the local message is marked failed.
    Fatal { message: String, unauthorized: bool },
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SendPayload {
    body: Option<String>,
    /// Local id of the message this one replies to; resolved to a network id at send time, because
    /// the parent may still be on its way out when the user replies to it.
    reply_to_local: Option<String>,
    attachment: Option<OutboxAttachment>,
    sticker: Option<crate::support::OutboxSticker>,
}

#[derive(Debug, Deserialize)]
struct EditPayload {
    event_id: String,
    body: String,
}

#[derive(Debug, Deserialize)]
struct DeletePayload {
    event_id: String,
    for_everyone: bool,
}

#[derive(Debug, Deserialize)]
struct ReactionPayload {
    event_id: String,
    key: String,
}

#[derive(Debug, Deserialize)]
struct ReadPayload {
    event_id: String,
}

#[derive(Debug, Deserialize)]
struct TypingPayload {
    typing: bool,
}

/// Drains the account's outbox until the task is aborted.
///
/// Only this account's rows are claimed: a worker that claimed a sibling's rows would strand them
/// in `in_flight` whenever this account is stopped mid-batch, and the sibling would wait for a
/// process restart before sending them. Rows left `in_flight` by a crash are recovered for this
/// account alone before the first claim: the worker only starts after the previous one stopped, so
/// the rows it finds are its own interrupted ones and no live sibling is touched.
pub async fn run(ctx: EngineContext, runtime: Arc<AccountRuntime>) {
    // Claimed rows are invisible to this worker until they are recovered, so a transient store
    // error must not leave them stranded: retry only until the first success, with the same
    // backoff shape as a failed claim, and stop as soon as it works.
    let mut recovery_delay = RECOVERY_RETRY;
    loop {
        match ctx
            .store
            .recover_account_in_flight_outbox(&runtime.account_id)
            .await
        {
            Ok(0) => break,
            Ok(recovered) => {
                tracing::info!(
                    account = %runtime.account_id,
                    recovered,
                    "recovered interrupted outbox rows"
                );
                break;
            }
            Err(err) => {
                tracing::warn!(
                    account = %runtime.account_id,
                    error = %err,
                    retry_in_ms = recovery_delay.as_millis(),
                    "cannot recover interrupted outbox rows"
                );
                tokio::time::sleep(recovery_delay).await;
                recovery_delay = (recovery_delay * 2).min(MAX_RECOVERY_RETRY);
            }
        }
    }
    let mut next_wake: Option<Instant> = None;
    loop {
        // A terminal runtime (the unauthorized arm below, or the actor's own `NeedsRelogin`
        // report) must not hand anything else to its connector, and must not claim more rows:
        // the session is gone until a fresh login replaces this runtime. Ending here leaves
        // unprocessed rows to the next runtime, which recovers this account's in-flight rows.
        if !may_dispatch(&runtime) {
            return;
        }
        let claimed = ctx
            .store
            .claim_due_outbox(&runtime.account_id, now_ms(), CLAIM_BATCH)
            .await;
        let items = match claimed {
            Ok(items) => items,
            Err(err) => {
                tracing::warn!(account = %runtime.account_id, error = %err, "cannot claim outbox rows");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };

        // A full batch means more rows may already be due: claiming again is real work, so the
        // idle recheck below must not delay them.
        let batch_full = items.len() as u32 >= CLAIM_BATCH;
        for item in items {
            // Checked before every row, so the rest of an already claimed batch is not dispatched
            // on the session the previous row just proved dead; it is recovered by the next one.
            if !may_dispatch(&runtime) {
                return;
            }
            let chat_id = item.chat_id.clone();
            match perform(&ctx, &runtime, &item).await {
                Ok(()) => {
                    if let Err(err) = ctx.store.complete_outbox(&item.txn_id).await {
                        tracing::warn!(txn = %item.txn_id, error = %err, "cannot complete an outbox row");
                    }
                    ctx.bus.timeline(&chat_id);
                    ctx.bus.chats();
                }
                Err(PerformError::Retry {
                    message,
                    next_attempt_at,
                }) => {
                    if let Err(err) = ctx
                        .store
                        .fail_outbox(&item.txn_id, &message, next_attempt_at)
                        .await
                    {
                        tracing::warn!(txn = %item.txn_id, error = %err, "cannot schedule an outbox retry");
                    }
                    let wake = instant_at(next_attempt_at);
                    next_wake = Some(next_wake.map_or(wake, |scheduled| scheduled.min(wake)));
                    // A retry is ordinary: the message waits for the connection or for a rate
                    // limit to lift. Only a permanent failure below is worth a warning.
                    tracing::debug!(txn = %item.txn_id, error = %message, "outbox row will retry");
                }
                Err(PerformError::Fatal {
                    message,
                    unauthorized,
                }) => {
                    if let Err(err) = ctx
                        .store
                        .fail_outbox(&item.txn_id, &message, i64::MAX)
                        .await
                    {
                        tracing::warn!(txn = %item.txn_id, error = %err, "cannot park an outbox row");
                    }
                    record_failure(&ctx, &item.txn_id, &message).await;
                    ctx.bus.timeline(&chat_id);
                    tracing::warn!(txn = %item.txn_id, error = %message, "outbox row failed permanently");
                    if unauthorized {
                        // Under the status lock, so a late `Online` from the connector cannot
                        // overwrite the termination this row just proved.
                        runtime.report_status(&ctx, alloy_protocol::ConnectionStatus::Terminated);
                        crate::accounts::mark_needs_relogin(&ctx, &runtime.account_id).await;
                    }
                }
            }
        }

        if batch_full {
            continue;
        }
        // A row scheduled earlier may not have been due yet when this batch's wake fired; ask the
        // store for the earliest pending retry so it is never forgotten until the idle recheck.
        match ctx.store.next_pending_outbox_at(&runtime.account_id).await {
            Ok(Some(next)) => {
                let wake = instant_at(next);
                next_wake = Some(next_wake.map_or(wake, |scheduled| scheduled.min(wake)));
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(account = %runtime.account_id, error = %err, "cannot read the next outbox retry time");
            }
        }

        match next_wake.take() {
            Some(wake) => {
                tokio::select! {
                    () = runtime.wait_outbox() => {}
                    () = tokio::time::sleep_until(wake) => {}
                }
            }
            None => {
                tokio::select! {
                    () = runtime.wait_outbox() => {}
                    () = tokio::time::sleep(OUTBOX_IDLE_RECHECK) => {}
                }
            }
        }
    }
}

/// Whether this runtime may still dispatch.
///
/// A terminal status is set by the unauthorized arm below (a connector that rejects the stored
/// session) and by the actor's `NeedsRelogin` path; both mean the session is gone until a fresh
/// login replaces the runtime. `Terminated` is final for a runtime, so this never reopens.
fn may_dispatch(runtime: &AccountRuntime) -> bool {
    runtime.connection_status() != Some(ConnectionStatus::Terminated)
}

async fn perform(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
    item: &OutboxItem,
) -> Result<(), PerformError> {
    let chat = ctx
        .store
        .get_chat(&item.chat_id)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| fatal("the chat no longer exists"))?;

    match item.op {
        OutboxOp::Send => send(ctx, runtime, item, &chat.remote_chat_id).await,
        OutboxOp::Edit => edit(ctx, runtime, item, &chat.remote_chat_id).await,
        OutboxOp::Delete => delete(ctx, runtime, item, &chat.remote_chat_id).await,
        OutboxOp::React | OutboxOp::Unreact => {
            react(ctx, runtime, item, &chat.remote_chat_id).await
        }
        OutboxOp::Read => read(ctx, runtime, item, &chat.remote_chat_id).await,
        OutboxOp::Typing => typing(runtime, item, &chat.remote_chat_id).await,
    }
}

async fn send(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
    item: &OutboxItem,
    remote_chat_id: &str,
) -> Result<(), PerformError> {
    let payload: SendPayload = serde_json::from_value(item.payload.clone())
        .map_err(|err| fatal(format!("malformed send payload: {err}")))?;
    let record = ctx
        .store
        .find_message_by_txn(&item.txn_id)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| fatal("the queued message is gone"))?;

    // One statement decides the attempt: a message the network already has (a persisted ack, an
    // echo carrying its remote id, a retry of a row that was never completed) is corrected to
    // `sent` and the row is closed instead of delivering it twice; anything else becomes `sending`.
    if !ctx
        .store
        .begin_sending_message(&record.message_id)
        .await
        .map_err(store_failure)?
    {
        return Ok(());
    }

    // A copy the engine made only for this upload is deleted once the outcome is final; a
    // retryable failure keeps it for the next attempt.
    let temporary_attachment = payload
        .attachment
        .as_ref()
        .filter(|attachment| attachment.temporary)
        .map(|attachment| attachment.path.clone());
    // A reply's target is resolved now, not when the user replied: the parent may have been on its
    // way out at that point.
    let reply_to = match &payload.reply_to_local {
        Some(parent_id) => match ctx
            .store
            .get_message(parent_id)
            .await
            .map_err(store_failure)?
        {
            Some(parent) => match reply_target(&parent) {
                ReplyTarget::Ready(remote) => Some(remote),
                ReplyTarget::Waiting => {
                    return Err(PerformError::Retry {
                        message: "waiting for the replied-to message to send".to_string(),
                        next_attempt_at: now_ms().saturating_add(
                            i64::try_from(retry_delay(item.attempts).as_millis())
                                .unwrap_or(i64::MAX),
                        ),
                    });
                }
                ReplyTarget::Lost => {
                    return Err(fatal("the message this replies to could not be sent"));
                }
            },
            None => return Err(fatal("the replied-to message is gone")),
        },
        None => None,
    };

    let sticker = if let Some(queued) = payload.sticker {
        let record = ctx
            .store
            .get_sticker(&queued.sticker_id)
            .await
            .map_err(store_failure)?
            .ok_or_else(|| fatal("the queued sticker was removed"))?;
        Some(
            crate::stickers::outgoing_sticker(ctx, &record, &runtime.account_id)
                .await
                .map_err(|err| match err.code.as_str() {
                    "network_error" | "unavailable" | "rate_limited" => retry_in(
                        &ConnectorError::Network {
                            message: err.message,
                        },
                        item.attempts,
                    ),
                    _ => fatal(err.message),
                })?,
        )
    } else {
        None
    };
    let outgoing = OutgoingMessage {
        sticker,
        txn_id: item.txn_id.clone(),
        remote_chat_id: remote_chat_id.to_string(),
        body: payload.body,
        formatted: None,
        reply_to,
        attachment: payload.attachment.map(|attachment| LocalAttachment {
            path: attachment.path,
            mime: attachment.mime,
            file_name: attachment.file_name,
            voice: attachment.voice,
            duration_ms: attachment.duration_ms,
        }),
    };

    let sent = runtime.connector.send(outgoing).await;
    if let Some(path) = &temporary_attachment {
        let will_retry = matches!(&sent, Err(err) if err.is_retryable());
        if !will_retry {
            remove_stored_file(path);
        }
    }
    match sent {
        Ok(ack) => {
            ctx.store
                .set_send_state(
                    &record.message_id,
                    SendState::Sent,
                    Some(ack.remote_msg_id),
                    Some(ack.sent_at),
                )
                .await
                .map_err(store_failure)?;
            // The message is sent; a stale chat preview is cosmetic and must not fail the row or
            // retract the acknowledgement.
            if let Err(err) = ctx
                .store
                .update_chat_meta(
                    &item.chat_id,
                    None,
                    None,
                    Some(record.message_id),
                    Some(ack.sent_at),
                )
                .await
            {
                tracing::warn!(
                    txn = %item.txn_id,
                    chat = %item.chat_id,
                    error = %err,
                    "the message was sent, but its chat preview was not updated"
                );
            }
            Ok(())
        }
        Err(err) => Err(classify(err, item.attempts)),
    }
}

async fn edit(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
    item: &OutboxItem,
    remote_chat_id: &str,
) -> Result<(), PerformError> {
    let payload: EditPayload = serde_json::from_value(item.payload.clone())
        .map_err(|err| fatal(format!("malformed edit payload: {err}")))?;
    let record = ctx
        .store
        .get_message(&payload.event_id)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| fatal("the edited message is gone"))?;
    let remote_msg_id = record
        .remote_msg_id
        .clone()
        .ok_or_else(|| fatal("the message has no network id"))?;

    match runtime
        .connector
        .edit(remote_chat_id, &remote_msg_id, payload.body.clone(), None)
        .await
    {
        Ok(()) => {
            ctx.store
                .edit_message_body(&record.message_id, Some(payload.body), None, now_ms())
                .await
                .map_err(store_failure)?;
            Ok(())
        }
        Err(err) => Err(classify(err, item.attempts)),
    }
}

async fn delete(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
    item: &OutboxItem,
    remote_chat_id: &str,
) -> Result<(), PerformError> {
    let payload: DeletePayload = serde_json::from_value(item.payload.clone())
        .map_err(|err| fatal(format!("malformed delete payload: {err}")))?;
    let record = ctx
        .store
        .get_message(&payload.event_id)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| fatal("the deleted message is gone"))?;
    let remote_msg_id = record
        .remote_msg_id
        .clone()
        .ok_or_else(|| fatal("the message has no network id"))?;

    match runtime
        .connector
        .delete(remote_chat_id, &remote_msg_id, payload.for_everyone)
        .await
    {
        Ok(()) => {
            ctx.store
                .mark_deleted(&record.message_id, now_ms())
                .await
                .map_err(store_failure)?;
            Ok(())
        }
        Err(err) => Err(classify(err, item.attempts)),
    }
}

async fn react(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
    item: &OutboxItem,
    remote_chat_id: &str,
) -> Result<(), PerformError> {
    let payload: ReactionPayload = serde_json::from_value(item.payload.clone())
        .map_err(|err| fatal(format!("malformed reaction payload: {err}")))?;
    let record = ctx
        .store
        .get_message(&payload.event_id)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| fatal("the reacted message is gone"))?;
    let remote_msg_id = record
        .remote_msg_id
        .clone()
        .ok_or_else(|| fatal("the message has no network id"))?;
    let own = runtime
        .remote_user_id
        .clone()
        .ok_or_else(|| fatal("the account has no signed-in user"))?;

    let result = match item.op {
        OutboxOp::React => {
            runtime
                .connector
                .react(remote_chat_id, &remote_msg_id, &payload.key)
                .await
        }
        _ => {
            runtime
                .connector
                .unreact(remote_chat_id, &remote_msg_id, &payload.key)
                .await
        }
    };

    match result {
        Ok(()) => {
            if item.op == OutboxOp::React {
                ctx.store
                    .set_reaction(&record.message_id, &own, &payload.key, now_ms())
                    .await
                    .map_err(store_failure)?;
            } else {
                ctx.store
                    .remove_reaction(&record.message_id, &own, &payload.key)
                    .await
                    .map_err(store_failure)?;
            }
            Ok(())
        }
        Err(err) => Err(classify(err, item.attempts)),
    }
}

async fn read(
    ctx: &EngineContext,
    runtime: &AccountRuntime,
    item: &OutboxItem,
    remote_chat_id: &str,
) -> Result<(), PerformError> {
    let payload: ReadPayload = serde_json::from_value(item.payload.clone())
        .map_err(|err| fatal(format!("malformed read payload: {err}")))?;
    let record = match ctx
        .store
        .get_message(&payload.event_id)
        .await
        .map_err(store_failure)?
    {
        Some(record) if record.chat_id == item.chat_id => Some(record),
        _ => None,
    };

    // A deleted message can no longer serve as the receipt anchor; the newest remaining message
    // of the chat is the next best position, and an empty chat has nothing to acknowledge.
    let remote_msg_id = match record
        .as_ref()
        .and_then(|record| record.remote_msg_id.clone())
    {
        Some(remote) => remote,
        None => match ctx
            .store
            .page_messages(&item.chat_id, None, 1)
            .await
            .map_err(store_failure)?
            .into_iter()
            .next()
            .and_then(|record| record.remote_msg_id)
        {
            Some(remote) => remote,
            None => return Ok(()),
        },
    };

    runtime
        .connector
        .mark_read(remote_chat_id, &remote_msg_id)
        .await
        .map_err(|err| classify(err, item.attempts))?;

    if let (Some(record), Some(own)) = (record, runtime.remote_user_id.clone()) {
        ctx.store
            .set_read_marker(&item.chat_id, &own, &record.message_id, now_ms())
            .await
            .map_err(store_failure)?;
    }
    Ok(())
}

/// Typing indicators are ephemeral: a failure is dropped instead of being retried or surfaced.
async fn typing(
    runtime: &AccountRuntime,
    item: &OutboxItem,
    remote_chat_id: &str,
) -> Result<(), PerformError> {
    let payload: TypingPayload = serde_json::from_value(item.payload.clone())
        .map_err(|err| fatal(format!("malformed typing payload: {err}")))?;
    if let Err(err) = runtime
        .connector
        .set_typing(remote_chat_id, payload.typing)
        .await
    {
        tracing::debug!(txn = %item.txn_id, error = %err, "typing indicator was not delivered");
    }
    Ok(())
}

/// Phrases that mark a `Protocol` error as a transport state rather than a contract violation.
///
/// A sidecar whose transport is restarting reports the state through its own protocol, so
/// "dgw: socket is not open" arrives as `ConnectorError::Protocol`. The call is retryable: it
/// says the transport is absent right now, not that the caller asked for something impossible.
/// Anything else under `Protocol` (malformed frame, unknown field) stays permanent.
const CONNECTIVITY_HINTS: [&str; 6] = [
    "socket is not open",
    "not connected",
    "was stopped",
    "connection closed",
    "transport closed",
    "sidecar",
];

/// Whether a protocol message names the connectivity state of the transport.
fn names_connectivity_state(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    CONNECTIVITY_HINTS.iter().any(|hint| lowered.contains(hint))
}

/// A retry at the backoff delay of `attempts` failed tries.
fn retry_in(err: &ConnectorError, attempts: i64) -> PerformError {
    PerformError::Retry {
        message: err.to_string(),
        next_attempt_at: now_ms()
            .saturating_add(i64::try_from(retry_delay(attempts).as_millis()).unwrap_or(i64::MAX)),
    }
}

fn classify(err: ConnectorError, attempts: i64) -> PerformError {
    match &err {
        ConnectorError::RateLimited { retry_after_ms } => PerformError::Retry {
            message: format!("rate limited: retry after {retry_after_ms} ms"),
            next_attempt_at: now_ms().saturating_add(
                i64::try_from(*retry_after_ms)
                    .unwrap_or(MAX_RETRY_DELAY_MS)
                    .min(MAX_RETRY_DELAY_MS),
            ),
        },
        ConnectorError::Unauthorized => PerformError::Fatal {
            message: "the stored session is no longer valid".to_string(),
            unauthorized: true,
        },
        ConnectorError::Protocol { message } if names_connectivity_state(message) => {
            retry_in(&err, attempts)
        }
        other if other.is_retryable() => retry_in(other, attempts),
        other => PerformError::Fatal {
            message: other.to_string(),
            unauthorized: false,
        },
    }
}

/// Marks the local message behind a failed outbox row, if the row has one.
async fn record_failure(ctx: &EngineContext, txn_id: &str, message: &str) {
    let Ok(Some(record)) = ctx.store.find_message_by_txn(txn_id).await else {
        return;
    };
    if let Err(err) = mark_message_failed(ctx, &record.message_id, message).await {
        tracing::warn!(message = %record.message_id, error = %err.message, "cannot record the send failure");
    }
}

fn fatal(message: impl Into<String>) -> PerformError {
    PerformError::Fatal {
        message: message.into(),
        unauthorized: false,
    }
}

/// What a reply needs from the message it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReplyTarget {
    /// The parent reached the network; the reply quotes this id.
    Ready(String),
    /// The parent is still on its way out; the reply waits for it instead of failing.
    Waiting,
    /// The parent never reached the network, so there is nothing to quote.
    Lost,
}

/// Decides a reply's parent from its local row. The user may reply before the parent is
/// acknowledged — replying to the message they just sent is ordinary — so the id is resolved here,
/// when the reply is actually sent, rather than when the reply was queued.
fn reply_target(parent: &MessageRecord) -> ReplyTarget {
    match &parent.remote_msg_id {
        Some(remote) => ReplyTarget::Ready(remote.clone()),
        None if parent.send_state == Some(SendState::Failed) => ReplyTarget::Lost,
        None => ReplyTarget::Waiting,
    }
}

fn store_failure(err: StoreError) -> PerformError {
    fatal(map_store(err).message)
}

fn remove_stored_file(path: &str) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => tracing::warn!(path = %path, error = %err, "cannot remove an uploaded file"),
    }
}

fn instant_at(timestamp_ms: i64) -> Instant {
    let delay = (timestamp_ms - now_ms()).clamp(0, 3_600_000);
    Instant::now() + Duration::from_millis(u64::try_from(delay).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_store::MessageKind;

    fn parent(remote: Option<&str>, state: Option<SendState>) -> MessageRecord {
        MessageRecord {
            message_id: "parent".to_string(),
            chat_id: "chat".to_string(),
            remote_msg_id: remote.map(str::to_string),
            txn_id: None,
            sender_remote_id: "u1".to_string(),
            is_own: true,
            sent_at: 0,
            edited_at: None,
            deleted_at: None,
            kind: MessageKind::Text,
            body: Some("hello".to_string()),
            formatted: None,
            reply_to_message_id: None,
            media_id: None,
            send_state: state,
            extra: None,
            is_pinned: false,
        }
    }

    #[test]
    fn a_reply_quotes_a_parent_that_reached_the_network() {
        assert_eq!(
            reply_target(&parent(Some("remote-1"), Some(SendState::Sent))),
            ReplyTarget::Ready("remote-1".to_string())
        );
    }

    #[test]
    fn a_reply_waits_while_its_parent_is_still_sending() {
        // Replying to the message you just sent is ordinary; the reply must not be refused while
        // the parent is on its way out (that used to surface as an engine error in the timeline).
        for state in [None, Some(SendState::Queued), Some(SendState::Sending)] {
            assert_eq!(
                reply_target(&parent(None, state)),
                ReplyTarget::Waiting,
                "state {state:?}"
            );
        }
    }

    #[test]
    fn a_reply_to_a_failed_parent_is_lost_rather_than_retried_forever() {
        assert_eq!(
            reply_target(&parent(None, Some(SendState::Failed))),
            ReplyTarget::Lost
        );
    }

    #[test]
    fn a_restarting_transport_retries_instead_of_failing_the_message() {
        // The live failure: while the Messenger transport restarts, the sidecar answers with
        // "dgw: socket is not open" as a protocol error. `run` sends `Retry` to `fail_outbox`
        // and never to `record_failure`, so the message the user sent stays pending for another
        // attempt instead of being marked failed.
        match classify(
            ConnectorError::Protocol {
                message: "dgw: socket is not open".to_string(),
            },
            1,
        ) {
            PerformError::Retry {
                next_attempt_at, ..
            } => {
                let now = now_ms();
                assert!(
                    next_attempt_at > now,
                    "retry scheduled at {next_attempt_at}, now {now}"
                );
                assert!(next_attempt_at - now <= MAX_RETRY_DELAY_MS);
            }
            PerformError::Fatal { .. } => panic!("a restarting transport must retry"),
        }
    }

    #[test]
    fn every_connectivity_phrase_retries_whatever_its_case() {
        for message in [
            "DGW: Socket Is Not Open",
            "not connected to the gateway",
            "the transport was stopped",
            "connection closed",
            "transport closed",
            "the Sidecar exited",
        ] {
            match classify(
                ConnectorError::Protocol {
                    message: message.to_string(),
                },
                3,
            ) {
                PerformError::Retry {
                    next_attempt_at, ..
                } => assert!(next_attempt_at > now_ms(), "{message}"),
                PerformError::Fatal { .. } => panic!("{message} must retry"),
            }
        }
    }

    #[test]
    fn network_failures_retry() {
        match classify(
            ConnectorError::Network {
                message: "connection reset by peer".to_string(),
            },
            1,
        ) {
            PerformError::Retry {
                next_attempt_at, ..
            } => assert!(next_attempt_at > now_ms()),
            PerformError::Fatal { .. } => panic!("a network failure must retry"),
        }
    }

    #[test]
    fn caller_and_contract_errors_stay_permanent() {
        for err in [
            ConnectorError::InvalidInput {
                message: "empty body and no attachment".to_string(),
            },
            ConnectorError::NotSupported {
                feature: "polls".to_string(),
            },
            ConnectorError::Protocol {
                message: "malformed frame: unknown field".to_string(),
            },
        ] {
            match classify(err.clone(), 1) {
                PerformError::Fatal { unauthorized, .. } => assert!(!unauthorized, "{err:?}"),
                PerformError::Retry { .. } => panic!("{err:?} must stay permanent"),
            }
        }
    }

    #[test]
    fn an_expired_session_stays_permanent_and_asks_for_a_relogin() {
        match classify(ConnectorError::Unauthorized, 1) {
            PerformError::Fatal {
                unauthorized: true, ..
            } => {}
            PerformError::Fatal { .. } => panic!("an expired session must request a re-login"),
            PerformError::Retry { .. } => panic!("an expired session must not retry"),
        }
    }
}
