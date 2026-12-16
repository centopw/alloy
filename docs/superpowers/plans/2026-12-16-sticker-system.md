# Sticker System Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. In this repo, tasks run as Loom swarm agents. Swarm sandboxes cannot write `.git`, so each task's **Commit** step is a hand-off: the agent lists its paths and message, and the orchestrator commits.

**Goal:** One sticker library (Telegram packs plus a device-local Saved pack) in a side panel, sendable to every Telegram and Messenger chat in the best form that chat accepts. Animated Telegram stickers are converted on device to animated WebP for encrypted Messenger chats.

**Architecture:**
- The store keeps packs, stickers and a recent list (migration 0010).
- Connectors report the library (Telegram) and pick the send form from an `OutgoingSticker` that carries every form the engine has.
- The engine owns library sync, save, import, send and the libwebp encode.
- The webview draws animation frames and hands them over as PNG temp files through the existing `write_temp_file` command.
- The UI is a side panel in the chat info panel's slot.

**Tech Stack:** Rust (grammers 0.12, rusqlite store, `image` 0.25, `webp-animation` over `libwebp-sys`), Go (mautrix-meta messagix, whatsmeow), Svelte 5 + TypeScript, `lottie-web` canvas build, Tauri 2.

**Spec:** `docs/superpowers/specs/2026-12-16-sticker-system-design.md` (approved 2026-12-16). Mockup: `docs/superpowers/specs/2026-12-16-sticker-panel-mockup.html`, option C.

## Global Constraints

- **Store:** the next migration is `0010`; migrations are append-only. Register it in `crates/alloy-store/src/migrate.rs` `MIGRATIONS`.
- **Architecture:** Messenger code stays in the AGPL sidecar `sidecars/alloy-meta`, never linked into Apache-2.0 crates. The sidecar `PROTOCOL_VERSION` stays `1`; every wire change is additive with `serde(default)` / `omitempty`.
- **libwebp:** BSD-3-Clause, built from source through `libwebp-sys` (via `webp-animation`). It must build for macOS arm64/x64, Windows, Linux and Android.
- **Conversion limits:** frames at most 512×512, at most 30 fps, at most 3 s. Output budget **500 000 bytes**. If over budget, lower quality first, then frame rate, then size.
- **Recent:** one Alloy-wide list, capped at **20**, seeded once from Telegram's recent stickers.
- **Saved:** belongs to the device. Logout keeps Saved stickers and their files and clears only the departed account's network reference. Only "Clear all data" removes them.
- **Files:** Telegram pack files live in the media cache (evictable). Saved, imported and converted files live in `<data dir>/stickers/`, outside the cache cap.
- **Panel:** grid tiles are still thumbnails; only the hovered or focused tile animates. Reactions keep their own popover.
- **UI rules:** ADR 0001: no decorative icons or emoji in chrome; pack icons are content. Every sticker button's accessible name is its emoji and pack title. Every string goes in `en.ftl` and `vi.ftl`.
- **Privacy:** seeds, tests and docs use only Alloy's demo cast and self-made assets (`mock/stickers.ts`). Never use real chat content.
- **Build:** `CARGO_TARGET_DIR=/tmp/alloy-target`. Run `just sidecar` before any `alloy-app` build. Gates per `AGENTS.md`.

## Plan-level calls (the owner should check these; they refine the spec)

1. **Animated WebP import (spec non-goal adjusted).** An imported WebP that is already animated and already fits (at most 512 px, at most 500 000 bytes) is kept as-is, as an animated sticker. Any other import becomes a still image. This costs no decode, and it gives Gate B a real path to send a hand-made animated sticker before conversion is built.
2. **Gate order.** Spike 2 (WebKit alpha) runs in Round 1, offline. Spikes 1 and 3 need the real send path, so they run as **Gate B** after Round 2, through `alloy-bridge` against the owner's data, with the installed app quit and the owner's permission. If Gate B fails, Round 3 builds the still-frame fallback instead of the animated path. Received encrypted stickers give no evidence either way: all 21 cached are still WebP.

## Review Focus

1. **Expired Telegram file reference on a send by reference** (`FILE_REFERENCE_EXPIRED`). Expected: refresh the set with `getStickerSet` and retry once. Test in Task 3.
2. **A pack sticker whose cached file was evicted, sent to Messenger.** Expected: the engine fetches it again before conversion and the send succeeds. Test in Task 5.
3. **The same animated sticker tapped twice while converting.** Expected: one conversion and two sends, in order. Test in Task 7.
4. **A sticker removed from Telegram while it is in Recent or on screen.** Expected: the Recent entry disappears through the cascade and the panel re-renders without error. Tests in Tasks 1 and 7.
5. **Import of a bad file** (over 20 MB, not an image, a renamed PDF). Expected: rejected with a clear error and nothing left in `<data dir>/stickers/`. Test in Task 5.

## Real-world tests (owner's rule, `AGENTS.md` item 9)

Every task tests the conditions real use brings, written before the passing case. The Review Focus list above is the minimum, not the whole. Each task's brief names its own cases. These apply to every task:

