//! Attachment picking. The dialog runs in Rust so that a `content://` URI returned on Android can
//! be copied into the app cache through `tauri-plugin-fs`, which can read it. A plain `std::fs`
//! read cannot. Copies keep the original file name, which the upload uses as the filename.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use alloy_engine::{Engine, EngineContext};
use percent_encoding::percent_decode_str;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, FilePath, PickerMode};
use tauri_plugin_fs::{FsExt, OpenOptions};

use crate::AppState;

/// Subdirectory of the app cache dir that holds copies of picked files.
const PICKS_DIR: &str = "picks";
/// Pick directories older than this are deleted at the next pick.
const PICK_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
/// File name used when a picked URI yields no usable name.
const FALLBACK_NAME: &str = "attachment";
/// Longest file name kept, in bytes. Common filesystems cap names at 255 bytes.
const MAX_NAME_BYTES: usize = 200;

/// Opens the system file picker and returns the chosen file's local path, or `None` when the
/// user cancels.
///
/// Plain filesystem paths (desktop) are returned unchanged. Content or file URIs (Android) are
/// copied into a unique directory under `<cache_dir>/picks/`, keeping the original file name.
#[tauri::command]
pub async fn pick_attachment(app: AppHandle) -> Result<Option<String>, String> {
    let root = prepare_picks_root(&app).await?;
    // The dialog blocks and the copy does blocking I/O. Both run off the async runtime.
    tauri::async_runtime::spawn_blocking(move || pick_blocking(&app, root))
        .await
        .map_err(|e| e.to_string())?
}

/// Opens the picker for several files at once. Empty when the user cancels.
#[tauri::command]
pub async fn pick_attachments(app: AppHandle) -> Result<Vec<String>, String> {
    let root = prepare_picks_root(&app).await?;
    tauri::async_runtime::spawn_blocking(move || pick_many_blocking(&app, root))
        .await
        .map_err(|e| e.to_string())?
}

/// Extensions the desktop media dialog offers. Android and iOS ignore them and show the system
/// media chooser instead.
const MEDIA_EXTENSIONS: [&str; 15] = [
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "avif", "mp4", "mov", "webm", "mkv", "m4v",
    "avi", "3gp",
];

/// Opens the media picker for one or more pictures or videos. Empty when the user cancels.
///
/// On Android and iOS this is the media chooser (images and videos) rather than the document
/// picker, so attaching a picture or a video lands in the gallery instead of a file browser.
#[tauri::command]
pub async fn pick_media_files(app: AppHandle) -> Result<Vec<String>, String> {
    let root = prepare_picks_root(&app).await?;
    tauri::async_runtime::spawn_blocking(move || pick_many_media_blocking(&app, root))
        .await
        .map_err(|e| e.to_string())?
}

/// Opens the system folder chooser for the encrypted media archive and returns the chosen
/// folder's path, or `None` when the user cancels.
///
/// The archive settings store this path as text (the engine writes into it), so the folder is not
/// registered on the attachment allowlist: nothing in the engine sends it as a file.
#[tauri::command]
pub async fn pick_archive_folder(app: AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || pick_archive_folder_blocking(&app))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(desktop)]
fn pick_archive_folder_blocking(app: &AppHandle) -> Result<Option<String>, String> {
    // The folder dialog blocks, and blocking_pick_folder must not run on the main thread.
    let Some(picked) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    match picked {
        FilePath::Path(path) => path
            .into_os_string()
            .into_string()
            .map(Some)
            .map_err(|_| "the chosen folder path is not valid UTF-8".to_owned()),
        // A desktop folder pick is always a path; a URL would mean the platform handed back a
        // location the engine cannot write into, so it is refused instead of stored as text.
        FilePath::Url(_) => Err("the chosen folder is not a local folder".to_owned()),
    }
}

/// Android offers no folder picker; the archive is desktop-first, so the button reports that
/// instead of opening a file dialog whose result could never be a folder.
#[cfg(mobile)]
fn pick_archive_folder_blocking(_app: &AppHandle) -> Result<Option<String>, String> {
    Err("choosing an archive folder is not available on this platform".to_owned())
}

/// Extensions of the pictures the composer takes from the clipboard.
const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "avif"];
/// Largest pasted picture, which bounds memory and cache use.
const MAX_PASTED_IMAGE_BYTES: u64 = 50 * 1024 * 1024;

