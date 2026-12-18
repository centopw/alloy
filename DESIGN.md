---
name: Alloy Brand Kit v1.0 (ADR 0023 — Copper + Ink / Paper)
adr: docs/decisions/0023-alloy-brand-kit.md
token_source: crates/alloy-theme
colors:
  alloy-dark:
    surface-canvas: '#17191c'
    surface-subtle: '#1e2024'
    surface-panel: '#222427'
    surface-elevated: '#282b2f'
    surface-hover: '#2d3035'
    surface-active: '#34383e'
    text-primary: '#f5f5f2'
    text-secondary: '#c2c4c6'
    text-muted: '#9a9ea3'
    text-link: '#e8a66a'
    text-on-accent: '#17191c'
    accent-primary: '#e8a66a'
    accent-fill: '#e8a66a'
    accent-hover: '#f0b985'
    accent-subtle: '#3a2d22'
    border-hairline: '#2e3034'
    border-prominent: '#747679'
    bubble-own-background: '#443223'
    bubble-own-text: '#f5f5f2'
    bubble-other-background: '#222427'
    bubble-other-text: '#f5f5f2'
    status-online: '#5fb98a'
    status-warning: '#e0a64e'
    status-error: '#ef8380'
    status-info: '#5db8e3'
    source-telegram: '#269bd0'
    source-telegram-text: '#5cbce8'
    source-messenger: '#e87776'
    source-messenger-text: '#f29a99'
  alloy-light:
    surface-canvas: '#f5f5f2'
    surface-subtle: '#efeeea'
    surface-panel: '#ffffff'
    surface-elevated: '#ffffff'
    surface-hover: '#e6e5e0'
    surface-active: '#dfded8'
    text-primary: '#17191c'
    text-secondary: '#4a4e53'
    text-muted: '#62676c'
    text-link: '#8a501d'
    text-on-accent: '#17191c'
    accent-primary: '#8a501d'
    accent-fill: '#e8a66a'
    accent-hover: '#d99557'
    accent-subtle: '#fbeadb'
    border-hairline: '#deddd8'
    border-prominent: '#84868a'
    bubble-own-background: '#f6dfcc'
    bubble-own-text: '#17191c'
    bubble-other-background: '#efeeea'
    bubble-other-text: '#17191c'
    source-telegram: '#269bd0'
    source-telegram-text: '#17678f'
    source-messenger: '#e87776'
    source-messenger-text: '#a83b3a'
  alloy-amoled:
    surface-canvas: '#000000'
    surface-subtle: '#0e0f11'
    surface-panel: '#0a0b0c'
    surface-elevated: '#16171a'
    surface-hover: '#1c1e21'
    surface-active: '#24262a'
    border-hairline: '#1f2124'
    border-prominent: '#646669'
    bubble-other-background: '#16171a'
typography:
  sans: "'Inter Variable', Inter, system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif"
  mono: "'JetBrains Mono Variable', 'JetBrains Mono', ui-monospace, monospace"
  scale:
    xs: 0.75rem    # 12px (caption, timestamps, metadata)
    sm: 0.8125rem  # 13px (list rows, compact controls)
    base: 0.875rem # 14px (body-small, composer, standard UI)
    lg: 1rem       # 16px (primary reading body)
    xl: 1.25rem    # 20px (H3 / section titles)
    xxl: 1.75rem   # 28px (H2 / top-level headings)
  chrome:
    title: 0.9375rem   # 15px (header / brand label)
    row: 0.8125rem     # 13px (sidebar row title)
    preview: 0.75rem   # 12px (sidebar message preview)
    meta: 0.75rem      # 12px (timestamps, badges)
  lineHeight:
    tight: 1.15
    normal: 1.5
    relaxed: 1.75
radii:
  none: 0px
  sm: 6px      # bubble tail, compact pills
  md: 10px     # controls, inputs, buttons, nested bubble cards
  lg: 10px     # controls alias
  xl: 16px     # bubbles, cards, floating shells / dialogs
  2xl: 16px    # floating shells alias
  full: 9999px # avatars, badges, status dots
