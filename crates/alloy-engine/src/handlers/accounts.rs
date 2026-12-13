//! Account commands: list, login, logout.

use std::path::Path;

use alloy_connector::{ConnectorError, HistoryCapabilities, LoginStep, SessionBlob};
use alloy_protocol::{
    AccountId, EngineCommand, EngineEvent, EngineResponse, HistoryEnrolmentOutcome, HistoryPin,
    LoginId, LoginInputDto, LoginStepDto, Network,
};
use alloy_store::AccountState as StoreAccountState;
use alloy_store::{AccountRecord, Network as StoreNetwork, NewAccount};
use uuid::Uuid;

use crate::accounts::{
    account_dto, accounts_dto, handle_connector_start_error, start_stored_account_locked,
    start_with_connector_raw, stop_failed_connector,
};
use crate::context::EngineContext;
use crate::convert;
use crate::error::{EngineError, map_connector, map_store};
use crate::factory;
use crate::login::PendingLogin;
use crate::router::{CommandGroup, GroupHandler, command_name};

/// Handler for account lifecycle commands (`CommandGroup::Accounts`).
pub struct AccountsHandler;

impl AccountsHandler {
    pub fn new() -> Self {
        Self
    }
}

impl Default for AccountsHandler {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl GroupHandler for AccountsHandler {
    fn group(&self) -> CommandGroup {
        CommandGroup::Accounts
    }