/// Stores a picture that reached the web view as raw clipboard data (a screenshot copied as an image, a
/// picture copied from a browser) under the pick cache, so the engine may send it. Returns its path.
#[tauri::command]
pub async fn save_pasted_image(
    app: AppHandle,
    data: String,
    file_name: String,
) -> Result<String, String> {
    let root = prepare_picks_root(&app).await?;
    tauri::async_runtime::spawn_blocking(move || {
        use base64::Engine as _;
        if data.len() as u64 > MAX_PASTED_IMAGE_BYTES / 3 * 4 + 4 {
            return Err("that picture is too large to send".to_owned());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| format!("the picture is not valid: {e}"))?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_PASTED_IMAGE_BYTES {
            return Err("that picture is empty or too large to send".to_owned());
        }
        let name = pasted_image_name(&file_name);
        store_pasted(&app, &root, &name, |dest| std::fs::write(dest, &bytes))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A picture copied as a file (Finder, Explorer, screenshot tools) reaches the web view as its path in text.
/// When `text` is exactly one picture path that exists, returns a sendable copy of that file; `None` when the
/// text is not such a path, so the caller pastes it as text.
#[tauri::command]
pub async fn import_pasted_image_path(
    app: AppHandle,
    text: String,
) -> Result<Option<String>, String> {
    let root = prepare_picks_root(&app).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = image_path_from_text(&text) else {
            return Ok(None);
        };
        let size = match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta.len(),
            _ => return Ok(None),
        };
        if size > MAX_PASTED_IMAGE_BYTES {
            return Err("that picture is too large to send".to_owned());
        }
        let name = pasted_image_name(&path.to_string_lossy());
        store_pasted(&app, &root, &name, |dest| {
            std::fs::copy(&path, dest).map(|_| ())
        })
        .map(Some)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Longest drop remembered from one drag-and-drop. Nothing realistic is this big, and a bounded
/// queue keeps a hostile or buggy source from growing the shell's memory.
const MAX_DROPPED_PATHS: usize = 64;
/// Drops kept at most. Two drops in the same event-loop turn are rare but real, and the older one
/// must not be silently lost; an abandoned batch is dropped from the front instead.
const MAX_DROPPED_BATCHES: usize = 4;

/// The files the operating system delivered in real drag-and-drops onto the web view, oldest first.
///
/// Only Rust sees that event, so this is the one place a dropped path is trusted: the page asks for a
/// batch instead of naming a file, and cannot admit something the user never dropped.
#[derive(Default)]
pub struct DroppedPaths(std::sync::Mutex<std::collections::VecDeque<Vec<std::path::PathBuf>>>);

impl DroppedPaths {
    /// Queues one drop's paths, capped so a page that never drains the queue cannot grow it.
    pub fn record(&self, paths: &[std::path::PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let mut queued = self.lock();
        if queued.len() == MAX_DROPPED_BATCHES {
            queued.pop_front();
        }
        queued.push_back(paths.iter().take(MAX_DROPPED_PATHS).cloned().collect());
    }

    /// The oldest drop not yet handed to the page, leaving it out of the queue.
    pub fn take(&self) -> Vec<std::path::PathBuf> {
        self.lock().pop_front().unwrap_or_default()
    }

    fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::VecDeque<Vec<std::path::PathBuf>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Registers the files from the last real drop so the engine may send them, and returns their paths.
///
/// Desktop drag-and-drop hands the web view paths only; the engine reads a file solely when it is on
/// its allowlist, so a dropped file that is never registered fails at send time. Registering here
/// rather than in the page keeps that decision in Rust, next to the event that proves the drop.
#[tauri::command]
pub async fn take_dropped_attachments(app: AppHandle) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || take_dropped_blocking(&app))
        .await
        .map_err(|e| e.to_string())?
}

/// Byte size of a file the engine is already allowed to send, for the preview's file card.
///
/// Asking for a path that is not on the allowlist reports nothing, so the page cannot use this to
/// probe the filesystem; it only ever describes a file the user has already attached.
#[tauri::command]
pub async fn attachment_size(app: AppHandle, path: String) -> Result<Option<u64>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let file = std::path::Path::new(&path);
        let state = app.state::<AppState>();
        if !state.engine.context().attachment_path_allowed(file) {
            return Ok(None);
        }
        Ok(std::fs::metadata(file)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len()))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn take_dropped_blocking(app: &AppHandle) -> Result<Vec<String>, String> {
    let Some(dropped_state) = app.try_state::<DroppedPaths>() else {
        return Ok(Vec::new());
    };
    let dropped = dropped_state.take();
    if dropped.is_empty() {
        return Ok(Vec::new());
    }
    let state = app.state::<AppState>();
    Ok(register_dropped(state.engine.context(), dropped))
}

/// Admits the dropped files to the engine allowlist and returns the paths the page may send.
///
/// Directories, unreadable paths and non-UTF-8 paths are skipped, and only the individual files are
/// admitted — never their directory — so dropping a folder cannot widen what the engine may read.
fn register_dropped(ctx: &EngineContext, dropped: Vec<std::path::PathBuf>) -> Vec<String> {
    let mut sendable = Vec::new();
    for path in dropped {
        // Canonicalizing resolves symlinks, so the admitted file is the one the drop really pointed at
        // — the same thing the picker does with a link it hands back (see `resolve_picked`).
        let canonical = match path.canonicalize() {
            Ok(file) if file.is_file() => file,
            Ok(dir) => {
                tracing::warn!(path = %dir.display(), "ignored a dropped directory");
                continue;
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "dropped file is not readable");
                continue;
            }
        };
        if let Err(err) = ctx.allow_attachment_path(&canonical) {
            tracing::warn!(path = %canonical.display(), %err, "failed to register dropped file");
            continue;
        }
        match canonical.into_os_string().into_string() {
            Ok(text) => sendable.push(text),
            Err(_) => tracing::warn!("dropped file path is not valid UTF-8"),
        }
    }
    sendable
}

/// Writes a pasted picture into a fresh directory under the pick cache and returns the file's path.
fn store_pasted(
    app: &AppHandle,
    root: &Path,
    name: &str,
    write: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<String, String> {
    let state = app.state::<AppState>();
    let ctx = state.engine.context();
    let dir = root.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create pick directory: {e}"))?;
    // Copies live only under the pick cache, so the engine may read anything beneath it.
    ctx.allow_attachment_root(root)
        .map_err(|e| format!("failed to register pick directory: {e}"))?;
    let dest = dir.join(name);
    if let Err(err) = write(&dest) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("failed to save the picture: {err}"));
    }
    dest.into_os_string()
        .into_string()
        .map_err(|_| "pick cache path is not valid UTF-8".to_owned())
}

