---
id: adr-0023-alloy-brand-kit
type: architecture-design
status: accepted
title: "ADR 0023: Alloy brand kit v1.0 visual identity, flat opaque surfaces, and typography"
parent: alloy-architecture
depends-on:
  - adr-0001-ui-visual-language
  - adr-0005-mobile-first-shell
  - adr-0012-shadcn-svelte-primitives
  - adr-0015-a11y-contrast-tokens
  - adr-0018-timestamps-and-chat-backgrounds
supersedes:
  - adr-0014-flush-light-material-shell
tags: [adr, design, ui, brand, theme, typography]
---

# 0023: Alloy brand kit v1.0 visual identity, flat opaque surfaces, and typography

- Status: accepted (2026-12-10); its hairline pane separators and the flush geometry it kept from 0014 are superseded by 0025, which also replaces its control/card radii (10/16px) with a 12/20px scale; the brand kit, flat opaque material and type stand.
- Date: 2026-12-10
- Supersedes: ADR 0014's material model (chromatic aurora, noise grain, translucent glass panes, `backdrop-filter` blur) and visual token values (palette, type scale, radii, motion timings, icon stroke).
- Source: Alloy Production Brand Kit v1.0 (`01_Brand_Guide/Alloy_Complete_Brand_Guide.pdf`, `06_Design_System/tokens.json`, `06_Design_System/contrast.json`, `05_Product_UI/unified-inbox-desktop.png`, `05_Product_UI/interface-components.png`).

## Context

ADR 0014 introduced a four-layer translucent shell over a radial-gradient aurora with SVG noise grain and `backdrop-filter` blur on navigation, conversation, and floating panes, paired with generic indigo/blue accents. While ADR 0014 improved geometry (flush panes, read-first Room Info, token discipline), the chromatic glass material and blue palette did not match Alloy's approved visual identity and added compositor overhead and contrast complexity across light and dark modes.

Alloy now has an approved production brand system (`v1.0`): a calm, mostly neutral interface anchored by **Ink** (`#17191C`) and **Paper** (`#F5F5F2`), with **Copper** (`#E8A66A`) reserved for selected controls, primary actions, unread emphasis, and own messages (~75% neutrals / 15% supporting surfaces / 10% Copper), flat opaque surfaces separated by hairlines, local **Inter** and **JetBrains Mono** typography, 1.75px round-cap icons, explicit source identification (dot + platform name), and plain-word message state tints.

## Decision

### 1. Built-in theme retuning (theme IDs unchanged)

Built-in themes `alloy-light`, `alloy-dark`, and `alloy-amoled` are retuned in `crates/alloy-theme/src/builtin.rs` and `packages/themes/alloy-{light,dark,amoled}.json`. Theme IDs do not change, so saved user preferences require no migration. Third-party and non-Alloy themes (`solarized-sand`, `midnight-ocean`, `nord-frost`, `dracula-night`, `catppuccin-mocha`, `rose-pine`, `emerald-forest`, `tokyo-sunset`, `cyber-amoled`) are left untouched.

- **`alloy-light`**: Paper canvas (`#F5F5F2`), white raised chrome (`#FFFFFF`), subtle surface (`#EFEEEA`), Ink primary text (`#17191C`, 16.13:1 on Paper), muted text (`#666B70`, 4.93:1 on Paper / 5.38:1 on White), Copper accent fill (`#E8A66A`) with Ink text on accent (`#17191C`, 8.47:1), deep Copper (`#8A501D`) for links/accent text and focus rings (never raw Copper text on Paper, which is 1.90:1, and never white on Copper, which is 2.08:1), hairline (`#DEDDD8`), light Copper tint (`#FBEADB`) for selected chat rows, light Copper tint (`#F6DFCC`) with Ink text for own bubbles, subtle (`#EFEEEA`) with Ink text for incoming bubbles.
- **`alloy-dark`**: Ink canvas (`#17191C`), dark raised chrome (`#222427`), Paper primary text (`#F5F5F2`, 16.13:1 on Ink), Copper accent fill (`#E8A66A`) with Ink text on accent (`#17191C`, 8.47:1), warm Copper (`#443223`) with Paper text for own bubbles, raised dark (`#222427`) with Paper text for incoming bubbles, dark warm Copper tint (`#3A2D22`) for selected chat rows, hairline (`#2E3034`).
- **`alloy-amoled`**: Extends `alloy-dark` onto a true black (`#000000`) canvas with `#0A0B0C` chrome, `#16171A` elevated/incoming bubbles, and `#1F2124` hairlines.

### 2. Flat, opaque material model (superseding ADR 0014's glass and aurora)

- Remove the chromatic aurora, monochrome SVG grain, and translucent `backdrop-filter` blur from the shell, side panels, conversation pane, composer popovers, dialogs, menus, and pickers.
- Chrome panes paint opaque `var(--alloy-color-surface-panel)`, the conversation paints opaque `var(--alloy-color-surface-canvas)`, and floating layers (menus, modals, pickers, command palette, settings) paint opaque `var(--alloy-color-surface-elevated)` with a 1px hairline border (`--alloy-color-border-hairline`) and quiet elevation shadow.
- Existing `--alloy-chrome-*`, `--alloy-chat-*`, and `--alloy-glass-*` alias variables in `tokens.css` are preserved and re-bound to the flat opaque tokens so downstream styles and custom themes stay intact without breaking selectors.