    async fn handle(
        &self,
        ctx: &EngineContext,
        cmd: EngineCommand,
    ) -> Result<EngineResponse, EngineError> {
        let name = command_name(&cmd);
        match cmd {
            EngineCommand::ListAccounts => Ok(EngineResponse::AccountsList {
                accounts: accounts_dto(ctx).await?,
            }),
            EngineCommand::ListNetworks => Ok(EngineResponse::Networks {
                networks: ctx.factory.networks().await,
            }),
            EngineCommand::BeginLogin { network } => begin_login(ctx, network).await,
            EngineCommand::SubmitLogin { login_id, input } => {
                submit_login(ctx, login_id, input).await
            }
            EngineCommand::CancelLogin { login_id } => cancel_login(ctx, &login_id).await,
            EngineCommand::Logout { account_id } => logout(ctx, &account_id).await,
            EngineCommand::ReconnectAccount { account_id } => reconnect(ctx, &account_id).await,
            EngineCommand::SetTelegramApp { api_id, api_hash } => {
                set_telegram_app(ctx, api_id, api_hash.expose()).await
            }
            EngineCommand::ClearTelegramApp => clear_telegram_app(ctx).await,
            EngineCommand::GetTelegramApp => get_telegram_app(ctx).await,
            EngineCommand::SetNetworkSetting {
                network,
                key,
                value,
            } => set_network_setting(ctx, network, &key, &value).await,
            EngineCommand::ClearNetworkSetting { network, key } => {
                clear_network_setting(ctx, network, &key).await
            }
            EngineCommand::EnrolHistory { account_id, pin } => {
                enrol_history(ctx, &account_id, pin).await
            }
            _ => Err(EngineError::invalid_argument(format!(
                "Command '{}' does not belong to the Accounts group",
                name
            ))),
        }
    }
}

async fn begin_login(ctx: &EngineContext, network: Network) -> Result<EngineResponse, EngineError> {
    // Checked before any directory is created, so a login that cannot start leaves nothing behind.
    // Telegram is always listed, but not ready until its application pair is configured.
    let ready = ctx
        .factory
        .networks()
        .await
        .iter()
        .any(|info| info.network == network && info.ready);
    if !ready {
        return Err(if network == Network::Telegram {
            factory::telegram_app_missing_error()
        } else {
            EngineError::not_supported(convert::network_label(network))
        });
    }
    let login_id = LoginId(Uuid::new_v4().to_string());
    // The account id is allocated before the first network call, so the connector's working
    // directory is the account's own directory. Nothing is renamed while a connector uses it.
    let account_id = Uuid::new_v4().to_string();
    let dir = ctx.accounts_dir().join(&account_id);
    std::fs::create_dir_all(&dir).map_err(|err| {
        EngineError::internal_error(format!(
            "cannot create the account directory {}: {err}",
            dir.display()
        ))
    })?;
    let connector = ctx
        .factory
        .create(network, dir.clone())
        .await
        .map_err(map_connector)?;
    let step = connector.begin_login().await;
    let attempt = PendingLogin {
        account_id,
        network,
        connector,
        dir,
    };
    settle_step(ctx, login_id, attempt, step).await
}

async fn submit_login(
    ctx: &EngineContext,
    login_id: LoginId,
    input: LoginInputDto,
) -> Result<EngineResponse, EngineError> {
    let attempt =
        ctx.logins.take(&login_id).await.ok_or_else(|| {
            EngineError::invalid_argument(format!("unknown login '{}'", login_id.0))
        })?;
    let step = attempt
        .connector
        .submit_login(convert::login_input(input))
        .await;
    settle_step(ctx, login_id, attempt, step).await
}

/// Handles the step a connector returned: finish the account, drop the attempt, or ask the user.
async fn settle_step(
    ctx: &EngineContext,
    login_id: LoginId,
    attempt: PendingLogin,
    step: LoginStep,
) -> Result<EngineResponse, EngineError> {
    match step {
        LoginStep::Done {
            remote_user_id,
            display_name,
            session,
            history,
        } => {
            complete_login(
                ctx,
                login_id,
                attempt,
                remote_user_id,
                display_name,
                session,
                history,
            )
            .await
        }
        LoginStep::Failed { reason } => {
            // The attempt never became an account, so its directory belongs to nobody. Its
            // connector is stopped rather than dropped: a Messenger attempt owns a live sidecar
            // process, and dropping the handle alone can leave it running beside the next login.
            if let Err(err) = attempt.connector.stop().await {
                tracing::debug!(error = %err, "stopping a failed login connector failed");
            }
            drop_directory(&attempt.dir);
            Ok(EngineResponse::LoginStep {
                login_id,
                step: LoginStepDto::Failed {
                    reason: convert::login_failure(reason),
                },
            })
        }
        step => {
            let dto = convert::pending_login_step(step)
                .ok_or_else(|| EngineError::internal_error("login step was not renderable"))?;
            ctx.logins.insert(login_id.clone(), attempt).await;
            Ok(EngineResponse::LoginStep {
                login_id,
                step: dto,
            })
        }
    }
}

async fn complete_login(
    ctx: &EngineContext,
    login_id: LoginId,
    attempt: PendingLogin,
    remote_user_id: String,
    display_name: String,
    session: SessionBlob,
    history: HistoryCapabilities,
) -> Result<EngineResponse, EngineError> {
    // Signing in again to a network account that is already linked refreshes that account. A
    // second row would violate `accounts(network, remote_user_id)` and leave the old row (and the
    // local data hanging off it) orphaned.
    let network = convert::network_protocol_to_store(attempt.network);
    if let Some(existing) = ctx
        .store
        .find_account_by_remote(network, &remote_user_id)
        .await
        .map_err(map_store)?
    {
        return relink_account(
            ctx,
            login_id,
            attempt,
            existing,
            display_name,
            session,
            history,
        )
        .await;
    }

    // The id and the directory were fixed when the attempt started, so the store row, the
    // connector and the directory agree without any move.
    let record = ctx
        .store
        .insert_account(NewAccount {
            account_id: Some(attempt.account_id),
            network,
            remote_user_id: Some(remote_user_id.clone()),
            display_name: Some(display_name),
            state: StoreAccountState::Active,
        })
        .await
        .map_err(|err| {
            drop_directory(&attempt.dir);
            map_store(err)
        })?;

    if let Err(err) = ctx
        .store
        .put_secret(&record.account_id, session.as_bytes())
        .await
    {
        // An account without its session could never be restored; undo the row and the directory.
        let _ = ctx.store.delete_account(&record.account_id).await;
        drop_directory(&attempt.dir);
        return Err(map_store(err));
    }

    // The login step is the only place the archive capability arrives, so record it before the
    // connector starts; a later launch from the stored session reads it back.
    if let Err(err) = ctx
        .store
        .put_history_capabilities(
            &record.account_id,
            convert::history_connector_to_store(history),
        )
        .await
    {
        tracing::warn!(
            account = %record.account_id,
            error = %err,
            "cannot record the account's archive capability"
        );
    }

    // A connector that cannot start does not undo the login: the credentials are valid and
    // stored, so the account exists. Only Unauthorized marks NeedsRelogin; retryable errors keep
    // the account Active and schedule background startup retries.
    let started = {
        // A logout of this id, or a second login completing at the same time, must not interleave
        // with this start: the account's lifecycle lock serialises them.
        let _guard = ctx.accounts.lock_lifecycle(&record.account_id).await;
        start_with_connector_raw(
            ctx,
            record.clone(),
            attempt.connector,
            Some(remote_user_id),
            history,
        )
        .await
    };
    match started {
        Ok(runtime) => {
            // The login answer carries the account, and a caller that immediately lists rooms
            // expects the first sync's chats to be there: wait for this account's sync only.
            runtime.wait_initial_sync().await;
        }
        Err(err) => {
            tracing::warn!(
                account = %record.account_id,
                error = %err,
                "account was stored but its connector did not start"
            );
            handle_connector_start_error(ctx, record.clone(), err).await;
        }
    }

    let record = ctx
        .store
        .get_account(&record.account_id)
        .await
        .map_err(map_store)?
        .unwrap_or(record);
    let account = account_dto(ctx, &record).await?;
    let accounts = accounts_dto(ctx).await?;
    ctx.sink.emit(EngineEvent::AccountsChanged { accounts });
    Ok(EngineResponse::LoginStep {
        login_id,
        step: LoginStepDto::Done { account },
    })
}

/// Refreshes an account that is already linked: its row and directory stay, its session is
/// replaced, and the connector is started again with the new session.
///
/// The login attempt that discovered the existing identity used a throwaway directory and
/// connector of its own (allocated before the network answered), so both are discarded here.
async fn relink_account(
    ctx: &EngineContext,
    login_id: LoginId,
    attempt: PendingLogin,
    existing: AccountRecord,
    display_name: String,
    session: SessionBlob,
    history: HistoryCapabilities,
) -> Result<EngineResponse, EngineError> {
    if let Err(err) = attempt.connector.stop().await {
        tracing::warn!(error = %err, "stopping the duplicate login connector failed");
    }
    drop_directory(&attempt.dir);

    // The whole relink is one lifecycle step: a startup restore, reconnect or logout of the same
    // account waits for it, so the old runtime is never replaced while it is being read.
    let _guard = ctx.accounts.lock_lifecycle(&existing.account_id).await;

    // The running connector still holds the old session; stop it before its secret is replaced so
    // the restarted one is the only live connection. `remove` also awaits the old tasks, so the
    // files they touch are quiescent before the new connector opens them.
    if let Some(runtime) = ctx.accounts.remove(&existing.account_id).await
        && let Err(err) = runtime.connector.stop().await
    {
        tracing::warn!(
            account = %existing.account_id,
            error = %err,
            "stopping the old connector before a re-login failed"
        );
    }

    if let Err(err) = ctx
        .store
        .put_secret(&existing.account_id, session.as_bytes())
        .await
    {
        // The old session was stopped, so the account cannot run until the user signs in again.
        let _ = ctx
            .store
            .update_account_state(&existing.account_id, StoreAccountState::NeedsRelogin)
            .await;
        return Err(map_store(err));
    }
    ctx.store
        .update_account_display_name(&existing.account_id, Some(&display_name))
        .await
        .map_err(map_store)?;
    ctx.store
        .update_account_state(&existing.account_id, StoreAccountState::Active)
        .await
        .map_err(map_store)?;
    // The refreshed login reports the archive capability again; `start_stored_account` reads it
    // from here because `restore` cannot carry it.
    if let Err(err) = ctx
        .store
        .put_history_capabilities(
            &existing.account_id,
            convert::history_connector_to_store(history),
        )
        .await
    {
        tracing::warn!(
            account = %existing.account_id,
            error = %err,
            "cannot record the account's archive capability"
        );
    }

    let record = ctx
        .store
        .get_account(&existing.account_id)
        .await
        .map_err(map_store)?
        .unwrap_or(existing);
    // Same contract as a first login: `start_stored_account` marks NeedsRelogin only on
    // Unauthorized/Decrypt/missing secret and schedules background retry for transient failures.
    if let Err(err) = start_stored_account_locked(ctx, record.clone()).await {
        tracing::warn!(
            account = %record.account_id,
            error = %err.message,
            "account was relinked but its connector did not start"
        );
    }

    let record = ctx
        .store
        .get_account(&record.account_id)
        .await
        .map_err(map_store)?
        .unwrap_or(record);
    let account = account_dto(ctx, &record).await?;
    let accounts = accounts_dto(ctx).await?;
    ctx.sink.emit(EngineEvent::AccountsChanged { accounts });
    Ok(EngineResponse::LoginStep {
        login_id,
        step: LoginStepDto::Done { account },
    })
}

/// Abandons an in-progress login: the attempt is dropped and its pre-allocated directory removed.
async fn cancel_login(
    ctx: &EngineContext,
    login_id: &LoginId,
) -> Result<EngineResponse, EngineError> {
    if let Some(attempt) = ctx.logins.take(login_id).await {
        // The attempt owns a connector (and, for Messenger, a sidecar process); stop it before the
        // handle is dropped so nothing from the abandoned attempt keeps running.
        if let Err(err) = attempt.connector.stop().await {
            tracing::debug!(error = %err, "stopping a cancelled login connector failed");
        }
        drop_directory(&attempt.dir);
    }
    // A login that already finished is not an error: the account it created stays.
    Ok(EngineResponse::LoginCancelled)
}

/// Restarts one account's connector after the user asked for it, or immediately retries an
/// `Active` account that is waiting in startup-retry backoff without a running connector yet.
async fn reconnect(
    ctx: &EngineContext,
    account_id: &AccountId,
) -> Result<EngineResponse, EngineError> {
    // Serialised with a relink, a logout or a startup restore of the same account: two restarts of
    // one connector would leave two sessions fighting over the same directory.
    let _guard = ctx.accounts.lock_lifecycle(&account_id.0).await;
    // The store row is authoritative for both branches: a runtime for an account that was
    // terminated meanwhile must not come back to life.
    let record = ctx
        .store
        .get_account(&account_id.0)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found(format!("account '{}'", account_id.0)))?;
    if record.state != StoreAccountState::Active {
        return Err(EngineError::auth_failed(format!(
            "account '{}' requires a fresh login before reconnecting",
            account_id.0
        )));
    }
    // A live runtime restarts its connector in place. A failed one (its task ended, the event
    // channel is closed) is replaced by `start_stored_account_locked`.
    if let Some(runtime) = ctx.accounts.get(&account_id.0).await
        && !runtime.has_failed()
    {
        if let Err(err) = runtime.reconnect().await {
            // The connector is between sessions; drop it and let the failure follow the same
            // classification as a startup attempt (retry, or NeedsRelogin).
            stop_failed_connector(&account_id.0, &runtime.connector, "reconnect").await;
            ctx.accounts.remove(&account_id.0).await;
            return Err(handle_connector_start_error(ctx, record, err).await);
        }
        return Ok(EngineResponse::AccountReconnected);
    }
    start_stored_account_locked(ctx, record).await?;
    Ok(EngineResponse::AccountReconnected)
}