fn has_image_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        })
}

/// A safe file name for a pasted picture, always ending in a picture extension.
fn pasted_image_name(raw: &str) -> String {
    let name = sanitize_file_name(raw);
    if has_image_extension(&name) {
        name
    } else if name == FALLBACK_NAME {
        "pasted-image.png".to_owned()
    } else {
        format!("{name}.png")
    }
}

/// The path in `text` when it is exactly one absolute picture path: plain, quoted or a `file://` URL.
pub(crate) fn image_path_from_text(text: &str) -> Option<std::path::PathBuf> {
    let trimmed = text.trim().trim_matches(['"', '\'']);
    if trimmed.is_empty() || trimmed.contains(['\n', '\r']) {
        return None;
    }
    let decoded;
    let raw = if let Some(rest) = trimmed.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        decoded = percent_decode_str(rest).decode_utf8().ok()?.into_owned();
        // `file:///C:/x.png` carries the drive letter after a slash.
        match decoded.as_bytes() {
            [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &decoded[1..],
            _ => decoded.as_str(),
        }
    } else {
        trimmed
    };
    let path = Path::new(raw);
    (path.is_absolute() && has_image_extension(raw)).then(|| path.to_path_buf())
}

fn picks_root(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join(PICKS_DIR))
}

/// The pick directories an unfinished send still points at, so the prune leaves them alone.
///
/// Only files inside the pick cache are protected: a desktop original lives wherever the user keeps
/// it and is never pruned either way.
fn queued_pick_dirs(picks_root: &Path, queued: &[String]) -> HashSet<PathBuf> {
    queued
        .iter()
        .filter_map(|path| {
            let rest = Path::new(path).strip_prefix(picks_root).ok()?;
            let first = rest.components().next()?;
            Some(picks_root.join(first))
        })
        .collect()
}

/// Reads the attachment paths of unfinished outbox rows for the prune that runs at the next pick.
///
/// A store failure protects everything: it is better to keep one stale copy than to delete a file
/// whose send is still waiting.
async fn protected_pick_dirs(app: &AppHandle, picks_root: &Path) -> HashSet<PathBuf> {
    let state = app.state::<AppState>();
    match state
        .engine
        .context()
        .store
        .pending_attachment_paths()
        .await
    {
        Ok(queued) => queued_pick_dirs(picks_root, &queued),
        Err(err) => {
            tracing::warn!(error = %err, "cannot read queued attachments; keeping every pick");
            let protected: HashSet<PathBuf> = std::fs::read_dir(picks_root)
                .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
                .unwrap_or_default();
            protected
        }
    }
}

/// The pick cache root, after pruning expired picks that no queued send needs.
async fn prepare_picks_root(app: &AppHandle) -> Result<PathBuf, String> {
    let root = picks_root(app)?;
    let keep = protected_pick_dirs(app, &root).await;
    prune_old_picks(&root, SystemTime::now(), &keep);
    Ok(root)
}

fn pick_blocking(app: &AppHandle, root: PathBuf) -> Result<Option<String>, String> {
    let Some(picked) = app.dialog().file().blocking_pick_file() else {
        return Ok(None);
    };
    resolve_picked(app, &root, picked).map(Some)
}

