//! Alloy desktop and mobile application shell.

mod background;
pub mod chrome;
pub mod commands;
mod logs;
mod notify;
mod pick;
mod save;
mod update;

#[cfg(mobile)]
mod tls;

use alloy_engine::context::EngineContext;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use alloy_engine::context::STORE_KEY_SECRET;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use alloy_engine::factory::TELEGRAM_APP_SECRET;
use alloy_engine::factory::{ConnectorFactory, DefaultConnectorFactory, MESSENGER_SIDECAR_ENV};
use alloy_engine::router::AppEngine;
use commands::{alloy_invoke, alloy_subscribe};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub struct AppState {
    pub engine: Arc<AppEngine>,
}

/// Environment variable that puts the OS keychain first. Any other value, or none, keeps the
/// owner-only secret file.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const SECRET_BACKEND_ENV: &str = "ALLOY_SECRET_BACKEND";

/// Picks where account secrets live.
///
/// The default is an owner-only file inside the app data directory, on every platform. The OS
/// keychain is opt-in ([`SECRET_BACKEND_ENV`]`=keychain`) because macOS ties a keychain item to the
/// code signature of the binary that created it: every unsigned development build and every release
/// is a new identity, so the system asks for the login password on each launch for no security the
/// app can rely on. The file is created 0600 inside a directory the OS keeps private to the user,
/// and a database key that never leaves this machine is what the keychain was protecting anyway.
///
/// Secrets a previous build sealed in the keychain are copied into the file once, so an existing
/// database keeps opening; after that the keychain is never read again.
fn open_secret_store(
    data_dir: &Path,
) -> Result<Arc<dyn alloy_storage::SecretStore>, alloy_storage::StorageError> {
    open_secret_store_with(data_dir, |file| adopt_keychain_secrets(data_dir, file))
}

/// [`open_secret_store`] with keychain adoption injected, so a test can prove the data directory
/// exists before adoption writes into it without touching this machine's keychain.
fn open_secret_store_with(
    data_dir: &Path,
    adopt: impl FnOnce(&alloy_storage::FileSecretStore) -> Result<(), alloy_storage::StorageError>,
) -> Result<Arc<dyn alloy_storage::SecretStore>, alloy_storage::StorageError> {
    // Adoption writes the keychain's secrets into this directory, so it must exist first: on a
    // missing directory `FileSecretStore::import` fails with `NotFound` and the warning would blame
    // the keychain for a write that never happened.
    std::fs::create_dir_all(data_dir)?;
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        if std::env::var(SECRET_BACKEND_ENV).as_deref() == Ok("keychain") {
            match alloy_storage::KeyringSecretStore::new(KEYRING_SERVICE) {
                Ok(store) => return Ok(Arc::new(store)),
                Err(err) => tracing::warn!(
                    error = %err,
                    "the OS keychain was requested but is unusable; using the owner-only file"
                ),
            }
        }
    }

    let file = alloy_storage::FileSecretStore::new(data_dir.join("secrets.json"));
    adopt(&file)?;
    Ok(Arc::new(file))
}

/// Service name every build has used for its keychain items.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const KEYRING_SERVICE: &str = "chat.alloy";

/// Copies the secrets older builds kept in the keychain into the file backend, once.
///
/// The file is authoritative: once it holds the database key nothing is adopted and the keychain
/// is not touched at all, so a locked, denied or absent keychain cannot stop a launch that was
/// already fine. Only a database that exists while the file lacks its key needs the keychain, and
/// only that read is fatal — a fresh database can simply mint a new key.
///
/// The Telegram application pair is the person's own setting and is re-enterable, so a keychain
/// that will not hand it over is logged and treated as absent, never as a startup failure.
fn adopt_keychain_secrets(
    data_dir: &Path,
    file: &alloy_storage::FileSecretStore,
) -> Result<(), alloy_storage::StorageError> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        adopt_missing_secrets(file, data_dir.join("alloy.db").exists(), |key| {
            alloy_storage::import_missing_from_keyring(KEYRING_SERVICE, &[key], file)
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        // Android and iOS have no keychain backend: the file is already the only store.
        let _ = (data_dir, file);
        Ok(())
    }
}

