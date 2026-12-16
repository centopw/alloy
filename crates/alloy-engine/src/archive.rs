//! The optional encrypted archive of full-size downloads (ADR 0024).
//!
//! A folder the user chooses holds one [`alloy_sync`] sealed entry per media id: chunks at
//! `<2-hex shard>/<hmac-id>.<seq>.blob` and a terminal manifest chunk at `seq = chunk_count`.
//! `key.blob` at the root is the archive key wrapped under the account master, the cross-device
//! copy; this device also keeps the same key in the OS secret store so a revocation can always
//! re-wrap it. Names are keyed HMACs, so the folder (and whatever cloud syncs it) reveals no
//! media id, chat or file name.
//!
//! Writes are a background task, never part of `GetMedia`: an archive failure logs a warning and
//! never fails a download. Reads happen only on a cache miss for a full file, list the entry's
//! chunks to learn the real highest sequence, and accept the entry only when the manifest and the
//! reassembled SHA-256 both match, so a crash mid-write reads as absent and a truncated file is
//! never served.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use alloy_sync::archive::{
    ArchiveError, ArchiveManifest, CHUNK_PAYLOAD_LEN, chunk_name, hmac_name, manifest_blob,
    reassemble,
};
use alloy_sync::blob::{BlobAddr, Layer};
use alloy_sync::keys::{BlobKeyRing, MasterKey};
use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::context::EngineContext;
use crate::error::{EngineError, map_store};
use crate::handlers::settings::SettingsHandler;
use crate::handlers::sync::{archive_key, has_archive_key, read_archive_key, read_master_key};

/// Directory the archive owns inside the folder the user picked.
const ARCHIVE_DIR: &str = "alloy";
/// The wrapped archive key, at the archive root.
const KEY_BLOB: &str = "key.blob";
/// Logical id of the wrapped key. Never a chunk name (those are 64 hex characters), so the AAD
/// keeps the two namespaces apart.
const KEY_LOGICAL_ID: &str = "archive-key";
/// Epoch of every archive blob: the archive key never rotates, so nothing is ever renamed.
const ARCHIVE_EPOCH: u32 = 0;
/// How long the avatar set is trusted before the writer recomputes it.
const AVATAR_TTL: Duration = Duration::from_secs(60);
/// How often the worker retries a pending re-wrap while the folder is unreachable.
const REWRAP_RETRY: Duration = Duration::from_secs(60);

/// Every way the folder itself can fail. A format failure is [`ArchiveError`]; this is the outer
/// layer, so a test double can fail mid-write the way a full disk or a vanished mount does.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveFolderError {
    #[error("archive folder is unreachable: {0}")]
    Unreachable(String),
    #[error("archive folder write failed: {0}")]
    Failed(String),
}

/// The archive folder, by name. Only `write` can fail mid-entry in a way the writer must survive;
/// reading uses blocking filesystem calls so a multi-gigabyte entry is not buffered twice.
#[async_trait]
pub trait ArchiveFolder: Send + Sync {
    /// Writes `name` (a path relative to the archive root) atomically: `name.tmp`, then rename.
    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), ArchiveFolderError>;
    /// File names directly inside `directory` (`""` is the archive root). A missing directory is
    /// an empty listing, not an error: an entry that was never written has no shard.
    async fn list(&self, directory: &str) -> Result<Vec<String>, ArchiveFolderError>;
    async fn remove(&self, name: &str) -> Result<(), ArchiveFolderError>;
    async fn exists(&self) -> bool;
}

/// The real folder on this device.
pub struct LocalFolder {
    root: PathBuf,
}

impl LocalFolder {
    /// The archive root for a folder the user picked (`<folder>/alloy`).
    pub fn at(folder: &Path) -> Self {
        Self {
            root: folder.join(ARCHIVE_DIR),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Absolute path of a name inside the archive root.
fn inside(root: &Path, name: &str) -> PathBuf {
    root.join(name)
}

fn folder_error(err: impl std::fmt::Display) -> ArchiveFolderError {
    ArchiveFolderError::Failed(err.to_string())
}

#[async_trait]
impl ArchiveFolder for LocalFolder {
    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), ArchiveFolderError> {
        let destination = inside(&self.root, name);
        let bytes = bytes.to_vec();
        tokio::task::spawn_blocking(move || {
            let parent = destination
                .parent()
                .ok_or_else(|| folder_error(format!("{} has no parent", destination.display())))?;
            std::fs::create_dir_all(parent).map_err(|err| {
                ArchiveFolderError::Unreachable(format!("{}: {err}", parent.display()))
            })?;
            // A reader must never see a partial file under a live name.
            let mut partial = destination.clone().into_os_string();
            partial.push(".tmp");
            let partial = PathBuf::from(partial);
            std::fs::write(&partial, &bytes)
                .map_err(|err| folder_error(format!("{}: {err}", partial.display())))?;
            std::fs::rename(&partial, &destination).map_err(|err| {
                let _ = std::fs::remove_file(&partial);
                folder_error(format!("{}: {err}", destination.display()))
            })
        })
        .await
        .map_err(folder_error)?
    }

    async fn list(&self, directory: &str) -> Result<Vec<String>, ArchiveFolderError> {
        let path = inside(&self.root, directory);
        tokio::task::spawn_blocking(move || {
            let entries = match std::fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(err) => {
                    return Err(ArchiveFolderError::Unreachable(format!(
                        "{}: {err}",
                        path.display()
                    )));
                }
            };
            let mut names = Vec::new();
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    names.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
            Ok(names)
        })
        .await
        .map_err(folder_error)?
    }

    async fn remove(&self, name: &str) -> Result<(), ArchiveFolderError> {
        let path = inside(&self.root, name);
        tokio::task::spawn_blocking(move || match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(folder_error(err)),
        })
        .await
        .map_err(folder_error)?
    }

    async fn exists(&self) -> bool {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || root.is_dir())
            .await
            .unwrap_or(false)
    }
}

/// What `settings.json` says about the archive. `archive` is user-owned (the UI writes the whole
/// object); `archive_state` is engine-owned and the UI never writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSettings {
    pub enabled: bool,
    pub folder: Option<PathBuf>,
}