| Task | Hostile cases it must test |
|---|---|
| 1 store | 200 packs × 120 stickers in one transaction (under 2 s); a re-sync that changes nothing; a sync racing a Recent touch on a deleted sticker; migration 0010 on a store with existing data; 300+ character titles and emoji with RTL, combining and zero-width characters; repeated and empty calls |
| 2 contract | JSON from older versions without the new fields; a sidecar payload missing every optional field |
| 3 Telegram | the connection drops partway through a sync; `FLOOD_WAIT` on a later set; a set removed between list and fetch; deleted or non-sticker documents in favourites and recents; 200 sets; a send while disconnected; a reference that expires twice |
| 4 Messenger | the connection drops during upload or send, leaving no stale txn; the echo arrives twice or early; a missing, 0-byte, truncated or mislabelled file; every form empty; the largest int64 catalogue id |
| 5 engine | an offline send that goes out on reconnect; a restart with a sticker in flight; a failed sync leaving the store unchanged; a burst of 100 change events causing at most 2 syncs; logout during a sync or send; failed downloads and bad imports leaving nothing behind; 20 rapid sends in order; a sticker removed while queued; `ListStickers` on 24 000 stickers in under 300 ms |
| 6 conversion | 90 frames at 512 px within budget; a corrupt or missing frame; an unwritable folder; the app quitting mid-conversion, leaving no `.part` or frame files on next start; two conversions of different stickers at once |
| 7 UI | the panel with 200 packs and 24 000 stickers stays responsive (render sections lazily, tiles still); 300+ character pack titles truncate without breaking layout; 390 px phone width; Vietnamese strings; keyboard only and screen reader names; 20 rapid taps; conversion failing or the window hiding mid-conversion; an offline send; memory stays bounded after scrolling the whole library back and forth (`just webkit-media-memory` style check, every tile media element uses `releaseMedia`) |
| 8 preview | seed a 200-pack library, a 300-character pack title, and a send that fails, so the hostile cases are visible in `pnpm dev` |

## Execution rounds

| Round | Tasks | Agents (harness) |
|---|---|---|
| 1 | 1 store, 2 contract and protocol, 0 spike 2 | store (codex), contract (codex), spike (agy), reviewer (omp) |
| 2 | 3 Telegram, 4 Messenger, 5 engine | telegram (codex), meta (agy), engine (codex), reviewer (omp) |
| Gate B | spikes 1 and 3, live, with the owner | orchestrator |
| 3 | 6 conversion, 7 UI, 8 mock and seed | convert (codex), ui (agy), seed (agy), reviewer (omp) |
| 4 | 9 release-build and live checks | orchestrator, with the owner |

---

### Task 0: Spike 2: WebKit keeps a VP9 sticker's alpha on a canvas

**Files:**
- Create: `docs/spikes/2026-12-16-stickers.md`. It is the spike log; Gate B appends to it.
- Scratch only, deleted after: a test page and a VP9-alpha `.webm` made with `ffmpeg -pix_fmt yuva420p`.