fn pick_many_blocking(app: &AppHandle, root: PathBuf) -> Result<Vec<String>, String> {
    let Some(picked) = app.dialog().file().blocking_pick_files() else {
        return Ok(Vec::new());
    };
    picked
        .into_iter()
        .map(|file| resolve_picked(app, &root, file))
        .collect()
}

/// The picker shared by both media commands: the media mode on mobile, media filters on desktop.
fn media_dialog(app: &AppHandle) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    app.dialog()
        .file()
        .set_picker_mode(PickerMode::Media)
        .add_filter("Pictures and videos", &MEDIA_EXTENSIONS)
}

fn pick_many_media_blocking(app: &AppHandle, root: PathBuf) -> Result<Vec<String>, String> {
    let Some(picked) = media_dialog(app).blocking_pick_files() else {
        return Ok(Vec::new());
    };
    picked
        .into_iter()
        .map(|file| resolve_picked(app, &root, file))
        .collect()
}

/// Makes one picked file sendable: desktop paths are registered as they are, URIs are copied into the pick cache.
fn resolve_picked(app: &AppHandle, picks_root: &Path, picked: FilePath) -> Result<String, String> {
    let state = app.state::<AppState>();
    let ctx = state.engine.context();
    match picked {
        FilePath::Path(path) => {
            // The user picked this file explicitly, so the engine may send exactly this file.
            ctx.allow_attachment_path(&path)
                .map_err(|e| format!("picked file is not readable: {e}"))?;
            path.into_os_string()
                .into_string()
                .map_err(|_| "picked file path is not valid UTF-8".to_owned())
        }
        uri @ FilePath::Url(_) => copy_into_pick_dir(app, ctx, picks_root, uri),
    }
}

/// Copies a picked URI into a fresh, uniquely named directory and returns the copy's path.
///
/// Android photo providers hand out `content://` URIs whose last segment is an opaque id
/// (`image:48`), not a file name, and no MIME type. The copy is therefore named from its actual
/// content, so the upload carries a readable name and the engine guesses the right MIME type from
/// the extension instead of `application/octet-stream`.
fn copy_into_pick_dir(
    app: &AppHandle,
    ctx: &EngineContext,
    picks_root: &Path,
    uri: FilePath,
) -> Result<String, String> {
    let name = file_name_from_uri(&uri);
    let dir = picks_root.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create pick directory: {e}"))?;
    // Copies live only under the pick cache, so the engine may read anything beneath it.
    ctx.allow_attachment_root(picks_root)
        .map_err(|e| format!("failed to register pick directory: {e}"))?;
    let dest = dir.join(&name);

    if let Err(err) = copy_uri_to(app, uri, &dest) {
        // Drop the partial copy so it does not linger until the next prune.
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("failed to read the picked file: {err}"));
    }
    let dest = match rename_for_content(&dir, &dest) {
        Ok(path) => path,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("failed to inspect the picked file: {err}"));
        }
    };
    dest.into_os_string()
        .into_string()
        .map_err(|_| "pick cache path is not valid UTF-8".to_owned())
}

/// Renames a copied file to carry the extension its content implies. A provider id such as
/// `msf:19` becomes a readable `attachment.txt`/`attachment.bin`; any other name is kept.
fn rename_for_content(dir: &Path, copy: &Path) -> io::Result<std::path::PathBuf> {
    use std::io::Read as _;

    let mut head = [0u8; 512];
    let read = std::fs::File::open(copy)?.read(&mut head)?;
    let head = &head[..read];
    let current = copy
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match sniff_extension(head) {
        Some(kind) => name_with_sniffed_type(&current, kind),
        // A provider id (`msf:19`, `image:48`) is not a name. Plain text is common and safe to
        // recognize; anything else becomes a generic file instead of an opaque row id.
        None if is_provider_id(&current) => {
            let kind = if looks_like_text(head) { "txt" } else { "bin" };
            format!("{FALLBACK_NAME}.{kind}")
        }
        None => return Ok(copy.to_path_buf()),
    };
    if name == current {
        return Ok(copy.to_path_buf());
    }
    let target = dir.join(name);
    std::fs::rename(copy, &target)?;
    Ok(target)
}

