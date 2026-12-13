//! Returning freed SQLite pages to the filesystem.
//!
//! Deleting rows only moves their pages to the freelist; the file itself never shrinks until a
//! `VACUUM` rewrites it. That rewrite needs free disk roughly the size of the database, so it is
//! gated: below the freelist threshold, or with too little free disk, it is skipped and logged
//! through the returned outcome. Switching the database to incremental `auto_vacuum` first means
//! every later call reclaims cheaply with `PRAGMA incremental_vacuum` instead of a second rewrite.

use crate::Store;
use crate::error::StoreError;

/// Free pages (in bytes) below which a rewrite is not worth its disk traffic.
pub const RECLAIM_MIN_FREELIST_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReclaimAction {
    /// Nothing to do, and why.
    Skip(String),
    Run,
}

/// Freelist of at least `min`, and free disk at least the database size (a full rewrite needs
/// room for the copy it writes before the original is replaced).
fn gate(freelist_bytes: u64, db_bytes: u64, free_disk_bytes: u64, min: u64) -> ReclaimAction {
    if freelist_bytes < min {
        return ReclaimAction::Skip(format!(
            "freelist {freelist_bytes} B is below the {min} B threshold"
        ));
    }
    if free_disk_bytes < db_bytes {
        return ReclaimAction::Skip(format!(
            "free disk {free_disk_bytes} B is below the database size {db_bytes} B"
        ));
    }
    ReclaimAction::Run
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReclaimOutcome {
    Skipped(String),
    Vacuumed {
        freelist_bytes_before: u64,
        freelist_bytes_after: u64,
    },
}

impl Store {
    /// Reclaim free pages when the volume has room. The caller supplies free disk because the
    /// store has no filesystem knowledge it could measure itself (in-memory databases have
    /// none at all); the engine measures the volume behind the data directory.
    pub async fn reclaim_space(&self, free_disk_bytes: u64) -> Result<ReclaimOutcome, StoreError> {
        self.reclaim_space_with(RECLAIM_MIN_FREELIST_BYTES, free_disk_bytes)
            .await
    }

    /// [`Self::reclaim_space`] with an explicit threshold, so a test can exercise the rewrite
    /// without a quarter-gigabyte of free pages.
    pub async fn reclaim_space_with(
        &self,
        min_freelist_bytes: u64,
        free_disk_bytes: u64,
    ) -> Result<ReclaimOutcome, StoreError> {
        self.with_conn(move |conn| {
            let page_size = pragma_i64(conn, "page_size")?;
            let page_count = pragma_i64(conn, "page_count")?;
            let freelist = pragma_i64(conn, "freelist_count")?;
            let freelist_bytes = freelist.saturating_mul(page_size);
            let db_bytes = page_count.saturating_mul(page_size);

            if let ReclaimAction::Skip(reason) = gate(
                freelist_bytes,
                db_bytes,
                free_disk_bytes,
                min_freelist_bytes,
            ) {
                return Ok(ReclaimOutcome::Skipped(reason));
            }

            // `auto_vacuum = INCREMENTAL` only takes effect at the next VACUUM, which is exactly
            // the rewrite below; after that, later calls reclaim with `incremental_vacuum`.
            let mode = pragma_i64(conn, "auto_vacuum")?;
            if mode == 2 {
                conn.execute_batch("PRAGMA incremental_vacuum")?;
            } else {
                conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM")?;
            }

            // In WAL mode the rewrite lands in the WAL and the main file only shrinks once that
            // is checkpointed back. Truncate so the reclaim is visible on disk, not just in the
            // freelist.
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;

            let after = pragma_i64(conn, "freelist_count")?;
            Ok(ReclaimOutcome::Vacuumed {
                freelist_bytes_before: freelist_bytes,
                freelist_bytes_after: after.saturating_mul(page_size),
            })
        })
        .await
    }

    /// Free pages currently held by the database, in bytes. Zero means every page is live.
    pub async fn freelist_byte_count(&self) -> Result<u64, StoreError> {
        self.with_read_conn(|conn| {
            let page_size = pragma_i64(conn, "page_size")?;
            let freelist = pragma_i64(conn, "freelist_count")?;
            Ok(freelist.saturating_mul(page_size))
        })
        .await
    }
}

/// One integer PRAGMA value. SQLite reports every one of them as a 64-bit integer.
fn pragma_i64(conn: &rusqlite::Connection, pragma: &str) -> Result<u64, StoreError> {
    let value: i64 = conn.pragma_query_value(None, pragma, |row| row.get(0))?;
    Ok(u64::try_from(value).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::{RECLAIM_MIN_FREELIST_BYTES, ReclaimAction, gate};

    #[test]
    fn gate_holds_both_conditions() {
        const MIB: u64 = 1024 * 1024;
        let min = RECLAIM_MIN_FREELIST_BYTES;
        assert!(matches!(
            gate(0, 1024 * MIB, u64::MAX, min),
            ReclaimAction::Skip(_)
        ));
        assert!(matches!(
            gate(255 * MIB, 1024 * MIB, u64::MAX, min),
            ReclaimAction::Skip(_)
        ));
        assert!(
            matches!(
                gate(256 * MIB, 1024 * MIB, u64::MAX, min),
                ReclaimAction::Run
            ),
            "at the threshold with disk to spare the rewrite runs"
        );
        assert!(
            matches!(
                gate(512 * MIB, 1024 * MIB, 512 * MIB, min),
                ReclaimAction::Skip(_)
            ),
            "a rewrite needs free disk at least the database size"
        );
        assert!(matches!(
            gate(512 * MIB, 1024 * MIB, 1024 * MIB, min),
            ReclaimAction::Run
        ));
    }
}