- [ ] **Step 1:** Build a page that plays the alpha `.webm` in a `<video>`, draws frame 0 to a 512×512 canvas, and prints `getImageData(2, 2, 1, 1).data[3]`, the alpha of a corner pixel outside the figure.
- [ ] **Step 2:** Open it in Safari (WebKit, the engine of the macOS WebView) and in Chrome (Chromium, the engine of Android's WebView). Record each alpha value. `0` means the transparency survives.
- [ ] **Step 3:** Write the results, the browser versions and a verdict for each platform in the spike log. If WebKit reports `255`, write: "macOS: video stickers convert to a still frame". Task 7 reads this line.
- [ ] **Step 4: Commit:** `docs/spikes/2026-12-16-stickers.md`, message `docs(spikes): record webkit video-sticker alpha result` + `Refs #136`.

### Task 1: Store: migration 0010 and sticker queries

**Files:**
- Create: `crates/alloy-store/migrations/0010_stickers.sql`, `crates/alloy-store/src/stickers.rs`
- Modify: `crates/alloy-store/src/migrate.rs` (register 0010), `src/lib.rs` (`mod stickers;` and re-exports), `src/model.rs` (records), `src/chats.rs` and `ChatUpsert` (`stickers_as_photos`), `src/media.rs` and `NewMedia`/`MediaRecord` (`catalogue_sticker_id`)
- Test: `crates/alloy-store/src/stickers.rs` (`#[cfg(test)]`), plus the existing migration checksum test

**Interfaces:**
- Produces. The schema:
  - `sticker_packs(pack_id TEXT PK, account_id TEXT NULL REFERENCES accounts ON DELETE CASCADE, kind TEXT CHECK IN ('telegram_set','telegram_favourites','telegram_recent','saved'), remote_set_id TEXT, short_name TEXT, title TEXT NOT NULL, position INTEGER NOT NULL, remote_hash TEXT, UNIQUE(account_id, kind, remote_set_id))`
  - `stickers(sticker_id TEXT PK, pack_id REFERENCES sticker_packs ON DELETE CASCADE, position INTEGER NOT NULL, remote_id TEXT, emoji TEXT, format TEXT CHECK IN ('static','lottie','video'), width INTEGER, height INTEGER, native_ref TEXT, native_account_id TEXT REFERENCES accounts ON DELETE SET NULL, catalogue_id TEXT, media_id TEXT, file_path TEXT, animated_path TEXT, still_path TEXT, created_at INTEGER NOT NULL)`
  - `sticker_recent(sticker_id TEXT PK REFERENCES stickers ON DELETE CASCADE, used_at INTEGER NOT NULL)`
  - `ALTER TABLE chats ADD COLUMN stickers_as_photos INTEGER NOT NULL DEFAULT 0`
  - `ALTER TABLE media ADD COLUMN catalogue_sticker_id TEXT`
- Produces. `Store` methods:
  - `replace_account_sticker_packs(&self, account_id: &str, packs: Vec<NewStickerPack>) -> Result<(), StoreError>`. Upserts by `(account_id, remote_id)` so `animated_path`/`still_path` survive a re-sync, and deletes packs and stickers the sync no longer lists.
  - `sticker_library(&self) -> Result<Vec<StickerPackRecord>, StoreError>`. Each record carries its stickers. Order: `saved`, then `telegram_favourites`, then `telegram_set` by `position`; `telegram_recent` is excluded.
  - `recent_stickers(&self, limit: u32) -> Result<Vec<StickerRecord>, StoreError>`, newest first.
  - `touch_recent_sticker(&self, sticker_id: &str, at: i64) -> Result<(), StoreError>`. Keeps at most 20 rows.
  - `seed_recent_if_empty(&self, sticker_ids: &[String], at: i64) -> Result<(), StoreError>`
  - `insert_saved_sticker(&self, sticker: NewSavedSticker) -> Result<String, StoreError>`. Creates the single `saved` pack on first use.
  - `get_sticker(&self, sticker_id: &str) -> Result<Option<StickerRecord>, StoreError>`
  - `delete_sticker(&self, sticker_id: &str) -> Result<Option<StickerRecord>, StoreError>`
  - `set_sticker_conversion(&self, sticker_id: &str, animated_path: Option<&str>, still_path: &str) -> Result<(), StoreError>`
  - `forget_account_stickers(&self, account_id: &str) -> Result<Vec<String>, StoreError>`. Returns the converted file paths of that account's pack stickers. On Saved stickers it sets `native_ref = NULL` and `native_account_id = NULL`. Call it before the account row is deleted.
- Produces. Types:
  - `StickerFormat { Static, Lottie, Video }`
  - `StickerPackKind { TelegramSet, TelegramFavourites, TelegramRecent, Saved }`
  - `StickerRecord`, `StickerPackRecord`, `NewStickerPack { kind, remote_set_id, short_name, title, position, remote_hash, stickers: Vec<NewPackSticker> }`, `NewPackSticker`, `NewSavedSticker`, all in `model.rs`

- [ ] **Step 1: Write the failing tests** in `stickers.rs`:
  - `migration_0010_applies_and_keeps_checksums`: open in memory; `pragma table_info(stickers)` lists `animated_path`.
  - `resync_keeps_conversions`: replace with sticker `remote_id = "d1"`; `set_sticker_conversion` on it; replace again with the same `d1`; `get_sticker` still has `animated_path == Some(..)`.
  - `resync_drops_missing_and_cascades_recent`: replace with `d1`, `d2`; touch recent `d2`; replace with `d1` only; `recent_stickers(20)` is empty.
  - `recent_is_capped_at_20`: touch 25 stickers; `recent_stickers(50).len() == 20`, newest first.
  - `library_order_is_saved_favourites_sets`: assert the order of kinds.
  - `forget_account_keeps_saved_and_clears_native_ref`: a saved sticker with `native_account_id = A`; `forget_account_stickers(A)`; delete account `A`; the saved sticker still exists, `native_ref` is `None` and `file_path` is unchanged.
- [ ] **Step 2: Run** `cargo test -p alloy-store stickers`. Expected: compile failure or FAIL.
- [ ] **Step 3: Implement** the migration and methods with the signatures above, following `media.rs` / `chats.rs` patterns. `ChatUpsert` gains `stickers_as_photos: bool` and `NewMedia` gains `catalogue_sticker_id: Option<String>`; update every constructor in the workspace.
- [ ] **Step 4: Run** `cargo test -p alloy-store` and `cargo clippy -p alloy-store --all-targets -- -D warnings`. Expected: PASS, no warnings.
- [ ] **Step 5: Commit:** the paths above, message `feat(store): add sticker library tables (migration 0010)` + `Refs #136`.

### Task 2: Connector contract and engine protocol

**Files:**
- Modify: `crates/alloy-connector/src/types.rs`, `src/connector.rs`, `src/fake.rs`, `src/lib.rs` (re-exports)
- Modify: `crates/alloy-protocol/src/lib.rs`; regenerate `apps/alloy/ui/src/lib/generated/protocol.ts` with `cargo run -p alloy-protocol --bin generate-types` (never hand-edit)
- Test: `crates/alloy-connector/tests/` (serde round-trips), `crates/alloy-protocol` tests

**Interfaces:**
- Produces, in `alloy-connector`:
  - `RemoteChat.stickers_as_photos: bool`, with `#[serde(default)]`
  - `MediaRef.catalogue_sticker_id: Option<String>`, with `#[serde(default)]`
  - `StickerFormat { Static, Lottie, Video }`, serde `snake_case`
  - `RemoteSticker { remote_id: String, remote_ref: String, media: MediaRef, emoji: Option<String>, format: StickerFormat }`. `remote_id` is stable (the document id); `remote_ref` is opaque, sends natively on its own account, and may change.
  - `RemotePackKind { Set, Favourites, Recent }`
  - `RemoteStickerPack { kind: RemotePackKind, remote_set_id: Option<String>, short_name: Option<String>, title: String, hash: Option<String>, stickers: Vec<RemoteSticker> }`
  - `StickerLibrary { packs: Vec<RemoteStickerPack> }` (Default)
  - `OutgoingSticker { native_ref: Option<String>, set_short_name: Option<String>, catalogue_id: Option<String>, file: Option<LocalAttachment>, animated_webp: Option<LocalAttachment>, still: Option<LocalAttachment>, emoji: Option<String>, width: Option<u32>, height: Option<u32> }`
  - `OutgoingMessage.sticker: Option<OutgoingSticker>`, with `#[serde(default)]`
  - `Connector::sticker_library(&self) -> Result<StickerLibrary, ConnectorError>`, with a default returning `Ok(StickerLibrary::default())`
  - `ConnectorEvent::StickersChanged`
- Produces, in `alloy-protocol`:
  - Commands:
    - `ListStickers`
    - `SendSticker { room_id: RoomId, sticker_id: String, reply_to: Option<EventId>, txn_id: Option<String> }`
    - `SaveSticker { room_id: RoomId, event_id: EventId }`
    - `ImportSticker { file_path: String }`
    - `RemoveSticker { sticker_id: String }`
    - `ConvertSticker { sticker_id: String, frame_paths: Vec<String>, frame_ms: u32 }`
  - Responses:
    - `StickersListed { packs: Vec<StickerPackDto>, recent: Vec<StickerDto> }`
    - `StickerSaved { sticker: StickerDto }`
    - `StickerConverted { sticker_id: String, animated: bool }`; `animated` is false when only a still fits
    - `SendSticker` returns the existing `MessageQueued { txn_id }`; `RemoveSticker` returns the existing `Done`.
  - Event: `StickersChanged`.
  - `StickerDto { id, pack_id, emoji: Option<String>, format: "static"|"lottie"|"video", width, height, media_id: Option<String>, file_path: Option<String>, converted: bool }`
  - `StickerPackDto { id, kind: "saved"|"telegram_favourites"|"telegram_set", title, stickers: Vec<StickerDto> }`
  - `RoomSummary.stickers_as_photos: bool`
- Router: the new commands map to `CommandGroup::Media` (`crates/alloy-engine/src/router.rs`). Task 5 adds the arms; this task adds stub arms that return `EngineError::unavailable("stickers are not ready")` so the workspace builds.

- [ ] **Step 1: Write the failing tests:**
  - `outgoing_message_without_sticker_still_parses`: JSON without `sticker` gives `None`.
  - `remote_chat_without_flag_defaults_false`.
  - `media_ref_without_catalogue_id_parses`.
  - `fake_connector_returns_empty_library`.
  - A protocol test: `SendSticker` JSON round-trips with `txn_id: null`.
- [ ] **Step 2: Run** `cargo test -p alloy-connector --features testing` and `cargo test -p alloy-protocol`. Expected: FAIL.
- [ ] **Step 3: Implement** the types and the default trait method. Update every `RemoteChat {..}` / `MediaRef {..}` / `OutgoingMessage {..}` construction in the workspace, tests included, with the new fields set to `false`/`None`. Regenerate `protocol.ts`.
- [ ] **Step 4: Run** `cargo test -p alloy-connector --features testing`, `cargo test -p alloy-protocol`, `cargo test -p alloy-engine --features testing`, `cargo clippy --workspace --all-targets -- -D warnings`, and `( cd apps/alloy/ui && pnpm check )`. Expected: PASS.
- [ ] **Step 5: Commit:** the paths above, message `feat(protocol): add the sticker contract and commands` + `Refs #136`.

### Task 3: Telegram: sync the library and send stickers

**Files:**
- Create: `crates/alloy-telegram/src/stickers.rs` (sync mapping, send-form choice)
- Modify: `crates/alloy-telegram/src/connector.rs` (`sticker_library`, the sticker branch in `send`, `StickersChanged` on `UpdateStickerSets` / `UpdateNewStickerSet` / `UpdateStickerSetsOrder` / `UpdateRecentStickers` / `UpdateFavedStickers` in `updates.rs`), `src/lib.rs`
- Test: `crates/alloy-telegram/src/stickers.rs` (`#[cfg(test)]`)

**Interfaces:**
- Consumes: Task 2's `StickerLibrary`, `RemoteStickerPack`, `RemoteSticker`, `OutgoingSticker` and `Connector::sticker_library`.
- Produces:
  - `fn library_from(all: tl::enums::messages::AllStickers, sets: Vec<tl::enums::messages::StickerSet>, faved: tl::enums::messages::FavedStickers, recent: tl::enums::messages::RecentStickers) -> StickerLibrary`
  - `fn sticker_format(doc: &tl::types::Document) -> Option<StickerFormat>`: `application/x-tgsticker` → Lottie, `video/webm` → Video, `image/webp` → Static
  - `enum TelegramStickerSend { ByRef(tl::enums::InputDocument), BySetShortName { short_name: String, remote_id: String }, Upload { path: String, emoji: String } }`
  - `fn choose_send(sticker: &OutgoingSticker) -> Option<TelegramStickerSend>`. Order: `native_ref`, then `set_short_name`, then `file`/`still` upload.
- Sync uses `messages.getAllStickers { hash }`, `messages.getStickerSet` for each set whose hash changed, `messages.getFavedStickers { hash }` and `messages.getRecentStickers { attached: false, hash }`. `remote_ref` is encoded with the existing `encode_pointer` (`mapping.rs`), and `remote_id` is the document id as a decimal string. `stickers_as_photos` is always `false` for Telegram chats.
- The send goes through the raw `messages.SendMedia`, as `send` already does for other media:
  - `ByRef` sends `InputMediaDocument`. On `FILE_REFERENCE_EXPIRED`, call `getStickerSet` for the owning set, take the fresh reference, and retry once.
  - `BySetShortName` calls `getStickerSet(InputStickerSetShortName)`, finds `remote_id`, and sends by that reference.
  - `Upload` sends `InputMediaUploadedDocument` with mime `image/webp`, `DocumentAttributeSticker { alt: emoji, stickerset: InputStickerSetEmpty }` and `DocumentAttributeImageSize`.

- [ ] **Step 1: Write the failing tests:**
  - `library_maps_sets_favourites_recent`: built from hand-made `tl::types` values. It asserts the pack kinds, titles, emoji from `DocumentAttributeSticker.alt` and the formats.
  - `choose_send_prefers_native_ref_then_short_name_then_upload`.
  - `upload_without_emoji_uses_empty_alt`.
  - `expired_reference_refreshes_once` (**Review Focus 1**): a fake invoker returns `FILE_REFERENCE_EXPIRED` then OK; assert exactly one `getStickerSet` and two `SendMedia`. Use the connector's existing test seam for raw invokes; if none exists, put the retry decision in a pure `fn retry_after_reference_error(err: &InvocationError) -> bool` and test that.
- [ ] **Step 2: Run** `cargo test -p alloy-telegram stickers`. Expected: FAIL.
- [ ] **Step 3: Implement** the functions above and wire them into `connector.rs`.
- [ ] **Step 4: Run** `cargo test -p alloy-telegram`, `cargo clippy -p alloy-telegram --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5: Commit:** the paths above, message `feat(telegram): sync sticker packs and send stickers` + `Refs #136`.

### Task 4: Messenger: carry catalogue ids, flag photo chats, send stickers

**Files:**
- Modify: `sidecars/alloy-meta/protocol.go`:
  - `MediaRef.CatalogueStickerID *string` (`json:"catalogue_sticker_id,omitempty"`)
  - `RemoteChat.StickersAsPhotos bool` (`json:"stickers_as_photos,omitempty"`)
  - `OutgoingSticker` mirroring Task 2, and `OutgoingMessage.Sticker *OutgoingSticker`
- Modify: `sidecars/alloy-meta/tables.go`: put `StickerId` into `CatalogueStickerID`.
- Modify: `sidecars/alloy-meta/send.go` / `e2ee.go`: before uploading any sticker file, set its MIME from `http.DetectContentType` on the file's first 512 bytes. Catalogue sticker attachments are labelled `image/webp` without a check. The engine also checks by header (`image::guess_format`) when it saves a sticker.
- Modify: `sidecars/alloy-meta/chats.go`: set `StickersAsPhotos` true for every chat that isn't `e2ee:`.
- Modify: `sidecars/alloy-meta/send.go`: in `sendMessage`, a sticker branch ahead of the body/attachment check.
- Modify: `sidecars/alloy-meta/e2ee.go`: build an encrypted `StickerMessage`.
- Modify: `crates/alloy-sidecar/src/`: mirror the wire types. The connector maps `CatalogueStickerID` onto `MediaRef.catalogue_sticker_id` and `StickersAsPhotos` onto `RemoteChat.stickers_as_photos`, and passes `OutgoingMessage.sticker` through. Update `src/bin/fake-sidecar.rs`.
- Test: `sidecars/alloy-meta/send_sticker_test.go` (new), `crates/alloy-sidecar/tests/sidecar.rs`

**Interfaces:**
- Consumes: Task 2's `OutgoingSticker` shape (JSON field names identical).
- Produces, in Go:
  - `func (m *Messenger) sendSticker(ctx context.Context, cli *messagix.Client, msg OutgoingMessage, threadKey int64, jid waTypes.JID, isE2EE bool) (any, *WireError)`
  - `func chooseStickerForm(s *OutgoingSticker, isE2EE bool) (form stickerForm, path string)`, where `stickerForm` is one of `formCatalogue`, `formE2EEAnimated`, `formE2EEStatic`, `formPhoto`.
- The choice:

  | Chat | Form, in order of preference |
  |---|---|
  | Encrypted | `animated_webp` → `StickerMessage` with `IsAnimated: true`; else `file` → `StickerMessage`; else `still` → `StickerMessage` |
  | Unencrypted | `catalogue_id` → `SendMessageTask{SendType: table.STICKER, StickerId}`; else `still`, then `file` → the existing photo upload (`SendType: table.MEDIA`) |

  The encrypted `StickerMessage` follows `mautrix-meta` `pkg/msgconv/to-whatsapp.go:397-410`: upload as `whatsmeow.MediaImage`, set the width and height, and keep the existing txn/otid echo bookkeeping (`m.txns`).

- [ ] **Step 1: Write the failing tests** in `send_sticker_test.go`:
  - `TestChooseStickerFormE2EEPrefersAnimated`
  - `TestChooseStickerFormE2EEFallsBackToStill`
  - `TestChooseStickerFormPlainUsesCatalogue`
  - `TestChooseStickerFormPlainFallsBackToPhoto`
  - `TestPlainCatalogueTaskHasStickerSendType`: build the task and assert `SendType == table.STICKER` and `StickerId` set.
  - `TestCatalogueStickerIDReachesMediaRef`: a table row with `StickerId: 42` yields `CatalogueStickerID == "42"`.
  - `TestPlainChatsAreFlaggedStickersAsPhotos`

  In Rust, add `sticker_send_params_round_trip` to `tests/sidecar.rs`.
- [ ] **Step 2: Run** `( cd sidecars/alloy-meta && go test ./... )`, expecting FAIL; and `cargo test -p alloy-sidecar --features fake-sidecar`, expecting FAIL.
- [ ] **Step 3: Implement** the functions above.
- [ ] **Step 4: Run** `( cd sidecars/alloy-meta && gofmt -l . && go vet ./... && go test ./... )`, `cargo test -p alloy-sidecar --features fake-sidecar` and `cargo clippy -p alloy-sidecar --all-targets --features fake-sidecar -- -D warnings`. Expected: PASS, `gofmt` silent.
- [ ] **Step 5: Commit:** the paths above, message `feat(meta): send stickers and report catalogue ids` + `Refs #136`.

### Task 5: Engine: library sync, save, import, remove, send

**Files:**
- Create: `crates/alloy-engine/src/stickers.rs` (sync and form gathering), `crates/alloy-engine/src/handlers/stickers.rs` (commands)
- Modify: `src/handlers/mod.rs`, `src/router.rs` (replace Task 2's stubs), `src/support.rs` (`OutgoingDraft.sticker: Option<OutboxSticker>` where `OutboxSticker { sticker_id: String }`, stored in the outbox payload; the forms are resolved at send time with `outgoing_sticker`, so an evicted file is fetched when the row actually goes out), `src/outbox.rs` (`SendPayload.sticker`, build `OutgoingMessage.sticker`), `src/projection.rs` (`RoomSummary.stickers_as_photos`), the engine's connector-event handling (`StickersChanged` → `stickers::sync_library`; also call it once after each runtime reaches `Online`), `src/handlers/accounts.rs` (logout calls `forget_account_stickers` and deletes the returned files before removing the account; it must spare `<data dir>/stickers/` otherwise), and the chat and media upsert paths (`stickers_as_photos`, `catalogue_sticker_id`)
- Test: `crates/alloy-engine/tests/stickers.rs` (new)

**Interfaces:**
- Consumes: Tasks 1 and 2.
- Produces:
  - `pub async fn sync_library(ctx: &EngineContext, runtime: &AccountRuntime) -> Result<(), EngineError>`. It stores the library, seeds Recent from the `Recent` pack when Recent is empty, and emits `EngineEvent::StickersChanged`.
  - `pub fn stickers_dir(ctx: &EngineContext) -> PathBuf` = `<data dir>/stickers`
  - `pub(crate) async fn outgoing_sticker(ctx: &EngineContext, sticker: &StickerRecord, account_id: &str) -> Result<OutgoingSticker, EngineError>`:
    - `native_ref` only when `native_account_id == account_id`;
    - `set_short_name` from the pack when it's a Telegram set;
    - `file` from `file_path`, or from the media cache via the existing `get_media` path. The cache file is fetched again if it was evicted (**Review Focus 2**).
  - The handlers:
    - **ListStickers** returns the library deduplicated by `remote_set_id` in account-added order, plus `recent_stickers(20)`.
    - **SaveSticker** copies the message's sticker media into `stickers_dir` and inserts a saved sticker with its emoji, format, `native_ref` (Telegram) or `catalogue_id`.
    - **ImportSticker:**
      - rejects files over 20 MB and anything that isn't PNG, WebP or JPEG by header (**Review Focus 5**);
      - an animated WebP that fits (at most 512 px, at most 500 000 bytes) is kept as-is (plan-level call 1): `animated_path` = the file, `still_path` = its first frame as lossless WebP, `file_path` = the still, format `static`. Telegram then uploads the still, and encrypted Messenger chats get the animation;
      - anything else is scaled to fit 512×512 keeping alpha and written as PNG;
      - a failure leaves no file behind.
    - **RemoveSticker** deletes the row and its files in `stickers_dir`.
    - **SendSticker:**
      - When the room's network is Messenger and the sticker is `lottie`/`video` without `animated_path`/`still_path`, it returns `EngineError::invalid_input("convert the sticker first")`. The UI converts before sending.
      - Otherwise it queues through `queue_message` with `MessageKind::Sticker`, a local echo whose media points at the sticker's static file or still, and `touch_recent_sticker`.

- [ ] **Step 1: Write the failing tests** in `tests/stickers.rs`, using the fake connector:
  - `sync_stores_library_and_seeds_recent_once`
  - `list_dedupes_a_set_installed_on_two_accounts`
  - `send_to_same_account_carries_native_ref`
  - `send_to_other_account_carries_short_name_not_ref`
  - `send_animated_to_messenger_without_conversion_is_rejected`
  - `send_after_conversion_carries_animated_and_still`
  - `evicted_pack_file_is_fetched_again_before_send` (Review Focus 2)
  - `import_rejects_non_image_and_leaves_nothing` (Review Focus 5)
  - `import_keeps_small_animated_webp_as_is`
  - `logout_keeps_saved_and_deletes_converted_pack_files`
  - `sticker_send_shows_sending_then_sent`: the outbox flow with the fake connector's ack.
- [ ] **Step 2: Run** `cargo test -p alloy-engine --features testing --test stickers`. Expected: FAIL.
- [ ] **Step 3: Implement** the functions and handlers above.
- [ ] **Step 4: Run** `cargo test -p alloy-engine --features testing`, `cargo clippy -p alloy-engine --all-targets --features testing -- -D warnings` and `cargo fmt --all -- --check`. Expected: PASS.
- [ ] **Step 5: Commit:** the paths above, message `feat(engine): sticker library, save, import and send` + `Refs #136`.

### Gate B: live spikes 1 and 3 (orchestrator, with the owner)

- [ ] Ask the owner to quit Alloy and to name one encrypted Messenger chat. Their own Telegram Saved Messages receives spike 3. Get a yes before any send.
- [ ] Build the Round 2 tree and run `alloy-bridge --data-dir "<the app's data dir>"`. Over its WebSocket, send:
  - `ImportSticker` with a hand-made 512×512 animated WebP, under 500 KB, made from the copper star in `mock/stickers.ts`, then `SendSticker` to the chosen Messenger chat (**spike 1**);
  - `ImportSticker` with a static WebP, then `SendSticker` to Saved Messages (**spike 3**).
- [ ] The owner checks: on the Messenger phone app and messenger.com, it animates as a sticker; on Telegram, it shows as a sticker, not a file or photo. Record the results in `docs/spikes/2026-12-16-stickers.md`, then stop the bridge and delete the test files.
- [ ] **If spike 1 fails:** Task 6 becomes "still frame only". It skips libwebp and writes `still_path` only (lossless WebP via `image`). Tell the owner before Round 3.

### Task 6: Engine: animated WebP conversion

**Files:**
- Create: `crates/alloy-engine/src/stickers/convert.rs`. Move `stickers.rs` into `stickers/mod.rs`.
- Modify: `crates/alloy-engine/Cargo.toml` (`webp-animation`, latest 0.x; record the exact version in the commit), `Cargo.lock`, `src/handlers/stickers.rs` (the `ConvertSticker` arm)
- Test: `crates/alloy-engine/src/stickers/convert.rs` (`#[cfg(test)]`), with fixtures generated in-test (no binary fixtures)

**Interfaces:**
- Consumes: the frame PNG paths that Task 7 writes with `write_temp_file` (under the already allow-listed `temp_voice/`).
- Produces:
  - `pub struct Encoded { pub animated: Option<Vec<u8>>, pub still: Vec<u8> }`
  - `pub fn encode_sticker(frames: &[PathBuf], frame_ms: u32, budget_bytes: usize) -> Result<Encoded, ConvertError>`:
    - decode each PNG with `image`, then encode an animated lossy WebP with alpha via `webp_animation::Encoder`;
    - budget ladder: quality 75 → 60 → 45, then keep every 2nd frame (`frame_ms * 2`), then scale 512 → 384 → 256;
    - `animated: None` when nothing fits;
    - `still`: frame `frames.len() / 2`, encoded as lossless WebP via `image`.
  - `ConvertSticker` runs `encode_sticker` in `spawn_blocking` with `budget_bytes = 500_000`. It writes atomically to `stickers_dir` (`<sticker_id>.anim.webp`, `<sticker_id>.still.webp`), calls `set_sticker_conversion`, deletes the frame temp files, and returns `StickerConverted { animated }`. On `animated: None` it still stores the still and returns `animated: false`.

- [ ] **Step 1: Write the failing tests:**
  - `encodes_alpha_and_stays_under_budget`: 30 generated 512×512 RGBA frames with a transparent corner. The output is under 500 000 bytes, decodes as animated, and the corner alpha is 0.
  - `ladder_reduces_until_it_fits`: 90 noisy frames with a budget of 150 000. Output fits, or `animated` is `None` with a still present.
  - `still_is_the_middle_frame`.
  - `rejects_zero_frames`.
- [ ] **Step 2: Run** `cargo test -p alloy-engine --features testing convert`. Expected: FAIL.
- [ ] **Step 3: Implement** as above.
- [ ] **Step 4: Run** the engine gates from Task 5, plus `cargo build -p alloy-engine --target aarch64-linux-android` if the Android NDK is configured locally; otherwise note that CI covers it. Expected: PASS.
- [ ] **Step 5: Commit:** the paths above, message `feat(engine): convert animated stickers to webp with libwebp` + `Refs #136`.

### Task 7: UI: sticker side panel, save, send and conversion

**Files:**
- Create:
  - `apps/alloy/ui/src/lib/stores/stickers.svelte.ts`
  - `src/lib/stores/stickerPanel.svelte.ts`
  - `src/lib/stickers/convert.ts`
  - `src/lib/components/stickers/StickerPanel.svelte`
  - `src/lib/components/stickers/StickerTile.svelte`
  - tests beside each
- Modify:
  - `src/lib/stores/ui.svelte.ts`: `openRoomInfo` closes the sticker panel.
  - `src/lib/components/shell/AdaptiveShell.svelte`: the side slot renders `StickerPanel` when `stickerPanel.isOpen`; `infoMode` counts it as open.
  - `src/lib/components/composer/Composer.svelte`: the smiley opens the panel on the Emoji tab with `onEmoji: addEmoji`; the phone keeps `BottomSheet`, following `EmojiPickerHost.svelte`.
  - `src/lib/components/timeline/MessageRow.svelte`: a `save-sticker` menu item on sticker messages.
  - `src/lib/i18n/en.ftl`, `vi.ftl`.
  - `scripts/check-bundle-split.mjs`, if it lists lazy modules: add the canvas lottie build.

**Interfaces:**
- Consumes: Task 2's protocol, and the existing helper in `src/lib/platform/files.ts` that calls `write_temp_file`.
- Produces:
  - `stickerPanel`: `{ isOpen, tab: 'emoji' | 'stickers', open(o: { tab?: 'emoji' | 'stickers'; onEmoji: (e: string) => void }): void, close(): void }`.
  - `stickers`:
    - state: `{ packs, recent, loading, converting: Set<string> }`;
    - methods: `load(): Promise<void>`, `send(roomId: string, sticker: StickerDto): Promise<void>`, `save(roomId: string, eventId: string): Promise<void>`, `importFile(): Promise<void>`, `remove(stickerId: string): Promise<void>`;
    - it subscribes to `StickersChanged` and reloads.
  - `convert.ts`: `renderFrames(sticker: StickerDto, src: string): Promise<{ frames: Blob[]; frameMs: number }>`:
    - Lottie uses a lazily imported `lottie-web/build/player/lottie_canvas`; video seeks a `<video>` and draws to a canvas;
    - at most 512×512, 30 fps, 3 s;
    - for `video` on a platform the spike log marks "still frame", one frame. The verdict is a constant `VIDEO_ALPHA_OK: Record<'macos' | 'android' | 'other', boolean>` in `convert.ts`, set from `docs/spikes/2026-12-16-stickers.md`.
- `send` flow:
  - If the room's network is Messenger and the format isn't `static` and the sticker isn't `converted`, then render frames, write each as PNG, call `ConvertSticker`, then call `SendSticker`.
  - While converting, `converting` holds the id and the tile shows progress.
  - When `StickerConverted.animated` is false, the panel's status line (`role="status"`) says the sticker went as a still image. It says this once per sticker; the sticker stays marked so it doesn't repeat.
  - A second tap of the same sticker waits on the in-flight conversion, then sends (**Review Focus 3**).
- The panel:
  - Emoji tab: embeds `EmojiPicker.svelte`.
  - Stickers tab: an emoji search, then sections Saved, Recent, Telegram favourites, then sets.
  - Pack strip with `+` (Import). A context menu on tiles: Remove (Saved only).
  - When `room.stickers_as_photos`, a quiet note line.
  - Tiles show a still thumbnail; only the hovered or focused tile animates. Arrow keys move, Enter sends, Escape closes.
  - It stays open across sends and room switches.

- [ ] **Step 1: Write the failing tests:**
  - `StickerPanel.test.ts`:
    - `opens on the emoji tab and inserts a picked emoji`;
    - `lists saved, recent, favourites, sets in that order`;
    - `search by emoji filters tiles`;
    - `shows the photo note only when stickers_as_photos`;
    - `arrow keys move focus and Enter sends`;
    - `only the focused tile animates`.
  - `stickers.test.ts`:
    - `converts before sending an animated sticker to messenger`;
    - `does not convert for telegram`;
    - `second tap waits for the running conversion` (Review Focus 3);
    - `reloads on StickersChanged and survives a removed recent sticker` (Review Focus 4);
    - `announces a still-image send once when conversion returns animated false`.
  - `AdaptiveShell` test: `opening room info closes the sticker panel and back`.
  - `MessageRow` test: `save sticker appears only on sticker messages`.
- [ ] **Step 2: Run** `pnpm exec vitest run --configLoader native src/lib/components/stickers src/lib/stores/stickers.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the stores, panel, conversion and wiring above.
- [ ] **Step 4: Run** `pnpm exec vitest run --configLoader native src/lib`, `pnpm check` and `pnpm build && pnpm check:bundle`. Expected: PASS, i18n in sync, the canvas lottie build absent from the initial bundle.
- [ ] **Step 5: Commit:** the paths above, message `feat(ui): sticker side panel with save, import and send` + `Refs #136`.

### Task 8: Dev preview: mock and seed

**Files:**
- Modify: `apps/alloy/ui/src/lib/ipc/mock.ts` (handle `ListStickers`, `SendSticker`, `SaveSticker`, `ImportSticker`, `RemoveSticker`, `ConvertSticker`; emit `StickersChanged`), `src/lib/mock/seed.ts` (packs, Recent, one unencrypted Messenger demo chat with `stickers_as_photos: true`), `src/lib/mock/seed.scenarios.test.ts`
- Reuse: the copper `.webm` and `.tgs` in `src/lib/mock/stickers.ts`. Add self-made static stickers there only if a case needs them.

**Interfaces:**
- Consumes: Tasks 2 and 7.
- Produces:
  - Seed:
    - a `saved` pack with 2 static and 1 animated sticker;
    - a Lottie pack and a video pack, titled with demo names;
    - a Recent list of 3;
    - one plain Messenger chat flagged `stickers_as_photos`.
  - `SendSticker` in the mock appends an own `Sticker` message (Sending → Sent).
  - `ConvertSticker` marks the sticker `converted`.

- [ ] **Step 1: Write the failing tests** in `seed.scenarios.test.ts`:
  - `sticker panel lists the seeded packs in order`
  - `sending an animated sticker to a messenger demo chat converts then shows it sent`
  - `the plain messenger demo chat shows the photo note`
- [ ] **Step 2: Run** `pnpm exec vitest run --configLoader native src/lib/mock`. Expected: FAIL.
- [ ] **Step 3: Implement** the mock handlers and seed above, and list the new cases in the seed's "Preview scenarios" header.
- [ ] **Step 4: Run** the full UI gate from Task 7 and look at the panel in `pnpm dev` (desktop and 390 px). Expected: PASS; screenshots in the swarm notes.
- [ ] **Step 5: Commit:** the paths above, message `feat(preview): seed sticker packs and sends` + `Refs #136`.

### Task 9: Release-build and live checks (orchestrator, with the owner)

- [ ] Push and confirm CI passes on all targets, and that the release workflow builds the Android APK with libwebp: `gh run watch`. If any target fails to link libwebp, fix it before the release (`.github/workflows/release.yml` toolchain).
- [ ] With the owner's yes and a dev build, send one sticker of each kind to a Telegram chat, an encrypted Messenger chat and an unencrypted Messenger chat:
  - static saved;
  - Lottie;
  - video;
  - imported;
  - Facebook catalogue.

  The owner confirms each on the receiving phone apps.
- [ ] Measure WebContent memory with the panel open on a library of about 10 packs (`footprint -p <pid>`, as in the 0.6.8 investigation). It must not grow more than 50 MB over the same window with the panel closed.
- [ ] Update `CHANGELOG.md` (an `## X.Y.Z (pre-release)` "Added" entry) and offer the owner a release.
