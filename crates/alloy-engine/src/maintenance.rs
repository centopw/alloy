//! Background maintenance that must never run on the engine's open path.
//!
//! Returning freed SQLite pages to the disk is a full rewrite, so it is spawned after the engine
//! is ready: `apps/alloy/src-tauri/src/lib.rs` `block_on`s `EngineContext::open` before the window
//! is shown, and a multi-gigabyte `VACUUM` there would freeze startup. The measurement lives here
//! because the store has no filesystem knowledge (an in-memory database has no volume at all).

use std::path::Path;

use crate::context::EngineContext;

/// Free bytes on the volume behind `path`, or `None` when this platform cannot measure it.
///
/// Only crates already in `Cargo.lock` are used: `rustix` on unix. Windows has no measurement
/// here on purpose — the Win32 call is `unsafe extern "system"` and this crate is
/// `#![forbid(unsafe_code)]`, so it reports `None` and the reclaim skips rather than guesses (the
/// gate needs a free-disk number it does not have; it never blocks a running app).
#[cfg(unix)]
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    let stats = rustix::fs::statvfs(path).ok()?;
    // `f_bavail` is blocks available to an unprivileged writer; `f_frsize` is the block size.
    Some(stats.f_bavail.saturating_mul(stats.f_frsize))
}

#[cfg(not(unix))]
pub fn free_disk_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Spawns the one-shot space reclaim. Never awaited: a failure is logged and retried at the next
/// startup, and a database that is small or short on disk is skipped by the store's own gate.
pub fn spawn_reclaim(ctx: &EngineContext) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        // A test closes the gate, then proves `open` returned anyway: that is only possible when
        // the reclaim was spawned rather than awaited.
        #[cfg(feature = "testing")]
        if gate_closed() {
            gate::mark_waiting(1);
            gate()
                .acquire()
                .await
                .expect("the gate is never closed")
                .forget();
            gate::mark_waiting(-1);
        }
        let free = free_disk_bytes(&ctx.data_dir).unwrap_or(0);
        match ctx.store.reclaim_space(free).await {
            Ok(alloy_store::ReclaimOutcome::Vacuumed {
                freelist_bytes_before,
                freelist_bytes_after,
            }) => tracing::info!(
                before = freelist_bytes_before,
                after = freelist_bytes_after,
                "reclaimed free database pages"
            ),
            Ok(alloy_store::ReclaimOutcome::Skipped(reason)) => {
                tracing::debug!(reason, "space reclaim skipped")
            }
            Err(err) => tracing::warn!(message = %err, "space reclaim failed"),
        }
    });
}

/// Test gate: while closed, a spawned reclaim waits on it. Producing a permit releases one.
#[cfg(feature = "testing")]
pub mod gate {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::Semaphore;

    static CLOSED: AtomicBool = AtomicBool::new(false);
    static WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static PERMITS: std::sync::LazyLock<Arc<Semaphore>> =
        std::sync::LazyLock::new(|| Arc::new(Semaphore::new(0)));

    /// Holds every reclaim spawned from now on until [`release`] is called.
    pub fn close() {
        CLOSED.store(true, Ordering::SeqCst);
    }

    /// Releases every waiting reclaim and lets later ones run ungated.
    pub fn release() {
        CLOSED.store(false, Ordering::SeqCst);
        PERMITS.add_permits(64);
    }

    /// How many spawned reclaims are currently parked on the gate.
    pub fn waiting() -> usize {
        WAITING.load(Ordering::SeqCst)
    }

    pub(crate) fn mark_waiting(delta: isize) {
        if delta > 0 {
            WAITING.fetch_add(delta as usize, Ordering::SeqCst);
        } else {
            WAITING.fetch_sub((-delta) as usize, Ordering::SeqCst);
        }
    }

    pub(crate) fn is_closed() -> bool {
        CLOSED.load(Ordering::SeqCst)
    }

    pub(crate) fn semaphore() -> Arc<Semaphore> {
        PERMITS.clone()
    }
}

#[cfg(feature = "testing")]
fn gate_closed() -> bool {
    gate::is_closed()
}

#[cfg(feature = "testing")]
fn gate() -> std::sync::Arc<tokio::sync::Semaphore> {
    gate::semaphore()
}
