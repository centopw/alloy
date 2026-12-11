# Storage: bounded cache, thumbnails, encrypted archive — Implementation Plan

> **For agentic workers:** swarm workers execute this plan task-by-task. Each slice below is one worker's non-overlapping file set. Steps use checkbox (`- [ ]`) syntax for tracking. There are **no Commit steps**: the owner forbids `git commit`; workers never run `git add`/`git commit`; the coordinator stages at the end.

**Goal:** Bound the media cache (5 GiB, mtime LRU), serve real thumbnails for both networks, sweep startup litter, stop and purge `event_log` growth, reclaim SQLite space, and add an optional encrypted archive to a user folder — with the archive key also held in the OS secret store so revocation can never strand it.

**Architecture:** Store migration 0007 adds the thumbnail columns; the connector contract gains one additive optional `MediaRef.thumbnail` field that Telegram encodes as a second pointer and the Messenger sidecar fills from `PreviewUrl`; the engine gains cache eviction, a startup sweep, and a background archive writer built on `alloy-sync`'s sealed-chunk crypto under a dedicated epoch-0 archive key.

**Tech Stack:** Rust workspace (edition 2024, MSRV 1.90), rusqlite 0.41, tokio, Tauri 2, Svelte 5, Go sidecar (mautrix-meta).

**Spec:** `docs/superpowers/specs/2026-12-10-storage-cache-archive-design.md` (owner-approved 2026-12-10, § Approval record).

## Global Constraints

From `AGENTS.md` / `CLAUDE.md` and the spec:

- Store migrations are append-only and checksummed (`crates/alloy-store/src/migrate.rs`): never edit an applied migration; a schema change is a new migration appended at the end.
- The AGPL sidecar (`sidecars/alloy-meta`) is never linked into Rust code; anything it gains is an NDJSON shape consumed by `crates/alloy-sidecar`.
- No iOS. Archive is desktop-first; Android later.
- UI follows ADR 0001 (`docs/decisions/0001-ui-visual-language.md`): no emoji or decorative icons, plain words.
- `remote_ref` stays opaque: the host stores it verbatim and never parses it (`crates/alloy-connector/src/types.rs`).
- Crypto is reused from `crates/alloy-sync`, not reinvented; `blob::seal`/`blob::open` cap a blob at `MAX_BLOB_BYTES` = 1 MiB and pad to `PAD_CLASS` = 4096.
- `just sidecar` must run before any build of `alloy-app`; avoid building alloy-app unless a proof needs it.
- Test commands: `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-connector --features testing`, `... -p alloy-engine --features testing`, `... -p alloy-sidecar --features fake-sidecar`, `... -p <crate>` for the rest; `( cd sidecars/alloy-meta && go vet ./... && go test ./... )`; `( cd apps/alloy/ui && pnpm check && pnpm test )`.
- fmt/clippy `-D warnings`/tests for the crate a slice owns only. Kill any command running over 5 minutes.
- Spec anti-goals: no unbounded cache in any mode; never serve full-size originals for thumbnail requests; eviction/archive failure must never delete a file a `media` row points to nor fail a user's download; the archive folder must be safe in a cloud-synced folder (sealed bodies, keyed-HMAC names).
- Spec decisions pinned by the owner: 5 GiB cap, mtime LRU, thumbnail falls back to the full file, archive opt-in and desktop-first, archive key secret `alloy.archive.key.v1`.

## Review Focus

Input classes the spec implies whose failure a reasonable user would notice first; each gets its test in the owning task below.

1. A thumbnail whose preview URL has expired (Messenger) — the tile must fall back to the full file, never error (S5 Task 9).
2. A process killed mid-download leaves `<media_id>.<uuid>.part` — startup sweep deletes it; a referenced file is never touched (S5 Task 11).
3. Revocation while the archive folder is unreachable — the archive still opens from the keychain copy; the pending re-wrap lands when the folder returns (S5 Task 13).
4. A crash mid-archive-write leaves chunks without a manifest — the entry reads as absent and is re-fetched; a truncated file is never served (S2 Task 6, S5 Task 12).
5. Eviction racing a rename-in — a just-written file may be evicted; the next view re-fetches and nothing breaks (S5 Task 10).

## File Structure

| Slice | Worker owns | Responsibility |
|---|---|---|
| S1 store | `crates/alloy-store/` | migration 0007, thumbnail columns, event_log appends off + purge, journal/reclaim pragmas |
| S2 sync | `crates/alloy-sync/` | `Layer::Media`, archive chunking/manifest/naming primitives |
| S3 connector | `crates/alloy-connector/` | `MediaRef.thumbnail` additive field |
| S4 telegram | `crates/alloy-telegram/` | photo thumbnail pointer encoding |
| S5 engine | `crates/alloy-engine/` | store_media_ref, GetMedia kind, cache eviction, sweep, archive writer + keychain, startup wiring |
| S6 meta | `sidecars/alloy-meta/` | capture `PreviewUrl` into NDJSON `thumbnail` |
| S7 ui | `apps/alloy/ui/src/lib/components/settings/`, `apps/alloy/src-tauri/src/archive.rs`, `apps/alloy/src-tauri/src/lib.rs` (one handler line) | Settings controls + folder picker command |
| S8 adr | `docs/decisions/0024-encrypted-local-archive.md` | ADR recording the amendment |

