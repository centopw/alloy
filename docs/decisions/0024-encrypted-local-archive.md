---
id: adr-0024-encrypted-local-archive
type: architecture-design
status: accepted
title: "ADR 0024: Encrypted local archive for downloaded media"
parent: alloy-architecture
depends-on:
  - adr-0020-server-primary-sync
  - adr-0019-desktop-secret-storage
  - adr-0021-tiered-local-secret-storage
tags: [adr, architecture, media, storage, crypto, sync]
---

# 0024: Encrypted local archive for downloaded media

- Status: accepted (2026-12-10)
- Date: 2026-12-10
- Amends: ADR 0020's "Media is **never** mirrored". The sync server still never receives media;
  this record adds a local, user-folder copy only.
- Design: `docs/superpowers/specs/2026-12-10-storage-cache-archive-design.md` (owner-approved
  2026-12-10). Plan: `docs/superpowers/plans/2026-12-10-storage-cache-archive.md`.

## Context

The media cache is bounded (5 GiB, mtime LRU) so a long-lived library stays under a disk budget.
Eviction is therefore normal, and for media that the network no longer serves — a deleted
attachment, an expired Messenger URL, a Telegram temporary file — eviction is data loss.

The user asked for a way to keep downloads. The obvious answer, "put the files in a folder", is
not safe by default: the folder is expected to live inside a cloud-synced directory (Drive,
Dropbox, an rclone mount), i.e. on a third party's disk, and plain files would hand that party the
chat media and its filenames. ADR 0020's zero-knowledge rules already describe how Alloy keeps
data opaque to a hostile byte store; the archive is the same shape, applied to a folder instead of
a server.

## Decision

Add an **optional, opt-in, encrypted archive**: every full-size media download is also written to a
folder the user chooses, as sealed chunks under keyed-HMAC names. The archive is desktop-first
(the folder picker and settings land with the desktop app; Android follows). It is per-device
state, never synced: the sync server still receives no media of any kind.

### Folder format

```
<folder>/alloy/key.blob                              the archive key, sealed
<folder>/alloy/<2-hex-prefix>/<hmac-id>.<seq>.blob   sealed chunks (seq = 0, 1, 2, ...)
```

- `hmac-id` = `HMAC-SHA256(archive_key.addr_key(0), media_id)` in hex, the same addressing scheme
  ADR 0020 uses for server blobs. The first two hex characters shard the directory. Neither the
  folder nor a cloud provider can enumerate or correlate entries; the names are stable for the
  life of the folder.
- Each file is a plain `alloy-sync` blob: `header || ChaCha20-Poly1305(padded body)`, AAD bound to
  `(Layer::Media, hmac-id, seq, epoch = 0)`. A chunk copied to another slot, or relabelled to
  another layer, fails to decrypt (ADR 0020 invariant 10).
- Files are split at `CHUNK_PAYLOAD_LEN`, the largest multiple of `PAD_CLASS` (4 KiB) whose sealed
  form (worst-case header + 16-byte tag + padding) still fits `MAX_BLOB_BYTES` (1 MiB). A chunk is
  written as `<name>.tmp` and renamed, so a reader never sees a partial file under a live name.

### Manifest and absence

After the last data chunk the writer seals one terminal manifest chunk at `seq = chunk_count`,
holding `{chunk_count, total_plaintext_len, sha256}` of the reassembled file. A reader lists the
entry's `<hmac-id>.<seq>.blob` files, takes the highest `seq` as the manifest, opens it, and
accepts the entry only when the count, length and hash all match.

An entry that is missing a chunk or the manifest, whose manifest does not describe the observed
chunk set, or whose reassembled bytes fail the length/hash check reads as **absent** and is
re-fetched. A truncated file is never served. A crash mid-write therefore costs a re-download, not
a corrupt file, and the writer's restart pass re-queues incomplete cache files.

### Key hierarchy

Reused from `crates/alloy-sync`; nothing new is invented.

| Material | Where it lives |
|---|---|
| Archive key (32 random bytes) | OS secret store, `alloy.archive.key.v1` (same store and API as `alloy.sync.master_key.v1`, ADR 0019/0021) |
| Same archive key, cross-device copy | `<folder>/alloy/key.blob`, sealed under the account master's `blob_key(0)` |
| Chunk AEAD key | `archive_key.blob_key(0)` |
| Chunk name key | `archive_key.addr_key(0)` |
| Chunk/manifest epoch | always 0 |