pub fn settings(settings: &Value) -> ArchiveSettings {
    let archive = settings.get("archive");
    ArchiveSettings {
        enabled: archive
            .and_then(|archive| archive.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        folder: archive
            .and_then(|archive| archive.get("folder"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from),
    }
}

/// Whether a revocation left a `key.blob` re-wrap behind for the writer to land.
pub fn pending_rewrap(settings: &Value) -> bool {
    settings
        .get("archive_state")
        .and_then(|state| state.get("pending_rewrap"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Records the pending re-wrap flag. Device-local bookkeeping: the UI never writes this key.
pub(crate) fn set_pending_rewrap(ctx: &EngineContext, pending: bool) -> Result<(), EngineError> {
    SettingsHandler::with_settings_lock(ctx, || {
        let mut settings = SettingsHandler::get_settings_file(ctx)?;
        let mut state = match settings.get("archive_state") {
            Some(Value::Object(_)) => settings["archive_state"].clone(),
            _ => json!({ "pending_rewrap": false }),
        };
        state["pending_rewrap"] = json!(pending);
        settings["archive_state"] = state;
        SettingsHandler::write_settings_file(ctx, settings)
    })
}

/// The archive's current settings, read from `settings.json`.
fn current_settings(ctx: &EngineContext) -> Result<ArchiveSettings, EngineError> {
    Ok(settings(&SettingsHandler::get_settings_file(ctx)?))
}

/// Rejects an enable request whose folder cannot hold the archive, with a message the UI shows.
/// Called before the setting is saved, so a rejected write changes nothing.
pub fn validate_enable(value: &Value) -> Result<(), EngineError> {
    let enabled = value
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !enabled {
        return Ok(());
    }
    let Some(folder) = value
        .get("folder")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
    else {
        return Err(EngineError::invalid_argument(
            "Choose a folder for the archive before turning it on.",
        ));
    };
    let folder = Path::new(folder);
    if !folder.is_dir() {
        return Err(EngineError::invalid_argument(format!(
            "The folder {} does not exist.",
            folder.display()
        )));
    }
    let root = folder.join(ARCHIVE_DIR);
    std::fs::create_dir_all(&root).map_err(|err| {
        EngineError::invalid_argument(format!(
            "The folder {} cannot be used for the archive: {err}",
            folder.display()
        ))
    })?;
    // A probe write, so a read-only volume is refused here instead of on the first download.
    let probe = root.join(".alloy-write-test");
    std::fs::write(&probe, b"alloy").map_err(|err| {
        EngineError::invalid_argument(format!(
            "The folder {} is not writable: {err}",
            folder.display()
        ))
    })?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

fn chunk_addr(hmac_id: &str, seq: u64) -> BlobAddr {
    BlobAddr::new(Layer::Media, hmac_id, seq, ARCHIVE_EPOCH)
}

fn key_addr() -> BlobAddr {
    BlobAddr::new(Layer::Media, KEY_LOGICAL_ID, 0, ARCHIVE_EPOCH)
}

fn archive_ring(key: &MasterKey) -> BlobKeyRing {
    BlobKeyRing::new(key, [ARCHIVE_EPOCH])
}

fn internal(context: &str, err: impl std::fmt::Display) -> EngineError {
    EngineError::internal_error(format!("archive: {context}: {err}"))
}

/// Writes `key.blob`: the archive key sealed under `master.blob_key(0)`.
pub(crate) async fn write_key_blob(
    folder: &dyn ArchiveFolder,
    master: &MasterKey,
    archive: &MasterKey,
) -> Result<(), EngineError> {
    let sealed = alloy_sync::blob::seal(
        &master.blob_key(ARCHIVE_EPOCH),
        &key_addr(),
        archive.expose_secret(),
    )
    .map_err(|err| internal("cannot seal key.blob", err))?;
    folder
        .write(KEY_BLOB, &sealed)
        .await
        .map_err(|err| EngineError::internal_error(err.to_string()))
}

/// Opens `key.blob` under `master`. `None` when it is absent, unreadable or was wrapped under a
/// different master: all three mean this device must not trust it.
pub(crate) async fn open_key_blob(root: &Path, master: &MasterKey) -> Option<MasterKey> {
    let path = root.join(KEY_BLOB);
    let ring = archive_ring(master);
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(path).ok()?;
        let plain = alloy_sync::blob::open(&ring, &key_addr(), &bytes).ok()?;
        let key: [u8; 32] = plain.as_slice().try_into().ok()?;
        Some(MasterKey::from_bytes(key))
    })
    .await
    .ok()
    .flatten()
}

/// Whether the folder already holds a wrapped key.
pub(crate) async fn has_key_blob(root: &Path) -> bool {
    let path = root.join(KEY_BLOB);
    tokio::task::spawn_blocking(move || path.is_file())
        .await
        .unwrap_or(false)
}

/// Writes one entry, streaming the file so a multi-gigabyte video is never held twice in memory.
///
/// The manifest is written last, after any stale chunk above the new chunk count is removed, so a
/// crash leaves either the previous complete entry or no manifest at all.
pub(crate) async fn write_file(
    folder: &dyn ArchiveFolder,
    key: &MasterKey,
    media_id: &str,
    path: &Path,
) -> Result<(), EngineError> {
    let mut ring = archive_ring(key);
    let addr_key = key.addr_key(ARCHIVE_EPOCH);
    let (shard, hmac_id) = hmac_name(&addr_key, media_id);
    if ring.get(ARCHIVE_EPOCH).is_none() {
        return Err(internal("key ring", "epoch 0 missing"));
    }

    let path_buf = path.to_path_buf();
    let open_path = path_buf.clone();
    let mut file = tokio::task::spawn_blocking(move || {
        std::fs::File::open(&open_path).map_err(|err| {
            EngineError::internal_error(format!("cannot read {}: {err}", open_path.display()))
        })
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("archive write task failed: {err}")))??;

    let mut buffer = vec![0u8; CHUNK_PAYLOAD_LEN];
    let mut seq = 0u64;
    let mut total = 0u64;
    let mut hasher = Sha256::new();
    loop {
        let read_path = path_buf.clone();
        let chunk_hmac = hmac_id.clone();
        let (returned_file, returned_buf, returned_hasher, returned_ring, chunk, eof) =
            tokio::task::spawn_blocking(move || {
                let filled = read_full(&mut file, &mut buffer).map_err(|err| {
                    EngineError::internal_error(format!(
                        "cannot read {}: {err}",
                        read_path.display()
                    ))
                })?;
                if filled == 0 {
                    return Ok((file, buffer, hasher, ring, None, true));
                }
                hasher.update(&buffer[..filled]);
                let blob_key = ring
                    .get(ARCHIVE_EPOCH)
                    .ok_or_else(|| internal("key ring", "epoch 0 missing"))?;
                let sealed = alloy_sync::blob::seal(
                    blob_key,
                    &chunk_addr(&chunk_hmac, seq),
                    &buffer[..filled],
                )
                .map_err(|err| internal("cannot seal a chunk", err))?;
                let eof = filled < buffer.len();
                Ok((
                    file,
                    buffer,
                    hasher,
                    ring,
                    Some((filled as u64, sealed)),
                    eof,
                ))
            })
            .await
            .map_err(|err| {
                EngineError::internal_error(format!("archive write task failed: {err}"))
            })??;

        file = returned_file;
        buffer = returned_buf;
        hasher = returned_hasher;
        ring = returned_ring;

        if let Some((filled, sealed)) = chunk {
            total += filled;
            folder
                .write(&format!("{shard}/{}", chunk_name(&hmac_id, seq)), &sealed)
                .await
                .map_err(|err| EngineError::internal_error(err.to_string()))?;
            seq += 1;
        }
        if eof {
            break;
        }
    }
    drop(file);
    drop(buffer);

    // A file that changed size leaves chunks above the new count behind; the reader takes the
    // highest sequence it lists as the manifest, so a stale chunk would make the entry unreadable.
    for name in folder
        .list(&shard)
        .await
        .map_err(|err| EngineError::internal_error(err.to_string()))?
    {
        if let Some(stale) = chunk_seq(&name, &hmac_id)
            && stale >= seq
        {
            let _ = folder.remove(&format!("{shard}/{name}")).await;
        }
    }

    let manifest = ArchiveManifest {
        chunk_count: seq,
        total_plaintext_len: total,
        sha256: hasher.finalize().into(),
    };
    let blob_key = ring
        .get(ARCHIVE_EPOCH)
        .ok_or_else(|| internal("key ring", "epoch 0 missing"))?;
    let sealed = alloy_sync::blob::seal(
        blob_key,
        &chunk_addr(&hmac_id, seq),
        &manifest_blob(&manifest),
    )
    .map_err(|err| internal("cannot seal the manifest", err))?;
    folder
        .write(&format!("{shard}/{}", chunk_name(&hmac_id, seq)), &sealed)
        .await
        .map_err(|err| EngineError::internal_error(err.to_string()))
}

/// Reads `buf` fully, returning how many bytes it holds (0 at end of file).
fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read as _;
    let mut filled = 0;
    while filled < buf.len() {
        let read = file.read(&mut buf[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

/// `<hmac>.<seq>.blob` → its sequence number. `None` for any other name, including a `.tmp`.
fn chunk_seq(name: &str, hmac_id: &str) -> Option<u64> {
    let rest = name.strip_prefix(hmac_id)?.strip_prefix('.')?;
    rest.strip_suffix(".blob")?.parse().ok()
}

/// Reassembles one entry, or `None` when the folder holds no complete copy.
///
/// The highest sequence present for the entry's HMAC name is read from the directory listing, not
/// from the manifest inside it: that listing is what tells an incomplete write from a truncated
/// one. A corrupt or truncated entry is never served.
pub(crate) async fn read_entry(
    root: &Path,
    key: Arc<MasterKey>,
    media_id: String,
) -> Result<Option<Zeroizing<Vec<u8>>>, EngineError> {
    let (shard, hmac_id) = hmac_name(&key.addr_key(ARCHIVE_EPOCH), &media_id);
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let shard_dir = root.join(&shard);
        let entries = match std::fs::read_dir(&shard_dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(internal(
                    "cannot list an archive shard",
                    format!("{}: {err}", shard_dir.display()),
                ));
            }
        };
        let mut last_seq: Option<u64> = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(seq) = chunk_seq(&name, &hmac_id) {
                last_seq = Some(last_seq.map_or(seq, |known| known.max(seq)));
            }
        }
        let Some(last_seq) = last_seq else {
            return Ok(None);
        };
        let ring = archive_ring(&key);
        let fetch = |seq: u64| std::fs::read(shard_dir.join(chunk_name(&hmac_id, seq))).ok();
        match reassemble(&ring, &hmac_id, last_seq, fetch) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(ArchiveError::Absent) => Ok(None),
            Err(err) => {
                // A chunk that fails authentication is not served; the next pass re-writes it.
                tracing::warn!(media_id = %media_id, %err, "archive entry is corrupt");
                Ok(None)
            }
        }
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("archive read task failed: {err}")))?
}

/// Whether the folder holds a complete entry: a manifest at the listed highest sequence that
/// describes exactly the chunk set present. Cheap enough to run once per cached file in a pass.
pub(crate) async fn entry_present(root: &Path, key: &MasterKey, media_id: &str) -> bool {
    let (shard, hmac_id) = hmac_name(&key.addr_key(ARCHIVE_EPOCH), media_id);
    let shard_dir = root.join(&shard);
    let ring = archive_ring(key);
    tokio::task::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir(&shard_dir) else {
            return false;
        };
        let mut seqs: Vec<u64> = entries
            .flatten()
            .filter_map(|entry| chunk_seq(&entry.file_name().to_string_lossy(), &hmac_id))
            .collect();
        if seqs.is_empty() {
            return false;
        }
        seqs.sort_unstable();
        let last = *seqs.last().expect("non-empty");
        let Ok(sealed) = std::fs::read(shard_dir.join(chunk_name(&hmac_id, last))) else {
            return false;
        };
        let Ok(plain) = alloy_sync::blob::open(&ring, &chunk_addr(&hmac_id, last), &sealed) else {
            return false;
        };
        let Ok(manifest) = serde_json::from_slice::<ArchiveManifest>(&plain) else {
            return false;
        };
        manifest.chunk_count == last && seqs.len() as u64 == last + 1
    })
    .await
    .unwrap_or(false)
}

