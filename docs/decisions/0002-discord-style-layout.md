---
id: adr-0002-discord-style-layout
type: architecture-design
status: draft
title: "ADR 0002: Discord-style layout, rounded surfaces, settings in a menu"
parent: alloy-architecture
depends-on: [adr-0001-ui-visual-language]
tags: [adr, ui, layout]
---

# 0002: Discord-style layout, rounded surfaces, settings in a menu

- Status: accepted (supersedes items 2, 4, 5 and 6 of 0001; keeps 1 (no emoji), 3 (per-user colours), 7, 8; shell material and geometry superseded by 0014; its column widths and the room row's 3px accent bar are superseded by 0025, an 88px labelled rail with a solid copper selected row)
- Date: 2026-10-17
- Source: maintainer direction with a Discord screenshot as the reference.

## Context
0001 chose a Telegram-style conversation surface (bubbles, chat-list rows, theme controls near the chat). The maintainer prefers Discord's design language: a persistent multi-column layout, flat message rows with avatars, one consistently rounded shape language, and every setting that is not used daily moved into a settings menu so the chat surface stays clean.

## Decision
1. **Four-column shell (desktop).**
   - Rail (72 px): a "home" entry (all rooms and direct messages), one round avatar per Matrix space and a "join/create" button. The active entry shows a left pill indicator and a squarer (rounded-rectangle) shape; inactive ones are circles.
   - Sidebar (240 px): space/home name header, a full-pill search field with its shortcut hint, grouped room list (Invites, Rooms, Direct messages). A row is room avatar + name, with a count badge when unread; no previews, no timestamps. Encrypted rooms show a small lock glyph. The row of the open room carries a 3 px accent bar on its leading edge, matching the rail's active pill.
   - Conversation: header (room name, topic, member-list toggle, search), message list, composer.
   - Members panel (240 px, toggleable, shown by default on wide windows): grouped by role (Admin, Moderator, Members, Invited), replaces the details drawer from #67. Room topic and encryption state sit on top of this panel.
   - Narrow layouts (< 900 px) collapse to one column with a drawer for rail+sidebar and a sheet for members, as before.
2. **User panel** pinned to the bottom of the sidebar: own avatar, display name, user id/status line and a settings gear. It is the only entry point for account/app settings besides the command palette.
3. **Settings menu** (full-screen overlay, left nav + content, Esc closes). Sections: My Account (profile, devices, sign out), Appearance (light/dark toggle, pure black, follow system, theme package, density, font size, message spacing), Security (recovery key, verification), Notifications, Advanced (developer HUD, cache, logs, transport), About. Nothing from these sections appears in the chat chrome. The theme toggle (a switch, per 0001 item 2) lives only in Appearance.
4. **Messages are flat rows, not bubbles.** 40 px round avatar on the first message of a group, coloured sender name (0001 item 3) + timestamp on one line, body below; follow-up messages within 7 minutes by one sender are compact rows (hover reveals the time in the gutter). Hover shows a floating rounded action bar (react, reply, edit, delete, more). Reactions are rounded pills under the body. Replies show a connected quote line above the message. Code blocks and quotes are rounded surfaces. Own messages are not right-aligned. The bubble/gutter option from 0001 is removed.
5. **Avatars everywhere.** Users, rooms and spaces always show an avatar: the Matrix avatar image (fetched via `GetMedia` thumbnail, cached) when present, otherwise coloured initials using the per-user colour tokens. Shape: circle for users and spaces in the rail, rounded square for rooms.
6. **One shape language.** All surfaces are rounded using a token scale: `--alloy-radius-sm` 4 px (inline code, tags), `-md` 8 px (inputs, buttons, list rows), `-lg` 16 px (cards, popovers, message action bar, code blocks, dialogs, settings panel, composer), `-full` (avatars, badges, reaction pills). The theme schema already carries these four tokens; the `lg` value moves from 12 px to 16 px. A nested element's radius is at most its parent's radius minus the padding between them. Hard-coded radii are not allowed in components.
7. **Composer** is one rounded field: attach (+) on the left, text, emoji on the right; send is Enter. No toolbar row. The attach control opens one tiered menu — **Photo or video** (the primary action), **File**, and a **More** flyout holding **Poll** and **Location** — so the composer row carries no separate poll or location buttons (see [0010](0010-secure-mobile-webview-origin.md) and [0011](0011-mobile-native-media-picker.md) for the mobile picker behind it). Picked, dropped or pasted files are **staged** in a preview strip above the field and leave the device only on an explicit Send; the text in the field becomes their caption (the first file of an album carries it). Every staged picture shows its own thumbnail and every staged video its poster frame; a staged file that cannot be previewed shows a muted file-type glyph instead of a blank tile, so the strip never looks stuck.
8. **Icons.** Still no emoji in chrome. The Lucide allowlist may grow with functional glyphs the layout needs (hash for rooms, lock, users, settings, plus, search, bell, pin). Controls keep `aria-label`.
9. **Keep daily controls only on the main surface**: search, new room, mention/reply/react/send, members toggle, unread badges. Everything else belongs to the settings menu or the room's context menu.

## Consequences
- Tokens: add `--alloy-radius-*` and sidebar/rail surface tokens to the theme crate (additive, schema v0 compatible); regenerate CSS with `gen-css`.
- UI work: `AdaptiveShell`, `RoomList`, `Timeline`, `MessageRow`, `Composer`, `SettingsDialog`, `RoomDetails` (becomes the members panel) are reworked; new `SpaceRail`, `UserPanel`, `Sidebar`, `MembersPanel`. The room-list filter chips of 0001 item 5 sit in a bordered segmented toggle above the grouped sections, and sections plus search stay the primary way to narrow the list.
- The emoji-guard test and the colour/AA requirements stay. Reviewers reject hard-coded radii and hex colours.
- The members, mention, upload-progress and media-viewer work of #66-#68 continues and plugs into this layout.

Note (2026-10-19): the separate members column described here was removed; members live in Room info > Members ([0006](0006-shared-controls-tags-and-one-members-ui.md)).