/// The adoption policy, with the per-key keychain read injected so a test can prove a locked
/// keychain is never consulted once the file holds the database key.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn adopt_missing_secrets(
    file: &alloy_storage::FileSecretStore,
    database_exists: bool,
    adopt_one: impl Fn(&str) -> Result<(), alloy_storage::StorageError>,
) -> Result<(), alloy_storage::StorageError> {
    if file.contains_all(&[STORE_KEY_SECRET])? {
        return Ok(());
    }
    if let Err(err) = adopt_one(STORE_KEY_SECRET) {
        if database_exists {
            return Err(err);
        }
        tracing::warn!(
            error = %err,
            "the keychain could not be read; starting with a fresh database key"
        );
        return Ok(());
    }
    if let Err(err) = adopt_one(TELEGRAM_APP_SECRET) {
        tracing::warn!(
            error = %err,
            "the keychain could not be read for the Telegram application pair; it stays unset"
        );
    }
    Ok(())
}

/// The Messenger sidecar executable, when this build has one.
///
/// [`MESSENGER_SIDECAR_ENV`] wins so a developer can point at a sidecar built elsewhere; otherwise
/// the sidecar Tauri bundled next to the app is used. A missing sidecar only removes Messenger from
/// the network list (ADR 0016): Telegram keeps working.
fn messenger_sidecar() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(MESSENGER_SIDECAR_ENV) {
        return Some(PathBuf::from(path));
    }
    let path = bundled_sidecar();
    if path.is_none() {
        tracing::info!("no Messenger sidecar next to the executable; Messenger is unavailable");
    }
    path
}

/// Desktop bundles ship the sidecar next to the main executable (`externalBin` in `tauri.conf.json`).
#[cfg(not(target_os = "android"))]
fn bundled_sidecar() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe
        .parent()?
        .join(format!("alloy-meta{}", std::env::consts::EXE_SUFFIX));
    path.is_file().then_some(path)
}

