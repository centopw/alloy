# Storage: bounded cache, real thumbnails, and an encrypted archive

Date: 2026-12-10. Status: approved by the owner on 2026-12-10 (answered "1"; § Approval record). Implementation plan: `docs/superpowers/plans/2026-12-10-storage-cache-archive.md`.
Sources for the problem statements: `shots/audit-media.md` (MEDIA-2, MEDIA-5) and `shots/audit-perf.md` (PERF-2), both round-1 audits in this swarm.

## Approval record (2026-12-10)

The owner approved this design in one go (answered "1" to the three questions the design's
done report asked). Recorded decisions:

1. **Change flags (§ Change flags): all four confirmed, as written.** Includes #2 MIGRATION
   (append-only migration 0007), #3 IRREVERSIBLE (delete existing `event_log` rows) and
   #4 MIGRATION (archive on-disk format + key material, now including the secret-store item
   `alloy.archive.key.v1`). #1 BREAKING is additive-optional in both directions.
2. **Revocation consequence: replaced by the keychain amendment (§ Key hierarchy).** The owner
   did not accept "archive permanently unreadable if the folder is unreachable at revocation".
   Instead the archive key is also stored in the OS secret store (`alloy.archive.key.v1`, same
   store and API as `master_key()`), `key.blob` stays the cross-device copy wrapped under the
   current master, and `reseal_after_revoke` re-wraps it — or records a device-local pending
   re-wrap when the folder is unreachable. Revocation must never make the archive unreadable on
   a device that holds the keychain copy.
3. **Coordinator defaults: accepted as written** — 5 GiB cache cap, mtime-based LRU eviction,
   thumbnail falls back to the full file when the network has none, archive opt-in and
   desktop-first.

Everything else in this document stands as decided in the sections below.

## Intent and why

A trial install reached 70+ GB. The code shows four causes:

1. **The media cache never evicts** [MEDIA-2]. `crates/alloy-engine/src/handlers/media.rs:71-134` (`get_media`) writes every fetched file to `<data dir>/media/<media_id>.<ext>` and keeps it forever. The only deletion paths are account delete (`handlers/accounts.rs`) and clear-all-data (`handlers/rooms.rs`), both via `clear_media_local_paths` (`crates/alloy-store/src/media.rs:94-120`). There is no size cap, no TTL, no LRU.
2. **The timeline downloads full-size files as "thumbnails"** [MEDIA-5]. `MediaView.svelte:86` calls `fetchPath('thumbnail')` for every visible image, but `GetMedia` ignores the `kind` argument (`handlers/media.rs:42-49`, the comment admits it). Both kinds are served from the same cache entry, so every grid tile is a full-resolution download.
3. **Cut-off downloads leave litter.** `get_media` downloads to `<media_id>.<uuid>.part` and renames on success (`media.rs:110-121`). A process killed mid-download leaves the `.part` file behind; nothing ever sweeps it.
4. **`event_log` doubles every write and is never read** [PERF-2]. Every chat, message, participant and read-marker mutation appends a JSON copy of the record (`crates/alloy-store/src/events.rs:61-70`; 18 call sites in `chats.rs` ×7, `messages.rs` ×9, `participants.rs` ×1, `read_markers.rs` ×1). The only readers of `events_since` / `latest_event_seq` are tests. The optional M6 gateway (ADR 0016) would run its own feed, so no planned consumer exists either.
5. **SQLite never gives space back.** `crates/alloy-store/src/migrate.rs:65-68` sets WAL, foreign keys, busy timeout and `synchronous=NORMAL`, but no `journal_size_limit`, no `auto_vacuum`, and no `VACUUM` anywhere.

Photos, videos and voice notes are already compressed on the network side; Telegram and Messenger keep originals. Re-compressing them buys little and costs a migration, so this design does not touch message or media encoding — it bounds what the device keeps.

## Goals

- The media cache has a size cap and evicts least-recently-opened files first.
- The timeline grid shows real thumbnails, not full-size originals.
- Orphan files (`.part` litter, files no row points to) are cleaned at startup.
- `event_log` stops growing.
- SQLite returns freed disk space to the OS.
- An optional, opt-in, encrypted archive lets the user keep every full-size download in a folder they choose (for example a Drive or Dropbox folder), and read from it before the network.

