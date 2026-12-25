---
id: alloy-ui
type: submodule-design
status: draft
title: alloy-ui — Svelte 5 view layer
parent: alloy-app
tags: [svelte, ui, view]
depends-on: [alloy-protocol]
---

## Responsibility

The Svelte 5 / TypeScript / Vite view layer. It consumes generated protocol types over a `Transport` (Tauri IPC in the app, `MockTransport` in development, the WS bridge for browser E2E), owns the runes stores that apply `VectorDiff` streams, and renders the shell, timeline, composer, settings, onboarding, tags and update surfaces. It also owns the theme store that consumes generated CSS variables, the platform-capability layer, and the audit tests (controls, native menus, tooltips, emoji guard). Below 900 px it renders the phone shell. For the regression cases seeded in the `pnpm dev` preview, see the **Preview scenarios** section at the top of `src/lib/mock/seed.ts`.

## Boundary

It talks only to the protocol through `ipc/`; it has no Rust crate dependencies, makes no network calls of its own and holds no product logic. Platform differences live in `platform/`, native controls are wrapped in shared components, and design tokens arrive as CSS variables from `alloy-theme`. It must not talk to a network or connector directly or bypass the engine. Pull-to-refresh and content-URI picking are wired through `platform/files.ts` and the shell's `pullToRefresh` action; the composer's tiered attach menu calls `pickMediaFiles` for pictures and videos and `pickFiles` for a plain file, with polls and locations under its More flyout. Staged pictures and videos each carry a thumbnail in the preview strip — a picture's image or a video's poster frame — and fall back to a file-type glyph when no preview can be drawn.

### UI stack

Interaction-heavy primitives are vendored from shadcn-svelte (Bits UI behaviour) into `src/lib/components/ui/**`; business surfaces — shell, timeline, composer, upload strip, media view, settings — stay hand-written. `crates/alloy-theme` remains the single source of design truth: `src/app.css` aliases shadcn's CSS variable contract onto the generated `--alloy-*` tokens, imports Tailwind's theme and utilities layers without Preflight (so `tokens.css` stays the authoritative reset), and keys dark mode off the `data-theme` attribute rather than a `.dark` class. Vendored files are never edited to satisfy a repo audit or to restyle; overrides go through the component's `class` prop. The deliberately excluded primitives (`ContextMenu`, `Select`, `Modal`, `TooltipLayer`, `Avatar`, `EmojiPicker`) encode product behaviour — the app-wide menu model, backstack integration and drag-to-dismiss sheets, global tooltip derivation, deterministic sender colours — that a generic primitive does not model. See decision 0012.