/// Media ids that a chat, participant or account uses as an avatar. Avatars are small, fetched at
/// thumbnail size and never archived (ADR 0024 § Scope).
async fn avatar_media_ids(ctx: &EngineContext) -> Result<HashSet<String>, EngineError> {
    let mut ids = HashSet::new();
    for account in ctx.store.list_accounts().await.map_err(map_store)? {
        if let Some(id) = account.avatar_media_id {
            ids.insert(id);
        }
        for archived in [false, true] {
            for chat in ctx
                .store
                .list_chats(Some(account.account_id.clone()), archived, u32::MAX)
                .await
                .map_err(map_store)?
            {
                if let Some(id) = chat.avatar_media_id.clone() {
                    ids.insert(id);
                }
                for participant in ctx
                    .store
                    .list_participants(&chat.chat_id)
                    .await
                    .map_err(map_store)?
                {
                    if let Some(id) = participant.avatar_media_id {
                        ids.insert(id);
                    }
                }
            }
        }
    }
    Ok(ids)
}

/// The avatar set, for a test that asserts what the writer skips.
#[cfg(feature = "testing")]
pub async fn avatar_ids_for_test(ctx: &EngineContext) -> Result<Vec<String>, EngineError> {
    Ok(avatar_media_ids(ctx).await?.into_iter().collect())
}

/// The archive key this device can use: the keychain copy, else the folder's `key.blob` under the
/// account master (a device that has the keychain copy never needs the second).
async fn load_key(ctx: &EngineContext, folder: &Path) -> Option<MasterKey> {
    // The keychain copy always wins: it is the one a revocation re-wraps from, so it is the
    // authority on this device even when `key.blob` is stale.
    if has_archive_key(ctx).await.ok()? {
        return read_archive_key(ctx).await.ok().flatten();
    }
    let master = read_master_key(ctx).await.ok().flatten()?;
    open_key_blob(LocalFolder::at(folder).root(), &master).await
}

/// Archives one downloaded file, if the archive is enabled and the row is in scope.
///
/// `avatars` is a cache of the ids that are profile pictures; it skips the expensive case without
/// a query. The membership decision itself is re-verified against the store below, because both
/// callers can hold a set that is older than the reference naming the avatar.
pub(crate) async fn archive_media(
    ctx: &EngineContext,
    media_id: &str,
    avatars: &HashSet<String>,
) -> Result<(), EngineError> {
    let settings = current_settings(ctx)?;
    if !settings.enabled {
        return Ok(());
    }
    let Some(folder) = settings.folder else {
        return Ok(());
    };
    let Some(row) = ctx.store.get_media(media_id).await.map_err(map_store)? else {
        return Ok(());
    };
    if avatars.contains(media_id) {
        return Ok(());
    }
    let Some(path) = row.local_path else {
        // Evicted between the queue push and this pass; the next download re-queues it.
        return Ok(());
    };
    let path_check = PathBuf::from(&path);
    let exists = tokio::task::spawn_blocking(move || path_check.is_file())
        .await
        .unwrap_or(false);
    if !exists {
        return Ok(());
    }
    // The set is a cache, not the truth: a chat, participant or account can name this id as its
    // avatar after the set was scanned (a first sync racing the first-enable backfill does
    // exactly that). Both callers pass a set, so the rule is enforced here, once, where the
    // cheap filter has already narrowed it to a file about to be written.
    if ctx
        .store
        .is_avatar_media(media_id)
        .await
        .map_err(map_store)?
    {
        return Ok(());
    }
    // A pending re-wrap always lands before anything else is written.
    if pending_rewrap(&SettingsHandler::get_settings_file(ctx)?) {
        rewrap_if_pending(ctx, &folder).await?;
    }

    let archive = archive_key(ctx).await?;
    let local = LocalFolder::at(&folder);
    if !local.exists().await {
        return Err(EngineError::internal_error(format!(
            "the archive folder {} is unreachable",
            folder.display()
        )));
    }
    if !has_key_blob(local.root()).await {
        let master = crate::handlers::sync::master_key(ctx).await?;
        write_key_blob(&local, &master, &archive).await?;
    }
    write_file(&local, &archive, media_id, Path::new(&path)).await?;
    tracing::debug!(media_id = %media_id, "archived a download");
    Ok(())
}

/// Re-wraps `key.blob` from the keychain copy under the current master and clears the flag.
pub(crate) async fn rewrap_if_pending(
    ctx: &EngineContext,
    folder: &Path,
) -> Result<(), EngineError> {
    let Some(archive) = read_archive_key(ctx).await? else {
        // Nothing can be re-wrapped without the keychain copy; leave the flag alone.
        return Ok(());
    };
    let master = crate::handlers::sync::master_key(ctx).await?;
    let local = LocalFolder::at(folder);
    match write_key_blob(&local, &master, &archive).await {
        Ok(()) => {
            set_pending_rewrap(ctx, false)?;
            tracing::info!(folder = %folder.display(), "re-wrapped the archive key");
            Ok(())
        }
        Err(err) => {
            set_pending_rewrap(ctx, true)?;
            Err(err)
        }
    }
}