## Non-goals

- Compressing message text — coordinator call, owner may correct: small gain next to media, and it would need a migration.
- Mirroring media to the sync server. ADR 0020 keeps media off the server; this design amends that only for the local encrypted archive (§ Archive, ADR 0024).
- An Android archive UI. Desktop-first; Android later.
- A native S3 backend. A folder synced by rclone works today; S3 is a later backend behind the same interface.
- Re-encoding, transcoding or shrinking media.
- Changing the `media` row identity `(account_id, remote_ref)` or the download-retry logic in the Telegram connector.

## Anti-goals

These are the failure modes this design must not recreate:

- An unbounded cache in any mode, including "archive enabled" (the archive is a copy, not a reason to keep the cache).
- Serving full-size originals for thumbnail requests.
- Silent data loss: eviction or archive failure must never delete a file a `media` row still points to, and an archive write failure must never fail the user's download.
- Leaking archive contents or names: the archive folder must be safe to put in a cloud-synced folder.

## Constraints

- Store migrations are append-only and checksummed (`crates/alloy-store/src/migrate.rs`): never edit an applied migration; a schema change is a new migration.
- The AGPL sidecar (`sidecars/alloy-meta`) is never linked into Rust code. Anything the sidecar gains (the thumbnail field) is an NDJSON shape, consumed by `crates/alloy-sidecar`.
- No iOS. Archive is desktop-first; Android later.
- UI follows ADR 0001 (`docs/decisions/0001-ui-visual-language.md`): no emoji or decorative icons, plain words. The Settings additions are two controls: a folder picker and a toggle.
- Crypto is reused from `crates/alloy-sync`, not reinvented (§ Archive encryption).
- `remote_ref` stays opaque: the host stores it verbatim and must never parse it (`crates/alloy-connector/src/types.rs:69-71`).

## Approaches considered

**Cache only.** Bounded cache, no archive. Rejected by the owner: a user who wants their downloads kept has nowhere to keep them; eviction becomes data loss once the network copy is gone.

**Keep everything locally.** No cap. Rejected by the owner: this is exactly what produced 70+ GB.

**Both (picked).** Bounded cache for everyone, by default, plus an optional "archive to a folder" setting. The owner rejected cache-only and keep-everything; the bounded cache with an opt-in encrypted archive covers both users.

**Plain archive vs encrypted archive (picked: encrypted).** The folder is expected to live inside Google Drive or Dropbox, i.e. on a third party's disk. ADR 0020's zero-knowledge rules apply: sealed bodies, keyed-HMAC file names, so the folder reveals nothing. A plain folder would leak chat media and filenames to whoever syncs it.

## Design: bounded media cache

Decided by the coordinator (owner may correct):

- **Cap: 5 GiB by default**, stored in `settings.json` (`<data dir>/settings.json`, read/written by `crates/alloy-engine/src/handlers/settings.rs:188-236`, which already does atomic tmp+rename writes), changeable in Settings. `settings.json` is free-form JSON today, so new keys need no schema migration. The cap key and the `archive.*` keys (§ Archive) are per-device: add them to `DEVICE_LOCAL_SETTINGS` (`crates/alloy-engine/src/handlers/sync.rs:76`) so they are never mirrored to a sync server and never replaced by a settings import.
- **Eviction: least recently opened first.** Track recency by the file's mtime. On every cache hit (`get_media`'s cached branch, `media.rs:88-95`), touch the file with `std::fs::File::set_modified`. No schema change: the store already holds `local_path` per row.
- **Enforce the cap at startup and after each successful download.** Keep a running total of cache bytes in memory so a download does not need a full directory stat; when the total exceeds the cap, delete oldest-mtime files until it fits. Clear only the columns of the deleted file: a full-file eviction clears `local_path`, `sha256` and `fetched_at` together (they are written together, `crates/alloy-store/src/media.rs:62-64`); a thumbnail eviction clears `thumbnail_path` only — the full-file columns stay, and `thumbnail_ref` stays so the thumbnail can be re-fetched.
- **Scope: only top-level files in `<data dir>/media/`.** Never recurse into subdirectories: `media/voice/` holds sent voice notes (`handlers/media.rs:217-238`) and is not cache. The cap is global across accounts; the media dir is shared.
- **A file a row points to is never evicted while the row needs it** — eviction deletes the file and clears the row together, so "cache miss" always means "re-fetch or archive", never "broken reference".
- Race note: eviction can delete a file that was just renamed in. The next view re-fetches it. Harmless; no lock needed.