/// True when a picked name is really a content-provider row id, not a file name.
///
/// DocumentsUI and the photo picker hand out `content://…/document/msf%3A19` style URIs, whose last
/// segment carries no name and no extension.
fn is_provider_id(name: &str) -> bool {
    let stem = Path::new(name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    !stem.is_empty() && (stem.contains(':') || stem.chars().all(|c| c.is_ascii_digit()))
}

/// True when the first bytes are text: valid UTF-8 with no control characters but whitespace.
fn looks_like_text(head: &[u8]) -> bool {
    if head.is_empty() || head.contains(&0) {
        return false;
    }
    if head
        .iter()
        .any(|b| b.is_ascii_control() && !b.is_ascii_whitespace())
    {
        return false;
    }
    // A short prefix can split the last multi-byte character; ignore up to three trailing bytes.
    (0..=3.min(head.len())).any(|cut| std::str::from_utf8(&head[..head.len() - cut]).is_ok())
}

/// The file name a copy should carry for the content it holds.
///
/// A provider id such as `image:48` carries no usable extension and is replaced with
/// `attachment.<kind>`. A real name keeps its stem and takes the extension the content actually
/// implies, because the MIME type the engine sends is derived from the extension.
fn name_with_sniffed_type(current: &str, kind: &str) -> String {
    let extension = Path::new(current)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|ext| {
            !ext.is_empty() && ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric())
        });
    let Some(extension) = extension else {
        return format!("{FALLBACK_NAME}.{kind}");
    };
    if extension.eq_ignore_ascii_case(kind) {
        return current.to_owned();
    }
    let stem = Path::new(current)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = if stem.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        stem
    };
    format!("{stem}.{kind}")
}

/// The media type implied by the first bytes of a file, as a file extension.
///
/// Providers that expose neither a name nor a MIME type are common on Android, so the copy is
/// identified by its magic number instead of trusting the picker.
fn sniff_extension(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if head.starts_with(b"RIFF") && head.len() >= 12 && &head[8..12] == b"WEBP" {
        return Some("webp");
    }
    if head.starts_with(b"RIFF") && head.len() >= 12 && &head[8..12] == b"AVI " {
        return Some("avi");
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return Some(match &head[8..12] {
            b"avif" | b"avis" => "avif",
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" => "heic",
            b"qt  " => "mov",
            _ => "mp4",
        });
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("mkv");
    }
    if head.starts_with(b"%PDF-") {
        return Some("pdf");
    }
    None
}

fn copy_uri_to(app: &AppHandle, uri: FilePath, dest: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.read(true);
    let mut source = app.fs().open(uri, options)?;
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)?;
    io::copy(&mut source, &mut target)?;
    Ok(())
}

/// Removes pick directories whose last modification is older than [`PICK_RETENTION`].
///
/// A directory holding a file an unfinished outbox row still points at is kept: the send may be
/// retried long after the pick was made, and deleting the copy would turn a slow send into a
/// permanent "file does not exist".
/// Best-effort: failures are logged and never block the pick.
fn prune_old_picks(picks_root: &Path, now: SystemTime, keep: &HashSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(picks_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if keep.contains(&path) {
            continue;
        }
        let expired = entry.file_type().is_ok_and(|t| t.is_dir())
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|modified| {
                    now.duration_since(modified)
                        .is_ok_and(|age| age > PICK_RETENTION)
                });
        if expired && let Err(err) = std::fs::remove_dir_all(&path) {
            tracing::warn!(path = %path.display(), %err, "failed to remove expired pick");
        }
    }
}

/// Best-effort file name for a picked URI.
///
/// Content URIs rarely carry a real name. The last path segment is the closest available
/// source. It is percent-decoded, and only its final component is kept, so no separator can
/// point outside the pick directory.
fn file_name_from_uri(uri: &FilePath) -> String {
    let raw = match uri {
        FilePath::Url(url) => url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
            .unwrap_or_default(),
        FilePath::Path(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    sanitize_file_name(&raw)
}

pub(crate) fn sanitize_file_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    *c,
                    '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                )
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return FALLBACK_NAME.to_owned();
    }
    truncate_to_bytes(trimmed, MAX_NAME_BYTES).to_owned()
}