spacing:
  scale-1: 4px
  scale-2: 8px
  scale-3: 12px
  scale-4: 16px
  scale-5: 20px
  scale-6: 24px
  scale-7: 32px
  scale-8: 40px
layout:
  rail-width: 56px
  header-height-desktop: 52px
  header-height-phone: 56px
  touch-target-mobile: 44px
  breakpoints:
    phone: '<= 899px'
    medium: '900px – 1099px'
    wide: '>= 1100px'
motion:
  instant: 75ms
  fast: 120ms
  normal: 180ms
  slow: 240ms
  reduced: 0ms
iconography:
  library: Lucide
  stroke-width: 1.75px
  stroke-linecap: round
  stroke-linejoin: round
---

# Alloy Design System (ADR 0023)

Alloy's visual identity is defined by **ADR 0023: Alloy Brand Kit v1.0** (`docs/decisions/0023-alloy-brand-kit.md`). `crates/alloy-theme` is the single source of truth for design tokens; `cargo run -p alloy-theme --bin gen-css` (`pnpm gen:themes` in `apps/alloy/ui`) compiles all 12 themes into `apps/alloy/ui/src/lib/theme/generated/themes.css` and `themes.json`.

## Brand & Style

Alloy is a calm, neutral, multi-network messaging workspace anchored by **Ink** (`#17191C`) and **Paper** (`#F5F5F2`), with **Copper** (`#E8A66A`) reserved for selected controls, primary actions, unread emphasis, and own messages (~75% neutrals / 15% supporting surfaces / 10% Copper).