Known limitations: the accessibility audit is pending (#20, #36); user-supplied keybinding and slash-command JSON packages are not loaded yet; only `switch` and `progress` are vendored so far, so the migration is incremental and most primitives remain hand-written.

### Shell material

The shell is a neutral canvas with borderless cards floating on it (decision 0025, replacing the
flush hairlines of 0023): `--alloy-shell-gap` (12px) between cards and at the window edge,
`--alloy-card-radius` (20px), no border and no shadow. Cards are the chat list, the conversation,
the composer, the details panel and the settings page; the chat surface is the card surface.

1. **Canvas** (`--alloy-shell-canvas`) paints the window background (`#ECEEF2` in light, `#111316` in dark, `#000000` in AMOLED) with no gradient or grain.
2. **Cards** (`--alloy-card-surface`) are opaque and flat (`#FFFFFF` in light, `#1C1F24` in dark); surface contrast alone tells a card from the canvas.
3. **Floating layers** (menus, dialogs, pickers, command palette) paint the elevated surface with a 1px hairline border and the only drop shadow (`--alloy-elevation-md/lg`), with no `backdrop-filter`.

The Alloy palette balances ~75% neutrals, 15% supporting surfaces, and 10% Copper (`#E8A66A`). Copper carries Ink text (`#17191C`, 8.47:1) on the selected row, the rail indicator, unread badges and own messages, which are solid copper in Alloy Light and Alloy Dark; the one filled button is near-black with white text in light themes and near-white with ink text in dark, so raw Copper is never body text nor a button fill. Destructive fills (`--alloy-danger-fill`) pair with `--alloy-danger-text` (`#FFFFFF`). Fonts are bundled locally via `@fontsource-variable/inter` (UI) and `@fontsource-variable/jetbrains-mono` (technical labels/code); Lucide icons render at `1.75px` stroke width with round caps and joins. Connected sources (Telegram `#269BD0`, Messenger `#0866FF`, Facebook Blue) always pair a coloured dot with the platform name. Geometry (`src/lib/layout.css`, `LAYOUT_LIMITS`): an 88px labelled navigation rail from 900px up (`--alloy-layout-rail-width`), chat list 280–440px (default 348), details 320–420px (default 380), settings column 720px, 52px header, 12px shell gutter; below 900px the rail gives way to the view switch plus the network and tag chips above the list, and the bottom bar. Chrome type uses `--alloy-font-size-title` (15px), `-row` (13px), `-preview` (12px) and `-meta` (12px) with `--alloy-letter-spacing-caps` on tracked micro labels.

The rail is navigation and filter state, not a second settings column (decision 0025): views All,
Unread, Direct, Groups and Archive are a single choice, networks and tags are toggles that combine
with it, and the theme switch and Settings sit at the bottom, each an icon above a 12px label. The
chat list header states the active view and scope chips with a clear action, so a filtered list
explains itself. The composer is its own card below the conversation at exactly its width (docked
under the whole card when forum topics are open), and Settings covers the area right of the rail,
which stays visible and active.

### Conversation surface

The chat keeps the shadcn chat *anatomy* without vendoring its React components (decision 0013), styled with the Alloy brand kit (decision 0023) inside the Copper Fluent card (decision 0025). Bubbles are the default layout on every device; `modern` (flat rows) and `irc` remain choices in Settings > Appearance. Bubbles use `--alloy-bubble-radius` (20px, the card radius), the sender-side tail `--alloy-bubble-radius-tail` (6px), and cap at `--alloy-bubble-max-width` (72%, 85% on phones). The sender side is the avatar side: left for received messages, right for own ones. Its corners tighten to the tail radius on every message, so a lone message shows the tail and a run from one sender joins into one column; bare pictures and albums are message surfaces too, so they take the same radius and tail. Cards nested inside a bubble (pictures, files, link and location cards, poll answers) use `--alloy-bubble-radius-nested` (12px) and never compete with the message surface around them. `modern` and `irc` draw no bubble, so a bare picture is the message surface there: it takes the 20px radius with no tail, because the avatar gutter already names the sender and there is no bubble corner to shape. Own bubbles use the theme's own-bubble surface (`--alloy-color-bubble-own-background`), which is solid copper with ink text in Alloy Light and Alloy Dark, with nested file tiles on a raised plate; received bubbles use `--alloy-bubble-other-surface`, which must stay visible on the card in every theme. Message states (Draft, Sending, Failed with Retry/Discard, Sent) pair plain words with semantic state tints (`--alloy-color-status-{draft,sending,failed,sent}-bg`); a failed message paints its own bubble with the failed tint and keeps the quiet status line inside it (alert icon, Failed to send, Retry), never a red box inside a normal bubble. Rhythm is tokenised (`--alloy-spacing-bubble-x/y`, `--alloy-avatar-grouped-size`), message meta is the xs token (12px) and sender names are `--alloy-font-size-preview`, semibold; date separators are centred rules. **Replies:** the quote is the bubble's first band, never a second surface above it, so one message reads as one bubble. `ReplyQuote` draws the quoted sender's name over a clamped excerpt on a 6px plate with a 3px spine in that sender's colour and an 8% tint of it; on an own bubble the plate comes from the bubble (`inOwnBubble`), not a second accent. When the original is in the timeline the quote is a button that jumps to it (44px tall on touch); otherwise it is static text. `modern` and `irc` keep the inline quote above the message text. **A touch rule may raise a control's tap target and add outer spacing; it must never re-declare shorthand `padding`.** At ≤899px the interactive rule makes the quote 44px tall, and a shorthand there resets its asymmetric left inset, which paints the 3px spine over the first glyph of the excerpt — the defect the 390 walk caught. The scroll engine (paging, anchoring, prepend) is untouched.

### Overlays

Dialogs, menus and pickers are portalled to the document body so they are never clipped by `overflow: hidden` panes or stacking contexts. `Modal` portals its backdrop for that reason; the same rule applies to any new overlay that can be opened from inside a pane.

### Room list

Tags live on the device, not on a server: the catalogue is the engine's `tags.json` in the data
directory and a chat's assignments are its `local_tags` column in the store (ADR 0016), so a restart or
an update finds the same groups. On desktop the rail owns the tags and networks, so the list shows
removable scope chips for the active view, account, network and tag instead of a filter or tag strip.
**Group** (one section per tag, untagged rooms last) and the account scope stay reachable through
the sort and pane menu, the same `roomSort` preference "By tag", so the two controls always agree.
Phones keep the tag chips and the Group control above the list, 44px tall on touch; a phone that
showed tags but no way to group them was the reported defect.

### Radius scale

One scale for the whole interface (decision 0025 shell, decision 0023 brand kit: card and bubble `20px`, control `12px`, small `6px`, pill `9999px`):

| Step | Token | Job | Surfaces |
|---|---|---|---|
| 20px | `--alloy-card-radius`, `--alloy-bubble-radius`, `--alloy-radii-xl`, `--alloy-radii-2xl`, `--alloy-glass-radius-shell`, `--alloy-glass-radius-panel` | shell card / bubble / floating shell | chat list, conversation, composer, details and settings cards; text bubble; bare picture/video/album; dialogs, command palette, menus, popovers, sheets, staged strip |
| 12px | `--alloy-radii-md`, `--alloy-radii-lg`, `--alloy-bubble-radius-nested`, `--alloy-glass-radius-control` | control / row / nested card | button, text field/area, select, chip, sidebar row, settings group, room-info row, picture/file card nested in bubble |
| 6px | `--alloy-radii-sm`, `--alloy-bubble-radius-tail` | small / inline / tail | bubble sender-side tail, tooltip, keyboard key, inline code, status tint chip, inline reply quote |
| 0 | — | flush junction | docked phone panel, narrow nav |
| full | `--alloy-radii-full` | round affordance | avatar, badge, tag, source dot, composer pill field, circular button |

### Settings surfaces

A settings group is one plate; its rows are separated by hairlines and nothing inside the group draws
a second outline. A choice that shows a preview (Settings > Appearance, message layout;
`SettingRadioCards`) is an even grid of tiles — three across when the column allows, one column below
36rem, so the last option never sits alone in a half-empty row. The tile *is* the chat canvas, so the
preview shows the real bubble contrast without a frame inside a card. Selection is the accent ring
plus a check in the footer and never repaints the surface, because a tint would wash out the preview
it is meant to show; the check slot is always reserved, so labels keep their width in every state.

### Room details panel

A transparent panel holding a scrolling stack of separate cards: a mint identity card (large
avatar, room name, alias, network and member count, topic or description, mute switch, close), a sky
shared-media card with its thumbnail grid, a coral shared-files card, and a plain members card. A
direct chat has no members card and an empty section draws no coloured card; on phones the panel is
full screen. Editing stays read-first, not a form (decision 0014): name, topic and private note
render as text and reveal a 24px pencil on hover/focus-within (always visible on touch and when the
value is empty). Clicking the pencil swaps the text for a focused `TextField`/`TextArea`; Enter
saves, Escape cancels, blur saves, and focus returns to the pencil after keyboard edits. Open fields
are never overwritten by store updates; closed fields follow the room. Sections are cards rather
than hairlines, with `--alloy-font-size-meta` headings; rows and nested cards are 44px-minimum with
`--alloy-radii-lg` surfaces. The Shared media switch hugs its labels instead of stretching across the
panel. A thumbnail is best-effort: when the engine refuses one the tile requests the original file
once and shows that, and when the webview rejects the picture too the retry falls back to the kind
icon instead of the browser's broken-image placeholder. Only a served URL is cached, a refusal is
retried on the next lookup, and the cache lives for one panel, so reopening Room info retries media
that failed earlier. Save errors surface inline; a private
note is stored only in the local store on this device and is never sent to the network.

