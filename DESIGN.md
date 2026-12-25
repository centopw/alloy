---
name: Copper Fluent
colors:
  shell-canvas: '#ECEEF2'
  card-surface: '#FFFFFF'
  surface-subtle: '#F2F4F7'
  surface-hover: '#E3E7EE'
  nav-active: '#DFE4EC'
  segment-track: '#E7EBF1'
  text-primary: '#17191C'
  text-secondary: '#565C66'
  ink: '#17191C'
  on-ink: '#FFFFFF'
  copper: '#E8A66A'
  copper-soft: '#F6DEC6'
  selected-surface: '#E8A66A'
  selected-text: '#17191C'
  primary-fill: '#17191C'
  primary-fill-hover: '#2C3036'
  primary-text: '#FFFFFF'
  badge-soft: '#F6DEC6'
  pastel-mint: '#C4EBD4'
  pastel-sky: '#D2E7FB'
  pastel-coral: '#FAD8CE'
  danger: '#B42318'
  danger-soft: '#FDECEC'
  bubble-other: '#F2F4F7'
  bubble-own: '#E8A66A'
  focus-ring: '#8A501D'
typography:
  display: { fontFamily: Inter, fontSize: 25px, fontWeight: '600', lineHeight: 32px, letterSpacing: -0.02em }
  heading: { fontFamily: Inter, fontSize: 16px, fontWeight: '600', lineHeight: 24px, letterSpacing: -0.01em }
  title: { fontFamily: Inter, fontSize: 15px, fontWeight: '600', lineHeight: 20px, letterSpacing: -0.01em }
  body: { fontFamily: Inter, fontSize: 15px, fontWeight: '400', lineHeight: 22px, letterSpacing: 0em }
  row: { fontFamily: Inter, fontSize: 13px, fontWeight: '400', lineHeight: 18px, letterSpacing: 0em }
  preview: { fontFamily: Inter, fontSize: 12px, fontWeight: '400', lineHeight: 16px, letterSpacing: 0em }
  meta: { fontFamily: Inter, fontSize: 12px, fontWeight: '500', lineHeight: 16px, letterSpacing: 0.01em }
  code: { fontFamily: JetBrains Mono, fontSize: 12px, fontWeight: '400', lineHeight: 16px, letterSpacing: 0em }
rounded:
  card: 20px
  bubble: 20px
  bubble-tail: 6px
  control: 12px
  small: 6px
  pill: 9999px
spacing:
  gutter: 12px
  space-1: 4px
  space-2: 8px
  space-3: 12px
  space-4: 16px
  space-5: 20px
  space-6: 24px
---

## Brand & Style

Alloy is a calm client for personal Telegram and Messenger accounts, and the shell is a Fluent-like workspace: a neutral canvas with borderless white cards, one warm copper accent, and one filled primary action per screen.

- **Tone and discipline:** Calm and fluent; two surfaces only — canvas and card — plus soft tints that carry meaning, with no gradients, grain, `backdrop-filter` or card borders.
- **Hierarchy:** Cards separate the jobs; inside a card, spacing and type weight do the work, and hairlines survive only as row dividers. Interaction is 150–180ms, hover a fill, selection copper.

Every colour derives from the theme palette: all twelve themes take the same shell with no schema change, dark themes inverting the canvas/card pair and deep-tinting the pastels.

## Colors

### Surface Architecture & Foundations
- **Shell Canvas (`#ECEEF2`):** The window background behind every card. Dark `#111316`; Pure black stays `#000000`.
- **Card Surface (`#FFFFFF`):** Chat list, conversation, composer, details and settings cards, and the chat surface itself. Dark `#1C1F24`.
- **Soft Surface (`#F2F4F7`):** Received bubbles, search fields, the pinned row, inset plates. Dark `#252931`.
- **Hover / Active Fill (`#E3E7EE` hover, `#DFE4EC` active):** Pointer feedback on rows and quiet controls; the rail item selected or toggled on. Dark `#2C313B` hover, `#252A33` active.

### Structural Strokes & Dividers
- **Row Divider (`rgba(23, 25, 28, 0.08)`):** The only line in the interface, and only inside a card between the rows of one group. Dark `rgba(255, 255, 255, 0.09)`.
- **Divider on Copper (`rgba(23, 25, 28, 0.16)`):** Separates text from the status line inside a selected row or own message.
- **Cards draw no border;** surface alone tells a card from the canvas.
- **Focus Ring (`--alloy-color-accent-primary`: `#8A501D` light, `#E8A66A` dark):** a 2px ring, 2px offset; never removed, never colour-only.

