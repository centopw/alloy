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

The shell is flush: no outer padding, no pane cards, panes joined by 1px hairlines
(`--alloy-chat-rim` -> `--alloy-color-border-hairline`). Surfaces are flat and opaque (decision 0023,
superseding decision 0014's aurora and translucent glass):

1. **Canvas** (`--alloy-canvas-art` / `--alloy-chat-surface`) paints opaque `--alloy-color-surface-canvas` (`#F5F5F2` Paper in light, `#17191C` Ink in dark, `#000000` in AMOLED).
2. **Chrome** (`--alloy-chrome-surface` / `--alloy-chrome-surface-strong`) paints opaque `--alloy-color-surface-panel` (`#FFFFFF` raised in light, `#222427` dark raised in dark) with no blur.
3. **Floating layers** (menus, dialogs, pickers, command palette, settings) paint opaque `--alloy-color-surface-elevated` with a 1px hairline border and quiet drop shadow (`--alloy-elevation-md/lg`), with no `backdrop-filter`.

The Alloy palette balances ~75% neutrals, 15% supporting surfaces, and 10% Copper (`#E8A66A`). Copper carries Ink text (`#17191C`, 8.47:1) on primary actions, selected controls, unread badges, and own-bubble tints; raw Copper is never ordinary body text on Paper, and white text is never painted on Copper. Destructive fills (`--alloy-danger-fill`) pair with `--alloy-danger-text` (`#FFFFFF`). Fonts are bundled locally via `@fontsource-variable/inter` (UI) and `@fontsource-variable/jetbrains-mono` (technical labels/code); Lucide icons render at `1.75px` stroke width with round caps and joins. Connected sources (Telegram `#269BD0`, Messenger `#0866FF`, Facebook Blue) always pair a coloured dot with the platform name. Geometry (`src/lib/layout.css`, `LAYOUT_LIMITS`): 56px rail, sidebar 200–320 (default 240), details 320–420 (default 380), 52px header. Chrome type uses `--alloy-font-size-title` (15px), `-row` (13px), `-preview` (12px) and `-meta` (12px) with `--alloy-letter-spacing-caps` for uppercase headings.

### Conversation surface

The chat keeps the shadcn chat *anatomy* without vendoring its React components (decision 0013), styled with the Alloy brand kit (decision 0023). Bubbles are the default layout on every device; `modern` (flat rows) and `irc` remain choices in Settings > Appearance. Bubbles use `--alloy-bubble-radius` (16px), the sender-side tail `--alloy-bubble-radius-tail` (6px), and cap at `--alloy-bubble-max-width` (72%, 85% on phones). The sender side is the avatar side: left for received messages, right for own ones. Its corners tighten to the tail radius on every message, so a lone message shows the tail and a run from one sender joins into one column; bare pictures and albums are message surfaces too, so they take the same radius and tail. Cards nested inside a bubble (pictures, files, link and location cards, poll answers) use `--alloy-bubble-radius-nested` (10px) and never compete with the message surface around them. `modern` and `irc` draw no bubble, so a bare picture is the message surface there: it takes the 16px radius with no tail, because the avatar gutter already names the sender and there is no bubble corner to shape. Own bubbles paint a light Copper tint (`#F6DFCC` with Ink text in light, `#443223` with Paper text in dark), with nested file tiles on raised `--alloy-color-surface-elevated`; received bubbles use `--alloy-bubble-other-surface` (`#EFEEEA` subtle in light, `#222427` raised in dark). Message states (Draft, Sending, Failed with Retry/Discard, Sent) pair plain words with semantic state tints (`--alloy-color-status-{draft,sending,failed,sent}-bg`). Rhythm is tokenised (`--alloy-spacing-bubble-x/y`, `--alloy-avatar-grouped-size`), message meta is the xs token (12px) and sender names are `--alloy-font-size-preview`, semibold; date separators are centred rules. **Replies stack:** in the bubble layout a replied message is a header, a quote card and the reply bubble — three separately rounded surfaces with a 4px gap, each hugging its content and sharing only the sender edge (right for own, left for received), so a two-character reply beside a long quote cannot open a notch. The header reads `Reply to <Name>` above the cards; the quote card is `ReplyQuote` `stacked` (the name is not repeated inside it), takes the full 16px radius and carries the quoted sender's colour as a 2px inset spine, clamped to three lines. In a group the quote card is the first surface, so it takes the 6px tail on the outer corner and the bubble below keeps its own radius. Inline quotes remain for `modern` and `irc`. **A touch rule may raise a card's tap target and add outer spacing; it must never re-declare shorthand `padding`.** At ≤899px the interactive rule makes the card 44px tall, and a shorthand there resets the quote card's asymmetric left inset, which paints the 2px spine over the first glyph of the excerpt — the defect the 390 walk caught. The scroll engine (paging, anchoring, prepend) is untouched.

### Overlays

Dialogs, menus and pickers are portalled to the document body so they are never clipped by `overflow: hidden` panes or stacking contexts. `Modal` portals its backdrop for that reason; the same rule applies to any new overlay that can be opened from inside a pane.

### Room list

Tags live on the device, not on a server: the catalogue is the engine's `tags.json` in the data
directory and a chat's assignments are its `local_tags` column in the store (ADR 0016), so a restart or
an update finds the same groups. The list shows one chip per tag that any room carries (catalogue order, then
anything a room still references), and a chip filters the list to that tag. Beside the chips, **Group**
turns the list into one section per tag, untagged rooms last; it is the same `roomSort` preference as
"By tag" in the sort menu, so the two controls always agree. Chips and the grouping control are
present on every layout including the phone — a phone that showed tags but no way to group them was
the reported defect — and they use the same quiet chip, 44px tall on touch.

### Radius scale

One scale for the whole interface based on the Alloy brand kit (decision 0023: small `6px`, control `10px`, card `16px`, pill `9999px`):

| Step | Token | Job | Surfaces |
|---|---|---|---|
| 16px | `--alloy-bubble-radius`, `--alloy-radii-xl`, `--alloy-radii-2xl`, `--alloy-glass-radius-shell`, `--alloy-glass-radius-panel` | card / bubble / floating shell | text bubble; bare picture/video/album; dialogs, settings, command palette, menus, popovers, sheets, staged strip |
| 10px | `--alloy-radii-md`, `--alloy-radii-lg`, `--alloy-bubble-radius-nested`, `--alloy-glass-radius-control` | control / row / nested card | button, text field/area, select, chip, sidebar row, settings group, room-info row, picture/file card nested in bubble |
| 6px | `--alloy-radii-sm`, `--alloy-bubble-radius-tail` | small / inline / tail | bubble sender-side tail, tooltip, keyboard key, inline code, status tint chip, inline reply quote |
| 0 | — | flush junction | docked phone panel, narrow nav, composer attached state, quote-to-reply seam |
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

Read-first, not a form (decision 0014). Identity is a horizontal 56px avatar with the room name,
alias and meta beside it; name, topic and private note render as text and reveal a 24px pencil on
hover/focus-within (always visible on touch and when the value is empty). Clicking the pencil swaps
the text for a focused `TextField`/`TextArea`; Enter saves, Escape cancels, blur saves, and focus
returns to the pencil after keyboard edits. Open fields are never overwritten by store updates;
closed fields follow the room. Sections are separated by hairlines and use the
`--alloy-font-size-meta` uppercase heading; rows and cards are 44px-minimum with
`--alloy-radii-lg` surfaces. The Shared media switch hugs its labels instead of stretching across the
panel. A thumbnail is best-effort: when the engine refuses one the tile requests the original file
once and shows that, and when the webview rejects the picture too the retry falls back to the kind
icon instead of the browser's broken-image placeholder. Only a served URL is cached, a refusal is
retried on the next lookup, and the cache lives for one panel, so reopening Room info retries media
that failed earlier. Save errors surface inline; a private
note is stored only in the local store on this device and is never sent to the network.

