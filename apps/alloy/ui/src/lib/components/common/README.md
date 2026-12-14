# Common Components

Foundation components for Alloy UI, implementing decision 0001 (text-first, colored user identity, Telegram-inspired).

## Components

### Avatar

Circular avatar with initials and optional image. Supports presence indicators.

**Props:**
- `userId?: string` - Matrix user ID for color derivation
- `displayName?: string | null` - Display name for initials
- `src?: string | null` - Image URL (fallback to initials)
- `size?: 'xs' | 'sm' | 'md' | 'lg' | 'xl'` - Default: `'md'` (36px)
- `presence?: 'online' | 'away' | 'busy' | 'offline' | null` - Colored dot indicator
- `alt?: string` - Image alt text (derived from displayName/userId if not provided)
- `class?: string` - CSS class

### UserName

Colored sender name. Uses deterministic color from Matrix user ID.

**Props:**
- `userId: string` - Matrix user ID (required)
- `displayName?: string | null` - Display name (defaults to userId)
- `class?: string` - CSS class

### Toggle

Accessible switch/toggle control with animation and reduced-motion support.

**Props:**
- `checked?: boolean` - Bindable state, default `false`
- `label: string` - Aria-label (required)
- `disabled?: boolean` - Default `false`
- `onchange?: (checked: boolean) => void` - Change callback
- `class?: string` - CSS class

**Keyboard:** Space, Enter to toggle. Focus-visible outline.

### SegmentedControl

Radio group with roving tabindex and keyboard navigation (arrows, Home, End).

**Props:**
- `options: Array<{ value: string; label: string }>` - Option list (required)
- `value?: string` - Bindable selected value
- `label?: string` - Aria-label for group
- `disabled?: boolean` - Default `false`
- `onchange?: (value: string) => void` - Change callback
- `class?: string` - CSS class

**Keyboard:** Arrow Left/Right, Up/Down to navigate. Home/End to jump.

### Badge

Unread count badge with optional muted variant. Does not render if count is 0 or undefined.

**Props:**
- `count?: number | string` - Badge count/label
- `variant?: 'default' | 'muted'` - Default: `'default'` (accent color)
- `max?: number` - Threshold for `{max}+` display (default: 99)
- `class?: string` - CSS class

### Button

Text-first button with optional leading icon. Variants: primary (accent), secondary (elevated surface with border), ghost (subtle), danger (red), and link (inline text action using `--alloy-color-text-link` with underline on hover).

**Props:**
- `variant?: 'primary' | 'secondary' | 'ghost' | 'danger' | 'link'` - Default: `'primary'`
- `size?: 'sm' | 'md' | 'lg'` - Default: `'md'`
- `disabled?: boolean` - Default `false`
- `loading?: boolean` - Default `false`
- `type?: 'button' | 'submit' | 'reset'` - Default: `'button'`
- `icon?: Component` - Lucide icon component (optional)
- `ariaLabel?: string` - Aria-label (optional)
- `tooltip?: string` - Tooltip text (`data-tooltip`)
- `shortcut?: string` - Keyboard shortcut hint (`data-shortcut`)
- `onclick?: (event: MouseEvent) => void` - Click handler
- `children?: Snippet` - Button text/content
- `class?: string` - CSS class

### IconButton

Standardized icon-only action button with uniform desktop sizing, corner radii, and automatic 44×44px touch-target expansion on mobile and coarse pointers (`@media (max-width: 899px), (pointer: coarse)`).

**Props:**
- `icon: Component` - Lucide icon component (required)
- `ariaLabel: string` - Accessible name (required)
- `size?: 'sm' | 'md' | 'lg'` - `sm` (28px), `md` (32px), `lg` (40px). Default: `'md'`
- `shape?: 'rounded' | 'circle'` - `rounded` (`--alloy-radii-md`) or `circle` (`--alloy-radii-full`). Default: `'rounded'`
- `variant?: 'ghost' | 'surface' | 'danger'` - Default: `'ghost'`
- `iconSize?: 16 | 20 | 24` - Overrides default icon size (`16` for `sm`, `20` for `md`/`lg`)
- `tooltip?: string` - Tooltip text (`data-tooltip`)
- `title?: string` - Native title attribute
- `shortcut?: string` - Keyboard shortcut hint (`data-shortcut`)
- `disabled?: boolean` - Default: `false`
- `type?: 'button' | 'submit' | 'reset'` - Default: `'button'`
- `el?: HTMLButtonElement | null` - Bindable button element reference
- `onclick?: (event: MouseEvent) => void` - Click handler
- `class?: string` - CSS class

