# Stickers: one library, sent the same way to Telegram and Messenger

Date: 2026-12-16. Status: approved by the owner on 2026-12-16 (answered "Approve"), including the
orchestrator's calls marked in the text. Implementation plan:
`docs/superpowers/plans/2026-12-16-sticker-system.md`.

## Intent and why

Alloy shows stickers people send (static, Lottie `.tgs` and video `.webm`; `MediaView.svelte`,
`LottieSticker.svelte`) but cannot send one. The send path knows text, files and voice notes only
(`EngineCommand::SendText`, `SendAttachment`, `SendVoice` in `crates/alloy-protocol/src/lib.rs`;
`alloy_connector::OutgoingMessage` carries a body or one `LocalAttachment`).

The owner wants to use stickers seamlessly, with the same collection in every chat, so a sticker
they like on Telegram can go to a Messenger friend and the other way round.

## Goals

1. A sticker library made of:
   - the owner's **Telegram sticker packs**, synced from the account: installed packs, Telegram
     favourites and Telegram recents;
   - an Alloy **Saved** pack: any sticker received on either network can be saved, and the owner
     can import their own images.
2. A **sticker side panel** (owner's choice, mockup option C): the composer's smiley button opens a
   panel docked on the right of the chat with **Emoji** and **Stickers** tabs. It stays open while
   chatting; clicking a sticker sends it.
3. Every sticker can be sent to every chat, in the best form that chat accepts (§ Send matrix).
4. **Animated Telegram stickers keep moving in encrypted Messenger chats**: converted on the device
   to an animated WebP (owner's choice "A", built as approach 1 below).
5. The dev preview (`pnpm dev`) seeds the sticker panel and sticker sends, so a regression shows up
   before a release (the owner asked for this for every recently broken case).

## Non-goals

- Syncing the Saved pack between devices, or pushing it to Telegram favourites (Telegram caps
  favourites at 5, 10 with Premium). Saved lives on each device.
- Creating or publishing Telegram sticker packs, or browsing/installing new packs from Telegram's
  catalogue inside Alloy. Packs are managed in Telegram; Alloy shows what is installed.
- Real stickers in **unencrypted** Messenger chats and groups beyond Facebook's own catalogue
  stickers: Messenger does not accept other stickers there, so they arrive as photos (owner agreed).
- Animated stickers going **from** Messenger **to** Telegram: they arrive as still stickers.
- Animated GIF import. Imports are still images.
- Keyword search. Search matches emoji only.
- iOS (decision D10).

## Anti-goals (a failure even if it technically works)

- A sticker sent to Messenger shows as a broken file, a black box, or a generic attachment.
- A video sticker loses its transparent background and arrives on a black square.
- Opening the panel costs hundreds of MB: dozens of animations playing at once in the grid.
  This repo just spent a round bringing WebContent memory down (`6c4823b`).
- An imported or saved sticker disappears because the media cache evicted it.
- The send stays "Sending" or fails silently while a conversion runs.
- A Telegram sticker sent by reference from the wrong account fails with an access-hash error.

## Constraints

- Architecture per `AGENTS.md` and ADR 0016: Telegram in-process on grammers; Messenger through the
  AGPL Go sidecar over NDJSON (`crates/alloy-sidecar` ⇄ `sidecars/alloy-meta`), never linked into
  Apache-2.0 code. Store migrations are append-only: the next is `0010`.
- New native dependency: **libwebp** (BSD-3-Clause, compatible with Apache-2.0), linked into
  `alloy-engine` through a Rust binding that builds it from source with `cc`. It must build for
  macOS arm64/x64, Windows, Linux and Android (the release matrix in `.github/workflows/release.yml`).
- UI rules: ADR 0001 (no decorative icons or emoji in chrome). Pack icons are each pack's own
  sticker thumbnail, which is content. Every sticker button needs an accessible name (its emoji and
  pack name).
- Memory: grid tiles show still thumbnails. Only the hovered or focused tile animates.
- Privacy: sample data in seeds, tests and docs uses Alloy's own demo cast and content only.

## Approaches considered

### Where the library comes from (owner chose C)
- A. Telegram packs only: no home for stickers received on Messenger.
- B. Alloy's own collection only: starts empty, ignores packs the owner already uses.
- **C. Both: Telegram packs plus an Alloy Saved pack.** Packs on day one, plus Messenger stickers.

### Animated Telegram stickers sent to Messenger (owner chose A)
- **A. Convert to an animated image on the device.** Keeps the animation in encrypted chats.
- B. Send a still frame: simple, loses the motion.
- C. Grey out animated packs in Messenger chats: part of the collection unusable.

### Where the picker lives (owner chose C)
- A. A Stickers tab in the existing emoji popover.
- B. A separate sticker button with its own popover.
- **C. A side panel that stays open**, in the chat info panel's slot; a bottom sheet on phones.

### How the conversion is built (owner chose 1)
1. **Draw frames in the app window, pack them in the engine.** The window already plays both
   animated formats (`lottie-web`, `<video>`). It draws each frame and hands the frames to the
   engine, which encodes an animated WebP with libwebp and caches it. One small C library to build.
2. Everything in the engine: rlottie (C++) and a VP9 decoder (libvpx/FFmpeg) plus libwebp. Same
   output everywhere and no window needed, but two or three heavy native libraries on every
   platform, Android included.
3. Everything in the window: WebAssembly libwebp loaded on demand. No native build change, but a
   ~300 KB module, slower encoding and a worker to keep the UI smooth.

## Phase 0: prove it before building (gate)

Three facts the design depends on and nobody has verified. Each is a small throwaway check, with its
result written to `docs/spikes/2026-12-xx-stickers.md`. If one fails, stop and bring the result back
to the owner before building the part that depends on it.

1. **Messenger plays an animated WebP sticker in an encrypted chat.** Send one hand-made animated
   WebP (512×512, under 500 KB) as a `StickerMessage` with `IsAnimated` set, following
   `mautrix-meta` `pkg/msgconv/to-whatsapp.go:397-410`, to **an encrypted chat the owner picks**.
   Check that it animates in the Messenger app on a phone and on messenger.com. This uses the
   owner's live account: ask first, and send nothing else. Failure means falling back to a still
   frame (owner's option B) for Messenger.
2. **The Mac's WebKit keeps a video sticker's transparency when drawn to a canvas.** Draw a
   Telegram `.webm` sticker (VP9 with alpha) to a canvas in the Tauri window on macOS and read back
   a pixel outside the figure; it must be transparent. Repeat in the Android WebView. Failure on a
   platform means video stickers convert to a still frame there.
3. **Telegram shows an uploaded static WebP as a sticker.** Upload a 512×512 WebP as
   `InputMediaUploadedDocument` with `DocumentAttributeSticker` to Saved Messages on the owner's
   account (ask first). Failure means Saved/imported stickers go to Telegram as photos.

## Design

### Library and storage (migration 0010)

New tables. The exact columns are the builder's, but they must hold the following:

- **Packs:** id, source (`telegram_set`, `telegram_favourites`, `telegram_recent`, `saved`), the
  Telegram account that owns it (null for Saved), Telegram set id and access hash, title, order,
  and Telegram's pack hash for cheap re-sync.
- **Stickers:** id, pack, order, emoji (from `DocumentAttributeSticker.alt` or the set's emoji
  index), format (`static`, `lottie`, `webm`), size, and:
  - the network reference used to send it natively (a Telegram document reference, or a Facebook
    catalogue sticker id);
  - the file;
  - an optional **converted animated WebP** and an optional **still** (both made once, then
    reused).
- **Recent:** sticker id and last-used time. This is one Alloy-wide list of stickers sent from
  Alloy on any network, capped at 20, seeded once from Telegram's recent list.

Files:
- **Telegram pack files** go through the existing media cache (`crates/alloy-engine/src/cache.rs`).
  They can be evicted and fetched again.
- **Saved, imported and converted files are user data.** They live in `<data dir>/stickers/`,
  outside the cache cap. They are deleted only when the sticker is removed or the user clears all
  data.

**Saved belongs to the device, not to an account** (orchestrator's call). Logging out of an account
keeps the Saved stickers and their files. It drops only the departed account's network reference,
so those stickers are then sent by upload. Logout cleanup (`handlers/accounts.rs`) must spare
`<data dir>/stickers/` and the Saved pack's rows. Converted files of a departed account's packs go
with that account.

**More than one Telegram account** (orchestrator's call). The owner has one Telegram account today,
so this is the minimal rule:
- Packs are stored per (account, set).
- The panel shows a set once, deduplicated by set id, in the order of the account added first.
  Favourites and recents from all accounts are merged by recency.

### Telegram sync (`crates/alloy-telegram`)

- On connect, and when Telegram reports a sticker-set change: `messages.getAllStickers`,
  `messages.getStickerSet` for each changed set, `messages.getFavedStickers` and
  `messages.getRecentStickers`, using the stored hashes so an unchanged library costs one round
  trip.
- The connector contract (`crates/alloy-connector`) gains a sticker-library call. It must also be
  implemented in `fake.rs` so engine tests can drive it.
- The Messenger connector returns an empty library: Messenger's own sticker store is out of scope.
  Its stickers enter the library only through Save.

### Save and import

- **Save sticker** is in the context menu of every received sticker message, on both networks. It
  copies the cached file into `<data dir>/stickers/` and keeps the network reference: a Telegram
  document reference, or a Facebook catalogue `StickerId`.
- **The catalogue `StickerId` has to be carried through first.** The sidecar reads it only to label
  the message as a sticker (`sidecars/alloy-meta/tables.go:100-120`); `RemoteMessage` and `MediaRef`
  have no field for it. So:
  - an incoming sticker's media gains an optional `sticker_id` field (sidecar `MediaRef`,
    `crates/alloy-sidecar`, the connector type);
  - it is stored in a media column (migration 0010).

  Catalogue stickers received before the upgrade can only be saved as plain images.
- **Check the real file type before any upload.** The sidecar labels every catalogue sticker
  attachment `image/webp` without checking the file.
- **Import** is the `+` at the end of the pack strip. It takes PNG, WebP or JPEG, scales it to fit
  512×512 keeping the alpha channel (reuse the engine's `image` crate, added in `6c4823b`), and saves
  it as a static sticker with no emoji.
- **Remove from Saved** is in the panel's context menu.

### Send matrix

The engine gathers every form it has for a sticker (preparing the converted animated WebP when the
destination is Messenger), and **the connector picks** the form its chat accepts.

| Sticker | Telegram chat | Messenger encrypted chat | Messenger unencrypted chat / group |
|---|---|---|---|
| From a Telegram pack, same account | by reference (no upload) | static: its WebP/PNG as a sticker; animated: converted animated WebP sticker | still frame as a photo |
| From a Telegram pack, other Telegram account | that account fetches the set by short name (`InputStickerSetShortName`) and sends by its own reference, keeping the animation; if that fails, upload like a Saved sticker | as above | as above |
| Saved from Messenger (catalogue `StickerId`) | its image uploaded as a sticker | its image as a sticker | **by `StickerId`, a real sticker** (`SendType = STICKER`) |
| Saved from Messenger (encrypted, WebP) | uploaded as a sticker (animated ones go still) | the same WebP as a sticker | as a photo |
| Imported image | uploaded as a sticker | as a sticker | as a photo |

- **Telegram, by reference:** `InputMediaDocument` with the stored document. If Telegram rejects an
  expired file reference, refresh it with `getStickerSet` and retry once.
- **Telegram, upload:** `InputMediaUploadedDocument`, mime `image/webp`, with
  `DocumentAttributeSticker { alt: emoji, stickerset: Empty }` and `DocumentAttributeImageSize`.
- **Messenger, encrypted:** a `ConsumerApplication_StickerMessage` with `StickerTransport`, width and
  height, and `IsAnimated` for converted stickers.
- **Messenger, unencrypted:**
  - a catalogue sticker goes as `SendMessageTask { SendType: STICKER, StickerId }`;
  - anything else goes through the existing photo upload (`sendMeta` with `SendType: MEDIA`).

The connector contract: `OutgoingMessage` gains an optional sticker field. It carries every form
the engine has for that sticker:
- the Telegram reference with its owning account;
- the Facebook catalogue id;
- the static file;
- the converted animated WebP;
- the still frame.

The connector chooses the form its chat accepts, so which chats are encrypted stays the connector's
business. The sidecar's NDJSON send params mirror the field; that's an additive protocol change, so
`PROTOCOL_VERSION` stays 1.

**A per-chat flag for the UI** (orchestrator's call). The panel's photo note and the seed need to
know which chats turn stickers into photos, and today nothing outside the sidecar knows. Chat ids
stay opaque to the host. Instead:
- the connector reports `stickers_as_photos: bool` on `RemoteChat`; the Messenger sidecar sets it
  for unencrypted chats and groups, and it is false everywhere else;
- the flag is stored in a `chats` column (migration 0010) and exposed on the protocol's room
  summary.

**Where the send-matrix tests live:**
- Engine tests (fake connector) check the forms the engine offers and the outbox flow.
- Connector tests check the choice for each cell: Rust tests in `alloy-telegram`, Go tests in
  `alloy-meta`. Sticker sends go through the outbox like any other message,
so retry, cancel, "Sending" and "Failed" behave as they do today.

### Conversion: animated Telegram sticker to animated WebP (approach 1)

- **When:** the first time an animated Telegram sticker is sent to any Messenger chat. The result is
  cached on the sticker, so every later send reuses it. Unencrypted chats use the still frame, which
  is made in the same pass.
- **In the window:**
  - Lottie: render with `lottie-web` on a canvas. `LottieSticker.svelte` uses `lottie_light`, which
    is SVG-only, so conversion needs a canvas-capable build, loaded lazily so it stays out of the
    initial bundle (`pnpm check:bundle`).
  - Video: draw the `<video>` to a canvas frame by frame.
  - Frames are drawn at up to 512×512, resampled to at most 30 fps, with a duration of at most 3 s
    (Telegram's own limits).
- **Hand-over:** don't send raw RGBA as JSON, which is about 1 MB per frame. Send compressed frames
  (PNG or similar) over Tauri's raw binary IPC, one call per frame or in small batches, under one
  conversion id. The mock transport accepts the same calls.
- **In the engine:**
  - Encode an animated WebP with libwebp (lossy, alpha kept) on `spawn_blocking`.
  - Size budget: under 500 KB. That's the WhatsApp/Messenger animated sticker limit, still to be
    confirmed by spike 1. If the first encode is too big, lower quality, then frame rate, then
    size, in that order.
  - Write atomically into `<data dir>/stickers/`.
  - Make a still frame from a representative frame.
- **Failure:** if conversion fails or can't meet the budget, send the still frame and tell the user
  once, in the message's own error line: the sticker went as a still image. Never fail silently and
  never block the send.
- **While it runs:** the tapped sticker in the panel shows progress. The message enters the timeline
  ("Sending") only once the converted file exists, so the outbox never waits on the window.

### Side panel (`apps/alloy/ui`)

- **Placement:** the composer's smiley button opens the panel in the right-hand slot that
  `RoomInfoPanel` uses (`AdaptiveShell.svelte` `.side`, `infoMode`). Opening one closes the other.
  The panel stays open across sends and room switches until closed.
- **Phones:** it opens where the keyboard was. `EmojiPickerHost.svelte` already switches to
  `BottomSheet` on phones; follow that pattern.
- **Tabs:**
  - **Emoji** embeds the existing `EmojiPicker.svelte`, so picks insert into the composer as today.
  - **Stickers** has an emoji search field, then sections in this order: Saved, Recent, Telegram
    favourites, then each Telegram pack in Telegram's order.
  - A pack strip jumps to a section; its last item is `+` (Import).
- **Unencrypted Messenger chats** get one quiet line at the top of the Stickers tab: stickers arrive
  here as photos.
- **Reactions** keep their small popover (`emojiPicker` store). Only the composer's emoji use moves
  into the panel.
- **Grid:** still thumbnails (the engine's 800 px bound applies). Only the hovered or focused tile
  plays. Keyboard: arrow keys move through the grid, Enter sends, Escape closes.
- **i18n:** every string goes in `en.ftl` and `vi.ftl` (`pnpm check:i18n`).

### Dev preview and tests

- **Seed and mock:** `mock/seed.ts` and `ipc/mock.ts` get:
  - a Saved pack with static and animated items;
  - two Telegram packs, one Lottie and one video, reusing the self-made copper stickers in
    `mock/stickers.ts`;
  - a Recent list;
  - an unencrypted Messenger chat that shows the photo note.

  The mock accepts sticker sends, appends a sticker message, and runs the conversion calls.
- **Tests:**
  - store migration and queries;
  - engine form selection for every cell of the send matrix (fake connector);
  - Telegram mapping of sync results and send requests;
  - sidecar request shapes (Go tests for both Messenger send paths);
  - conversion encode with real libwebp on a fixture (size budget, alpha kept, still made);
  - panel behaviour (sections, search, keyboard, slot shared with the info panel);
  - the seed scenarios.

## Change flags

1. **MIGRATION:** new store migration `0010` (append-only): sticker tables, a `chats` column for
   `stickers_as_photos`, and a media column for the catalogue `sticker_id`.
2. **DEPENDENCY:** libwebp (native, BSD-3) in `alloy-engine`; the canvas-capable `lottie-web` build
   in the UI, loaded lazily.
3. **PROTOCOL:** all additive:
   - new engine commands and events for the library, send, save, import, remove and conversion;
   - an optional sticker field on `OutgoingMessage` and in the sidecar send params;
   - `stickers_as_photos` on `RemoteChat` and the room summary;
   - an optional `sticker_id` on incoming sticker media.
4. **LIVE ACCOUNT:** spikes 1 and 3 send real messages from the owner's accounts, with permission
   asked first, to a chat the owner picks.

## Verification

- Phase 0 results are written down before Phase 1 starts.
- Per-crate gates as in `AGENTS.md`, plus `just sidecar` and the full UI gate (`vitest`,
  `pnpm check`, `pnpm build && pnpm check:bundle`).
- **Release-build check:** the engine links libwebp on all four CI targets plus the Android APK
  (`release.yml`).
- **Live check, with the owner:** send one sticker of each kind to:
  - a Telegram chat;
  - an encrypted Messenger chat;
  - an unencrypted Messenger chat.

  Confirm on the receiving side (phone apps) that each arrives in the expected form.
- **Memory:** measure WebContent with the panel open on a 10-pack library, the same way as the
  0.6.8 investigation (`footprint -p`).

## What is left to the builder

- Exact table columns, indexes, and the shape of the new protocol commands and events.
- The libwebp binding crate, the frame hand-over format, and the encoder settings, as long as the
  budget and alpha hold.
- When the Telegram library re-syncs beyond "on connect and on change".
- Visual details of the panel within ADR 0001 and the mockup's layout.
- How many Recent items to show, up to the cap of 20.

## References

- Mockup: `docs/superpowers/specs/2026-12-16-sticker-panel-mockup.html`, option C ("a side panel
  that stays open"), the owner's pick. Options A and B are kept for context. Its sample content is
  Alloy's own demo cast.
- `mautrix-meta` `pkg/msgconv/to-whatsapp.go:397-410` (encrypted sticker send),
  `pkg/messagix/table/enums.go:160-169` (`SendType STICKER`), `pkg/connector/capabilities.go:140`
  (Messenger accepts `image/png` and `image/webp` stickers).
- `crates/alloy-telegram/src/mapping.rs` (sticker detection, document pointers),
  `sidecars/alloy-meta/e2ee.go` (`stickerRef`), `sidecars/alloy-meta/tables.go:100-120` (`StickerId`).