async fn logout(
    ctx: &EngineContext,
    account_id: &AccountId,
) -> Result<EngineResponse, EngineError> {
    // No startup restore, retry, relink or reconnect of this account may run while its rows and
    // directory are being deleted: it would insert the runtime back after the deletion.
    let _guard = ctx.accounts.lock_lifecycle(&account_id.0).await;
    let record = ctx
        .store
        .get_account(&account_id.0)
        .await
        .map_err(map_store)?
        .ok_or_else(|| EngineError::not_found(format!("account '{}'", account_id.0)))?;

    match ctx.accounts.remove(&account_id.0).await {
        Some(runtime) => {
            if let Err(err) = runtime.connector.logout().await {
                tracing::warn!(account = %account_id.0, error = %err, "remote logout failed");
            }
        }
        None => revoke_stored_session(ctx, &record).await,
    }

    close_account_views(ctx, &account_id.0).await;

    // The archive's entries for this account go before the rows that name them: afterwards the
    // app can no longer compute the HMAC names. An unreachable folder only warns.
    if let Err(err) = crate::archive::purge_account(ctx, &account_id.0).await {
        tracing::warn!(
            account = %account_id.0,
            message = %err.message,
            "cannot purge this account's archived files"
        );
    }

    let cached = ctx
        .store
        .clear_media_local_paths(Some(account_id.0.as_str()))
        .await
        .map_err(map_store)?;
    if !cached.is_empty() {
        tokio::task::spawn_blocking(move || {
            for path in cached {
                remove_cached_file(&path);
            }
        })
        .await
        .map_err(|err| EngineError::internal_error(format!("logout cleanup task failed: {err}")))?;
    }

    ctx.store
        .delete_account(&account_id.0)
        .await
        .map_err(map_store)?;
    let account_dir = ctx.accounts_dir().join(&account_id.0);
    tokio::task::spawn_blocking(move || {
        let _ = std::fs::remove_dir_all(account_dir);
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("logout cleanup task failed: {err}")))?;

    ctx.bus.chats();
    let accounts = accounts_dto(ctx).await?;
    ctx.sink.emit(EngineEvent::AccountsChanged { accounts });
    Ok(EngineResponse::LoggedOut {
        account_id: account_id.clone(),
    })
}