### Functional Accents
- **Copper (`#E8A66A`):** Selection and warmth — selected chat row, own messages in the Alloy themes, the rail's active indicator, soft unread badges, the brand mark. It carries Ink text (`#17191C`); copper is never body text and white never sits on it.
- **Primary Fill (`#17191C` light, `#F3F4F6` dark):** Exactly one filled button per screen — Send, Add account, the first-run action — with `on-ink` text.
- **Mint (`#C4EBD4`), Sky (`#D2E7FB`), Coral (`#FAD8CE`):** Flat pastel cards only in the details panel, start screen and settings page, each with its text pair and a `-control`; dark themes use deep tints (`#1B3328`, `#1A2D40`, `#38221D`) and light text.
- **Danger (`#B42318`, soft `#FDECEC`):** Failed sends and destructive confirmations; a failed message turns its own bubble pale red with the quiet status line inside it, never a red box beside it. Success (`#1D6847`) marks connected and delivered states with words.

### Typography Hierarchy
- **Text Primary (`#17191C` light, `#F3F4F6` dark):** Row names, message bodies, card titles, input text.
- **Text Secondary (`#565C66` light, `#A1A9B5` dark):** Previews, subtitles, rail labels, timestamps.
- **Muted / Draft (`#8F4212` light, `#F0B27A` dark):** Draft markers and quiet meta; a draft keeps the word "Draft:".

## Typography

Inter for the interface, JetBrains Mono for identifiers, code and labels; both bundled locally. Sizes run through the `--alloy-font-size-*` chrome tokens so the text-size preference scales them.

### Functional Applications
- **`display` (25px/600):** Page title in a card header — "Chats", "Settings", a room name on the phone.
- **`heading` (16px/600) / `title` (15px/600):** Card headings, panel titles, and the open room's name.
- **`body` (15px/400):** Message text and composer text.
- **`row` (13px/400):** Chat names, list rows, settings values.
- **`preview` (12px/400):** Last-message previews, secondary panel text, rail labels.
- **`meta` (12px/500):** Timestamps, counts, status lines; caps labels use `--alloy-letter-spacing-caps`.
- **`code` (12px/400 JetBrains Mono):** Inline code, message ids, network handles.

## Layout & Spacing

The window is a canvas with cards on it: a 12px gutter at the edge and between every card. No docked panes, no hairlines between regions.

### Column Architecture (Desktop Layout)
1. **Navigation Rail (Far Left):** 88px, on the canvas, no card. Brand mark, views, networks and tag toggles; theme and Settings at the bottom.
2. **Chat List Card:** 280–440px, default 348, user-resizable: view title, chat count and sort, search, removable scope chips, rows.
3. **Conversation Card:** Fluid, minimum 480px: header, pinned row, timeline.
4. **Composer Card:** Below the conversation at exactly its width; with forum topics it docks under the whole card.
5. **Details Card:** 320–420px when open (default 380, user-resizable), the third card in the row.
6. **Settings:** Covers the area right of the rail while the rail stays active; one column of cards, maximum 720px.

### Adaptive Behavior
- **Desktop (≥900px):** Rail + chat list + conversation, plus the details card when open.
- **Narrow (<900px):** No rail; the view switch, then one scrolling chip row of networks, tags and Group.
- **Phone:** Single pane with the existing drill-down, the bottom bar's destinations, 44px targets, safe-area insets; the composer stays at the bottom of the chat pane.
- **Reduced motion:** 0ms.

### Internal Spacing Cadence
- **12px:** Between cards and at the window edge.
- **16–20px:** Inside a card: header padding, row padding, settings rows.
- **8px:** Between a row's avatar and its text, between chips, inside quiet buttons.
- **4px:** Between a name and its preview, between a message's text and its status line.

## Elevation & Depth

### Elevation Tiers
- **Tier 0 (Canvas):** The only background.
- **Tier 1 (Cards):** 20px radius, no border, no shadow.
- **Tier 2 (Inset plates):** Received bubbles, search, the pinned row, segmented tracks. 12px on controls, 20px on bubbles.
- **Tier 3 (Floating layers):** Menus, dialogs, popovers, the command palette, tooltips: opaque card surface, a hairline border, the only drop shadow, portalled to the document body.

## Shapes

One soft, fluent shape language: large radii on cards, small radii on controls, full pills for avatars and badges; a nested radius is at most its parent's minus the padding between them.

### Corner Radii Guidelines
- **20px (`--alloy-card-radius`, `--alloy-bubble-radius`):** Every card, text bubbles, bare pictures and albums, and floating shells.
- **12px (`--alloy-radii-md`/`lg`, `--alloy-bubble-radius-nested`):** Buttons, fields, search, chips, chat rows including the selected one, rail items, settings rows, cards nested in a bubble.
- **6px (`--alloy-radii-sm`):** Bubble tail, tooltips, inline code, keyboard keys.
- **Pill (`--alloy-radii-full`):** Avatars — people, chats and groups alike are circles — badges, rail indicator, segmented thumbs.
- **0:** The phone's flush pane junction.

## Components

### Navigation Rail
- **Dimensions:** 88px wide, full height, on the canvas, no card or divider; items stack 2px apart within a group and 12px between groups.
- **Item:** 20px icon above a 12px label, 46px tall, 12px radius; hover and focus paint the active-navigation surface, and the selected view carries a 3px copper indicator on its leading edge.
- **Groups:** Views (single choice) above networks and tag toggles; badges are chips, not solid dots.
- **Bottom:** Theme toggle and Settings; Settings keeps the active treatment while open.
- **Phones:** No rail; a view switch and one chip row (networks, tags, Group) above the chat list.