## Design: real thumbnails

Decided by the coordinator (owner may correct): one additive optional field carries thumbnails for both networks. The least invasive path:

- **Connector contract** (`crates/alloy-connector/src/types.rs`): add `#[serde(default)] thumbnail: Option<MediaRef>` to `MediaRef`. Additive and optional: old JSON still deserializes, old builds ignore the field, new builds see `None` from old connectors.
- **Telegram** (in-process, no protocol change): `MediaPointer` already carries `thumb` and `size` (`crates/alloy-telegram/src/mapping.rs:954-973`), and `pointer_location` already passes `thumb` as `thumb_size` to `InputPhotoFileLocation` (`mapping.rs:1075-1081`). So the connector encodes a second pointer for the same photo with a small thumbnail size and puts it in `thumbnail`. The host never parses `remote_ref`; the connector produces both pointers. Photos only: documents and videos carry no photo sizes, avatars are already small.
- **Messenger** (sidecar): the preview URL exists on the attachment rows but is not captured today. mautrix-meta v0.2610.0 attachment rows expose `PreviewUrl`, `PreviewUrlMimeType` and `PreviewUrlExpirationTimestampMs` (`pkg/messagix/table/attachments.go`). `sidecars/alloy-meta/tables.go` (`attachmentRef`) reads `PreviewUrl` into the new `thumbnail` field of the NDJSON media object (`protocol.go` `MediaRef` mirrors the Rust type). Encrypted (blob) attachments keep their media keys in `remote_ref` and have no fetchable preview; `thumbnail` stays `None` for them.
- **Preview URLs expire.** A thumbnail fetch that fails after expiry is non-fatal: fall back to the full file (today's behaviour, no regression). The sidecar does not refresh previews in this design.
- **Store** (MIGRATION): new migration `0007` adds three nullable columns to `media`: `thumbnail_ref TEXT` (the network's thumbnail reference, opaque), `thumbnail_mime TEXT` (the preview's own type — a Messenger `image/jpeg` preview on a `video/mp4` row must not be cached as `.mp4`), and `thumbnail_path TEXT` (the cached thumbnail file). `insert_media`'s upsert refreshes `thumbnail_ref` on conflict when the incoming reference is non-null, so rows created before 0007 pick up thumbnails on the next re-sync of that message; the cache columns stay untouched by inserts, as today.
- **Cache**: a thumbnail is cached beside its original as `<media_id>.t.<ext>` under the same row. `GetMedia { kind: Thumbnail }` serves `thumbnail_path` when set, fetching via `thumbnail_ref` when needed; when the row has no thumbnail or the fetch fails, it falls back to the full file. `kind: File` is unchanged. Thumbnails are small and never archived.
- **Flags**: BREAKING (connector contract + NDJSON gain an additive optional field; both directions stay compatible) and MIGRATION (append-only migration 0007, nullable columns only). Undo: a later migration drops the columns; reverting the field is safe both ways because unknown fields are ignored.

## Design: startup sweep

Decided by the coordinator (owner may correct). At engine open, before accounts restore:

1. Delete every `*.part` file under `<data dir>/media/` (top level only).
2. Delete every top-level file whose path is not referenced by any `media` row's `local_path` or `thumbnail_path`.
3. For every row whose cached file is gone, clear only that file's columns: `local_path` gone → clear `local_path`, `sha256`, `fetched_at`; `thumbnail_path` gone → clear `thumbnail_path` only.

Scope rules: never recurse into subdirectories (`media/voice/` is not cache); never touch paths outside the media dir; the file-exists check is the same one `get_media` already does (`media.rs:88-90`). The sweep deletes only files nothing references, so it loses no readable data; a later re-fetch restores anything evicted or cleared.

## Design: event_log containment

Decided by the coordinator (owner may correct):

- **Stop the growth: remove the 18 in-transaction `events::append` calls** in `chats.rs`, `messages.rs`, `participants.rs` and `read_markers.rs`. Keep the `append_event`, `events_since` and `latest_event_seq` API and the table, so nothing else breaks and a future consumer can still be pointed at the table.
- **Tests that assert mutation events must be updated**: `crates/alloy-store/tests/engine_api.rs` and `tests/store.rs` call `events_since` after mutations. They pin a contract with no production reader; update them to append explicitly or drop the event assertions.
- **Existing rows**: nothing reads them, and the M6 gateway runs its own feed (ADR 0016). Deleting them is a one-shot cleanup: `DELETE FROM event_log`, then the reclaim step (§ SQLite) to return the space. **This deletion cannot be undone — flagged IRREVERSIBLE; the owner confirms it in one go (§ Change flags).** Stopping the appends alone stops growth; the deletion only reclaims what is already there.

## Design: SQLite journal and space reclamation

Decided by the coordinator (owner may correct):

- **Add `PRAGMA journal_size_limit`** (suggest 64 MiB) to `configure()` in `crates/alloy-store/src/migrate.rs:65-68`. This bounds the WAL file; it is a per-connection runtime pragma, no migration.
- **Return freed space**: switching to incremental `auto_vacuum` needs one full `VACUUM`, which needs free disk about the size of the DB. Design: check `freelist_count * page_size`; when it exceeds a threshold (suggest 256 MiB) and free disk on the volume is at least the DB size, set `PRAGMA auto_vacuum = INCREMENTAL` first (the mode takes effect at the next VACUUM), run one `VACUUM`, and use `PRAGMA incremental_vacuum(N)` per connection from then on. Run this in the background after the engine starts — never inside `EngineContext::open`, which Tauri `block_on`s before the window is shown (`apps/alloy/src-tauri/src/lib.rs:207`) and which would freeze startup for a multi-GB database. When disk is tight, skip, log, and retry at a later startup. `VACUUM` rewrites the file but is crash-safe and loses no data; it is not flagged IRREVERSIBLE.

## Design: encrypted archive to a user folder

Owner decisions: bounded cache for everyone plus an optional archive; archive files are encrypted, consistent with ADR 0020. Coordinator decisions (owner may correct): desktop-first, folder picked with the tauri-plugin-dialog directory picker, every full-size file Alloy downloads is also written to the archive, a cache miss reads the archive before the network, thumbnails are not archived, native S3 later, an rclone-synced folder works now.

### Settings and enablement

- New `settings.json` keys: `archive.enabled` (bool) and `archive.folder` (path). The folder is chosen with the directory picker; Alloy validates it is writable and creates `<folder>/alloy/` if absent. No schema migration: `settings.json` is free-form JSON. Both keys are per-device and go into `DEVICE_LOCAL_SETTINGS` (§ Bounded media cache), so a sync-server settings import never enables the archive at a path that does not exist on the importing device.
- The archive is per-device state, not synced state. Losing the folder loses the archive copy; the cache and the networks remain.

### On-disk format

- `<folder>/alloy/key.blob` — the archive key, sealed (§ Key hierarchy).
- `<folder>/alloy/<2-hex-prefix>/<hmac-id>.<seq>.blob` — sealed chunks. The prefix shards the directory; `hmac-id` is `HMAC(addr_key, media_id)` in hex, as ADR 0020 names blobs (`HMAC(addr_key, logical_id)`, ADR 0020 §Decision 2), so folder contents reveal no media id, chat or file name. Both keys come from the archive key at a fixed epoch (§ Key hierarchy), so names never change across master rotations or epoch bumps.
- Chunks are addressed deterministically: `BlobAddr(Layer::Media, hmac_id, seq, 0)` with `seq` starting at 0. After the last data chunk, the writer seals one terminal **manifest chunk** (`seq = chunk_count`) holding `{chunk_count, total_plaintext_len, sha256 of the reassembled file}`. Reassembly reads data chunks `seq = 0, 1, 2, …`, then the manifest, and accepts the entry only when the manifest opens and the count, length and hash all match. A crash mid-write leaves a missing manifest or a mismatch: the entry reads as absent and is re-downloaded or re-backfilled — a truncated file is never served. No index file is needed because the filenames carry the grouping.
- `Layer` gains `Media = 7` (`crates/alloy-sync/src/blob.rs:48-54`): the decoder checks the layer tag, so a swap or relabel fails to decrypt, as ADR 0020 invariant 10 requires.

### Chunking

`blob::seal`/`blob::open` (`crates/alloy-sync/src/blob.rs:157-177`) cap a blob at `MAX_BLOB_BYTES` = 1 MiB (`blob.rs:32`) and pad to `PAD_CLASS` = 4096 (`blob.rs:29`). Files are therefore split into chunks whose sealed size stays under the cap: payload chunk size = the largest multiple of 4096 below `MAX_BLOB_BYTES` minus header and tag (builder computes it from the constants in `blob.rs`). Padding overhead is at most 4 KiB per chunk, under 0.5% at ~1 MiB chunks.

### Key hierarchy

Reused from `crates/alloy-sync`, nothing new invented:

- **A dedicated archive key**: 32 random bytes, generated on first archive use and kept in the OS secret store as `alloy.archive.key.v1` (§ Rotation safety). It is its own `MasterKey` (`MasterKey::from_bytes`) with a ring pinned at epoch 0 (`BlobKeyRing::new(.., [0])`): chunks are sealed under `archive_key.blob_key(0)` and named with `archive_key.addr_key(0)` — the existing per-epoch derivations (`crates/alloy-sync/src/keys.rs:68-74`). Because the archive key never changes, names and sealing keys survive every master rotation; only the wrap of `key.blob` changes.
- `key.blob` is the archive key wrapped under the account master's blob key (`master.blob_key(0)`). The account master key comes from `master_key()` (`crates/alloy-engine/src/handlers/sync.rs:2343`), created on first use, secret `alloy.sync.master_key.v1`; ADR 0020's 24-word phrase wraps it with argon2id, so a new device recovers it.
- **Keychain copy (owner amendment, 2026-12-10):** the archive key is also stored in the OS
  secret store, using the same store and API as `master_key()`
  (`crates/alloy-engine/src/handlers/sync.rs:2343`, secret `alloy.sync.master_key.v1`): secret
  `alloy.archive.key.v1`, next to it, created on first archive use. `key.blob` in the folder
  stays the cross-device copy, wrapped under the current master (`master.blob_key(0)`).
- **Rotation safety:** revocation does not keep the old master. `reseal_after_revoke`
  (`crates/alloy-engine/src/sync/mod.rs:643-679`) generates a new master, stores it, and drops
  the old one. Re-wrapping `key.blob` under the new master is a step inside that flow, done
  before the old master is discarded; chunks need no work because their keys are archive-derived.
  When the archive folder is unreachable at revocation time, the revocation records a
  device-local pending re-wrap (a `DEVICE_LOCAL_SETTINGS` key, e.g. `archive.pending_rewrap`);
  the archive writer re-wraps `key.blob` from the keychain copy the next time the folder is
  reachable, before writing anything else. Revocation must never make the archive unreadable on
  a device that holds the keychain copy.
- **Remaining edge case, stated plainly:** a device without the keychain copy (no
  `alloy.archive.key.v1` entry) reads the archive only through `key.blob` under the current
  master — so it depends on a re-wrap landing (by a device that holds the keychain copy) before
  it can read entries sealed before the rotation.
- File names use `HMAC(archive_key.addr_key(0), media_id)`, so neither the folder nor a cloud provider can enumerate or correlate entries, and the names are stable for the life of the folder.

### Read and write paths

- **Write is a background task, never inline.** After a successful download and rename into the cache, if the archive is enabled the file is queued; a background task chunks, seals and writes each chunk (`<name>.tmp` then rename). `GetMedia` returns as soon as the cache entry exists — a multi-GB video must not wait for a second copy. An archive failure logs a warning and never fails the download. An interrupted write leaves an incomplete chunk set, which the manifest check reads as absent; the background pass re-queues incomplete cache files at startup and periodically, so restarts self-heal.
- **What gets archived**: only full-size (`kind: File`) downloads of message attachments. Avatars are excluded — they are small, fetched at thumbnail size, and thousands of profile pictures would pollute a cloud folder; the writer skips any media id referenced as `avatar_media_id` by a chat or participant. The thumbnail fallback path (a thumbnail request with no `thumbnail_ref`) never reads from or writes to the archive: it fetches from the network as today, so a grid tile never reassembles gigabytes.
- **Read**: on a cache miss with the archive enabled, reassemble from chunks (manifest-checked) and write the result into the cache as a normal entry (subject to eviction). Only then, if the archive has no complete copy, go to the network — and archive what the network returned.
- **Backfill on first enable**: enabling the archive on an existing library runs a one-time background pass that copies existing cache files (same scope rules: message media, no avatars, no thumbnails) into the archive. Resumable, logged, never blocks the UI. Without it, eviction would delete files the user just opted to keep.
- **Thumbnails are never archived** (owner decision). They stay cache-only.
- **Account deletion purges the archive**: account delete and clear-all-data enumerate the account's media rows first, compute their HMAC names, and delete the archive files before the rows go. If the folder is unreachable at that moment, warn and document the orphaned entries — the user can delete the folder; the app cannot enumerate them afterwards.
- The folder writer sits behind a small trait (write/read/list by name) so a native S3 backend can be added later without touching the format or the crypto.

### ADR 0024

ADR 0020 says media is **never** mirrored (`docs/decisions/0020-server-primary-sync.md:88`). This design amends that for the encrypted local archive only: the sync server still never receives media. The builder writes `docs/decisions/0024-encrypted-local-archive.md` as part of this work; it states the amendment, the folder format, and the key hierarchy above.

## Change flags

Every change that is BREAKING, IRREVERSIBLE or MIGRATION, listed together so the owner can confirm them in one go. Everything else in this doc is additive behaviour with no flag.

| # | Change | Flag | Touches | Undo |
|---|--------|------|---------|------|
| 1 | `MediaRef.thumbnail` optional field; NDJSON media object gains `thumbnail` | BREAKING (additive optional field; both directions compatible) | `crates/alloy-connector/src/types.rs`, `sidecars/alloy-meta/protocol.go` + `tables.go`, `crates/alloy-telegram/src/mapping.rs` | Revert the field; unknown fields are ignored, so old and new builds interoperate |
| 2 | `media` table gains nullable `thumbnail_ref`, `thumbnail_mime`, `thumbnail_path` | MIGRATION (append-only 0007, nullable columns only) | `crates/alloy-store/migrations/0007_*.sql`, `migrate.rs` list | A later migration drops the columns, or leave them unused |
| 3 | Delete existing `event_log` rows (one-shot cleanup after appends stop) | IRREVERSIBLE (rows are gone; nothing reads them) | store DB | None — that is the point; keep the appends-stop change if the owner declines |
| 4 | Archive on-disk format (chunks + manifest, `key.blob`, fixed epoch 0), `Layer::Media`, secret-store item `alloy.archive.key.v1` (keychain copy of the archive key) | MIGRATION (new on-disk format, new key material, new secret-store item) | `crates/alloy-sync/src/blob.rs` (Layer), new archive module, `settings.json` keys, `DEVICE_LOCAL_SETTINGS`, engine secret helpers next to `master_key()` | Delete the folder (loses the archive copy only; cache and networks remain) — deleting user data is IRREVERSIBLE for the archive |
| 5 | ADR 0024 | — (document) | `docs/decisions/0024-encrypted-local-archive.md` | Revert the document |

Not flagged, for the record: cache cap and eviction (deletes only files nothing references; recoverable from network or archive); startup sweep (deletes orphan `.part` and unreferenced files only); removing the `event_log` appends (no production reader); `journal_size_limit` and `VACUUM`/`auto_vacuum` (runtime pragmas; `VACUUM` is crash-safe and needs free disk ≈ DB size, checked before running).

## Verification per part

- **Cache cap and eviction**: engine unit test (`cargo test -p alloy-engine --features testing`): fill the cache past a small test cap, assert the oldest-mtime file is deleted, its row's `local_path` cleared, and that touching a file (newer mtime) moves it to the back of the eviction order. Measurement: `du -sh <data dir>/media` stays under the cap after a burst of downloads.
- **Thumbnails**: Telegram mapping test — a photo produces a `thumbnail` pointer whose `thumb_size` is the small rendition; engine test — `GetMedia { kind: Thumbnail }` returns the `.t.` path, and falls back to the full file when `thumbnail_ref` is `None`. Sidecar test (`cargo test -p alloy-sidecar --features fake-sidecar` plus a Go test in `sidecars/alloy-meta`): an attachment with `PreviewUrl` yields a `thumbnail` field; an encrypted attachment yields `None`.
- **Startup sweep**: test — plant a `*.part` file, an orphan file, and a row whose file is missing; run the sweep; assert the litter is gone, referenced files survive, `media/voice/` is untouched, and the stale row's columns are cleared.
- **event_log**: test — after mutations, `SELECT COUNT(*) FROM event_log` is unchanged; the DB size stays stable across a simulated sync session (PERF-2's metric). Updated store tests pass.
- **SQLite**: test — `PRAGMA journal_size_limit` is set after `configure()`; on a bloated DB (insert, delete, no vacuum) the reclaim path shrinks `freelist_count` and the file size; with insufficient free disk it skips and logs.
- **Archive**: `alloy-sync`-level test — seal/open round-trip of a chunked file across the 1 MiB boundary; a missing or mismatched manifest chunk reads as absent (truncation test); chunks sealed at epoch 0 still open after a master rotation and after re-wrapping `key.blob` under a new master (rotation-safety requirement); folder listing contains only HMAC names and sealed blobs (no plaintext ids or names); cache-miss-reads-archive test — with the archive on and the cache cleared, `GetMedia` returns the archived bytes without a network call; archive-write-failure test — the download still succeeds; avatar and thumbnail-fallback files are never written to the folder; revocation-with-unreachable-folder test — revoke while the archive folder is unreachable and the archive still opens (the keychain copy `alloy.archive.key.v1` carries the key); after the folder returns, the pending re-wrap runs and `key.blob` opens under the new master.

## What is left to the builder

- Exact chunk payload constant (compute from `blob.rs` header constants; keep sealed size < `MAX_BLOB_BYTES`).
- Where the sweep and eviction hooks live: engine open path (`EngineContext::open` / `AppEngine::new`) and after each download in `get_media`; whether eviction keeps a running byte total in memory (suggested) or stats the directory.
- Where the background archive task, the restart re-queue pass and the first-enable backfill live (engine actor task vs a dedicated spawn); the manifest payload shape is the builder's as long as it pins chunk count, total length and the file hash.
- The Settings UI component placement for the two archive controls and the cap field, following ADR 0001.
- Updating the `alloy-store` tests that assert mutation events.
- Writing ADR 0024.
- The `settings.json` key names above are suggestions; the builder may refine them as long as they stay free-form JSON and stay in `DEVICE_LOCAL_SETTINGS`.

## References

- `shots/audit-media.md` — MEDIA-2, MEDIA-5 (round-1 audit).
- `shots/audit-perf.md` — PERF-2 (round-1 audit).
- `docs/decisions/0020-server-primary-sync.md` — zero-knowledge rules, HMAC names, media-never-mirrored line.
- `docs/decisions/0016-on-device-connectors.md` — M6 gateway is post-milestone and runs its own feed.
- `docs/decisions/0001-ui-visual-language.md` — UI rules for the Settings additions.