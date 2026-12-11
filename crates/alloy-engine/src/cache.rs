//! Bounded media cache: the size cap and its least-recently-used eviction.
//!
//! Scope is the top-level files of `<data dir>/media/` only: `media/voice/` holds the user's own
//! outgoing voice notes and `media/backgrounds/` their chat backgrounds, and neither is cache.
//! Recency is the file's mtime, refreshed by [`touch`] on every cache hit; eviction deletes the
//! oldest file together with the row columns that name it, so a cache miss always means "fetch
//! again", never a broken reference.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::context::EngineContext;
use crate::error::{EngineError, map_store};
use crate::handlers::settings::SettingsHandler;

/// Owner-confirmed default, shared by every account: 5 GiB.
pub const DEFAULT_CAP_BYTES: u64 = 5 * 1024 * 1024 * 1024;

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
pub async fn enforce_cap(ctx: &EngineContext) -> Result<u64, EngineError> {
    let cap = cap_bytes(&SettingsHandler::get_settings_file(ctx)?);
    let media_dir = ctx.media_dir();
    let Ok(entries) = std::fs::read_dir(&media_dir) else {
        return Ok(0);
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

    files.sort_by_key(|file| file.2);
    let mut removed = 0u64;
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
        removed += 1;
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