/// Drops the open timeline windows and room-scoped subscriptions of one account.
///
/// Without this a logged-out account keeps live projection tasks subscribed to `ChangeBus`, still
/// emitting its now-deleted chats to the UI.
async fn close_account_views(ctx: &EngineContext, account_id: &str) {
    let mut chats = ctx
        .store
        .list_chats(Some(account_id.to_string()), false, 1000)
        .await
        .unwrap_or_default();
    chats.extend(
        ctx.store
            .list_chats(Some(account_id.to_string()), true, 1000)
            .await
            .unwrap_or_default(),
    );
    for chat in chats {
        if let Some(window) = ctx.timelines.remove(&chat.chat_id).await {
            ctx.subscriptions.cancel(&window.subscription_id).await;
        }
        ctx.subscriptions
            .cancel_room(&alloy_protocol::RoomId(chat.chat_id.clone()))
            .await;
    }
}

/// Best-effort remote revocation for an account that is not running.
async fn revoke_stored_session(ctx: &EngineContext, record: &AccountRecord) {
    let Ok(Some(session)) = ctx.store.get_secret(&record.account_id).await else {
        return;
    };
    let dir = ctx.accounts_dir().join(&record.account_id);
    let Ok(connector) = ctx
        .factory
        .create(convert::network_store_to_protocol(record.network), dir)
        .await
    else {
        tracing::warn!(account = %record.account_id, "cannot build a connector to revoke the session");
        return;
    };
    if connector.restore(SessionBlob::new(session)).await.is_err() {
        let _ = connector.stop().await;
        return;
    }
    if let Err(err) = connector.logout().await {
        tracing::warn!(account = %record.account_id, error = %err, "remote logout failed");
    }
}