/// Longest prefix of `s` that is at most `max` bytes and ends on a char boundary.
fn truncate_to_bytes(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_keeps_only_last_component() {
        assert_eq!(
            sanitize_file_name("primary:Download/report.pdf"),
            "report.pdf"
        );
        assert_eq!(sanitize_file_name("..\\..\\evil.sh"), "evil.sh");
        assert_eq!(
            sanitize_file_name("invoice\u{202E}fdp.exe"),
            "invoicefdp.exe"
        );
    }

    #[test]
    fn sanitize_falls_back_for_empty_or_dot_names() {
        assert_eq!(sanitize_file_name(""), FALLBACK_NAME);
        assert_eq!(sanitize_file_name(".."), FALLBACK_NAME);
        assert_eq!(sanitize_file_name("a/.."), FALLBACK_NAME);
        assert_eq!(sanitize_file_name("\u{7}"), FALLBACK_NAME);
    }

    #[test]
    fn sanitize_truncates_on_char_boundary() {
        let long = "é".repeat(200); // 400 bytes
        let out = sanitize_file_name(&long);
        assert!(out.len() <= MAX_NAME_BYTES);
        assert!(out.chars().all(|c| c == 'é'));
    }

    /// A queued send may be retried long after the pick: its copy must outlive the retention.
    #[test]
    fn an_expired_pick_a_queued_send_needs_is_kept() {
        let root = scratch_dir().join("picks");
        let queued = root.join("queued-uuid");
        let stale = root.join("stale-uuid");
        for dir in [&queued, &stale] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("clip.webm"), b"bytes").unwrap();
        }
        // Every directory is older than the retention without waiting 24 h: the clock the prune
        // compares against is pushed past it.
        let later = SystemTime::now() + PICK_RETENTION + Duration::from_secs(60);
        let keep = queued_pick_dirs(
            &root,
            &[queued.join("clip.webm").to_string_lossy().into_owned()],
        );

        prune_old_picks(&root, later, &keep);

        assert!(
            queued.join("clip.webm").exists(),
            "a file an unfinished send still points at must survive the prune"
        );
        assert!(
            !stale.exists(),
            "a pick nothing references is still cleaned up"
        );
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    /// A real outbox row's attachment path protects its pick directory (the MEDIA-8 failure mode).
    #[test]
    fn an_outbox_row_keeps_its_pick_directory() {
        let base = scratch_dir();
        let root = base.join("picks");
        let dir = root.join("pick-uuid");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("photo.jpg");
        std::fs::write(&file, [0xFFu8, 0xD8, 0xFF]).unwrap();

        let ctx = test_context(&base);
        tauri::async_runtime::block_on(ctx.store.insert_account(alloy_store::NewAccount {
            account_id: Some("account-1".to_owned()),
            network: alloy_store::Network::Telegram,
            remote_user_id: None,
            display_name: None,
            state: alloy_store::AccountState::Active,
        }))
        .expect("account row for the outbox foreign key");
        let chat_id =
            tauri::async_runtime::block_on(ctx.store.upsert_chat(alloy_store::ChatUpsert {
                stickers_as_photos: false,
                account_id: "account-1".to_owned(),
                remote_chat_id: "chat-1".to_owned(),
                kind: alloy_store::ChatKind::Direct,
                title: None,
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: None,
                parent_remote_chat_id: None,
                is_forum: false,
            }))
            .expect("chat row for the outbox foreign key");
        let queued =
            tauri::async_runtime::block_on(ctx.store.enqueue_outbox(alloy_store::NewOutboxItem {
                txn_id: None,
                account_id: "account-1".to_owned(),
                chat_id,
                op: alloy_store::OutboxOp::Send,
                payload: serde_json::json!({
                    "body": null,
                    "attachment": { "path": file.to_string_lossy(), "temporary": false }
                }),
                next_attempt_at: 0,
                created_at: 0,
            }))
            .expect("queue the attachment");

        let pending = tauri::async_runtime::block_on(ctx.store.pending_attachment_paths())
            .expect("read queued attachments");
        let later = SystemTime::now() + PICK_RETENTION + Duration::from_secs(60);
        prune_old_picks(&root, later, &queued_pick_dirs(&root, &pending));

        assert!(
            file.exists(),
            "the queued send ({queued}) still needs its picked copy"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Only paths inside the pick cache name a directory to protect.
    #[test]
    fn queued_paths_outside_the_pick_cache_protect_nothing() {
        let root = Path::new("/cache/picks");
        let keep = queued_pick_dirs(
            root,
            &[
                "/cache/picks/one/photo.jpg".to_owned(),
                "/Users/someone/Documents/report.pdf".to_owned(),
                "/cache/picks-other/two/x.png".to_owned(),
            ],
        );
        assert_eq!(keep, HashSet::from([PathBuf::from("/cache/picks/one")]));
    }

    #[test]
    fn a_drop_queue_hands_over_its_paths_once() {
        let dropped = DroppedPaths::default();
        dropped.record(&[std::path::PathBuf::from("/tmp/report.pdf")]);
        assert_eq!(
            dropped.take(),
            vec![std::path::PathBuf::from("/tmp/report.pdf")]
        );
        assert!(
            dropped.take().is_empty(),
            "a consumed drop is not sendable twice"
        );
    }

    #[test]
    fn a_newer_drop_waits_its_turn_behind_one_the_page_has_not_taken() {
        let dropped = DroppedPaths::default();
        dropped.record(&[std::path::PathBuf::from("/tmp/first.txt")]);
        dropped.record(&[std::path::PathBuf::from("/tmp/second.txt")]);
        assert_eq!(
            dropped.take(),
            vec![std::path::PathBuf::from("/tmp/first.txt")]
        );
        assert_eq!(
            dropped.take(),
            vec![std::path::PathBuf::from("/tmp/second.txt")]
        );
    }

    #[test]
    fn an_empty_drop_is_not_queued() {
        let dropped = DroppedPaths::default();
        dropped.record(&[]);
        dropped.record(&[std::path::PathBuf::from("/tmp/a.txt")]);
        assert_eq!(dropped.take(), vec![std::path::PathBuf::from("/tmp/a.txt")]);
        assert!(dropped.take().is_empty());
    }

    #[test]
    fn a_page_that_never_drains_the_queue_keeps_only_the_newest_drops() {
        let dropped = DroppedPaths::default();
        // Seven drops recorded, four kept: the oldest three are abandoned, never admitted later.
        for index in 0..MAX_DROPPED_BATCHES + 3 {
            dropped.record(&[std::path::PathBuf::from(format!("/tmp/{index}.png"))]);
        }
        assert_eq!(dropped.take(), vec![std::path::PathBuf::from("/tmp/3.png")]);
    }

    #[test]
    fn a_huge_drop_is_capped() {
        let paths: Vec<std::path::PathBuf> = (0..MAX_DROPPED_PATHS + 10)
            .map(|index| std::path::PathBuf::from(format!("/tmp/{index}.png")))
            .collect();
        let dropped = DroppedPaths::default();
        dropped.record(&paths);
        assert_eq!(dropped.take().len(), MAX_DROPPED_PATHS);
    }

    #[test]
    fn a_dropped_file_becomes_sendable_and_nothing_else_does() {
        let dir = scratch_dir();
        let dropped = dir.join("report.pdf");
        let ignored = dir.join("notes.txt");
        std::fs::write(&dropped, b"%PDF-1.7").unwrap();
        std::fs::write(&ignored, b"private").unwrap();

        let ctx = test_context(&dir);
        let sendable = register_dropped(&ctx, vec![dropped.clone()]);

        assert_eq!(
            sendable,
            vec![dropped.canonicalize().unwrap().to_str().unwrap()]
        );
        assert!(ctx.attachment_path_allowed(&dropped));
        assert!(
            !ctx.attachment_path_allowed(&ignored),
            "the directory a dropped file sits in must not come along with it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dropped_directory_admits_nothing() {
        let dir = scratch_dir();
        let inside = dir.join("secret.txt");
        std::fs::write(&inside, b"private").unwrap();

        let ctx = test_context(&dir);
        let sendable = register_dropped(&ctx, vec![dir.clone()]);

        assert!(sendable.is_empty());
        assert!(
            !ctx.attachment_path_allowed(&inside),
            "dropping a folder must not make everything inside it sendable"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dropped_path_that_is_not_there_admits_nothing() {
        let dir = scratch_dir();
        let ctx = test_context(&dir);
        assert!(register_dropped(&ctx, vec![dir.join("gone.png")]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_link_admits_the_file_it_points_at() {
        // Pinning the intent: canonicalizing means the engine reads the real file, exactly as it does
        // for a link the picker hands back. The link itself is never what gets admitted.
        let dir = scratch_dir();
        let target = dir.join("target.png");
        std::fs::write(&target, [0x89, b'P', b'N', b'G']).unwrap();
        let link = dir.join("link.png");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let ctx = test_context(&dir);
        let sendable = register_dropped(&ctx, vec![link.clone()]);

        assert_eq!(
            sendable,
            vec![target.canonicalize().unwrap().to_str().unwrap()]
        );
        assert!(ctx.attachment_path_allowed(&link));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real engine context over a throwaway data dir, so the allowlist under test is the production one.
    fn test_context(dir: &Path) -> EngineContext {
        let secrets: std::sync::Arc<dyn alloy_storage::SecretStore> = std::sync::Arc::new(
            alloy_storage::FileSecretStore::new(dir.join("secrets.json")),
        );
        // The allowlist lives on the context, not the store, so an in-memory database is enough.
        let store = alloy_store::Store::open_in_memory([7u8; 32]).expect("open the test store");
        EngineContext::with_store(
            store,
            dir.to_path_buf(),
            secrets.clone(),
            std::sync::Arc::new(alloy_engine::factory::DefaultConnectorFactory::from_env(
                secrets,
                dir.to_path_buf(),
            )),
        )
    }

    #[cfg(unix)]
    #[test]
    fn pasted_text_that_is_one_absolute_picture_path_is_recognised() {
        let png = Path::new("/Users/a/Captures/shot 1.png").to_path_buf();
        assert_eq!(
            image_path_from_text("/Users/a/Captures/shot 1.png\n"),
            Some(png.clone())
        );
        assert_eq!(
            image_path_from_text("\"/Users/a/Captures/shot 1.png\""),
            Some(png.clone())
        );
        assert_eq!(
            image_path_from_text("file:///Users/a/Captures/shot%201.png"),
            Some(png.clone())
        );
        assert_eq!(
            image_path_from_text("file://localhost/Users/a/Captures/shot%201.PNG"),
            Some(Path::new("/Users/a/Captures/shot 1.PNG").to_path_buf())
        );
    }

    #[cfg(windows)]
    #[test]
    fn pasted_text_that_is_one_absolute_picture_path_is_recognised_on_windows() {
        let png = Path::new(r"C:\Users\a\Captures\shot 1.png").to_path_buf();
        assert_eq!(
            image_path_from_text("C:\\Users\\a\\Captures\\shot 1.png\r\n"),
            Some(png.clone())
        );
        assert_eq!(
            image_path_from_text("file:///C:/Users/a/Captures/shot%201.png"),
            Some(png)
        );
    }

    #[test]
    fn other_pasted_text_stays_text() {
        assert_eq!(image_path_from_text("see /Users/a/x.png please"), None);
        assert_eq!(image_path_from_text("/Users/a/x.png\n/Users/a/y.png"), None);
        assert_eq!(
            image_path_from_text("x.png"),
            None,
            "a relative name is not a file we can find"
        );
        assert_eq!(image_path_from_text("https://example.com/x.png"), None);
        assert_eq!(image_path_from_text("/Users/a/notes.txt"), None);
        assert_eq!(image_path_from_text(""), None);
    }

    #[test]
    fn the_media_picker_offers_every_pasted_picture_kind_and_video() {
        for image in IMAGE_EXTENSIONS {
            assert!(
                MEDIA_EXTENSIONS.contains(&image),
                "the media picker must offer {image}"
            );
        }
        for video in ["mp4", "mov", "webm"] {
            assert!(
                MEDIA_EXTENSIONS.contains(&video),
                "the media picker must offer {video}"
            );
        }
    }

    #[test]
    fn pasted_pictures_always_end_in_a_picture_extension() {
        assert_eq!(
            pasted_image_name("/tmp/a/Screenshot 1.JPG"),
            "Screenshot 1.JPG"
        );
        assert_eq!(pasted_image_name("image"), "image.png");
        assert_eq!(pasted_image_name(""), "pasted-image.png");
        assert_eq!(pasted_image_name("../../evil"), "evil.png");
    }

    #[test]
    fn content_type_is_read_from_the_first_bytes() {
        assert_eq!(
            sniff_extension(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0]),
            Some("png")
        );
        assert_eq!(sniff_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(sniff_extension(b"GIF89a..."), Some("gif"));

        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&[0, 0, 0, 0]);
        webp.extend_from_slice(b"WEBPVP8 ");
        assert_eq!(sniff_extension(&webp), Some("webp"));

        let mut mp4 = vec![0, 0, 0, 0x18];
        mp4.extend_from_slice(b"ftypisom");
        assert_eq!(sniff_extension(&mp4), Some("mp4"));

        let mut mov = vec![0, 0, 0, 0x14];
        mov.extend_from_slice(b"ftypqt  ");
        assert_eq!(sniff_extension(&mov), Some("mov"));

        assert_eq!(sniff_extension(b"%PDF-1.7"), Some("pdf"));
        assert_eq!(sniff_extension(b"hello"), None);
    }

    #[test]
    fn a_provider_id_becomes_a_readable_attachment_name() {
        // Android photo providers hand out ids such as `image:48`, which carry no extension.
        assert_eq!(name_with_sniffed_type("image:48", "jpg"), "attachment.jpg");
        assert_eq!(
            name_with_sniffed_type("attachment", "png"),
            "attachment.png"
        );
        // A real name keeps its stem; the content wins over a misleading extension.
        assert_eq!(
            name_with_sniffed_type("IMG_1234.jpg", "png"),
            "IMG_1234.png"
        );
        assert_eq!(name_with_sniffed_type("report.pdf", "pdf"), "report.pdf");
    }

    #[test]
    fn a_provider_id_without_a_known_type_becomes_a_readable_file() {
        // A numeric row id: provider ids with `:` are not legal file names on Windows.
        let dir = scratch_dir();
        let copy = dir.join("1234");
        std::fs::write(&copy, [0u8, 1, 2, 3]).unwrap();
        let renamed = rename_for_content(&dir, &copy).unwrap();
        assert_eq!(renamed.file_name().unwrap(), "attachment.bin");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_text_becomes_a_txt_file() {
        let dir = scratch_dir();
        let copy = dir.join("5678");
        std::fs::write(&copy, "release notes\n- one\n").unwrap();
        let renamed = rename_for_content(&dir, &copy).unwrap();
        assert_eq!(renamed.file_name().unwrap(), "attachment.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_real_name_is_left_alone_when_the_content_is_unknown() {
        let dir = scratch_dir();
        let copy = dir.join("notes");
        std::fs::write(&copy, [0u8, 1, 2]).unwrap();
        let renamed = rename_for_content(&dir, &copy).unwrap();
        assert_eq!(renamed, copy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("alloy-pick-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