`alloy-sidecar` needs **no change**: it passes `MediaRef` through as serde JSON in both directions (`crates/alloy-sidecar/src/lib.rs:310` serializes the whole ref for `fetch_media`; incoming NDJSON deserializes into `alloy_connector` types), so the additive field flows without code. Its proof command is unaffected.

Slice dependency order: **S1, S2, S3 first** (contract + migration land before consumers), then **S4, S5, S6** (consumers; S6 is independent of the Rust slices end-to-end but lands with them), then **S7** (needs S5's settings keys), **S8** anytime.

---

## Slice S1: alloy-store — migration 0007, event_log containment, reclaim

- **Files:** `crates/alloy-store/migrations/0007_media_thumbnails.sql` (create), `src/migrate.rs`, `src/media.rs`, `src/model.rs`, `src/chats.rs`, `src/messages.rs`, `src/participants.rs`, `src/read_markers.rs`, `src/events.rs`, `tests/engine_api.rs`, `tests/store.rs`
- **Closes:** PERF-2 (event_log write amplification); spec causes 3-purge and 5 (SQLite space)
- **Proof:** `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store`
- **Depends on:** nothing
- **Contract changes:** Task 1 (MIGRATION 0007).

### Task 1: Migration 0007 + thumbnail columns  **[CONTRACT: MIGRATION]**

**Files:** create `crates/alloy-store/migrations/0007_media_thumbnails.sql`; modify `src/migrate.rs` (append to `MIGRATIONS`, after `0006_account_history`), `src/model.rs` (`MediaRecord`, `NewMedia`), `src/media.rs` (`insert_media`, new helpers).

- [ ] **Step 1: Write the failing test** in `tests/store.rs`: `insert_media` with `thumbnail_ref: Some(...)` then re-`insert_media` with a new `thumbnail_ref` on the same `(account_id, remote_ref)` → row's `thumbnail_ref` refreshed; a row inserted with `None` keeps `None`; `get_media` returns the thumbnail columns. Also: `set_media_thumbnail_path` clears only thumbnail columns when passed `None`.
- [ ] **Step 2: Run it to verify it fails** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store thumbnail` → compile error (field missing).
- [ ] **Step 3: Write the migration** `0007_media_thumbnails.sql`:

```sql
ALTER TABLE media ADD COLUMN thumbnail_ref TEXT;
ALTER TABLE media ADD COLUMN thumbnail_mime TEXT;
ALTER TABLE media ADD COLUMN thumbnail_path TEXT;
```

Register in `MIGRATIONS` as `name: "0007_media_thumbnails"` (append-only; never touch 0001–0006).
- [ ] **Step 4: Extend the model** — `MediaRecord` gains `thumbnail_ref: Option<String>`, `thumbnail_mime: Option<String>`, `thumbnail_path: Option<String>`; `NewMedia` gains `thumbnail_ref: Option<String>`, `thumbnail_mime: Option<String>`. `rows::media` reads the new columns. `insert_media`'s upsert refreshes `thumbnail_ref`/`thumbnail_mime` on conflict when the incoming value is non-null (`COALESCE(excluded.thumbnail_ref, media.thumbnail_ref)` pattern, as `avatar_media_id` does in `chats.rs`); cache columns stay untouched by inserts.
- [ ] **Step 5: Add thumbnail column helpers** in `src/media.rs`: `set_media_thumbnail_path(&self, media_id, path: Option<String>, mime: Option<String>) -> Result<MediaRecord, StoreError>` — writes `thumbnail_path` + `thumbnail_mime` only (never `local_path`/`sha256`/`fetched_at`); `None` clears only `thumbnail_path`. Add `list_media_referencing(...)` only if S5's sweep needs it — otherwise skip (YAGNI).
- [ ] **Step 6: Run the tests** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store` → PASS, including existing migration checksum tests.

### Task 2: Stop the event_log appends (18 call sites)

**Files:** modify `src/chats.rs` (×7), `src/messages.rs` (×9), `src/participants.rs` (×1), `src/read_markers.rs` (×1); keep `src/events.rs` API (`append_event`, `events_since`, `latest_event_seq`) and the table.

- [ ] **Step 1: Update the tests that pin the old contract** — `tests/engine_api.rs:82,697,828` and `tests/store.rs:154,190,448-477` assert `events_since` non-empty after mutations. Replace with: mutations produce no events (`events_since` stays empty) — or, where a test genuinely exercises the event API, call `append_event` explicitly first. Do not delete the API tests wholesale; keep at least one that drives `append_event` → `events_since` directly so the kept API stays proven.
- [ ] **Step 2: Run to verify they fail** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store events` → FAIL (appends still happen).
- [ ] **Step 3: Delete the 18 in-transaction `events::append` calls** in the four files. No other change: no signature changes, no table change.
- [ ] **Step 4: Run the crate tests** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store` → PASS.

### Task 3: One-shot purge + journal limit + space reclaim

**Files:** modify `src/events.rs` (add `purge_event_log`), `src/migrate.rs` (`configure()`), create `src/reclaim.rs`; wire `pub use` in `src/lib.rs`.

- [ ] **Step 1: Write the failing tests** — `purge_event_log`: insert rows via `append_event`, purge, `events_since` empty, `SELECT COUNT(*)` = 0. Reclaim: on a **file-backed** temp DB (not `open_in_memory` — VACUUM does not shrink memory DBs), insert + delete many rows so `freelist_count` grows, call `reclaim_space()`, assert `freelist_count` drops and file size shrinks; with a mocked/forced insufficient-free-disk path it skips and returns a logged outcome (test the skip decision function directly, e.g. `reclaim_decision(freelist_bytes, db_size, free_disk) -> ReclaimAction`).
- [ ] **Step 2: Run to verify they fail** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store purge` → compile error.
- [ ] **Step 3: Implement** — `purge_event_log(&self) -> Result<u64, StoreError>` (returns deleted row count; `DELETE FROM event_log`). In `configure()` (`migrate.rs:65-68`) add `PRAGMA journal_size_limit = 67108864` (64 MiB). `reclaim.rs`:

```rust
pub enum ReclaimAction { Skip(String), Run }
pub fn reclaim_decision(freelist_bytes: u64, db_bytes: u64, free_disk_bytes: u64) -> ReclaimAction
// Run when freelist_bytes >= 256 MiB && free_disk_bytes >= db_bytes; else Skip(reason)
pub async fn reclaim_space(&self) -> Result<(), StoreError>
// decision → Skip: log + return Ok. Run: PRAGMA auto_vacuum = INCREMENTAL (takes effect at
// next VACUUM), one VACUUM, then PRAGMA incremental_vacuum(N) per later call.
```

- [ ] **Step 4: Run the tests** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-store` → PASS.

---

## Slice S2: alloy-sync — Layer::Media + archive primitives

- **Files:** `crates/alloy-sync/src/blob.rs` (modify), `crates/alloy-sync/src/archive.rs` (create), `crates/alloy-sync/src/lib.rs` (module + exports)
- **Closes:** enables the archive (spec § Design: encrypted archive); no audit ID of its own
- **Proof:** `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-sync`
- **Depends on:** nothing
- **Contract changes:** Task 4 (`Layer` gains a wire tag — authenticated; decoder checks it).

### Task 4: `Layer::Media = 7`  **[CONTRACT: wire tag]**

**Files:** modify `crates/alloy-sync/src/blob.rs:48-55`.

- [ ] **Step 1: Write the failing test** — seal with `Layer::Media`, open with an addr whose layer is `Media` → ok; open the same blob with a `Message` addr → `BlobError::WrongLayer`.
- [ ] **Step 2: Run to verify it fails** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-sync layer` → compile error.
- [ ] **Step 3: Add** `Media = 7,` to `enum Layer` (next free value after `Message = 6`; the decoder already checks the tag).
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-sync` → PASS.

### Task 5: Archive chunking, manifest and naming primitives

**Files:** create `crates/alloy-sync/src/archive.rs`; export from `src/lib.rs`.

- [ ] **Step 1: Write the failing tests** (in `archive.rs`'s `#[cfg(test)]`):
  - `chunk_payload_len_below_cap`: `CHUNK_PAYLOAD_LEN` computed so `seal`'s padded output stays ≤ `MAX_BLOB_BYTES` for any chunk (assert `seal(...).unwrap().len() <= MAX_BLOB_BYTES`).
  - `roundtrip_across_mib_boundary`: split a 3 MiB + 1 byte file into chunks with `split_chunks`, seal each, reassemble via `open` → bytes equal.
  - `manifest_pins_shape`: `ArchiveManifest { chunk_count, total_plaintext_len, sha256 }` serializes (JSON) and round-trips; a mismatched manifest (wrong count or hash) fails `verify_manifest`.
  - `truncated_entry_reads_absent`: reassembly with the manifest chunk missing → `ArchiveError::Absent` (never partial bytes).
  - `names_are_stable`: `hmac_name(addr_key, media_id)` returns `(prefix2hex, "<hmac-hex>.<seq>.blob")` deterministic across calls; different media ids → different names; no plaintext id appears in the name.
- [ ] **Step 2: Run to verify they fail** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-sync archive` → compile error.
- [ ] **Step 3: Implement** the primitives (pure functions over byte slices; no IO — S5 owns the folder):

```rust
pub const CHUNK_PAYLOAD_LEN: usize = /* largest multiple of PAD_CLASS(4096) below
    MAX_BLOB_BYTES minus the sealed header+tag overhead; compute from blob.rs constants
    (FIXED_HEADER_LEN=36, TAG_LEN=16, padding to PAD_CLASS) so seal() output <= MAX_BLOB_BYTES */;

pub fn split_chunks(data: &[u8]) -> impl Iterator<Item = &[u8]>; // CHUNK_PAYLOAD_LEN slices
pub struct ArchiveManifest { pub chunk_count: u64, pub total_plaintext_len: u64, pub sha256: [u8; 32] }
pub fn manifest_blob(manifest: &ArchiveManifest) -> Vec<u8>;      // JSON payload, sealed by caller
pub fn verify_manifest(m: &ArchiveManifest, chunk_count: u64, total_len: u64, sha256: &[u8; 32]) -> bool;
pub fn hmac_name(addr_key: &AddrKey, media_id: &str) -> (String, String); // ("ab", "cd..ef.0.blob")
pub enum ArchiveError { Absent, Corrupt(BlobError) }
```

Sealing/opening reuses `blob::seal`/`blob::open` with `BlobAddr(Layer::Media, hmac_id, seq, 0)`; the manifest is the chunk at `seq = chunk_count`. Epoch is always 0 (archive key ring pinned at epoch 0, S5).
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-sync` → PASS.

---

## Slice S3: alloy-connector — `MediaRef.thumbnail`

- **Files:** `crates/alloy-connector/src/types.rs` (modify + unit tests in the same file or `tests/`)
- **Closes:** enables MEDIA-5 end-to-end
- **Proof:** `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-connector --features testing`
- **Depends on:** nothing
- **Contract changes:** Task 6 (**BREAKING**, additive-optional both directions; serde default keeps old JSON valid).

### Task 6: Additive optional `thumbnail` field  **[CONTRACT: BREAKING additive]**

**Files:** modify `crates/alloy-connector/src/types.rs:73-88` (`pub struct MediaRef`).

- [ ] **Step 1: Write the failing tests**:
  - old JSON (no `thumbnail` key) deserializes with `thumbnail == None`;
  - a `MediaRef` with `thumbnail: Some(nested)` round-trips through serde JSON;
  - nested thumbnail keeps its own opaque `remote_ref`.
- [ ] **Step 2: Run to verify it fails** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-connector thumbnail` → compile error.
- [ ] **Step 3: Add to `MediaRef`**:

```rust
/// Network-side thumbnail reference when the network exposes one (Telegram photo
/// rendition, Messenger preview). Additive and optional: absent on old connectors,
/// `None` on old rows. The host never parses either ref.
#[serde(default)]
pub thumbnail: Option<Box<MediaRef>>,
```

(`Box` keeps the struct small; `#[serde(default)]` is required for old-JSON compatibility.)
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-connector --features testing` → PASS. Also `cargo clippy -p alloy-connector --all-targets -- -D warnings`.

---

## Slice S4: alloy-telegram — photo thumbnail pointer

- **Files:** `crates/alloy-telegram/src/mapping.rs` (modify; unit tests beside it)
- **Closes:** MEDIA-5 (Telegram half)
- **Proof:** `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-telegram`
- **Depends on:** S3 (Task 6 — the `thumbnail` field must exist)
- **Contract changes:** none (in-process connector; no protocol change)

### Task 7: Encode a second pointer for photos

**Files:** modify `crates/alloy-telegram/src/mapping.rs` — `photo_ref` (:451-475) and `largest_photo_size` (:~430-450).

- [ ] **Step 1: Write the failing tests** — mapping a `MessageMediaPhoto` yields `media.thumbnail == Some(ref)` where `ref.remote_ref` decodes (`decode_pointer`) to a `MediaPointer` whose `thumb` is a small rendition and whose `size`/`size_bytes` is smaller than the full ref's; a document/video message yields `thumbnail == None`; an avatar (`avatar_ref`, :914) yields `None`.
- [ ] **Step 2: Run to verify it fails** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-telegram thumbnail` → FAIL.
- [ ] **Step 3: Implement** — in `photo_ref`, build a second `MediaPointer` from the **smallest available photo size** (or the standard small rendition when the list has one), same `chat`/`msg`/`id`/`access_hash`/`file_reference`/`dc_id`, `thumb` set to that rendition's type, `size` = its bytes; `encode_pointer` it into a `MediaRef` (`mime: "image/jpeg"`, `file_name: Some(format!("photo-{}-thumb.jpg", photo.id))`) and set it as `thumbnail`. `pointer_location` (:1051) already passes `pointer.thumb` as `thumb_size` for `PointerKind::Photo`, so `fetch_media` (:2018 in `connector.rs`) fetches the small rendition with **no change** — verify that in the test by decoding + asserting `thumb_size` reaches `InputPhotoFileLocation`.
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-telegram` → PASS; `cargo clippy -p alloy-telegram --all-targets -- -D warnings`.

---

## Slice S5: alloy-engine — thumbnails through the engine, cache cap, sweep, archive, startup wiring

- **Files:** `crates/alloy-engine/src/handlers/media.rs`, `src/actor.rs` (`store_media_ref` :757-778), `src/handlers/sync.rs` (archive-key helpers; `DEVICE_LOCAL_SETTINGS` :76), `src/sync/mod.rs` (`reseal_after_revoke`), `src/handlers/settings.rs` (settings read/write for the new keys), `src/context.rs` (`EngineContext::open`), create `src/cache.rs`, `src/sweep.rs`, `src/archive.rs`; tests: create `tests/storage.rs`
- **Closes:** MEDIA-2, MEDIA-5 (engine half), PERF-2 (purge + reclaim wiring), spec cause 3 (sweep), cause 5 (wiring)
- **Proof:** `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-engine --features testing`
- **Depends on:** S1 (0007 columns, `purge_event_log`, `reclaim_space`), S2 (archive primitives), S3 (`MediaRef.thumbnail`)
- **Contract changes:** Task 12 (**MIGRATION-class**: new secret-store item `alloy.archive.key.v1`, new on-disk format; owner-confirmed flag #4), Task 13 (re-wrap protocol inside `reseal_after_revoke`).
- **Note for the coordinator:** `src/actor.rs` and `tests/engine.rs`/`tests/connection.rs` are owned by engine-conn in the current swarm; this slice touches `actor.rs` (`store_media_ref` only) and adds a **new** test file, so coordinate if engine-conn is still active.

### Task 8: Archive-key secret helpers  **[CONTRACT: secret-store item]**

**Files:** modify `crates/alloy-engine/src/handlers/sync.rs` (next to `master_key()` :2343).

- [ ] **Step 1: Write the failing test** (in `tests/storage.rs` or the file's test mod) — first call generates and stores; second call returns the same key; the secret name is `alloy.archive.key.v1`.
- [ ] **Step 2: Run to verify it fails** — compile error.
- [ ] **Step 3: Implement**, mirroring `master_key()` exactly (`SecretStore::get_secret` → `StorageError::SecretNotFound` → generate + `set_secret`):

```rust
pub(crate) const ARCHIVE_KEY_SECRET: &str = "alloy.archive.key.v1";
pub(crate) async fn archive_key(ctx: &EngineContext) -> Result<MasterKey, EngineError>
pub(crate) async fn has_archive_key(ctx: &EngineContext) -> Result<bool, EngineError>
```

- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-engine --features testing archive_key` → PASS.

### Task 9: `store_media_ref` + `GetMedia` honors `kind`

**Files:** modify `src/actor.rs` (`store_media_ref`), `src/handlers/media.rs` (`handle` :45-49, `get_media`).

- [ ] **Step 1: Write the failing tests** (fake connector; its `fetch_media` writes `fake-media:<remote_ref>:<mime>`, so distinct refs yield distinct bytes):
  - a message whose `MediaRef.thumbnail` is `Some` lands in the row's `thumbnail_ref`/`thumbnail_mime` (S1 columns);
  - `GetMedia { kind: "thumbnail" }` on a row with `thumbnail_path` set returns the `.t.` path;
  - same with `thumbnail_path` unset but `thumbnail_ref` set → fetches the thumbnail ref into `<media_id>.t.<ext>`;
  - same with `thumbnail_ref == None` → falls back to the full file (today's behaviour);
  - `GetMedia { kind: "file" }` unchanged;
  - an expired/failed thumbnail fetch (fake returns error for the thumbnail ref) falls back to the full file, never errors (Review Focus 1).
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement** — `store_media_ref` passes `media.thumbnail.as_ref().map(|t| t.remote_ref.clone())` and the thumbnail mime into `NewMedia` (S1 fields). In `get_media`: match on `kind` (`"thumbnail"` vs anything else = file); for thumbnails use the record's `thumbnail_ref` + `thumbnail_mime` (the preview's own type — never cache a `video/mp4` row's jpeg preview as `.mp4`), cache file `<media_id>.t.<ext>`, write via `set_media_thumbnail_path`; on fetch failure fall back to the full-file path. Keep the `.part`+rename download discipline for thumbnails too.
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-engine --features testing` → PASS.

### Task 10: Cache cap + mtime LRU eviction

**Files:** create `src/cache.rs`; modify `src/handlers/media.rs` (touch on hit, enforce after download), `src/handlers/settings.rs` (cap key).

- [ ] **Step 1: Write the failing tests** — set a small test cap via settings (`media_cache.cap_bytes`); fill the cache past it (fake downloads); assert the oldest-mtime file is deleted, its row's `local_path`/`sha256`/`fetched_at` cleared together, the file a *newer* mtime survives; `touch` on a cache hit moves a file to the back of the eviction order; thumbnails evict via `thumbnail_path` only (full-file columns stay); race case (Review Focus 5): write a cache file, `enforce_cap` evicts it, then `GetMedia` for that media id re-fetches and returns a fresh file (no broken reference).
- [ ] **Step 2: Run to verify them fail.**
- [ ] **Step 3: Implement** in `src/cache.rs`:

```rust
pub const DEFAULT_CAP_BYTES: u64 = 5 * 1024 * 1024 * 1024; // 5 GiB, owner-confirmed
pub fn cap_bytes(settings: &serde_json::Value) -> u64        // media_cache.cap_bytes, default
pub async fn touch(ctx: &EngineContext, path: &Path)        // File::set_modified(now), best-effort
pub async fn enforce_cap(ctx: &EngineContext)               // delete oldest-mtime top-level
                                                            // files in media/ until under cap;
                                                            // clear row columns per file kind
```

Scope rules (spec § Bounded media cache): top-level files in `<data dir>/media/` only — never recurse (`media/voice/`, `media/backgrounds/` are not cache); a file a row points to is evicted *together with* clearing its row's columns (full file → `local_path`+`sha256`+`fetched_at`; thumbnail → `thumbnail_path` only); cap is global across accounts. Hook `touch` into `get_media`'s cached branch and `enforce_cap` after each successful download rename + at engine open (after sweep). Running byte total in memory is the suggested optimization; stats-on-enforce is acceptable.
- [ ] **Step 4: Run** — crate tests → PASS.

### Task 11: Startup sweep

**Files:** create `src/sweep.rs`; modify `src/context.rs` (`EngineContext::open`).

- [ ] **Step 1: Write the failing test** — plant `<media_id>.<uuid>.part`, an orphan top-level file, and a row whose `local_path` file is missing (and one whose `thumbnail_path` is missing); plant `media/voice/note.opus`; run `sweep(ctx)`; assert litter + orphan gone, referenced files survive, `media/voice/` untouched, stale row's columns cleared per-kind.
- [ ] **Step 2: Run to verify it fails.**
- [ ] **Step 3: Implement** `pub async fn sweep(ctx: &EngineContext) -> Result<SweepReport, EngineError>`: (1) delete `*.part` top-level; (2) delete top-level files not referenced by any row's `local_path`/`thumbnail_path`; (3) clear columns of rows whose file is gone (per-kind rule from Task 10). Never recurse; never touch paths outside the media dir; file-exists check identical to `get_media`'s. Call it from `EngineContext::open` before accounts restore (bounded work: directory listing + store queries — acceptable in open; anything unbounded is not).
- [ ] **Step 4: Run** — crate tests → PASS.

### Task 12: Archive writer + keychain + background task  **[CONTRACT: on-disk format + secret store]**

**Files:** create `src/archive.rs` (engine); modify `src/handlers/media.rs` (queue after download), `src/handlers/settings.rs` (archive keys into `DEVICE_LOCAL_SETTINGS`), `src/context.rs` (spawn the worker).

- [ ] **Step 1: Write the failing tests** —
  - round-trip: write a file through the writer, read it back through the reader (S2 primitives + folder trait);
  - cache-miss-reads-archive: archive on, cache cleared, `GetMedia` returns archived bytes with **no** connector call (fake connector counts calls);
  - write-failure: folder made unwritable mid-write → download still succeeds, warning logged;
  - scope: avatars (media id referenced as `avatar_media_id` by a chat/participant/account) and thumbnail-fallback files are never written;
  - truncation: kill mid-write (delete the manifest chunk) → entry reads absent, re-queued;
  - folder listing contains only HMAC names (no plaintext media ids);
  - keychain: `alloy.archive.key.v1` created on first archive use; archive opens after simulating a master rotation (chunks unaffected — archive-derived keys).
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement**:
  - folder trait behind an impl for a local path (write/read/list by name) so S3-native can come later without touching format or crypto:

```rust
#[async_trait::async_trait]
pub trait ArchiveFolder: Send + Sync {
    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), ArchiveFolderError>;
    async fn read(&self, name: &str) -> Result<Vec<u8>, ArchiveFolderError>;
    async fn list(&self) -> Result<Vec<String>, ArchiveFolderError>;
    async fn exists(&self) -> bool;
}
```
  - `key.blob` = archive key (32 bytes) sealed under `master.blob_key(0)` via S2; chunks `BlobAddr(Layer::Media, hmac_id, seq, 0)`; manifest at `seq = chunk_count` (S2). Writer: `<name>.tmp` then rename.
  - settings keys `archive.enabled` (bool), `archive.folder` (path), `archive.pending_rewrap` (bool) under a top-level `archive` object — add `"archive"` **and** `"media_cache"` to `DEVICE_LOCAL_SETTINGS` (`sync.rs:76`) so neither crosses a sync bundle. Folder validated writable; `<folder>/alloy/` created if absent.
  - background writer: spawned task (never inline — `GetMedia` returns when the cache entry exists); queue = in-memory set + restart re-queue pass (scan cache files, re-queue those whose archive entry is incomplete); first-enable backfill = one-time background pass over existing cache files (same scope rules), resumable, logged.
  - account deletion purge: `handlers/accounts.rs` delete / clear-all-data enumerate the account's media rows, compute HMAC names, delete archive files before rows go; unreachable folder → warn, document orphans (do not fail the delete).
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-engine --features testing` → PASS.

### Task 13: Revocation re-wrap + pending re-wrap  **[CONTRACT: re-wrap protocol]**

**Files:** modify `src/sync/mod.rs` (`reseal_after_revoke` :643-679), `src/archive.rs` (re-wrap + pending handling).

- [ ] **Step 1: Write the failing tests** —
  - revoke with folder reachable: after `reseal_after_revoke`, `key.blob` opens under the **new** master; archive chunks still open (unchanged keys);
  - revoke with folder unreachable: outcome records `archive.pending_rewrap = true` in settings; the archive **still opens** on this device (keychain copy — Review Focus 3);
  - folder returns: the writer's next pass re-wraps `key.blob` from the keychain copy **before writing anything else**, clears the flag; a device reading only `key.blob` then opens it under the new master;
  - no archive enabled: revocation unaffected (no flag, no work).
- [ ] **Step 2: Run to verify they fail.**
- [ ] **Step 3: Implement** — inside `reseal_after_revoke`, after the new master is stored and before the old master is dropped: if `archive.enabled`, try re-wrap (`read keychain archive_key` → seal under `new_master.blob_key(0)` → write `key.blob`); on folder-unreachable set `archive.pending_rewrap = true` (settings write, device-local). In the archive writer's pass, before any other write: if the flag is set and the keychain copy exists, re-wrap + clear the flag. Revocation must never make the archive unreadable on a device holding the keychain copy.
- [ ] **Step 4: Run** — crate tests → PASS; `cargo clippy -p alloy-engine --all-targets -- -D warnings`.

### Task 14: Startup wiring — purge, reclaim, archive worker

**Files:** modify `src/context.rs` (`EngineContext::open`).

- [ ] **Step 1: Write the failing test** — open an engine over a DB with event_log rows: after startup wiring runs, `event_log` is empty (purge ran); `reclaim_space` is invoked **outside** the blocking open path (assert it is spawned, not awaited in `open` — e.g. a test hook/counter, or assert `open` returns quickly on a bloated DB).
- [ ] **Step 2: Run to verify it fails.**
- [ ] **Step 3: Implement** — in `EngineContext::open` (after sweep): `purge_event_log` (one-shot, idempotent — spec flag #3, owner-confirmed IRREVERSIBLE); spawn background `reclaim_space` (S1 Task 3) — **never** run VACUUM inside `open`: `apps/alloy/src-tauri/src/lib.rs:207` `block_on`s it before the window, and a multi-GB VACUUM would freeze startup; spawn the archive worker when `archive.enabled`.
- [ ] **Step 4: Run** — `CARGO_TARGET_DIR=/tmp/alloy-target cargo test -p alloy-engine --features testing` → PASS.

---

## Slice S6: sidecars/alloy-meta — capture `PreviewUrl`

- **Files:** `protocol.go`, `tables.go`, plus a Go test (create `media_thumbnail_test.go` or extend existing tests)
- **Closes:** MEDIA-5 (Messenger half)
- **Proof:** `( cd sidecars/alloy-meta && go vet ./... && go test ./... )`
- **Depends on:** nothing (NDJSON additive field; independent of the Rust slices end-to-end)
- **Contract changes:** Task 15 (**BREAKING additive** — NDJSON media object gains `thumbnail`; protocol version unchanged, both directions compatible: Rust `#[serde(default)]`, Go ignores unknown fields)

### Task 15: `MediaRef.Thumbnail` from attachment previews  **[CONTRACT: NDJSON additive]**

**Files:** modify `protocol.go:214-224` (`MediaRef`), `tables.go:41-60` (`attachmentRef`), `tables.go:16-40` (`attachmentsByMessage`).

- [ ] **Step 1: Write the failing test** — an `LSInsertAttachment` row with `PreviewUrl` + `PreviewUrlMimeType` set yields `ref.Thumbnail` with `RemoteRef == PreviewUrl` and the preview's mime; an encrypted `LSInsertBlobAttachment` row yields `Thumbnail == nil` (blob attachments keep media keys in `remote_ref`, no fetchable preview); a row without `PreviewUrl` yields `nil`.
- [ ] **Step 2: Run to verify it fails** — `( cd sidecars/alloy-meta && go test ./... -run Thumbnail )` → compile error.
- [ ] **Step 3: Implement** — add to `protocol.go`:

```go
// Thumbnail mirrors alloy_connector::MediaRef.thumbnail (additive, optional).
Thumbnail *MediaRef `json:"thumbnail,omitempty"`
```

In `tables.go`, extend `attachmentRef` (or `attachmentsByMessage`, whichever keeps the signature smallest) to read `att.PreviewUrl` / `att.PreviewUrlMimeType` from `table.LSTable` attachment rows (mautrix-meta v0.2610.0 `pkg/messagix/table/attachments.go`) and build the nested ref; `omitempty` keeps the wire shape unchanged when absent. **Do not** refresh previews or honor `PreviewUrlExpirationTimestampMs` here — expiry is handled engine-side by fallback (S5 Task 9).
- [ ] **Step 4: Run** — `( cd sidecars/alloy-meta && go vet ./... && go test ./... )` → PASS.

---

## Slice S7: UI — Settings controls + folder picker

- **Files:** create `apps/alloy/src-tauri/src/archive.rs` + one `generate_handler!` line in `apps/alloy/src-tauri/src/lib.rs`; create `apps/alloy/ui/src/lib/components/settings/sections/StorageArchive.svelte` (+ `StorageArchive.test.ts`); wire into `SettingsDialog.svelte`
- **Closes:** exposes MEDIA-2 cap + archive (no audit ID of its own)
- **Proof:** `( cd apps/alloy/ui && pnpm check && pnpm test )`
- **Depends on:** S5 (settings keys `media_cache.cap_bytes`, `archive.enabled`, `archive.folder` exist); soft-depends on nothing else. UI can be built against `GetSettings`/`SetSetting`, which already exist.
- **Contract changes:** none new (reuses `SetSetting`/`GetSettings`; the picker command is a new Tauri command, additive).
- **Note for the coordinator:** a new `apps/alloy/src-tauri/src/archive.rs` avoids `commands.rs`, which engine-conn owns in the current swarm.

### Task 16: Archive + cap settings UI

- [ ] **Step 1: Folder picker command** — `apps/alloy/src-tauri/src/archive.rs`: `#[tauri::command] pub async fn pick_archive_folder(app: tauri::AppHandle) -> Result<Option<String>, String>` using `tauri_plugin_dialog::DialogExt` directory picker (plugin already initialized, `lib.rs:169`; pattern: `pick.rs:339`); register in `generate_handler!` (`lib.rs:236`). Return `None` when cancelled.
- [ ] **Step 2: Settings section** — `StorageArchive.svelte` per ADR 0001 (plain words, no decorative icons, existing `SettingToggle`/`SettingRow` controls): toggle "Archive downloads to a folder" → `archive.enabled`; folder row showing `archive.folder` + "Choose…" button → `pick_archive_folder` then `SetSetting archive.folder`; cache cap field (MiB) → `media_cache.cap_bytes` (default 5120). Desktop-first: the section renders as-is; no Android-specific gating beyond what existing sections do.
- [ ] **Step 3: Tests** — `StorageArchive.test.ts`: toggle writes `archive.enabled` via the settings command; cap field writes `media_cache.cap_bytes`; folder button invokes `pick_archive_folder` and writes `archive.folder` on a picked path, writes nothing on cancel. Run `( cd apps/alloy/ui && pnpm test )`.
- [ ] **Step 4: Verify** — `( cd apps/alloy/ui && pnpm check && pnpm test )` → PASS.

---

## Slice S8: ADR 0024

- **Files:** create `docs/decisions/0024-encrypted-local-archive.md`
- **Closes:** spec flag #5 (document)
- **Proof:** none (document); reviewer checks it against the spec's § Archive sections
- **Depends on:** nothing (write alongside; content fixed by the approved spec)

### Task 17: Write ADR 0024

- [ ] **Step 1: Write the ADR** — status accepted; amends ADR 0020's "Media | **never** mirrored" (`docs/decisions/0020-server-primary-sync.md:88`) for the encrypted **local** archive only (the sync server still never receives media); records the folder format (`<folder>/alloy/key.blob`, sharded `<2-hex-prefix>/<hmac-id>.<seq>.blob`, terminal manifest chunk), the key hierarchy (dedicated archive key pinned at epoch 0; keychain copy `alloy.archive.key.v1`; `key.blob` wrapped under the current master; re-wrap inside `reseal_after_revoke`; device-local pending re-wrap), and the owner amendment of 2026-12-10. Follow the existing ADR format in `docs/decisions/`.

---

## Slice summary (dependency order)

| Slice | Files (owned) | Findings | Proof | Depends on |
|---|---|---|---|---|
| S1 store | `crates/alloy-store/` | PERF-2, causes 3/5 | `cargo test -p alloy-store` | — |
| S2 sync | `crates/alloy-sync/` | (archive enables) | `cargo test -p alloy-sync` | — |
| S3 connector | `crates/alloy-connector/src/types.rs` | enables MEDIA-5 | `cargo test -p alloy-connector --features testing` | — |
| S4 telegram | `crates/alloy-telegram/src/mapping.rs` | MEDIA-5 | `cargo test -p alloy-telegram` | S3 |
| S5 engine | `crates/alloy-engine/` | MEDIA-2, MEDIA-5, PERF-2 | `cargo test -p alloy-engine --features testing` | S1, S2, S3 |
| S6 meta | `sidecars/alloy-meta/` | MEDIA-5 | `go vet ./... && go test ./...` | — |
| S7 ui | settings components + `src-tauri/src/archive.rs` | (exposure) | `pnpm check && pnpm test` | S5 |
| S8 adr | `docs/decisions/0024-*.md` | (document) | review | — |

Contract-changing tasks (marked in place): Task 1 (migration 0007), Task 4 (`Layer` wire tag), Task 6 (connector field), Task 8 + 12 + 13 (secret store + on-disk format + re-wrap protocol), Task 15 (NDJSON additive field).