fn drop_directory(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(path = %dir.display(), error = %err, "cannot remove the login directory");
        }
    }
}

fn remove_cached_file(path: &str) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(path = %path, error = %err, "cannot remove a cached media file");
        }
    }
}

/// Enrols this device in the account's encrypted history archive, once, with the user's PIN.
///
/// The PIN exists only for the length of this call: it is validated, handed to the connector and
/// dropped. Nothing here stores it, logs it, or puts it in an error message, and the outcome for
/// every expected failure is a typed response the UI branches on.
async fn enrol_history(
    ctx: &EngineContext,
    account_id: &AccountId,
    pin: HistoryPin,
) -> Result<EngineResponse, EngineError> {
    let digits = pin.expose();
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(EngineError::invalid_argument(
            "the archive PIN must be exactly six digits",
        ));
    }
    let runtime = ctx
        .accounts
        .get(&account_id.0)
        .await
        .ok_or_else(|| EngineError::not_found(format!("account '{}'", account_id.0)))?;

    let outcome = match runtime
        .connector
        .enrol_history(alloy_connector::HistoryPin::new(digits))
        .await
    {
        Ok(enrolment) => {
            let history = alloy_connector::HistoryCapabilities {
                pin_backup: enrolment.pin_backup || runtime_history(&runtime).pin_backup,
                enrolled: enrolment.enrolled,
            };
            let outcome = if enrolment.enrolled {
                HistoryEnrolmentOutcome::Enrolled
            } else {
                HistoryEnrolmentOutcome::NotSupported
            };
            apply_history(ctx, &account_id.0, &runtime, history).await;
            outcome
        }
        Err(ConnectorError::PinBackupUnavailable) => {
            // The sidecar said the account had a backup and the archive disagrees; the capability
            // is the more recent truth, so stop offering the PIN.
            let mut history = runtime_history(&runtime);
            history.pin_backup = false;
            history.enrolled = false;
            apply_history(ctx, &account_id.0, &runtime, history).await;
            HistoryEnrolmentOutcome::PinBackupUnavailable
        }
        Err(ConnectorError::PinRejected { attempts_remaining }) => {
            HistoryEnrolmentOutcome::PinRejected { attempts_remaining }
        }
        Err(ConnectorError::PinLockedOut) => HistoryEnrolmentOutcome::LockedOut,
        Err(ConnectorError::NotSupported { .. }) => HistoryEnrolmentOutcome::NotSupported,
        Err(other) => return Err(map_connector(other)),
    };

    if matches!(outcome, HistoryEnrolmentOutcome::Enrolled) {
        let accounts = accounts_dto(ctx).await?;
        ctx.sink.emit(EngineEvent::AccountsChanged { accounts });
        // Enrolling unlocks the archive for an account that was started before the PIN existed, so
        // the startup pass may have stopped at the unenrolled check. Run the one-shot media repair
        // now, in the background: it re-reads the network's archive and must not delay the reply.
        if runtime.network == StoreNetwork::Messenger {
            let ctx = ctx.clone();
            let runtime = runtime.clone();
            tokio::spawn(async move {
                crate::accounts::repair_archive_media(&ctx, &runtime).await;
            });
        }
    }
    Ok(EngineResponse::HistoryEnrolment { outcome })
}