/// Android ships the sidecar as the native library `liballoymeta.so`, because an app may only
/// execute files from its native library directory. That directory carries an install-specific hash,
/// so its path is read back from the mapped libraries instead of guessed.
#[cfg(target_os = "android")]
fn bundled_sidecar() -> Option<PathBuf> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let dir = maps.lines().find_map(|line| {
        let path = line.split_whitespace().last()?;
        if path.ends_with("/liballoy_app_lib.so") {
            std::path::Path::new(path).parent()
        } else {
            None
        }
    })?;
    ["liballoymeta.so", "liballoy-meta.so", "alloy-meta"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Opens the engine the window talks to, or returns the message to show instead of starting.
///
/// Every hard failure of the settings, secrets and database is turned into a string the shell can
/// display: no `?` may escape `setup`, because Tauri reacts to that by panicking the process after
/// the event loop started, where a packaged app shows nothing at all.
fn open_engine(
    data_dir: &Path,
    secret_store: Arc<dyn alloy_storage::SecretStore>,
    factory: Arc<dyn ConnectorFactory>,
) -> Result<Arc<AppEngine>, String> {
    std::fs::create_dir_all(data_dir).map_err(|err| {
        format!(
            "The data directory {} could not be created: {err}",
            data_dir.display()
        )
    })?;
    // The database is opened before the window is shown so the first `ListChats` is served from
    // the stored projection instead of racing the migrations.
    let ctx = tauri::async_runtime::block_on(EngineContext::open(
        data_dir.to_path_buf(),
        secret_store,
        factory,
    ))
    .map_err(|err| {
        format!(
            "The local database in {} could not be opened.\n\n{} ({})\n\nThe app cannot run without it, so it will close.",
            data_dir.display(),
            err.message,
            err.code
        )
    })?;

    let temp_voice_path = data_dir.join(save::TEMP_VOICE_DIR);
    std::fs::create_dir_all(&temp_voice_path).map_err(|err| {
        format!(
            "The voice-clip directory {} could not be created: {err}",
            temp_voice_path.display()
        )
    })?;
    if let Err(err) = ctx.allow_attachment_root(&temp_voice_path) {
        tracing::warn!(error = %err, "cannot allow the voice-clip directory");
    }
    Ok(Arc::new(AppEngine::new(ctx)))
}

/// Builds the production factory for `data_dir`, with the app's version for Telegram's device list.
fn connector_factory(
    secret_store: Arc<dyn alloy_storage::SecretStore>,
    data_dir: &Path,
    app_version: Option<String>,
) -> Arc<dyn ConnectorFactory> {
    let mut factory =
        DefaultConnectorFactory::new(secret_store, messenger_sidecar(), data_dir.to_path_buf());
    factory.app_version = app_version;
    Arc::new(factory)
}

/// Shows a startup failure in a native dialog, then leaves the app.
///
/// The dialog is queued on the event loop, so `setup` must not wait for it: the same thread that
/// would draw it is the one running `setup`. Hiding the window keeps the broken, engine-less page
/// out of sight while the message is up, and commands that still arrive fail with a structured
/// "state not managed" error instead of crashing anything.
fn report_startup_failure(handle: &tauri::AppHandle, message: &str) {
    tracing::error!(%message, "Alloy cannot start");
    let handle = handle.clone();
    let message = message.to_string();
    let _ = std::thread::spawn(move || {
        if let Some(window) = handle.get_webview_window("main") {
            let _ = window.hide();
        }
        handle
            .dialog()
            .message(message)
            .title("Alloy cannot start")
            .kind(MessageDialogKind::Error)
            .buttons(MessageDialogButtons::Ok)
            .blocking_show();
        handle.exit(1);
    });
}

/// Stops the projections a page owned, without blocking the event loop.
///
/// A reloaded or closed window leaves the engine's room list and timelines subscribed to the
/// change bus with nobody to receive their diffs; releasing them here keeps the next page from
/// running beside dead tasks that re-query the store on every change.
fn release_page_projections(handle: &tauri::AppHandle) {
    let Some(state) = handle.try_state::<AppState>() else {
        // Setup failed or has not run: there is no engine to release.
        return;
    };
    let engine = state.engine.clone();
    tauri::async_runtime::spawn(async move {
        commands::clear_projections(&engine).await;
    });
}

/// How long quitting waits for account teardown before leaving anyway.
const STOP_BUDGET: Duration = Duration::from_secs(5);

/// Runs `work` on the Tauri runtime and waits for it at most `budget`.
///
/// Returns `false` when the budget ran out. Quitting uses this for [`AppEngine::stop`], so a
/// wedged connector cannot hold the process open: an outbox row claimed by an unfinished send
/// stays `in_flight` and is reset to `pending` on the next launch, which keeps it resumable.
fn wait_bounded(work: impl Future<Output = ()> + Send + 'static, budget: Duration) -> bool {
    let (done, finished) = std::sync::mpsc::channel();
    tauri::async_runtime::spawn(async move {
        work.await;
        let _ = done.send(());
    });
    match finished.recv_timeout(budget) {
        Ok(()) => true,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            tracing::warn!(
                "the engine did not stop within {} s; quitting without waiting for it",
                budget.as_secs()
            );
            false
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            // The task ended without reporting: it panicked, or the runtime is already gone.
            tracing::warn!("the engine teardown ended without finishing");
            false
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Installed first so every startup log, including the setup hook's, is captured.
    logs::init();
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(update::PendingUpdate::default());
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_notification::init())
        // Tauri forwards a drop to the page and to Rust in the same event-loop turn, and this listener
        // runs inside that turn: the page can only ask for a batch afterwards, so the queue is filled
        // before any invoke is served. Recording here rather than trusting a path the page names is
        // what keeps the engine allowlist no wider than the files the user actually dropped.
        .on_webview_event(|webview, event| {
            let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event
            else {
                return;
            };
            if let Some(dropped) = webview.try_state::<pick::DroppedPaths>() {
                dropped.record(paths);
            }
        })
        // Closing the window keeps the process alive on macOS and during a mobile suspend; the
        // page is gone there too, so its projections must not outlive it. A reload needs no hook:
        // the new document's `alloy_subscribe` clears before it binds its own channel, which is the
        // only point ordered before the page can create a subscription (a spawned hook could run
        // after that and cancel the new page's room list).
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                release_page_projections(window.app_handle());
            }
        })
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| PathBuf::from("./data"));

            // Every failure below is shown to the person instead of escaping `setup`: Tauri turns
            // an `Err` here into a panic, and a packaged app shows no window and no message.
            // The directory exists before the secret store opens: adoption writes the keychain's
            // secrets into it, and a missing directory would turn that write into a logged
            // "keychain could not be read" on the first launch after the directory is removed.
            let started = std::fs::create_dir_all(&data_dir)
                .map_err(|err| {
                    format!(
                        "The data directory {} could not be created: {err}",
                        data_dir.display()
                    )
                })
                .and_then(|()| {
                    open_secret_store(&data_dir).map_err(|err| {
                        format!(
                            "The secret store in {} could not be opened.\n\n{err}\n\nThe app cannot start without it, so it will close.",
                            data_dir.display()
                        )
                    })
                })
                .and_then(|secret_store| {
                    // The Telegram application pair is the user's own, sealed in this same secret
                    // store; the factory reads it on every `ListNetworks`/`BeginLogin`, so a pair
                    // entered while the app runs takes effect without a restart (ADR 0016).
                    let factory = connector_factory(
                        secret_store.clone(),
                        &data_dir,
                        Some(app.package_info().version.to_string()),
                    );
                    open_engine(&data_dir, secret_store, factory)
                });

            let engine = match started {
                Ok(engine) => engine,
                Err(message) => {
                    // The dialog is drawn by the event loop, so the loop must keep running: the
                    // helper hides the empty window, shows the message, and exits afterwards.
                    report_startup_failure(app.handle(), &message);
                    return Ok(());
                }
            };

            // Account actors reconnect in the background: each one owns a connector and an outbox
            // worker, and a dead session only marks that account for a fresh login.
            let accounts = engine.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = accounts.start().await {
                    tracing::error!(error = %err.message, "cannot load the connected accounts");
                }
            });

            app.manage(AppState { engine });
            app.manage(pick::DroppedPaths::default());
            if let Err(err) = notify::register_click_handler(app.handle()) {
                // A missing click handler only costs the notification jump; it must not stop the app.
                tracing::warn!(error = %err, "notification clicks will not open the room");
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            alloy_invoke,
            alloy_subscribe,
            pick::pick_attachment,
            pick::pick_attachments,
            pick::pick_media_files,
            pick::pick_archive_folder,
            pick::save_pasted_image,
            pick::import_pasted_image_path,
            pick::take_dropped_attachments,
            pick::attachment_size,
            save::save_media,
            save::write_temp_file,
            background::save_background,
            background::delete_background,
            logs::debug_logs,
            logs::debug_clear_logs,
            logs::debug_save_logs,
            chrome::import_chrome_session,
            update::check_update,
            update::download_update,
            update::apply_update,
            notify::notify_permission,
            notify::notify_permission_state,
            notify::notify_message,
            notify::autostart_get,
            notify::autostart_set,
            notify::open_permission_settings
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|handle, event| {
            if let tauri::RunEvent::Exit = event {
                // Quitting stops the engine, bounded: an in-flight outbox send either finishes or
                // stays claimed in SQLite and is reset to `pending` on the next launch. A wedged
                // connector must not keep the process alive.
                if let Some(state) = handle.try_state::<AppState>() {
                    let engine = state.engine.clone();
                    wait_bounded(async move { engine.stop().await }, STOP_BUDGET);
                }
            }
        });
}