- **Tone:** Calm, legible, utilitarian, and distraction-free across both light and dark rooms.
- **Visual Discipline:** Flat, opaque surfaces separated by crisp `1px` hairlines. No chromatic aurora backgrounds, no noise grain, no translucent glass panes, and no `backdrop-filter` blur (ADR 0023 supersedes ADR 0014's glass model).
- **Accessibility:** Every shipped theme is checked automatically by `crates/alloy-theme` and `apps/alloy/ui/src/lib/theme/contrast-a11y.test.ts` for WCAG 2.1 AA contrast (`>= 4.5:1` for text and interactive labels, `>= 3:1` for prominent borders).
- **No Decorative Emoji:** UI chrome uses crisp Lucide icons (`1.75px` stroke, round caps and joins) rather than decorative emoji (ADR 0001).

## Colors & Themes

### Shipped Themes (12 Total)

Built-in Alloy themes carry the Copper + Ink / Paper brand identity:
- **`alloy-light`** (`light`): Paper canvas (`#F5F5F2`), white raised chrome (`#FFFFFF`), subtle surface (`#EFEEEA`), Ink primary text (`#17191C`, 16.13:1 on Paper), Copper fill (`#E8A66A`) with Ink on-accent (`#17191C`, 8.47:1), Deep Copper (`#8A501D`) for links/focus rings (never raw Copper text on Paper), hairline (`#DEDDD8`), light Copper tint (`#FBEADB`) for selected rows, own bubble (`#F6DFCC` / `#17191C`), incoming bubble (`#EFEEEA` / `#17191C`).
- **`alloy-dark`** (`dark`): Ink canvas (`#17191C`), raised chrome (`#222427`), subtle surface (`#1E2024`), elevated floating surface (`#282B2F`), Paper primary text (`#F5F5F2`, 16.13:1 on Ink), Copper accent (`#E8A66A`) with Ink on-accent (`#17191C`), hairline (`#2E3034`), warm Copper tint (`#3A2D22`) for selected rows, own bubble (`#443223` / `#F5F5F2`), incoming bubble (`#222427` / `#F5F5F2`).
- **`alloy-amoled`** (`amoled`): True black canvas (`#000000`), `#0A0B0C` chrome, `#16171A` elevated/incoming bubbles, `#1F2124` hairlines, preserving Copper accents and Ink-on-Copper readability.

Nine additional community/palette themes ship alongside the built-ins (`catppuccin-mocha`, `cyber-amoled`, `dracula-night`, `emerald-forest`, `midnight-ocean`, `nord-frost`, `rose-pine`, `solarized-sand`, `tokyo-sunset`), all validated by the same 81-check WCAG AA contrast suite.

### Semantic Surface Tokens

All components consume canonical `--alloy-color-*` tokens (no `--alloy-glass-*` or legacy prototype aliases):
- **Canvas (`--alloy-color-surface-canvas`):** Central conversation stage and root background.
- **Subtle (`--alloy-color-surface-subtle`):** Inset controls, composer fields, secondary pills, and code blocks.
- **Panel / Chrome (`--alloy-color-surface-panel`):** Flat opaque navigation rail, room list sidebar, and room info inspector.
- **Elevated (`--alloy-color-surface-elevated`):** Opaque floating layers — modals, popovers, context menus, command palette, pickers, and settings dialogs.
- **Hover / Active (`--alloy-color-surface-hover`, `--alloy-color-surface-active`):** Interactive pointer hover and pressed states.
- **Borders (`--alloy-color-border-hairline`, `--alloy-color-border-subtle`, `--alloy-color-border-prominent`):** `1px` panel partitions and accessible control outlines.
- **Destructive Controls (`--alloy-danger-fill`, `--alloy-danger-text`):** Derived `color-mix(in srgb, var(--alloy-color-status-error) 70%, black)` paired with `#FFFFFF` so destructive buttons always clear 4.5:1 even when primary accent text is dark Ink.

### Source Identification & Message States

- **Network Sources:** Always paired as a coloured dot plus explicit platform name — never colour alone.
  - **Telegram:** `#269BD0` dot, `#17678F` light / `#5CBCE8` dark text.
  - **Messenger:** `#E87776` dot, `#A83B3A` light / `#F29A99` dark text.
- **Message States:** Draft, Sending, Failed (with Retry/Discard), and Sent use plain words paired with mode-adapted semantic tints (`--alloy-color-status-{draft,sending,failed,sent}-bg`).
- **Sender Name Palette:** Deterministic 12-color per-user palette (`--alloy-color-user-1..12`) for group conversation legibility.

## Typography

Fonts are bundled locally via Vite (`@fontsource-variable/inter` and `@fontsource-variable/jetbrains-mono`) with zero external network font requests.

### Scale (`rem` over 16px root baseline)

`apps/alloy/ui/src/lib/tokens.css` expresses the type scale in `rem` so user `prefs.fontScale` scales the entire UI proportionally across every active theme:

| Token | Value | px at 100% | Role |
| --- | --- | --- | --- |
| `--alloy-typography-size-xs` | `0.75rem` | `12px` | Captions, timestamps, metadata, previews |
| `--alloy-typography-size-sm` | `0.8125rem` | `13px` | Sidebar rows, compact controls, secondary labels |
| `--alloy-typography-size-base` | `0.875rem` | `14px` | Standard UI body, composer text, inspector fields |
| `--alloy-typography-size-lg` | `1rem` | `16px` | Primary reading body / expanded copy |
| `--alloy-typography-size-xl` | `1.25rem` | `20px` | Section headings (H3) |
| `--alloy-typography-size-xxl` | `1.75rem` | `28px` | Top-level view / onboarding headings (H2) |

Chrome helper tokens: `--alloy-font-size-title` (`0.9375rem` / `15px`), `--alloy-font-size-row` (`0.8125rem` / `13px`), `--alloy-font-size-preview` (`0.75rem` / `12px`), `--alloy-font-size-meta` (`0.75rem` / `12px`). Line heights: `1.15` tight (headings), `1.5` normal (body), `1.75` relaxed.

## Layout, Breakpoints & Spacing

Alloy uses a flush, edge-to-edge multi-pane workspace separated by `1px` hairlines (`--alloy-color-border-hairline`), with shared geometry defined in `apps/alloy/ui/src/lib/layout.css` and `apps/alloy/ui/src/lib/mobile.css`.

### Column Architecture
1. **Navigation Rail (Far Left):** `56px` wide (`--alloy-layout-rail-width: 56px`).
2. **Room List Sidebar:** Docked panel separated by a `1px` hairline, with `16px` gutter (`--alloy-layout-gutter`), `8px` row inset, and `12px` horizontal row padding.
3. **Conversation Timeline (Center):** Fluid reading column on `--alloy-color-surface-canvas` with `52px` desktop header (`56px` on phones) and sticky bottom composer.
4. **Room Details / Search Inspector (Right):** Read-first collapsible panel on `--alloy-color-surface-panel`.

### Responsive Breakpoints (ADR 0002 / ADR 0005)
- **Wide Desktop (`>= 1100px`):** Multi-pane shell with rail, sidebar, conversation, and docked inspector.
- **Medium (`900px – 1099px`):** Rail + sidebar + conversation; inspector opens as an overlay drawer.
- **Phone / Narrow (`<= 899px`):** Single-pane drill-down navigation with a `56px` bottom `MobileTabBar`, `44px` minimum touch targets (`--alloy-touch-target`), `16px` form inputs to prevent mobile browser zoom, and safe-area inset handling (`--alloy-safe-area-*`).

### Spacing & Density
4px base grid (`--alloy-spacing-scale-1..8`: `4, 8, 12, 16, 20, 24, 32, 40px`). Density presets (`[data-density="compact" | "normal" | "cozy"]`) adjust avatar size (`28 / 36 / 40px`), item padding (`4 / 8 / 12px`), and bubble padding (`12x8 / 14x10 / 16x12px`).

## Elevation, Radii & Motion

### Flat Opaque Surface Architecture
- **Docked Panes:** Flat opaque `surface-canvas` (conversation) and `surface-panel` (chrome), separated by `1px` `border-hairline` — no shadows, no backdrop blur.
- **Floating Layers (Modals, Menus, Popovers, Pickers, Command Palette):** Opaque `surface-elevated` with a `1px solid var(--alloy-color-border-hairline)` frame, quiet drop shadow (`--alloy-elevation-md` or `--alloy-elevation-lg`), and dark scrim (`--alloy-color-scrim`) behind modals.

### Brand Radii (`6px / 10px / 16px / 9999px`)
- **`--alloy-radii-none` (`0px`):** Docked structural panes and split dividers.
- **`--alloy-radii-sm` (`6px`):** Message bubble tail corner (`--alloy-bubble-radius-tail`), compact chips/badges.
- **`--alloy-radii-md` / `--alloy-radii-lg` (`10px`):** Interactive controls, inputs, buttons, nested cards inside bubbles (`--alloy-bubble-radius-nested`), and shadcn-svelte `--radius`.
- **`--alloy-radii-xl` / `--alloy-radii-2xl` (`16px`):** Message bubbles (`--alloy-bubble-radius`), cards, and floating dialog/menu shells.
- **`--alloy-radii-full` (`9999px`):** Avatars, unread count pills, status dots, and pill toggles.

### Motion & Reduced Motion
- Durations: `75ms` instant, `120ms` fast, `180ms` normal, `240ms` slow.
- `tokens.css` is the single source of truth for `@media (prefers-reduced-motion: reduce)` and `[data-reduced-motion="true"]`, collapsing all durations to `0ms` / `0.01ms` and disabling smooth scrolling.

## Token Discipline & Audits

- `apps/alloy/ui/src/lib/tokens-audit.test.ts` enforces zero colour literals, zero non-zero `border-radius` literals, scale-aligned spacing, and zero deprecated `--alloy-glass-*`, `--alloy-brand-highlight`, or legacy prototype aliases across all shipped Svelte components and `tokens.css`.
- `apps/alloy/ui/src/app.css` is the sole bridge from vendored shadcn-svelte/Bits UI primitives to `--alloy-*` tokens, using Tailwind v4 without Preflight and `@custom-variant dark` keyed off `data-theme`.