### Select

Accessible custom dropdown trigger (`aria-haspopup="menu"`) that opens the app-wide context menu on desktop and an action sheet on phones. Shows the selected label with a chevron, supports roving keyboard navigation, and marks the current option with a selected checkmark.

### TextField

Design-system text input wrapping `<input>` with support for leading icon, bindable value and element ref, error/invalid styling, and 44px touch targets on mobile.

### TextArea

Design-system multiline text input wrapping `<textarea>` with bindable value and element ref, token styling, error states, and optional automatic height expansion via `rows` and `maxRows`.

### EmojiPicker

One emoji picker for the composer and message reactions. `EmojiPicker.svelte` is the content: category tabs, search, Recently used, grouped sections with sticky headings, skin tones, keyboard support. `EmojiPickerHost.svelte` is mounted once in the root layout and shows it as a popover on desktop or a bottom sheet on phones. Open it with `emojiPicker.open({ anchor, onpick, keepOpen? })` from `stores/emojiPicker.svelte.ts`. Emoji data loads lazily from `emojibase-data` (`content/emoji.ts`); recents and the skin tone persist in `stores/emojiRecents.ts`.

## Context Menus

The OS-native context menu never appears. `installNativeMenuGuard` (`platform/nativeMenu.ts`, installed in the root layout) suppresses it everywhere and opens our text-edit, link, or selection menu where one applies. A component that needs its own menu uses `use:contextmenu={() => items}` (`platform/contextmenu.ts`). Do not register `oncontextmenu` handlers that bypass `contextMenu.open`; `lib/native-menu-audit.test.ts` enforces this.

A row with `submenu` opens a flyout instead of selecting: the row shows a chevron, has no `onselect`, and its flyout is either a static `items` list or a function re-run on each open. `submenu.search` adds a search field that filters rows by label (trimmed, case-insensitive). With `search.create`, a non-empty query with no exact label match adds a create row (`label(query)`) that calls `onCreate(query)`. `submenu.maxHeight` (default 320px) caps the flyout before it scrolls. `keepOpen` runs `onselect` without closing, so toggles stay open. On desktop, flyouts open beside their row (`placeFlyout`); Arrow-Left or Escape steps back one level, and Tab closes the whole menu. On phones, the flyout drills into the same action sheet with a Back row. Filtering uses `submenuView`; `isSubmenuAction` and `resolveSubmenuItems` are shared with the component.

## Tokens Used

- `--alloy-color-accent-primary`: Primary action, toggle checked state
- `--alloy-color-surface-canvas`, `--alloy-color-surface-subtle`, `--alloy-color-surface-hover`, `--alloy-color-surface-panel`: Background layers
- `--alloy-color-text-primary`, `--alloy-color-text-secondary`, `--alloy-color-text-on-accent`: Text colors
- `--alloy-color-user-1..12`: User identity colors
- `--alloy-color-status-{online,away,busy,offline,error}`: Status indicators
- `--alloy-radii-*`: Border radius
- `--alloy-typography-*`: Font sizes, weights
- `--alloy-motion-duration-fast`: Transition timing
- `--alloy-elevation-sm`: Shadow for depth

## Testing

Each component includes keyboard event handlers and ARIA roles. Test with `@testing-library/svelte` or Vitest component tests.

## Design Rules (Decision 0001)

- No decorative emoji icons anywhere in the component library
- Icons (Lucide) are text-only when UI affords text labels
- User colors are applied to sender names (UserName) and avatar backgrounds (Avatar)
- No color-only identity: names are always shown
- Toggle for theme switching (in Shell); segmented controls for density/layout options
- Tailored for light, dark, and AMOLED themes