The archive key is its own `MasterKey` with a `BlobKeyRing` pinned at epoch 0. Because it never
changes, a master rotation or an epoch bump renames nothing and re-seals no chunk; only the wrap in
`key.blob` changes. Revocation re-wraps `key.blob` under the new master before the old master is
discarded; when the folder is unreachable at that moment the revocation records a device-local
pending re-wrap (`settings.json`, device-local) and the archive writer performs it the next time the
folder is reachable, before writing anything else. A device that holds the keychain copy can always
read the archive, so revocation never strands it on that device.

A device without the keychain copy reads the archive only through `key.blob` under its current
master, so it depends on a re-wrap landing first. This is stated as the known limit of the design.

### Scope of what is archived

- Only full-size (`kind: File`) downloads of message attachments.
- Not avatars (thousands of profile pictures would pollute a cloud folder) and not thumbnails.
- The thumbnail-fallback path never reads or writes the archive, so a grid tile never reassembles
  a multi-gigabyte file.
- Reads go to the archive only on a cache miss, and the result is written back into the cache as a
  normal evictable entry.
- Enabling the archive on an existing library runs a resumable background backfill with the same
  scope rules.
- Account deletion and clear-all-data compute the account's entry names and delete the archive
  files before the rows go. If the folder is unreachable, the orphaned entries are documented as
  undeletable by the app afterwards; the user deletes the folder.

### Settings

`archive.enabled` and `archive.folder` live in `settings.json` (free-form JSON, no schema
migration) and are device-local: they are in `DEVICE_LOCAL_SETTINGS`, so a settings import from the
sync server never enables the archive at a path that does not exist on the importing device.

## Threat model, as acceptance criteria

| # | Invariant | Verified by |
|---|---|---|
| 1 | A synced folder reveals no media ids, chat or file names | names are HMAC hex; `names_are_stable` asserts a 64-hex name, a 2-hex shard and that no plaintext id appears |
| 2 | The folder holds no plaintext | every file is a sealed blob; `chunk_payload_len_below_cap` and `roundtrip_across_mib_boundary` exercise real seal/open |
| 3 | A relocated or relabelled chunk does not decrypt | blob AAD + layer tag; `media_layer_round_trips_and_rejects_a_relabel` |
| 4 | A crash or truncation never yields a partial file | `truncated_entry_reads_absent`, `manifest_pins_shape` |
| 5 | A master rotation does not invalidate archive entries | chunk keys are derived from the archive key at epoch 0, not the master |
| 6 | The sync server still receives no media | `Layer::Media` is a local numbering; no upload path names it |

## Consequences

- Signed-in devices can keep downloads beyond the cache cap without giving the storage provider
  readable content, and a cache miss can still be served offline.
- The folder is seconds-source-of-truth for nothing: losing it loses the archive copy only. The
  cache and the networks remain.
- Archive write failure never fails the download: the write is a background task, and a failure
  logs a warning.
- `Layer::Media` extends the authenticated layer namespace. It is additive: old readers reject
  tag 7 as unknown rather than misreading it, and it is never sent to a server.
- New dependency edge: `hmac 0.12` on `alloy-sync` (already in the lockfile through `hkdf`, and
  used directly by `alloy-engine`). No new crate enters the graph; the primitives stay RustCrypto.

## Alternatives considered

- **Plain files in the folder.** Rejected: the folder is on a third party's disk, so it would leak
  the media and its filenames. It also makes names unstable and the folder enumerable.
- **Cache-only, no archive.** Rejected: eviction becomes data loss for media the network no longer
  serves.
- **Keep everything, unbounded.** Rejected: unbounded disk growth, and it does not answer "put my
  downloads where I can find them".
- **Mirror media to the sync server.** Rejected: ADR 0020's rule stands; the server never holds
  attachment bytes.
- **One SQLite index for the archive.** Rejected: an index is a second source of truth that can
  desync from the folder; the manifest chunk plus the filename grouping makes each entry
  self-verifying and copy-safe.

## Slices

- `alloy-sync`: `Layer::Media`, chunk/manifest/naming primitives (`crates/alloy-sync/src/archive.rs`).
- `alloy-engine`: cache cap and eviction, startup sweep, archive writer, keychain copy, wiring.
- `alloy-ui` + `src-tauri`: the two settings controls and the folder picker.