### 3. Local typography, radii, motion, and iconography

- **Fonts**: Bundle `Inter` (`@fontsource-variable/inter`, OFL) for UI and `JetBrains Mono` (`@fontsource-variable/jetbrains-mono`, OFL) for technical labels and code locally via Vite. No network font requests.
- **Type scale**: Relative `rem` scale over 16px root baseline matching the brand scale while keeping `prefs.fontScale` proportional: caption `12px` (`xs`), `13px` (`sm`), body-small `14px` (`base`), body `16px` (`lg`), H3 `20px` (`xl`), H2 `28px` (`xxl`); chrome uses title `15px` (brand label), row `13px`, preview/meta `12px`; heading line-height `1.15`, body line-height `1.5`.
- **Radii**: Small `6px` (`radii.sm`, bubble tail), control `10px` (`radii.md`/`lg`, nested bubble card, controls), card/bubble/shell `16px` (`radii.xl`/`2xl`, bubbles, floating shells), pill `9999px` (`radii.full`). *Superseded by 0025: control and nested card `12px`, card and bubble `20px`; the small and pill steps stand.*
- **Spacing**: 4px grid (`--alloy-spacing-scale-1..8`: 4, 8, 12, 16, 20, 24, 32, 40px).
- **Motion**: `120ms` fast, `180ms` normal, `240ms` slow; `0ms` under `prefers-reduced-motion` or `data-reduced-motion="true"`.
- **Iconography**: Lucide icons render at `1.75px` stroke width (`--alloy-icon-stroke-width: 1.75`) with round caps and round joins.

### 4. Source identification and message states

- **Source identification**: Connected networks stay identifiable without replacing Alloy branding. Telegram (`#269BD0` dot, `#17678F` light / `#5CBCE8` dark text) and Messenger (`#0866FF` Facebook Blue dot, `#0464FF` light / `#3C87FF` dark text, per Meta's February 2025 Messenger icon guidance) are rendered as a coloured dot paired with the platform name in the chat header, sidebar scope pills, and settings — never colour alone.
- **Message states**: Draft, Sending, Failed (with Retry/Discard), and Sent use plain words paired with mode-adapted semantic tints (`color.status.{draft_bg,sending_bg,failed_bg,sent_bg}`), never colour alone.

### 5. Additive schema and ADR 0015 contrast extensions

- New schema fields in `crates/alloy-theme/src/schema.rs` and `schemas/theme.schema.json` (`color.source.*`, `color.border.hairline`, `color.status.{draft_bg,sending_bg,failed_bg,sent_bg}`, `icon.stroke_width`) are all optional. `ThemeResolver::fill_derived_defaults` supplies mode-appropriate defaults when absent, so existing and custom user themes keep loading with zero breaking changes.
- Because `color.text.on_accent` is Ink (`#17191C`) on Copper (`#E8A66A`) while `--alloy-danger-fill` (`color-mix(status.error 70%, black)`) is dark red, destructive controls paint `--alloy-danger-text` (`#FFFFFF`) rather than `text.on_accent`.
- The ADR 0015 theme checker (`crates/alloy-theme/src/resolver.rs` and `contrast-a11y.test.ts`) verifies the flat opaque chrome/chat surfaces, white-on-danger-fill, source text on canvas and panel, primary text on `accent.subtle` (selected rows), and primary text on all four message-state tints across all 12 shipped themes.

### 6. What remains unchanged from earlier ADRs

- **ADR 0001**: Single design-token source in `crates/alloy-theme`, no decorative emoji, theme switcher, deterministic per-user name colours (`color.user.1..12`), and bubble chat default.
- **ADR 0005**: Mobile-first adaptive shell, 44px touch targets on narrow/coarse viewports, safe-area inset handling, and phone single-pane navigation.
- **ADR 0012**: Vendored shadcn-svelte/Bits UI primitives, Tailwind v4 without Preflight, `data-theme`-driven dark variant, and `app.css` as the sole shadcn-to-Alloy token bridge.
- **ADR 0014 (kept parts)**: Flush geometry (no outer shell padding or pane cards), read-first Room Details panel, portalled overlays, and the token-discipline audit (`tokens-audit.test.ts`).
- **ADR 0015**: Automated WCAG AA (4.5:1) contrast enforcement in `alloy-theme` and `contrast-a11y.test.ts`, luminance-chosen avatar initials (`pickAvatarOnColor`), derived own-bubble meta (82%), and derived danger fill (70% black).
- **ADR 0018**: Timestamp formatting and per-chat background preferences.

## Consequences

- Every built-in Alloy theme presents a unified Ink / Paper / Copper identity with flat opaque panes, crisp hairlines, local Inter + JetBrains Mono typography, and verified WCAG AA contrast across every surface and state.
- Removing `backdrop-filter` from panes and popovers eliminates continuous GPU backdrop recomposition on desktop and Android WebViews while preserving full layout and overlay portability.
- Theme authors who omit the new optional brand keys inherit compliant defaults automatically.