/// The archive flags this runtime currently holds.
fn runtime_history(runtime: &crate::accounts::AccountRuntime) -> HistoryCapabilities {
    *runtime
        .history
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Records new archive flags on the runtime and in the store, so a relaunch agrees with the UI.
async fn apply_history(
    ctx: &EngineContext,
    account_id: &str,
    runtime: &crate::accounts::AccountRuntime,
    history: HistoryCapabilities,
) {
    *runtime
        .history
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = history;
    if let Err(err) = ctx
        .store
        .put_history_capabilities(account_id, convert::history_connector_to_store(history))
        .await
    {
        tracing::warn!(account = %account_id, error = %err, "cannot record the account's archive capability");
    }
}

/// Stores the user-entered Telegram application pair, sealed in the OS keyring.
async fn set_telegram_app(
    ctx: &EngineContext,
    api_id: i32,
    api_hash: &str,
) -> Result<EngineResponse, EngineError> {
    let record = factory::TelegramAppRecord::parse(api_id, api_hash)
        .map_err(EngineError::invalid_argument)?;
    factory::save_telegram_app(ctx.secrets.as_ref(), &record).await?;
    Ok(EngineResponse::TelegramAppSet { configured: true })
}

/// Deletes the sealed pair; Telegram is unready again and cannot log in.
async fn clear_telegram_app(ctx: &EngineContext) -> Result<EngineResponse, EngineError> {
    factory::clear_telegram_app(ctx.secrets.as_ref()).await?;
    Ok(EngineResponse::TelegramAppCleared)
}

/// The declaration of one network setting, or the `invalid_argument` naming what is declared.
fn network_setting(
    network: Network,
    key: &str,
) -> Result<&'static factory::NetworkSettingSpec, EngineError> {
    factory::network_setting_spec(network, key).ok_or_else(|| {
        let declared: Vec<&str> = factory::network_setting_specs(network)
            .iter()
            .map(|spec| spec.key)
            .collect();
        let label = convert::network_label(network);
        let message = if declared.is_empty() {
            format!("{label} declares no settings, so '{key}' is not one of them")
        } else {
            format!(
                "'{key}' is not a {label} setting; {label} declares {}",
                declared
                    .iter()
                    .map(|key| format!("'{key}'"))
                    .collect::<Vec<String>>()
                    .join(", ")
            )
        };
        EngineError::invalid_argument(message)
    })
}