/// After a master rotation: re-wrap `key.blob` from the keychain copy under the new master, or
/// record the pending re-wrap when the folder cannot be reached. `key.blob` is the only part of
/// the archive a rotation touches; chunks are sealed under the archive key, which never changes.
pub(crate) async fn rewrap_after_rotation(
    ctx: &EngineContext,
    master: &MasterKey,
) -> Result<(), EngineError> {
    let settings = current_settings(ctx)?;
    if !settings.enabled {
        return Ok(());
    }
    let Some(folder) = settings.folder else {
        return Ok(());
    };
    let Some(archive) = read_archive_key(ctx).await? else {
        // The keychain copy is what a re-wrap reads; without it there is nothing to do here.
        tracing::warn!(
            "the archive key is not in the secret store, so key.blob was not re-wrapped"
        );
        return Ok(());
    };
    let local = LocalFolder::at(&folder);
    match write_key_blob(&local, master, &archive).await {
        Ok(()) => {
            set_pending_rewrap(ctx, false)?;
            Ok(())
        }
        Err(err) => {
            tracing::warn!(
                folder = %folder.display(),
                message = %err.message,
                "the archive folder is unreachable; the re-wrap is pending"
            );
            set_pending_rewrap(ctx, true)
        }
    }
}

/// Deletes this account's archive entries before its rows go. An unreachable folder is a warning,
/// never a failed logout: the orphaned entries are documented as undeletable by the app.
pub(crate) async fn purge_account(
    ctx: &EngineContext,
    account_id: &str,
) -> Result<(), EngineError> {
    let settings = current_settings(ctx)?;
    if !settings.enabled {
        return Ok(());
    }
    let Some(folder) = settings.folder else {
        return Ok(());
    };
    let Some(archive) = load_key(ctx, &folder).await else {
        tracing::warn!(
            account = %account_id,
            "cannot open the archive key, so this account's archived files were left in the folder"
        );
        return Ok(());
    };
    let local = LocalFolder::at(&folder);
    if !local.exists().await {
        tracing::warn!(
            folder = %folder.display(),
            account = %account_id,
            "the archive folder is unreachable; its entries for this account are orphaned"
        );
        return Ok(());
    }
    let addr_key = archive.addr_key(ARCHIVE_EPOCH);
    let ids = ctx
        .store
        .media_ids_for_account(account_id)
        .await
        .map_err(map_store)?;
    for media_id in ids {
        let (shard, hmac_id) = hmac_name(&addr_key, &media_id);
        let names = match local.list(&shard).await {
            Ok(names) => names,
            Err(err) => {
                tracing::warn!(shard = %shard, %err, "cannot list an archive shard");
                continue;
            }
        };
        for name in names {
            if chunk_seq(&name, &hmac_id).is_some() {
                let _ = local.remove(&format!("{shard}/{name}")).await;
            }
        }
    }
    Ok(())
}

/// Restores an archived entry into the cache on a cache miss, returning the served path.
///
/// Used only for full-file reads: the thumbnail fallback path never touches the archive, so a grid
/// tile never reassembles a multi-gigabyte file.
pub(crate) async fn restore_to_cache(
    ctx: &EngineContext,
    media_id: &str,
    mime: Option<&str>,
) -> Option<String> {
    let settings = current_settings(ctx).ok()?;
    if !settings.enabled {
        return None;
    }
    let folder = settings.folder?;
    let key = Arc::new(load_key(ctx, &folder).await?);
    let bytes = match read_entry(LocalFolder::at(&folder).root(), key, media_id.to_string()).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return None,
        Err(err) => {
            tracing::warn!(media_id = %media_id, message = %err.message, "archive read failed");
            return None;
        }
    };
    let media_dir = ctx.media_dir();
    let destination = media_dir.join(format!("{media_id}.{}", extension(mime)));
    let partial = media_dir.join(format!("{media_id}.{}.part", uuid::Uuid::new_v4()));
    let dest_write = destination.clone();
    let written = tokio::task::spawn_blocking(move || {
        if let Err(err) = std::fs::create_dir_all(&media_dir) {
            tracing::warn!(message = %err, "cannot create the media cache");
            return false;
        }
        if let Err(err) = std::fs::write(&partial, &bytes) {
            tracing::warn!(message = %err, "cannot write an archived file into the cache");
            let _ = std::fs::remove_file(&partial);
            return false;
        }
        if let Err(err) = std::fs::rename(&partial, &dest_write) {
            tracing::warn!(message = %err, "cannot store an archived file in the cache");
            let _ = std::fs::remove_file(&partial);
            return false;
        }
        crate::cache::touch(&dest_write);
        true
    })
    .await
    .unwrap_or(false);
    if !written {
        return None;
    }
    let path = destination.to_string_lossy().into_owned();
    if let Err(err) = ctx
        .store
        .set_media_local_path(
            media_id,
            Some(path.clone()),
            None,
            Some(crate::support::now_ms()),
        )
        .await
    {
        tracing::warn!(message = %err, "cannot record an archived cache entry");
    }
    if let Err(err) = crate::cache::enforce_cap(ctx).await {
        tracing::warn!(message = %err.message, "cannot enforce the media cache cap");
    }
    Some(path)
}

/// The cache extension for an archive read; the same names `get_media` writes.
fn extension(mime: Option<&str>) -> &'static str {
    crate::handlers::media::cache_extension(mime)
}

/// Marks a media id for the background writer. Never blocks and never fails a download.
#[derive(Clone, Default)]
pub struct ArchiveWriter {
    inner: Arc<WriterInner>,
}

#[derive(Default)]
struct WriterInner {
    sender: Mutex<Option<mpsc::UnboundedSender<String>>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Jobs handed to the worker, and jobs it has finished. A test waits for `pending() == 0`
    /// before asserting what the writer did, so "never archived" is not a race.
    queued: std::sync::atomic::AtomicU64,
    processed: std::sync::atomic::AtomicU64,
}