#[cfg(all(
    test,
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
mod tests {
    use super::*;
    use alloy_storage::{FileSecretStore, StorageError};
    use std::cell::Cell;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "alloy-app-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn locked_keychain() -> Result<(), StorageError> {
        Err(StorageError::KeyringError(
            "the keychain is locked".to_string(),
        ))
    }

    #[test]
    fn a_file_that_already_holds_the_store_key_never_touches_the_keychain() {
        let dir = TempDir::new("stored-key");
        // A database exists, and the file already holds its key: the keychain may be locked.
        std::fs::write(dir.0.join("alloy.db"), b"").unwrap();
        let file = FileSecretStore::new(dir.0.join("secrets.json"));
        file.import(&[(STORE_KEY_SECRET, "stored".to_string())])
            .unwrap();

        let reads = Cell::new(0);
        let result = adopt_missing_secrets(&file, dir.0.join("alloy.db").exists(), |_| {
            reads.set(reads.get() + 1);
            locked_keychain()
        });

        assert!(
            result.is_ok(),
            "a stored key must not fail the launch: {result:?}"
        );
        assert_eq!(reads.get(), 0, "the keychain must not be read at all");
    }

    #[test]
    fn a_missing_telegram_pair_is_not_a_startup_failure() {
        let dir = TempDir::new("telegram-missing");
        std::fs::write(dir.0.join("alloy.db"), b"").unwrap();
        let file = FileSecretStore::new(dir.0.join("secrets.json"));

        // The store key still lives in the keychain; the optional Telegram pair does not.
        let result = adopt_missing_secrets(&file, dir.0.join("alloy.db").exists(), |key| {
            if key == STORE_KEY_SECRET {
                file.import(&[(STORE_KEY_SECRET, "stored".to_string())])
            } else {
                assert_eq!(key, TELEGRAM_APP_SECRET);
                locked_keychain()
            }
        });

        assert!(
            result.is_ok(),
            "an optional secret must stay optional: {result:?}"
        );
        assert!(file.contains_all(&[STORE_KEY_SECRET]).unwrap());
    }

    #[test]
    fn a_missing_store_key_with_a_database_is_fatal() {
        let dir = TempDir::new("key-missing");
        std::fs::write(dir.0.join("alloy.db"), b"").unwrap();
        let file = FileSecretStore::new(dir.0.join("secrets.json"));

        let result = adopt_missing_secrets(&file, true, |key| {
            assert_eq!(key, STORE_KEY_SECRET);
            locked_keychain()
        });

        assert!(result.is_err(), "an unreadable key would lose the database");
    }

    #[test]
    fn a_missing_store_key_without_a_database_starts_fresh() {
        let dir = TempDir::new("fresh-db");
        let file = FileSecretStore::new(dir.0.join("secrets.json"));

        let result = adopt_missing_secrets(&file, false, |_| locked_keychain());

        assert!(
            result.is_ok(),
            "a fresh database can mint its own key: {result:?}"
        );
    }
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("alloy-shell-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn factory() -> Arc<dyn ConnectorFactory> {
        Arc::new(DefaultConnectorFactory::new(
            Arc::new(alloy_storage::InMemorySecretStore::new()),
            None,
            std::env::temp_dir(),
        ))
    }

    #[test]
    fn engine_open_failure_is_a_message_not_a_panic() {
        // A data directory that is really a file cannot hold a database; the shell must describe
        // that instead of letting the error escape `setup`, which Tauri turns into a panic.
        let dir = TempDir::new("dir-is-file");
        let not_a_dir = dir.0.join("data");
        std::fs::write(&not_a_dir, b"occupied").unwrap();

        let result = open_engine(
            &not_a_dir,
            Arc::new(alloy_storage::InMemorySecretStore::new()),
            factory(),
        );

        let Err(message) = result else {
            panic!("a file cannot be a data directory");
        };
        assert!(
            message.contains("could not be created"),
            "the message must say what failed: {message}"
        );
    }

    #[test]
    fn a_corrupt_secret_file_is_reported_not_silently_replaced() {
        let dir = TempDir::new("corrupt-secrets");
        std::fs::write(dir.0.join("secrets.json"), b"{ not json").unwrap();

        let result = open_secret_store(&dir.0);

        assert!(
            result.is_err(),
            "a corrupt secret file must fail the open, not mint a new key"
        );
    }

    #[test]
    fn a_stored_key_makes_the_launch_independent_of_the_keychain() {
        let dir = TempDir::new("stored-key-open");
        std::fs::write(dir.0.join("alloy.db"), b"").unwrap();
        let file = alloy_storage::FileSecretStore::new(dir.0.join("secrets.json"));
        file.import(&[(alloy_engine::context::STORE_KEY_SECRET, "stored".into())])
            .unwrap();

        // The keychain is whatever this machine has; the file decides, so the open never fails
        // on a locked or absent keychain.
        assert!(open_secret_store(&dir.0).is_ok());
    }

    #[test]
    fn the_secret_store_creates_its_data_directory_before_adoption_writes() {
        // A first launch after the app data directory was removed must still adopt the keychain's
        // secrets: adoption writes into that directory, so it has to exist before the write. The
        // real adoption reads this machine's keychain, so the write is injected.
        let dir = TempDir::new("missing-data-dir");
        let missing = dir.0.join("vn.hce.alloy");

        let store = open_secret_store_with(&missing, |file| {
            file.import(&[("alloy.store.key.v1", "adopted".to_string())])
        })
        .expect("a missing data directory must be created, not fail the store");

        assert!(
            missing.is_dir(),
            "the store must create the directory it writes into"
        );
        let file = alloy_storage::FileSecretStore::new(missing.join("secrets.json"));
        assert!(
            file.contains_all(&["alloy.store.key.v1"]).unwrap(),
            "the adopted secret must reach the file"
        );
        drop(store);
    }

    #[test]
    fn the_exit_wait_returns_when_teardown_finishes() {
        assert!(wait_bounded(async {}, Duration::from_millis(500)));
    }

    #[test]
    fn the_exit_wait_gives_up_on_a_wedged_engine() {
        let started = std::time::Instant::now();
        let finished = wait_bounded(std::future::pending(), Duration::from_millis(100));
        assert!(
            !finished,
            "a wedged teardown must not hold the process open"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the wait must be bounded, took {:?}",
            started.elapsed()
        );
    }
}