/// Stores one runtime setting, after checking it against the network's declaration.
///
/// A non-secret value goes to `<data_dir>/network_settings.json`, a secret one to the OS keyring;
/// an empty value clears whatever was stored. Nothing here touches a running connector: the value
/// is read when the next connector for that network is created.
async fn set_network_setting(
    ctx: &EngineContext,
    network: Network,
    key: &str,
    value: &str,
) -> Result<EngineResponse, EngineError> {
    let spec = network_setting(network, key)?;
    let validated = factory::validate_network_setting(spec, value)?;
    let path = ctx.network_settings_path();
    factory::store_network_setting(ctx.secrets.as_ref(), &path, network, spec, &validated).await?;
    let settings = factory::read_network_settings(&path)?;
    Ok(EngineResponse::NetworkSettingSet {
        setting: convert::network_setting_dto(network, spec, &settings),
    })
}

/// Removes the stored value of one runtime setting; the declared default applies again.
async fn clear_network_setting(
    ctx: &EngineContext,
    network: Network,
    key: &str,
) -> Result<EngineResponse, EngineError> {
    let spec = network_setting(network, key)?;
    factory::clear_network_setting(
        ctx.secrets.as_ref(),
        &ctx.network_settings_path(),
        network,
        spec,
    )
    .await?;
    Ok(EngineResponse::NetworkSettingCleared)
}

/// Reports the pair in effect without ever returning the hash.
async fn get_telegram_app(ctx: &EngineContext) -> Result<EngineResponse, EngineError> {
    let resolved = factory::resolve_telegram_app(ctx.secrets.as_ref()).await;
    Ok(match resolved {
        Some(resolved) => EngineResponse::TelegramApp {
            configured: true,
            api_id: Some(resolved.config.api_id),
            source: convert::telegram_app_source(resolved.source),
        },
        None => EngineResponse::TelegramApp {
            configured: false,
            api_id: None,
            source: alloy_protocol::TelegramAppSource::None,
        },
    })
}
