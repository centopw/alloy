//! Bounded media cache: the size cap and its least-recently-used eviction.
//!
//! Scope is the top-level files of `<data dir>/media/` only: `media/voice/` holds the user's own
//! outgoing voice notes and `media/backgrounds/` their chat backgrounds, and neither is cache.
//! Recency is the file's mtime, refreshed by [`touch`] on every cache hit; eviction deletes the
//! oldest file together with the row columns that name it, so a cache miss always means "fetch
//! again", never a broken reference.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "testing")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use tokio::sync::watch;

use crate::context::EngineContext;
use crate::error::{EngineError, map_store};
use crate::handlers::settings::SettingsHandler;

/// Owner-confirmed default, shared by every account: 5 GiB.
pub const DEFAULT_CAP_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Single-flight coordinator for [`enforce_cap`].
///
/// Overlapping callers (concurrent downloads, thumbnails, archive restores) coalesce into one
/// active directory scan with at most one follow-up pass per wave, so a burst of downloads never
/// launches redundant parallel `read_dir` scans while still guaranteeing `cap_bytes` is enforced
/// for every file written before a caller entered.
#[derive(Clone)]
pub(crate) struct CacheEvictor {
    state: Arc<Mutex<EvictionState>>,
    done_tx: Arc<watch::Sender<u64>>,
    #[cfg(feature = "testing")]
    passes: Arc<AtomicU64>,
}

#[derive(Default)]
struct EvictionState {
    running: bool,
    rerun_requested: bool,
    generation: u64,
}

struct LeaderGuard {
    state: Arc<Mutex<EvictionState>>,
    done_tx: Arc<watch::Sender<u64>>,
    active: bool,
}

impl Drop for LeaderGuard {
    fn drop(&mut self) {
        if self.active {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.running = false;
            state.rerun_requested = false;
            let generation = state.generation;
            let _ = self.done_tx.send(generation);
        }
    }
}

impl Default for CacheEvictor {
    fn default() -> Self {
        Self::new()
    }
}

impl CacheEvictor {
    pub(crate) fn new() -> Self {
        let (done_tx, _rx) = watch::channel(0u64);
        Self {
            state: Arc::new(Mutex::new(EvictionState::default())),
            done_tx: Arc::new(done_tx),
            #[cfg(feature = "testing")]
            passes: Arc::new(AtomicU64::new(0)),
        }
    }

    #[cfg(feature = "testing")]
    pub(crate) fn passes(&self) -> u64 {
        self.passes.load(Ordering::SeqCst)
    }

    async fn enforce(&self, ctx: &EngineContext) -> Result<u64, EngineError> {
        let waiter = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if !state.running {
                state.running = true;
                state.rerun_requested = false;
                None
            } else {
                state.rerun_requested = true;
                // The in-flight pass completes `generation + 1`; the follow-up pass that observes
                // our files completes `generation + 2`.
                let target = state.generation.saturating_add(2);
                Some((self.done_tx.subscribe(), target))
            }
        };

        if let Some((mut rx, target)) = waiter {
            while *rx.borrow_and_update() < target {
                if rx.changed().await.is_err() {
                    break;
                }
                let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if !state.running && state.generation < target {
                    break;
                }
            }
            return Ok(0);
        }

        let mut guard = LeaderGuard {
            state: self.state.clone(),
            done_tx: self.done_tx.clone(),
            active: true,
        };
        let mut total_removed = 0u64;
        loop {
            #[cfg(feature = "testing")]
            self.passes.fetch_add(1, Ordering::SeqCst);

            let result = enforce_cap_once(ctx).await;
            match result {
                Ok(removed) => {
                    total_removed = total_removed.saturating_add(removed);
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    state.generation = state.generation.saturating_add(1);
                    let generation = state.generation;
                    if state.rerun_requested {
                        state.rerun_requested = false;
                        let _ = self.done_tx.send(generation);
                        continue;
                    }
                    state.running = false;
                    guard.active = false;
                    let _ = self.done_tx.send(generation);
                    return Ok(total_removed);
                }
                Err(err) => {
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    state.running = false;
                    state.rerun_requested = false;
                    guard.active = false;
                    let _ = self.done_tx.send(state.generation);
                    return Err(err);
                }
            }
        }
    }
}

/// Number of `enforce_cap` directory scan passes executed on `ctx` (for coalescing tests).
#[cfg(feature = "testing")]
pub fn eviction_passes(ctx: &EngineContext) -> u64 {
    ctx.cache_eviction.passes()
}