### Channels & Room List
- **Card:** 20px radius, 20px padding. The header holds the view title (`display`), the chat count and one sort button (Newest, Unread, Name).
- **Header state:** The active view names the list, and active networks and tags show as removable scope chips under the search ("Telegram ×"), so a filtered list explains itself. Tag grouping and the account scope sit in the sort and pane menu; phones show one chip row of networks and tags.
- **Row:** 40px avatar, name in `row` at 600 weight, preview in text-secondary, time and unread badge on the right; the selected row is a solid copper fill with ink text and one target, and muted rooms keep the name in text-secondary with a muted bell.

### Message Timeline & Message Groups
- **Header:** 44px avatar, room name (`display`), network dot with member count, notifications and details toggles.
- **Pinned row:** A soft inset plate with the pin icon, author, a clamped excerpt and a close control.
- **Bubbles:** Received on the soft surface, own solid copper with ink text in the Alloy themes, both 20px with a 6px sender-side tail; a 32px circle avatar sits on the sender side, and time and ticks sit inside the bubble bottom-right in `meta`.
- **Replies:** The quote is the bubble's first band, not a second surface: a 3px sender-colour spine, a 6px radius, an 8% tint, the sender's name over a clamped excerpt, and a click that jumps to the original. `modern` and `irc` keep it above the text.
- **Failed:** The bubble turns `status-failed-bg` with a soft `status-error` rim and the quiet status line inside it: alert icon, "Failed to send" · Retry (retryable only) · Discard (transaction only).
- **Motion:** New messages fade in only when reduced motion is off.

### Message Composer
- **Card:** Its own card below the conversation, exactly its width, 20px radius, 20px padding; with forum topics it docks under the combined card.
- **Field:** Soft surface, 12px radius, no border; focus draws the accent ring on the field, not a glow. The placeholder names the room ("Message Dev Circle").
- **Controls:** Attach left, send right as the screen's filled primary button, disabled with a quiet fill until there is something to send.
- **Attachment strip:** Staged pictures and videos keep thumbnails above the field in the same card, whose four corners stay.

### Settings Page
- **Placement:** Covers everything right of the rail, which stays visible and active; choosing a view, network or tag closes it and applies that filter, and the open chat stays mounted behind it. Phones use the whole screen.
- **Cards:** Appearance (theme, density, text size as segmented controls) in a plain card, and connected accounts as a sky pastel card with the one filled primary action, Add account, and Log out per account; the server's Sync now lives in Devices & Sync.
- **Rows:** Name and description left, control right — segmented tracks or quiet buttons, never full-width bars.
- **Behavior:** Changes apply immediately; Esc or the rail's chat entry returns to the chat.

### Room Details Card
- **Placement:** The details column's wrapper is transparent and stacks separate cards; on phones a full-screen sheet from the conversation header.
- **Content:** Mint identity card (large avatar, name, network and member count, topic, mute switch, close), sky shared-media card with its thumbnail grid, coral shared-files card, then a plain members card; a direct chat has none, an empty section no tinted card.
- **Editing:** Read-first as in decision 0014; tags, search, pinned messages, links and chat background sit in the matching card.

### Start Screen
- **Layout:** Centered cards on the canvas: mint "N chats waiting for you" (up to four unread chats), coral drafts, sky accounts with their state; empty cards are hidden.
- **Action:** The mint card's single filled button opens the first unread (recent chats when nothing is unread); Manage in the accounts card opens settings.

### Rich Embed Cards & Code Blocks
- **Card Shell:** Soft surface, 12px radius, no border; media fills the top with the card's radius.
- **File rows:** A file-type glyph, name and size, and a download control; on copper bubbles they sit on a raised plate.
- **Code Blocks:** A full-width soft plate with a `meta` language tag and a copy button; inline code is a 6px chip.

### Filter Tags & Reaction Chips
- **Chips:** Soft surface or transparent with a hairline, 12px radius, 28px tall, `preview` text; the active chip uses the active-navigation fill with ink text.
- **Reactions:** Pills under the bubble, soft surface with a count; reacted-by-you uses the copper-soft tint with ink text.

### Buttons
- **Primary:** Near-black with white text on light themes, near-white with ink text on dark; 36px tall, 13px/600 label. Exactly one per screen.
- **Secondary:** Field surface, no border, primary text; hover paints the hover surface.
- **Quiet:** Transparent with primary text; hover fills the field surface; used for Retry and Sync now where it is not the page's primary action.
- **Focus:** A 2px `--alloy-color-accent-primary` ring with a 2px offset on every button, never removed.

### Modal Dialogs
- **Backdrop:** A flat neutral scrim at 40%, no blur.
- **Card Shell:** 20px radius, card surface, 24px padding, a hairline above the footer actions; 420–560px wide.
- **Behavior:** Esc and outside click close, focus is trapped and returned, and the primary action is the only filled button.
