//! Startup sweep of the media cache directory.
//!
//! A process killed mid-download leaves `<media_id>.<uuid>.part`; a file the user's store no
//! longer names is litter too. The sweep removes both and clears rows whose file disappeared, so
//! every row that names a file names one that exists. It never recurses (`media/voice/` and
//! `media/backgrounds/` are not cache) and never deletes a path a row still names.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::context::EngineContext;
use crate::error::{EngineError, map_store};

/// What one sweep did. Logged by the caller and asserted by the tests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SweepReport {
    pub partials_removed: u64,
    pub orphans_removed: u64,
    pub rows_cleared: u64,
}

pub async fn sweep(ctx: &EngineContext) -> Result<SweepReport, EngineError> {
    let media_dir = ctx.media_dir();
    let rows = ctx.store.cached_media().await.map_err(map_store)?;

    let (mut report, stale_rows) = tokio::task::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir(&media_dir) else {
            return (SweepReport::default(), Vec::new());
        };

        let mut referenced: HashSet<PathBuf> = HashSet::new();
        for row in &rows {
            if let Some(path) = &row.local_path {
                referenced.insert(PathBuf::from(path));
            }
            if let Some(path) = &row.thumbnail_path {
                referenced.insert(PathBuf::from(path));
            }
        }

        let mut report = SweepReport::default();
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Never recurse: a subdirectory is not cache.
            if !file_type.is_file() {
                continue;
            }
            let path = entry.path();
            let partial = entry.file_name().to_string_lossy().ends_with(".part");
            if !partial && referenced.contains(&path) {
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) if partial => report.partials_removed += 1,
                Ok(()) => report.orphans_removed += 1,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "cannot remove a stale cache file"
                ),
            }
        }

        // The file-exists check is exactly `get_media`'s, so a column the sweep keeps is one the
        // cache hit will accept.
        let mut stale_rows = Vec::new();
        for row in rows {
            let stale_file = row
                .local_path
                .as_deref()
                .is_some_and(|path| !Path::new(path).is_file());
            let stale_thumbnail = row
                .thumbnail_path
                .as_deref()
                .is_some_and(|path| !Path::new(path).is_file());
            if stale_file || stale_thumbnail {
                stale_rows.push((row.media_id, stale_file, stale_thumbnail));
            }
        }

        (report, stale_rows)
    })
    .await
    .map_err(|err| EngineError::internal_error(format!("cache sweep task failed: {err}")))?;

    for (media_id, stale_file, stale_thumbnail) in stale_rows {
        if stale_file {
            crate::cache::clear_columns(ctx, &media_id, false).await;
        }
        if stale_thumbnail {
            crate::cache::clear_columns(ctx, &media_id, true).await;
        }
        report.rows_cleared += 1;
    }

    Ok(report)
}