/// The cap as `settings.json` holds it (`media_cache.cap_bytes`).
pub fn cap_bytes(settings: &serde_json::Value) -> u64 {
    settings
        .get("media_cache")
        .and_then(|cache| cache.get("cap_bytes"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(DEFAULT_CAP_BYTES)
}

/// Marks a cached file as just used, which moves it to the back of the eviction order.
/// Best-effort: a file that cannot be touched still serves, it just keeps its old mtime.
pub fn touch(path: &Path) {
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .or_else(|_| std::fs::File::open(path));
    let Ok(file) = opened else {
        return;
    };
    let _ = file.set_modified(SystemTime::now());
}

/// Deletes the oldest files until the cache fits [`cap_bytes`]. Returns how many files were
/// removed. A file a row names is deleted together with that row's columns; an unreferenced file
/// is deleted on its own.
///
/// Concurrent callers coalesce on `ctx` into one active scan with at most one follow-up pass.
pub async fn enforce_cap(ctx: &EngineContext) -> Result<u64, EngineError> {
    ctx.cache_eviction.enforce(ctx).await
}

/// Executes one eviction pass: filesystem scanning, metadata stats, sorting, and file removal run
/// on a blocking thread, followed by asynchronous database column clears.
async fn enforce_cap_once(ctx: &EngineContext) -> Result<u64, EngineError> {
    let blocking_ctx = ctx.clone();
    let evicted = tokio::task::spawn_blocking(move || -> Result<Vec<PathBuf>, EngineError> {
        let cap = cap_bytes(&SettingsHandler::get_settings_file(&blocking_ctx)?);
        let media_dir = blocking_ctx.media_dir();
        let Ok(entries) = std::fs::read_dir(&media_dir) else {
            return Ok(Vec::new());
        };

        let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total = 0u64;
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_file() {
                continue;
            }
            // A `.part` file belongs to a download in flight, not to the cache.
            if entry.file_name().to_string_lossy().ends_with(".part") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            total += metadata.len();
            files.push((
                entry.path(),
                metadata.len(),
                metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            ));
        }
        if total <= cap {
            return Ok(Vec::new());
        }

        files.sort_by_key(|file| file.2);
        let mut evicted = Vec::new();
        for (path, len, _) in files {
            if total <= cap {
                break;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %err,
                        "cannot evict a cached media file"
                    );
                    continue;
                }
            }
            total = total.saturating_sub(len);
            evicted.push(path);
        }
        Ok(evicted)
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("cache eviction task failed: {err}")))??;

    if evicted.is_empty() {
        return Ok(0);
    }

    let rows = ctx.store.cached_media().await.map_err(map_store)?;
    // Which row each cached path belongs to, and which column family clearing it means.
    let mut owners: HashMap<PathBuf, (&str, bool)> = HashMap::new();
    for row in &rows {
        if let Some(path) = &row.local_path {
            owners.insert(PathBuf::from(path), (&row.media_id, false));
        }
        if let Some(path) = &row.thumbnail_path {
            owners.insert(PathBuf::from(path), (&row.media_id, true));
        }
    }

    let removed = evicted.len() as u64;
    for path in evicted {
        if let Some((media_id, thumbnail)) = owners.remove(&path) {
            clear_columns(ctx, media_id, thumbnail).await;
        }
    }
    Ok(removed)
}

/// Forgets the cache columns of one row after its file was deleted. `thumbnail` selects the
/// thumbnail columns only; anything else clears the full file's `local_path`/`sha256`/`fetched_at`
/// together, because they describe one file.
pub(crate) async fn clear_columns(ctx: &EngineContext, media_id: &str, thumbnail: bool) {
    let cleared = if thumbnail {
        ctx.store
            .set_media_thumbnail_path(media_id, None, None)
            .await
    } else {
        ctx.store
            .set_media_local_path(media_id, None, None, None)
            .await
    };
    if let Err(err) = cleared {
        // The file is gone either way; a row still naming it is repaired on the next sweep.
        tracing::warn!(
            media_id,
            error = %err,
            "cannot clear a media row for an evicted file"
        );
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn the_default_cap_is_five_gibibytes() {
        assert_eq!(cap_bytes(&serde_json::json!({})), 5 * 1024 * 1024 * 1024);
        assert_eq!(
            cap_bytes(&serde_json::json!({ "media_cache": { "cap_bytes": 1024 } })),
            1024,
            "the setting wins over the default"
        );
    }
}
