---
id: adr-0025-copper-fluent-shell
type: architecture-design
status: accepted
title: "ADR 0025: Copper Fluent shell — floating cards on a neutral canvas, a labelled navigation rail, and one primary action per screen"
parent: alloy-architecture
depends-on:
  - adr-0001-ui-visual-language
  - adr-0002-discord-style-layout
  - adr-0005-mobile-first-shell
  - adr-0014-flush-light-material-shell
  - adr-0015-a11y-contrast-tokens
  - adr-0023-alloy-brand-kit
supersedes:
  - adr-0014-flush-light-material-shell
tags: [adr, design, ui, shell, layout, theme]
---

# 0025: Copper Fluent shell

- Status: accepted (2026-12-24)
- Issue: #136
- Date: 2026-12-24
- Supersedes: the flush geometry ADR 0023 kept from ADR 0014 (the window edge is the pane edge, no outer padding, panes joined by hairlines), ADR 0023's hairline pane separators, and ADR 0002's column widths.
- Source: owner approval of the Copper Fluent design for the real app (issue #136); palette and type measured from the approved screens.

## Context

After ADR 0023 the shell is flat, flush and dense: every pane is an opaque plate that meets its neighbour at a 1px hairline, the window edge is the pane edge, and the chat runs edge to edge. That geometry came from ADR 0014 as a reaction to frosted cards; it makes the app read as one framed tool, and it leaves the chat list, the conversation and the details panel looking like slices of a single surface. The filters that narrow the chat list — views, networks, tags — were split between chips above the list and menus, so the rail held navigation only (a 56px icon strip) and the real filters were one click deep.

The owner chose a different shell: a calm, Fluent-like composition where the conversation is a white card floating on a neutral canvas, a labelled rail carries the app's real filters, copper is the only warm accent, and each screen has exactly one filled primary action. The reference is a complete set of screens (inbox light and dark, room details, settings, empty state, phone list and chat, rail in a filtered and a short state), not a mockup of one panel.

## Decision

### 1. Floating cards on a neutral canvas

The shell paints a neutral `--alloy-shell-canvas` behind borderless cards: `--alloy-card-surface` at `--alloy-card-radius` (20px), with `--alloy-shell-gap` (12px) between cards and at the window edge. The chat list, the conversation, the composer, the details panel and the settings page are separate cards. Cards carry no border and no shadow; depth comes from surface contrast alone, so the canvas is the only background and a card never competes with the content on it.

The chat surface **is** the card surface in every theme, so rows, the conversation header and the timeline sit on one surface. Pure black keeps a true `#000000` canvas behind its cards.

### 2. A labelled 88px navigation rail at 900px and wider

The rail is `--alloy-layout-rail-width` (88px) wide and carries the brand mark at the top, then the app's real filters:

- **Views** — All, Unread, Direct, Groups, Archive as a single choice (one selected at a time), each with a soft fill and a copper indicator on the leading edge when active.
- **Networks** — Telegram and Messenger as toggles that combine with the chosen view.
- **Tags** — the user's tags as toggles that combine with the view and the networks.
- **Bottom** — the theme toggle and Settings.

Each item is an icon above a 12px label; the label is always visible, never a tooltip-only icon. Badges are chips, not solid dots: a chat row's count is the soft badge chip with ink text, the rail's is a copper chip with ink text. The rail is navigation and filter state, not a second settings column, and it holds no state the chat list cannot show: the header of the chat list states the current view and the active scope chips with a clear action, so a filtered list always explains itself.

Below 900px there is no rail: the phone keeps the view switch and one scrolling chip row — its networks, its tags and Group — above the list, and the bottom bar keeps the app's destinations. Nothing the rail offers becomes desktop-only.

### 3. Copper selection, ink text, one primary action per screen

The selected chat row is a solid copper fill (`--alloy-selected-surface` = Copper, `--alloy-selected-text` = Ink) on the same 12px-rounded row shape as the rest of the list; everything else is plain rows on the card. Own messages are solid copper with ink text in the Alloy themes; other themes keep their own bubble colours. Network dots and names keep the ADR 0023 source identification. Every avatar is a circle — a person, a one-to-one chat and a group alike — so no row turns into a squircle tile.

Each screen has exactly one filled primary button — near-black with white text on light themes, near-white with ink text on dark themes (`--alloy-primary-fill`, `--alloy-primary-fill-hover`, `--alloy-primary-text`): Send in the composer, Add account in settings, the first-run action on the start screen. Every other control is secondary (soft fill) or a quiet text button, so the eye has one target per screen. A failed message paints its own bubble pale red and keeps the quiet status line and Retry inside it, so the failure reads on the message and never as a red box beside it.

### 4. Pastel tint cards only where they inform

Mint (`--alloy-tint-mint`), sky (`--alloy-tint-sky`) and coral (`--alloy-tint-coral`) are flat pastel cards, each with `-text`, `-text-secondary` and a `-control` for the buttons and chips drawn on it. They appear only in the room details panel, the start screen and the settings page; dark themes swap to deep tints of the same hues. They never appear in the chat list, the conversation or the composer, which stay neutral so copper remains the only accent in the chat itself.

### 5. The composer is its own card

The composer sits below the conversation at exactly its width, as a separate card with the same 20px radius and the same 12px gutter. With forum topics it docks under the whole conversation card so the topics list and the composer share one card boundary. On phones it stays pinned at the bottom of the single pane, inside the safe area, above the bottom bar.

### 6. Settings covers the area right of the rail

Settings covers everything right of the rail while the rail stays visible and usable with Settings active; choosing a view, network or tag closes it and applies that filter, and the open chat stays mounted behind it so scroll position and draft survive. Content is a column of cards (max 720px) with segmented controls for theme, density and text size, and a sky pastel card listing connected accounts, each row with its own Log out, plus Reconnect when the session needs it, beside the card's one filled action, Add account. Sync now is not an account row: it belongs to the server panel under Devices & Sync. On phones it takes the whole screen.

### 7. Tokens, derived for all twelve themes

The shell is described by tokens, not literals; they derive from the colours every theme already carries, so all twelve built-in themes and custom user themes keep working with no schema change. Alloy Light and Alloy Dark take the exact approved values.

| Token | Use |
|---|---|
| `--alloy-shell-canvas` | window background behind the cards |
| `--alloy-card-surface`, `--alloy-card-radius` (20px) | chat list, conversation, composer, details and settings cards; no border, no shadow |
| `--alloy-shell-gap` (12px) | gutters between cards and at the window edge |
| `--alloy-selected-surface`, `--alloy-selected-text`, `--alloy-selected-text-secondary` | selected chat row (solid copper with ink in Alloy themes, accent fill + on-accent elsewhere) |
| `--alloy-nav-active-surface`, `--alloy-nav-indicator` | rail item active fill, copper indicator |
| `--alloy-primary-fill`, `--alloy-primary-fill-hover`, `--alloy-primary-text` | the one filled button per screen |
| `--alloy-field-surface` | search, inputs, pinned message row |
| `--alloy-segment-track`, `--alloy-segment-thumb` | segmented controls |
| `--alloy-badge-soft`, `--alloy-badge-soft-text` | unread count in a chat row |
| `--alloy-tint-mint`, `-sky`, `-coral`, each with `-text`, `-text-secondary`, `-control` | pastel cards in details, start screen and settings |
| `--alloy-bubble-other-surface` | received bubble; must stay visible on the card in every theme |
| `--alloy-layout-rail-width` (88px) | navigation rail |

### 8. What it supersedes, and what stays

Superseded: the flush geometry ADR 0023 kept from ADR 0014 (window-edge panes, no outer padding, no cards), ADR 0023's hairline separators between panes, and ADR 0002's column widths (72px icon rail, 240px sidebar, 240px members column). ADR 0001's filter chips above the list remain on phones; on desktop the filters live in the rail. ADR 0014's stacked reply bubble and its 20/8/12 radii are superseded by the conversation anatomy that ships with this shell: one 20px bubble with the quote as its first band, a 12px nested card, a 6px sender tail, and the inline quote kept for `modern` and `irc`.

Stays in force: one design-token source in `crates/alloy-theme`; functional icons only, one set, no emoji or decorative glyphs; deterministic per-user name colours; no gradients, noise or blur; WCAG AA (4.5:1) text in all twelve themes; the phone drill-down of ADR 0005 and its 44px targets; read-first room details; portalled overlays; the audit tests that forbid colour, radius and spacing literals in components.

## Alternatives considered

- **A fully labelled sidebar instead of an 88px rail.** It shows views, networks and tags with more room for text, but it takes back the width the floating layout just won for the chat list and conversation, and it repeats what the chat list header already states. Rejected.
- **Teal accent on Fluent layers.** Closer to stock Fluent, but it weakens the Alloy identity and splits the warm accent between selection and primary actions; copper already owns selection, own messages and focus. Rejected.
- **No rail; keep the filters in a menu.** Maximum chat width, but it hides the filters again, which is the problem this shell set out to fix. Rejected.

## Consequences

- `DESIGN.md` and `apps/alloy/ui/SPEC.md` describe this shell; the old dense dark, hairline-separated layout they described is gone.
- Contrast work moves to the new surfaces: ink on copper for the selected row and own bubbles, badge-soft text, pastel card text and controls, and the card-versus-canvas boundary in every theme. The existing ADR 0015 checks extend to them; a card that vanishes into its canvas fails review.
- The 12px gutters mean the window edge is canvas, not a pane: pointer targets and the phone's edge gestures must be checked against the gutter, not the old flush edge.
- The rail carries filter state, so the chat list header must keep stating the active view and scopes with a clear action — a rail-only filter the list does not explain is a defect.
- Phones keep every destination and filter; the bottom bar and the filter row above the list are the phone's rail.