impl ArchiveWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts the background writer for the current settings, plus the backfill pass over the
    /// existing cache. Idempotent: an already-running writer is left alone.
    pub fn start(&self, ctx: &EngineContext) {
        let mut sender = self
            .inner
            .sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if sender.is_some() {
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let worker = ctx.clone();
        let task = tokio::spawn(async move { run(worker, rx).await });
        *sender = Some(tx);
        *self
            .inner
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(task);
    }

    /// Stops accepting new writes. The archive's files stay; a later enable starts a new pass.
    pub fn stop(&self) {
        self.inner
            .sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = self
            .inner
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }

    pub fn running(&self) -> bool {
        self.inner
            .sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Queues one media id for the writer. Returns whether a writer accepted it.
    pub fn queue(&self, media_id: &str) -> bool {
        let sender = self
            .inner
            .sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let accepted = sender
            .as_ref()
            .is_some_and(|sender| sender.send(media_id.to_string()).is_ok());
        if accepted {
            self.inner
                .queued
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        accepted
    }

    /// Jobs queued but not yet handled. Zero means the writer is idle on what it was given.
    pub fn pending(&self) -> u64 {
        self.inner
            .queued
            .load(std::sync::atomic::Ordering::SeqCst)
            .saturating_sub(
                self.inner
                    .processed
                    .load(std::sync::atomic::Ordering::SeqCst),
            )
    }

    fn mark_processed(&self) {
        self.inner
            .processed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Starts the writer when the archive is enabled on disk. Used by engine open and by the settings
/// handler, so a toggle takes effect without a restart.
pub(crate) fn start_if_enabled(ctx: &EngineContext) {
    let Ok(settings) = current_settings(ctx) else {
        return;
    };
    if settings.enabled && settings.folder.is_some() {
        ctx.archive.start(ctx);
    } else {
        ctx.archive.stop();
    }
}

/// The writer task: a backfill pass, then one pass per queued media id, with the pending re-wrap
/// retried in between.
async fn run(ctx: EngineContext, mut rx: mpsc::UnboundedReceiver<String>) {
    if let Err(err) = backfill(&ctx).await {
        tracing::warn!(message = %err.message, "the archive backfill pass failed");
    }
    let mut tick = tokio::time::interval(REWRAP_RETRY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let avatars = AvatarCache::default();
    // Which media are avatars changes as sync names chat and participant photos, so a job that
    // arrives after the writer went idle re-reads the set; jobs in one burst share it.
    let mut set: Option<Arc<HashSet<String>>> = None;
    loop {
        tokio::select! {
            job = rx.recv() => {
                let Some(media_id) = job else { break };
                match current_settings(&ctx) {
                    // Disabled between the queue push and this pass: the file stays cache-only.
                    Ok(settings) if !settings.enabled => {}
                    Ok(_) => match avatars.get(&ctx, set.is_none()).await {
                        Ok(avatars_now) => {
                            set = Some(avatars_now.clone());
                            if let Err(err) = archive_media(&ctx, &media_id, &avatars_now).await {
                                tracing::warn!(
                                    media_id = %media_id,
                                    message = %err.message,
                                    "cannot archive a download"
                                );
                            }
                        }
                        Err(err) => {
                            tracing::warn!(message = %err.message, "cannot read the avatar set")
                        }
                    },
                    Err(err) => {
                        tracing::warn!(message = %err.message, "cannot read the archive settings")
                    }
                }
                if rx.is_empty() {
                    set = None;
                }
                ctx.archive.mark_processed();
            }
            _ = tick.tick() => {
                let Ok(settings) = current_settings(&ctx) else { continue };
                if !settings.enabled {
                    continue;
                }
                let (Some(folder), Ok(file)) = (settings.folder, SettingsHandler::get_settings_file(&ctx)) else {
                    continue;
                };
                if pending_rewrap(&file)
                    && let Err(err) = rewrap_if_pending(&ctx, &folder).await
                {
                    tracing::debug!(message = %err.message, "the archive re-wrap is still pending");
                }
            }
        }
    }
}

/// The avatar set, recomputed at most once per [`AVATAR_TTL`] so a pass does not re-list every
/// chat for every file.
#[derive(Default)]
struct AvatarCache {
    at: Mutex<Option<(Instant, Arc<HashSet<String>>)>>,
}

impl AvatarCache {
    /// The set, recomputed when `refresh` is asked for or the TTL has passed.
    async fn get(
        &self,
        ctx: &EngineContext,
        refresh: bool,
    ) -> Result<Arc<HashSet<String>>, EngineError> {
        if !refresh {
            let cached = self.at.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, ids)) = cached.as_ref()
                && at.elapsed() < AVATAR_TTL
            {
                return Ok(ids.clone());
            }
        }
        let ids = Arc::new(avatar_media_ids(ctx).await?);
        *self.at.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((Instant::now(), ids.clone()));
        Ok(ids)
    }
}

/// One pass over the existing cache: every full-size file whose entry is not complete is written
/// to the archive. Runs at each writer start, so the first enable backfills and a restart heals an
/// interrupted write.
async fn backfill(ctx: &EngineContext) -> Result<(), EngineError> {
    let settings = current_settings(ctx)?;
    if !settings.enabled {
        return Ok(());
    }
    let Some(folder) = settings.folder else {
        return Ok(());
    };
    let archive = match read_archive_key(ctx).await? {
        Some(key) => key,
        None => {
            // First archive use on this device: create the keychain copy now, so the backfill can
            // write chunks under it.
            archive_key(ctx).await?
        }
    };
    let local = LocalFolder::at(&folder);
    if !local.exists().await {
        return Err(EngineError::internal_error(format!(
            "the archive folder {} is unreachable",
            folder.display()
        )));
    }
    let avatars = avatar_media_ids(ctx).await?;
    let mut written = 0u64;
    for row in ctx.store.cached_media().await.map_err(map_store)? {
        if row.local_path.is_none() || avatars.contains(&row.media_id) {
            continue;
        }
        if entry_present(local.root(), &archive, &row.media_id).await {
            continue;
        }
        match archive_media(ctx, &row.media_id, &avatars).await {
            Ok(()) => written += 1,
            Err(err) => {
                tracing::warn!(media_id = %row.media_id, message = %err.message, "backfill skipped a file");
            }
        }
    }
    if written > 0 {
        tracing::info!(files = written, "archive backfill pass finished");
    }
    Ok(())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use std::sync::Arc;

    use alloy_storage::InMemorySecretStore;
    use tempfile::TempDir;

    use super::*;
    use crate::factory::FakeConnectorFactory;

    /// A real context over a temp data directory, the same shape `EngineContext::open` builds.
    fn context(dir: &TempDir) -> EngineContext {
        let store = alloy_store::Store::open_in_memory([7; 32]).expect("in-memory store");
        EngineContext::with_store(
            store,
            dir.path().to_path_buf(),
            Arc::new(InMemorySecretStore::new()),
            Arc::new(FakeConnectorFactory::new()),
        )
    }

    fn master(seed: u8) -> MasterKey {
        MasterKey::from_bytes([seed; 32])
    }

    /// A folder that fails after `writes` successful writes, the way a full disk does mid-entry.
    struct FailingFolder {
        files: Mutex<BTreeMap<String, Vec<u8>>>,
        writes: AtomicUsize,
        fail_after: usize,
    }

    impl FailingFolder {
        fn new(fail_after: usize) -> Self {
            Self {
                files: Mutex::new(BTreeMap::new()),
                writes: AtomicUsize::new(0),
                fail_after,
            }
        }

        fn files(&self) -> Vec<String> {
            self.files
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .keys()
                .cloned()
                .collect()
        }
    }

    #[async_trait]
    impl ArchiveFolder for FailingFolder {
        async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), ArchiveFolderError> {
            if self.writes.fetch_add(1, Ordering::SeqCst) >= self.fail_after {
                return Err(ArchiveFolderError::Failed("the disk is full".to_string()));
            }
            self.files
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name.to_string(), bytes.to_vec());
            Ok(())
        }

        async fn list(&self, directory: &str) -> Result<Vec<String>, ArchiveFolderError> {
            let prefix = format!("{directory}/");
            Ok(self
                .files()
                .into_iter()
                .filter_map(|name| name.strip_prefix(&prefix).map(str::to_string))
                .collect())
        }

        async fn remove(&self, name: &str) -> Result<(), ArchiveFolderError> {
            self.files
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(name);
            Ok(())
        }

        async fn exists(&self) -> bool {
            true
        }
    }

    async fn write_media(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).expect("write a media file");
        path
    }

    #[tokio::test]
    async fn the_archive_key_is_created_once_and_kept_in_the_secret_store() {
        let dir = TempDir::new().expect("temp dir");
        let ctx = context(&dir);
        assert!(
            !crate::handlers::sync::has_archive_key(&ctx)
                .await
                .expect("read"),
            "first archive use has not happened yet"
        );
        let first = archive_key(&ctx).await.expect("create");
        assert!(
            crate::handlers::sync::has_archive_key(&ctx)
                .await
                .expect("read"),
            "the key is stored on first use"
        );
        let second = archive_key(&ctx).await.expect("read again");
        assert_eq!(
            first.expose_secret(),
            second.expose_secret(),
            "a second call returns the stored key, never a new one"
        );
        let stored = ctx
            .secrets
            .get_secret("alloy.archive.key.v1")
            .await
            .expect("the secret is under the approved name");
        assert!(!stored.is_empty());
    }

    #[tokio::test]
    async fn an_entry_round_trips_through_the_folder() {
        let dir = TempDir::new().expect("temp dir");
        let key = master(1);
        let local = LocalFolder::at(dir.path());
        let path = write_media(&dir, "file.bin", b"hello archive").await;
        write_file(&local, &key, "media-1", &path)
            .await
            .expect("write the entry");
        let read = read_entry(local.root(), Arc::new(master(1)), "media-1".to_string())
            .await
            .expect("read")
            .expect("the entry exists");
        assert_eq!(read.as_slice(), b"hello archive");
    }

    #[tokio::test]
    async fn an_entry_larger_than_one_chunk_round_trips() {
        let dir = TempDir::new().expect("temp dir");
        let key = master(2);
        let local = LocalFolder::at(dir.path());
        let bytes = vec![7u8; CHUNK_PAYLOAD_LEN + 1234];
        let path = write_media(&dir, "big.bin", &bytes).await;
        write_file(&local, &key, "media-big", &path)
            .await
            .expect("write the entry");
        let read = read_entry(local.root(), Arc::new(master(2)), "media-big".to_string())
            .await
            .expect("read")
            .expect("the entry exists");
        assert_eq!(read.len(), bytes.len());
        assert_eq!(read.as_slice(), bytes.as_slice());
    }

    #[tokio::test]
    async fn a_missing_manifest_reads_as_absent() {
        let dir = TempDir::new().expect("temp dir");
        let key = master(3);
        let local = LocalFolder::at(dir.path());
        let path = write_media(&dir, "file.bin", &vec![9u8; CHUNK_PAYLOAD_LEN + 10]).await;
        write_file(&local, &key, "media-trunc", &path)
            .await
            .expect("write the entry");

        // Kill the terminal manifest chunk, exactly what a crash before the last write leaves.
        let (shard, hmac_id) = hmac_name(&key.addr_key(ARCHIVE_EPOCH), "media-trunc");
        let manifest = local.root().join(&shard).join(chunk_name(&hmac_id, 2));
        std::fs::remove_file(&manifest).expect("delete the manifest");
        let read = read_entry(local.root(), Arc::new(master(3)), "media-trunc".to_string())
            .await
            .expect("read");
        assert!(
            read.is_none(),
            "an entry without its manifest reads as absent, never as a partial file"
        );
        assert!(
            !entry_present(local.root(), &key, "media-trunc").await,
            "and the backfill pass re-queues it"
        );
    }

    #[tokio::test]
    async fn a_truncated_chunk_is_never_served() {
        let dir = TempDir::new().expect("temp dir");
        let key = master(4);
        let local = LocalFolder::at(dir.path());
        let path = write_media(&dir, "file.bin", b"the original bytes").await;
        write_file(&local, &key, "media-corrupt", &path)
            .await
            .expect("write the entry");

        let (shard, hmac_id) = hmac_name(&key.addr_key(ARCHIVE_EPOCH), "media-corrupt");
        let chunk = local.root().join(&shard).join(chunk_name(&hmac_id, 0));
        let mut bytes = std::fs::read(&chunk).expect("read the chunk");
        let last = bytes.len() - 10;
        bytes.truncate(last);
        std::fs::write(&chunk, &bytes).expect("truncate the chunk");

        let read = read_entry(
            local.root(),
            Arc::new(master(4)),
            "media-corrupt".to_string(),
        )
        .await
        .expect("read");
        assert!(read.is_none(), "a truncated chunk is not served");
    }

    #[tokio::test]
    async fn a_failure_mid_write_leaves_the_entry_absent() {
        let dir = TempDir::new().expect("temp dir");
        let folder = FailingFolder::new(1);
        let key = master(5);
        let path = write_media(&dir, "file.bin", &vec![1u8; CHUNK_PAYLOAD_LEN + 1]).await;
        let failure = write_file(&folder, &key, "media-fail", &path).await;
        assert!(failure.is_err(), "the write reports the failure");
        // Whatever landed, there is no manifest describing it.
        let (shard, hmac_id) = hmac_name(&key.addr_key(ARCHIVE_EPOCH), "media-fail");
        assert!(
            !folder
                .files()
                .iter()
                .any(|name| name == &format!("{shard}/{}", chunk_name(&hmac_id, 2))),
            "the manifest is never written when a data chunk failed"
        );
    }

    #[tokio::test]
    async fn the_folder_holds_only_hmac_names() {
        let dir = TempDir::new().expect("temp dir");
        let key = master(6);
        let local = LocalFolder::at(dir.path());
        let archive = master(7);
        write_key_blob(&local, &key, &archive)
            .await
            .expect("key.blob");
        let path = write_media(&dir, "file.bin", b"secret bytes").await;
        write_file(&local, &archive, "tg:plaintext-media-id", &path)
            .await
            .expect("write the entry");

        let mut names = vec!["key.blob".to_string()];
        for entry in std::fs::read_dir(local.root()).expect("list the root") {
            let entry = entry.expect("entry");
            if entry.file_type().expect("type").is_dir() {
                let shard = entry.file_name().to_string_lossy().into_owned();
                assert_eq!(shard.len(), 2, "the shard is a two-character prefix");
                for file in std::fs::read_dir(entry.path()).expect("list the shard") {
                    names.push(
                        file.expect("file")
                            .file_name()
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        assert_eq!(names[0], "key.blob");
        for name in &names[1..] {
            let (hmac_id, seq) = name.split_once('.').expect("hmac.seq.blob");
            assert_eq!(hmac_id.len(), 64, "names are 64 hex characters: {name}");
            assert!(hmac_id.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(
                seq.strip_suffix(".blob")
                    .is_some_and(|seq| seq.parse::<u64>().is_ok())
            );
            assert!(
                !name.contains("plaintext") && !name.contains("tg:"),
                "no plaintext media id appears in the folder: {name}"
            );
        }
    }

    #[tokio::test]
    async fn key_blob_is_wrapped_under_the_master() {
        let dir = TempDir::new().expect("temp dir");
        let local = LocalFolder::at(dir.path());
        write_key_blob(&local, &master(8), &master(9))
            .await
            .expect("write key.blob");
        let opened = open_key_blob(local.root(), &master(8))
            .await
            .expect("opens");
        assert_eq!(opened.expose_secret(), master(9).expose_secret());
        assert!(
            open_key_blob(local.root(), &master(10)).await.is_none(),
            "another master cannot open the wrap"
        );
    }

    #[tokio::test]
    async fn a_rotation_re_wraps_key_blob_and_chunks_still_open() {
        let dir = TempDir::new().expect("temp dir");
        let folder = TempDir::new().expect("archive folder");
        let ctx = context(&dir);
        let archive = archive_key(&ctx).await.expect("archive key");
        let local = LocalFolder::at(folder.path());
        write_key_blob(&local, &master(11), &archive)
            .await
            .expect("old wrap");
        let path = write_media(&dir, "file.bin", b"unchanged chunks").await;
        write_file(&local, &archive, "media-rotate", &path)
            .await
            .expect("write the entry");

        std::fs::write(
            ctx.data_dir.join("settings.json"),
            serde_json::to_string(&json!({
                "archive": { "enabled": true, "folder": folder.path() },
            }))
            .expect("settings"),
        )
        .expect("write settings");

        rewrap_after_rotation(&ctx, &master(12))
            .await
            .expect("re-wrap");
        let opened = open_key_blob(local.root(), &master(12))
            .await
            .expect("key.blob opens under the new master");
        assert_eq!(opened.expose_secret(), archive.expose_secret());
        let read = read_entry(
            local.root(),
            Arc::new(archive_key(&ctx).await.expect("key")),
            "media-rotate".to_string(),
        )
        .await
        .expect("read");
        assert_eq!(
            read.expect("the entry is still readable").as_slice(),
            b"unchanged chunks",
            "chunks are sealed under the archive key, so a rotation does not touch them"
        );
    }

    #[tokio::test]
    async fn an_unreachable_folder_records_the_pending_re_wrap() {
        let dir = TempDir::new().expect("temp dir");
        let ctx = context(&dir);
        let archive = archive_key(&ctx).await.expect("archive key");
        // The entry was written before the folder went away; the keychain copy must keep it
        // readable on this device.
        let folder = TempDir::new().expect("archive folder");
        let local = LocalFolder::at(folder.path());
        write_key_blob(&local, &master(15), &archive)
            .await
            .expect("the original wrap");
        let path = write_media(&dir, "file.bin", b"readable on this device").await;
        write_file(&local, &archive, "media-offline", &path)
            .await
            .expect("write the entry");

        // A file where the folder path is makes every write fail: `create_dir_all` cannot replace
        // it, which is what a vanished or unmounted volume looks like to the writer.
        let missing = folder.path().join("gone");
        std::fs::write(&missing, b"not a folder").expect("plant a file");
        std::fs::write(
            ctx.data_dir.join("settings.json"),
            serde_json::to_string(&json!({
                "archive": { "enabled": true, "folder": missing },
            }))
            .expect("settings"),
        )
        .expect("write settings");

        rewrap_after_rotation(&ctx, &master(13))
            .await
            .expect("the revocation itself is unaffected");
        let settings = SettingsHandler::get_settings_file(&ctx).expect("settings");
        assert!(
            pending_rewrap(&settings),
            "the writer must land the re-wrap when the folder returns"
        );

        // Review Focus 3: a revocation whose re-wrap failed still leaves the archive readable on
        // the device that holds the keychain copy.
        let key = Arc::new(
            load_key(&ctx, folder.path())
                .await
                .expect("the keychain copy"),
        );
        let read = read_entry(local.root(), key, "media-offline".to_string())
            .await
            .expect("read");
        assert_eq!(
            read.expect("the entry still opens").as_slice(),
            b"readable on this device"
        );
    }

    #[tokio::test]
    async fn a_pending_re_wrap_lands_before_the_next_write() {
        let dir = TempDir::new().expect("temp dir");
        let folder = TempDir::new().expect("archive folder");
        let ctx = context(&dir);
        let archive = archive_key(&ctx).await.expect("archive key");
        set_pending_rewrap(&ctx, true).expect("flag");
        let local = LocalFolder::at(folder.path());
        std::fs::create_dir_all(local.root()).expect("archive root");

        rewrap_if_pending(&ctx, folder.path())
            .await
            .expect("re-wrap");
        let settings = SettingsHandler::get_settings_file(&ctx).expect("settings");
        assert!(
            !pending_rewrap(&settings),
            "a landed re-wrap clears the flag"
        );
        let opened = open_key_blob(
            local.root(),
            &crate::handlers::sync::master_key(&ctx)
                .await
                .expect("master"),
        )
        .await
        .expect("key.blob opens under the current master");
        assert_eq!(opened.expose_secret(), archive.expose_secret());
    }

    /// Enables the archive on `folder` and leaves `settings.json` otherwise empty.
    fn enable_archive(ctx: &EngineContext, folder: &Path) {
        // A real enable creates `<folder>/alloy` before the first write (`validate_enable`), so
        // without this the folder is unreachable and a "nothing was written" assert would pass
        // against a directory that does not exist.
        std::fs::create_dir_all(folder.join(ARCHIVE_DIR)).expect("archive root");
        SettingsHandler::write_settings_file(
            ctx,
            json!({
                "archive": { "enabled": true, "folder": folder.to_string_lossy() },
                "archive_state": { "pending_rewrap": false },
            }),
        )
        .expect("write settings");
    }

    /// Inserts an account and a media row whose cache file holds `bytes`; returns both ids.
    async fn cached_media(ctx: &EngineContext, dir: &TempDir, bytes: &[u8]) -> (String, String) {
        // `media.account_id` is a foreign key, so the row needs a real account behind it.
        let account = ctx
            .store
            .insert_account(alloy_store::NewAccount {
                account_id: None,
                network: alloy_store::Network::Telegram,
                remote_user_id: None,
                display_name: None,
                state: alloy_store::AccountState::Active,
            })
            .await
            .expect("insert account");
        let id = ctx
            .store
            .insert_media(alloy_store::NewMedia {
                catalogue_sticker_id: None,
                account_id: account.account_id.clone(),
                remote_ref: format!("tg:{}", bytes.len()),
                mime: Some("application/octet-stream".to_string()),
                size_bytes: Some(bytes.len() as i64),
                width: None,
                height: None,
                duration_ms: None,
                file_name: None,
                thumbnail_ref: None,
                thumbnail_mime: None,
            })
            .await
            .expect("insert media");
        let path = dir.path().join(format!("{id}.bin"));
        std::fs::write(&path, bytes).expect("write the cache file");
        ctx.store
            .set_media_local_path(
                &id,
                Some(path.to_string_lossy().into_owned()),
                None,
                Some(1),
            )
            .await
            .expect("point the row at the file");
        (account.account_id, id)
    }

    /// The writer must land a pending re-wrap before the first write, so a device holding only
    /// `key.blob` can open what that write produced. This calls `archive_media`, the one path both
    /// the queue and the backfill go through, so the wiring is what is exercised.
    #[tokio::test]
    async fn the_first_write_after_a_rotation_re_wraps_before_writing() {
        let dir = TempDir::new().expect("temp dir");
        let folder = TempDir::new().expect("archive folder");
        let ctx = context(&dir);
        let archive = archive_key(&ctx).await.expect("archive key");
        let local = LocalFolder::at(folder.path());
        std::fs::create_dir_all(local.root()).expect("archive root");
        // A revocation rotated the master and left the old wrap behind: only the keychain copy can
        // open the archive until the writer lands the new one.
        write_key_blob(&local, &master(31), &archive)
            .await
            .expect("the stale wrap");
        enable_archive(&ctx, folder.path());
        set_pending_rewrap(&ctx, true).expect("flag");
        let (_account, id) = cached_media(&ctx, &dir, b"written after the rotation").await;

        archive_media(&ctx, &id, &HashSet::new())
            .await
            .expect("archive");

        let current = crate::handlers::sync::master_key(&ctx)
            .await
            .expect("current master");
        let opened = open_key_blob(local.root(), &current)
            .await
            .expect("a device holding only key.blob must open it after the first write");
        assert_eq!(opened.expose_secret(), archive.expose_secret());
        assert!(
            !pending_rewrap(&SettingsHandler::get_settings_file(&ctx).expect("settings")),
            "the landed re-wrap clears the flag"
        );
        let read = read_entry(local.root(), Arc::new(opened), id)
            .await
            .expect("read");
        assert_eq!(
            read.expect("the entry reads under the re-wrapped key")
                .as_slice(),
            b"written after the rotation"
        );
    }

    /// A stale avatar snapshot must not archive an avatar. This is the first-sync race: the set was
    /// scanned before the chat named the id, and `archive_media` has to re-verify at the boundary.
    #[tokio::test]
    async fn a_stale_avatar_set_does_not_archive_an_avatar() {
        let dir = TempDir::new().expect("temp dir");
        let folder = TempDir::new().expect("archive folder");
        let ctx = context(&dir);
        enable_archive(&ctx, folder.path());
        let (account, id) = cached_media(&ctx, &dir, b"a profile picture").await;
        ctx.store
            .upsert_chat(alloy_store::ChatUpsert {
                stickers_as_photos: false,
                account_id: account,
                remote_chat_id: "tg:chat-1".to_string(),
                kind: alloy_store::ChatKind::Direct,
                title: None,
                avatar_media_id: Some(id.clone()),
                last_message_id: None,
                last_activity_at: None,
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("name the avatar");

        // The empty set is what the backfill captured before that upsert.
        archive_media(&ctx, &id, &HashSet::new())
            .await
            .expect("archive");

        assert_eq!(
            std::fs::read_dir(LocalFolder::at(folder.path()).root())
                .expect("the archive root exists")
                .count(),
            0,
            "an avatar is never written, even from a stale set"
        );
    }

    /// The boundary query covers participants, not just chats: `actor.rs` upserts a participant
    /// avatar for every member whose photo changed, so a member photo named after the set snapshot
    /// must not be archived either.
    #[tokio::test]
    async fn a_participant_avatar_is_not_archived_from_a_stale_set() {
        let dir = TempDir::new().expect("temp dir");
        let folder = TempDir::new().expect("archive folder");
        let ctx = context(&dir);
        enable_archive(&ctx, folder.path());
        let (account, id) = cached_media(&ctx, &dir, b"a member photo").await;
        let chat_id = ctx
            .store
            .upsert_chat(alloy_store::ChatUpsert {
                stickers_as_photos: false,
                account_id: account,
                remote_chat_id: "tg:chat-2".to_string(),
                kind: alloy_store::ChatKind::Direct,
                title: None,
                avatar_media_id: None,
                last_message_id: None,
                last_activity_at: None,
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("chat");
        ctx.store
            .upsert_participant(&chat_id, "user-1", None, None, Some(id.clone()), None)
            .await
            .expect("name the participant avatar");

        archive_media(&ctx, &id, &HashSet::new())
            .await
            .expect("archive");

        assert_eq!(
            std::fs::read_dir(LocalFolder::at(folder.path()).root())
                .expect("the archive root exists")
                .count(),
            0,
            "a participant avatar is never written, even from a stale set"
        );
    }

    /// A media id whose cache file shrank must still read: the reader takes the highest listed
    /// sequence as the manifest, so chunks above the new count have to go.
    #[tokio::test]
    async fn re_archiving_a_smaller_file_keeps_the_entry_readable() {
        let dir = TempDir::new().expect("temp dir");
        let folder = TempDir::new().expect("archive folder");
        let local = LocalFolder::at(folder.path());
        let key = Arc::new(master(41));
        // Longer than one chunk, then shorter than one: the second write leaves a stale tail.
        let long = vec![7_u8; CHUNK_PAYLOAD_LEN + 1_000];
        let path = write_media(&dir, "grows.bin", &long).await;
        write_file(&local, &key, "media-shrink", &path)
            .await
            .expect("the first write");
        let path = write_media(&dir, "shrinks.bin", b"short").await;
        write_file(&local, &key, "media-shrink", &path)
            .await
            .expect("the second write");

        let read = read_entry(local.root(), key, "media-shrink".to_string())
            .await
            .expect("read");
        assert_eq!(
            read.expect("a re-archived smaller file must read")
                .as_slice(),
            b"short"
        );
    }

    #[tokio::test]
    async fn revocation_does_no_archive_work_when_the_archive_is_off() {
        let dir = TempDir::new().expect("temp dir");
        let ctx = context(&dir);
        let _ = archive_key(&ctx).await.expect("archive key");
        rewrap_after_rotation(&ctx, &master(14))
            .await
            .expect("no work, no failure");
        let settings = SettingsHandler::get_settings_file(&ctx).expect("settings");
        assert!(
            !pending_rewrap(&settings),
            "an archive that was never enabled records no pending re-wrap"
        );
        assert!(
            settings.get("archive_state").is_none(),
            "and writes no archive state at all"
        );
    }

    #[tokio::test]
    async fn enabling_rejects_a_folder_that_cannot_hold_the_archive() {
        let dir = TempDir::new().expect("temp dir");
        let missing = dir.path().join("does-not-exist");
        let error = validate_enable(&json!({
            "enabled": true,
            "folder": missing,
        }))
        .expect_err("a missing folder is rejected");
        assert_eq!(error.code, "invalid_argument");
        assert!(
            error.message.contains("does not exist"),
            "{}",
            error.message
        );

        let okay = TempDir::new().expect("folder");
        validate_enable(&json!({ "enabled": true, "folder": okay.path() }))
            .expect("a writable folder is accepted");
        assert!(
            okay.path().join(ARCHIVE_DIR).is_dir(),
            "the archive root is created on enable"
        );
    }

    #[tokio::test]
    async fn the_archive_settings_come_from_the_user_object_only() {
        let raw = json!({
            "archive": { "enabled": true, "folder": "/tmp/archive" },
            "archive_state": { "pending_rewrap": true },
        });
        let parsed = crate::archive::settings(&raw);
        assert!(parsed.enabled);
        assert_eq!(parsed.folder.as_deref(), Some(Path::new("/tmp/archive")));
        assert!(pending_rewrap(&raw));
        assert!(!pending_rewrap(&json!({ "archive": { "enabled": true } })));
    }

    #[tokio::test]
    async fn the_avatar_set_includes_participants_and_chats() {
        let dir = TempDir::new().expect("temp dir");
        let ctx = context(&dir);
        let store = &ctx.store;
        let account = store
            .insert_account(alloy_store::NewAccount {
                account_id: None,
                network: alloy_store::Network::Telegram,
                remote_user_id: Some("remote".to_string()),
                display_name: None,
                state: alloy_store::AccountState::Active,
            })
            .await
            .expect("account");
        let chat_id = store
            .upsert_chat(alloy_store::ChatUpsert {
                stickers_as_photos: false,
                account_id: account.account_id.clone(),
                remote_chat_id: "chat".to_string(),
                kind: alloy_store::ChatKind::Direct,
                title: None,
                avatar_media_id: Some("chat-avatar".to_string()),
                last_message_id: None,
                last_activity_at: None,
                parent_remote_chat_id: None,
                is_forum: false,
            })
            .await
            .expect("chat");
        store
            .upsert_participant(
                &chat_id,
                "user",
                None,
                None,
                Some("user-avatar".to_string()),
                None,
            )
            .await
            .expect("participant");

        let ids = avatar_media_ids(&ctx).await.expect("avatar set");
        assert!(ids.contains("chat-avatar"));
        assert!(ids.contains("user-avatar"));
        assert!(!ids.contains("message-attachment"));
    }

    #[test]
    fn write_file_keeps_single_worker_runtime_responsive() {
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("single-worker runtime");

        rt.block_on(async {
            let dir = TempDir::new().expect("temp dir");
            let folder = LocalFolder::at(dir.path());
            let key = master(42);
            // Multi-chunk file so read_full + SHA-256 + ChaCha20Poly1305 run across multiple chunks.
            let payload = vec![0x5Au8; CHUNK_PAYLOAD_LEN * 2 + 17];
            let source = dir.path().join("video.bin");
            std::fs::write(&source, &payload).expect("write source");

            let done = Arc::new(AtomicBool::new(false));
            let ticks = Arc::new(AtomicUsize::new(0));
            let done_probe = done.clone();
            let ticks_probe = ticks.clone();
            let probe = tokio::spawn(async move {
                let mut max_delay = Duration::ZERO;
                let interval = Duration::from_millis(2);
                while !done_probe.load(Ordering::Relaxed) {
                    let start = Instant::now();
                    tokio::time::sleep(interval).await;
                    let delay = start.elapsed().saturating_sub(interval);
                    if delay > max_delay {
                        max_delay = delay;
                    }
                    ticks_probe.fetch_add(1, Ordering::Relaxed);
                }
                max_delay
            });

            tokio::time::sleep(Duration::from_millis(6)).await;
            let write_task = tokio::spawn(async move {
                write_file(&folder, &key, "media-responsive", &source)
                    .await
                    .expect("write_file");
                assert!(entry_present(folder.root(), &key, "media-responsive").await);
            });
            write_task.await.expect("write task");
            done.store(true, Ordering::Relaxed);
            let max_delay = probe.await.expect("probe task");
            assert!(
                ticks.load(Ordering::Relaxed) >= 2,
                "concurrent timer must keep ticking during archive write_file"
            );
            assert!(
                max_delay < Duration::from_millis(200),
                "single-worker timer stalled for {max_delay:?} during archive write_file"
            );
        });
    }
}
