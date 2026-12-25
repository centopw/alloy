/**
 * Demo content for the in-browser engine (`pnpm dev`, screenshots, E2E walks).
 *
 * Everything here speaks protocol v2: local store ids for accounts, chats and messages, opaque
 * remote user ids, and per-network capabilities. Two personal accounts are seeded — Telegram and
 * Messenger — so the room list, account grouping and network badges have something real to show.
 *
 * This module is developer sample content: it is imported only by `src/lib/ipc/mock.ts`, which
 * `index.ts` reaches through a statically-false `import.meta.env.DEV` branch.
 *
 * ## Preview scenarios
 *
 * Open `pnpm dev` and inspect these chats to verify every guarded regression before release:
 *
 * 1. **Formatted Telegram line breaks, mentions & rich blocks** — *Dev Circle* (`DEMO_ROOM.telegramDev`):
 *    - Own multi-line checklist (`dev-8`) with literal `\n`, indented `  - ` sub-items, blank lines,
 *      a display-name mention `@Kai Moreno` (`tg://user?id=519440208`, no username), a `@jonasw`
 *      username mention, and `#42`. Correct: line breaks and indentation stay intact inside
 *      `.body.html`, both mentions render as clickable pills opening their profile cards, and the
 *      sidebar preview stays single-line.
 *    - Received rich-formatted message (`dev-9`) with bold, italic, link, inline code, multi-line
 *      `<pre>` block, and multi-line `<blockquote>` keeping literal newlines.
 *    - Received `@username` mention (`dev-10`) highlighting `@maravogel` and `@priyanair` as
 *      clickable pills, plus compact reply quotes (`dev-5` plain, `dev-11` quoting the multi-line
 *      formatted checklist) clamped inside the bubble with non-interactive mention pills.
 * 2. **Large encrypted Messenger photos with bounded thumbnails** — *Minh Tran* (`DEMO_ROOM.messengerMinh`):
 *    - Direct encrypted Messenger chat titled with the person's real name carrying four high-res
 *      camera photos (`3024×4032`, `4032×3024`, `2048×1536`, `2400×3200`) whose thumbnails are
 *      downscaled to at most 640 px on the long edge (`<= THUMBNAIL_MAX_EDGE`). Correct: tiles and
 *      Room info grid load small thumbnails with no dev-guard outline, while clicking a photo opens
 *      the full-resolution file in the lightbox.
 * 3. **Kind-aware media & bounded avatars** — *Lena Fischer* (`DEMO_ROOM.messengerLena`), sidebar
 *    and chat headers:
 *    - `GetMedia` returns the bounded thumbnail for `kind: 'thumbnail'` and the full image for
 *      `kind: 'file'` on every seeded photo and avatar. Correct: zero oversized-thumbnail warnings.
 * 4. **Animated stickers (`.webm` and `.tgs`)** — *Jonas Weber* (`DEMO_ROOM.telegramJonas`):
 *    - One `video/webm` sticker and one gzipped Lottie `application/x-tgsticker` sticker. Correct:
 *      both play muted in-place without a bubble chrome and pause under reduced motion.
 * 5. **Reopen cached chat after background arrivals** — `MockTransport.deliverIncomingMessage`:
 *    - Opening a chat, closing it, delivering background messages, reopening it, and sending a
 *      message transitions `Queued` → `Sending` → `Sent` via aligned index diffs (never stuck on
 *      `Sending`).
 * 6. **Sticker library, send, save and hostile cases** — the composer's Stickers panel and chats:
 *    - Packs in order: *Saved* (`saved`, 2 static + 1 animated), *Copper Lottie* (`DEMO_STICKER_PACK.lottie`,
 *      4 `.tgs` stickers), *Copper Motion* (`DEMO_STICKER_PACK.video`, 4 `.webm` stickers, including
 *      `DEMO_STICKER.stillOnly` and `DEMO_STICKER.failingSend`), and a Telegram set whose title is
 *      exactly 300 characters with RTL and emoji (`DEMO_STICKER_PACK.longTitle`); Recent lists 3.
 *      Correct: the panel lists them in that order, static/emoji tiles render, and the 300-character
 *      title truncates without breaking layout.
 *    - Plain Messenger chat *Ivy Chen* (`DEMO_ROOM.messengerIvy`) is unencrypted and carries
 *      `stickers_as_photos: true`; every other room is `false`. Correct: the Stickers tab shows the
 *      "stickers arrive as photos" note only there.
 *    - Sending an unconverted animated sticker to any Messenger chat fails with
 *      `{ code: 'invalid_input', reason: 'sticker_needs_conversion' }`, then `ConvertSticker` marks it
 *      converted and the retried send arrives as an own sticker message (Queued → Sending → Sent).
 *      `DEMO_STICKER.stillOnly` converts with `animated: false` so the panel announces the still image;
 *      sending `DEMO_STICKER.failingSend` goes Queued → Sending → **Failed** (never stuck on Sending).
 *    - Save, import and remove answer with real shapes, update the library and emit
 *      `StickersChanged`; saving a non-sticker message is rejected with `invalid_argument`.
 *    - Scenario flag `?scenario=sticker-library-200` in `pnpm dev` (or
 *      `new MockTransport({ scenarios: ['sticker-library-200'] })` / `seedDemo({ scenarios })`): a
 *      generated library of 200 packs × 120 stickers = 24 000 stickers, the long 300-character title
 *      on the first pack, for panel responsiveness checks.
 */

import type {
  Account,
  AccountId,
  CapabilitiesDto,
  ChatKind,
  EventId,
  MediaSource,
  NotificationCount,
  RoomId,
  RoomMemberDto,
  RoomSummary,
  RoomTagDef,
  StickerDto,
  StickerPackDto,
  TimelineItemDto,
  TimelineItemPreview,
  UserId,
} from '../generated/index.js';
import {
  COPPER_BADGE_STICKER_DATA_URL,
  COPPER_BADGE_STICKER_THUMB_DATA_URL,
  COPPER_STAR_STICKER_DATA_URL,
  COPPER_STAR_STICKER_THUMB_DATA_URL,
  TGS_STICKER_BYTES,
  TGS_STICKER_DATA_URL,
  WEBM_STICKER_BYTES,
  WEBM_STICKER_DATA_URL,
} from './stickers.js';

/**
 * Maximum long-edge dimension for seeded demo thumbnails.
 * Always within the engine's `THUMB_EDGE = 800` bound (`crates/alloy-engine/src/handlers/media.rs`).
 */
export const DEMO_THUMBNAIL_MAX_EDGE = 640;

/** Full-resolution file plus optional bounded thumbnail for `MockTransport`'s `GetMedia` handler. */
export interface DemoMediaEntry {
  /** Full-size asset returned for `kind: 'file'`. */
  file: string;
  /** Downscaled preview returned for `kind: 'thumbnail'`, never above `DEMO_THUMBNAIL_MAX_EDGE`. */
  thumbnail?: string;
}

/** What one mock transport starts with; every collection is fresh per instance. */
export interface DemoState {
  accounts: Account[];
  rooms: RoomSummary[];
  members: Map<RoomId, RoomMemberDto[]>;
  timelines: Map<RoomId, TimelineItemDto[]>;
  tags: RoomTagDef[];
  drafts: Map<RoomId, { text: string; reply_to: EventId | null }>;
  notes: Map<RoomId, string>;
  /** `media_id` → full file and bounded thumbnail data URLs for `GetMedia`. */
  media: Map<string, DemoMediaEntry>;
  /** Remote user id → display name, for profiles the chat list does not already carry. */
  people: Record<UserId, string>;
  /** Remote user id → avatar media source, for user profile lookups. */
  peopleAvatars: Record<UserId, MediaSource>;
  /** Sticker library packs in the engine's order: Saved, favourites, then Telegram sets. */
  stickerPacks: StickerPackDto[];
  /** Most recently sent stickers, newest first. */
  recentStickers: StickerDto[];
}

/** Preview scenarios switched on with `?scenario=` or `MockTransport({ scenarios })`. */
export type PreviewScenario = 'sticker-library-200';

/** Options for `seedDemo`. */
export interface SeedOptions {
  /** Extra preview scenarios (generated hostile data) on top of the normal demo cast. */
  scenarios?: Iterable<PreviewScenario>;
}

/**
 * Deterministic UUID v4-shaped id for a demo label.
 *
 * The store assigns UUIDs; readable literals would leak into tests and screenshots as obviously
 * synthetic, so the seed derives stable ids from a namespace and a label instead.
 */
export function stableId(namespace: string, label: string): string {
  const key = `${namespace}:${label}`;
  const a = fnv1a(key, 0x9e3779b9);
  const b = fnv1a(key, 0x85ebca6b);
  const c = fnv1a(key, 0xc2b2ae35);
  const d = fnv1a(key, 0x27d4eb2f);
  const variant = ((Number.parseInt(c[0], 16) & 0x3) | 0x8).toString(16);
  return `${a}-${b.slice(0, 4)}-4${b.slice(5, 8)}-${variant}${c.slice(1, 4)}-${c.slice(4, 8)}${d}`;
}

function fnv1a(input: string, seed: number): string {
  let hash = (0x811c9dc5 ^ seed) >>> 0;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, '0');
}

/** Local chat ids, exported so tests and scripts can address a seeded chat without a lookup. */
export const DEMO_ROOM = {
  telegramDev: stableId('chat', 'telegram-dev-circle'),
  telegramJonas: stableId('chat', 'telegram-jonas'),
  telegramPriya: stableId('chat', 'telegram-priya'),
  telegramWeekly: stableId('chat', 'telegram-rust-weekly'),
  telegramSam: stableId('chat', 'telegram-sam'),
  messengerLena: stableId('chat', 'messenger-lena'),
  messengerMinh: stableId('chat', 'messenger-minh'),
  messengerFlat: stableId('chat', 'messenger-flat-4b'),
  messengerTomas: stableId('chat', 'messenger-tomas'),
  messengerCycling: stableId('chat', 'messenger-cycling'),
  /** Plain (unencrypted) Messenger chat: stickers arrive as photos. */
  messengerIvy: stableId('chat', 'messenger-ivy'),
  telegramForum: stableId('chat', 'telegram-rust-forum'),
  telegramForumGeneral: stableId('chat', 'telegram-rust-forum-general'),
  telegramForumReleases: stableId('chat', 'telegram-rust-forum-release-notes'),
  telegramForumOffTopic: stableId('chat', 'telegram-rust-forum-off-topic'),
} as const;

export const DEMO_ACCOUNT = {
  telegram: stableId('account', 'telegram-mara'),
  messenger: stableId('account', 'messenger-mara'),
} as const;

export const DEMO_TAG = {
  work: 'work',
  friends: 'friends',
  home: 'home',
} as const;

/** Sticker packs seeded into the library. `saved` is the store's fixed pack id. */
export const DEMO_STICKER_PACK = {
  saved: 'saved',
  lottie: stableId('sticker-pack', 'copper-lottie'),
  video: stableId('sticker-pack', 'copper-video'),
  longTitle: stableId('sticker-pack', 'copper-long-title'),
} as const;

/**
 * A 300-character pack title with right-to-left text and emoji, for layout and truncation checks.
 * Built by code so the exact length stays under test.
 */
function longStickerPackTitle(): string {
  const head = Array.from('بسته استیکر مسی ✨🪙 Copper demo pack — ');
  const rtlFiller = Array.from('متن راست‌چین برای آزمون چیدمان ');
  const latinFiller = Array.from('sticker title stress test ');
  const out = [...head];
  let round = 0;
  while (out.length < 300) {
    const pool = round % 2 === 0 ? rtlFiller : latinFiller;
    for (const ch of pool) {
      if (out.length >= 300) break;
      out.push(ch);
    }
    round += 1;
  }
  return out.slice(0, 300).join('');
}

/** Sticker pack titles, exported so tests and the panel preview agree. */
export const DEMO_STICKER_PACK_TITLE = {
  saved: 'Saved',
  lottie: 'Copper Lottie',
  video: 'Copper Motion',
  longTitle: longStickerPackTitle(),
} as const;

/** Special seeded sticker ids for the dev preview's hostile cases. */
export const DEMO_STICKER = {
  /** The single animated sticker in the Saved pack. */
  savedAnimated: stableId('sticker', 'saved-copper-pulse'),
  /**
   * Video sticker whose `ConvertSticker` answers `animated: false`, as when a platform can only
   * produce a still frame. The panel announces the still-image send once.
   */
  stillOnly: stableId('sticker', 'video-copper-still-only'),
  /** Video sticker whose send walks Queued → Sending → Failed, never stuck on Sending. */
  failingSend: stableId('sticker', 'video-copper-failing-send'),
} as const;

const TG_MARA: UserId = 'tg:478200113';
const TG_JONAS: UserId = 'tg:201884557';
const TG_PRIYA: UserId = 'tg:338112904';
const TG_SAM: UserId = 'tg:415902771';
/** Matches `alloy_telegram::mapping::encode_peer` (`u<id>`) for `tg://user?id=519440208` mentions. */
const TG_KAI_NUMERIC_ID = 519440208;
const TG_KAI: UserId = `u${TG_KAI_NUMERIC_ID}`;
const TG_RUST_WEEKLY: UserId = 'tg:rust-weekly';

const FB_MARA: UserId = 'fb:100048821337';
const FB_LENA: UserId = 'fb:100073211994';
const FB_MINH: UserId = 'fb:100091248802';
const FB_TOMAS: UserId = 'fb:100084520118';
const FB_IVY: UserId = 'fb:100090077331';

/** Telegram: edits inside 48 h, one reaction per user, no polls or shared locations. */
export const TELEGRAM_CAPABILITIES: CapabilitiesDto = {
  edit: true,
  edit_window_secs: 172_800,
  delete_for_everyone: true,
  reactions: true,
  max_reactions_per_user: 1,
  replies: true,
  threads: false,
  typing: true,
  read_receipts: true,
  delivered_receipts: true,
  voice: true,
  polls: false,
  location: false,
  max_upload_bytes: 2_097_152_000,
  formatted_text: true,
  pin_chats: true,
  pin_messages: true,
  topics: true,
  history: { pin_backup: false, enrolled: false },
};

/** Messenger: 15-minute edit window, 25 MiB attachments, polls but no shared locations. */
export const MESSENGER_CAPABILITIES: CapabilitiesDto = {
  edit: true,
  edit_window_secs: 900,
  delete_for_everyone: true,
  reactions: true,
  max_reactions_per_user: null,
  replies: true,
  threads: false,
  typing: true,
  read_receipts: true,
  delivered_receipts: true,
  voice: true,
  polls: true,
  location: false,
  max_upload_bytes: 26_214_400,
  formatted_text: false,
  pin_chats: true,
  pin_messages: false,
  history: { pin_backup: true, enrolled: false },
};

/** The deterministic test connector: enough to exercise the flows, nothing network-specific. */
export const FAKE_CAPABILITIES: CapabilitiesDto = {
  edit: true,
  edit_window_secs: null,
  delete_for_everyone: true,
  reactions: true,
  max_reactions_per_user: null,
  replies: true,
  threads: false,
  typing: true,
  read_receipts: true,
  delivered_receipts: true,
  voice: true,
  polls: false,
  location: false,
  max_upload_bytes: null,
  formatted_text: false,
  pin_chats: true,
  pin_messages: true,
  history: { pin_backup: false, enrolled: false },
};

const CAPABILITIES_BY_NETWORK: Record<Account['network'], CapabilitiesDto> = {
  telegram: TELEGRAM_CAPABILITIES,
  messenger: MESSENGER_CAPABILITIES,
  fake: FAKE_CAPABILITIES,
};

/** Capabilities a freshly connected account of `network` gets. */
export function capabilitiesFor(network: Account['network']): CapabilitiesDto {
  return { ...CAPABILITIES_BY_NETWORK[network] };
}

/**
 * Pinned chats first, archived ones last, then newest activity. The engine's room-list projection
 * keeps this order, so every diff the mock emits preserves it.
 */
export function sortRoomList(rooms: RoomSummary[]): RoomSummary[] {
  return rooms.sort((a, b) => {
    if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
    if (a.pinned && a.pin_order !== b.pin_order) {
      // The user's own arrangement of the pinned block; a pin without an order goes after the ordered ones.
      if (a.pin_order == null) return 1;
      if (b.pin_order == null) return -1;
      return a.pin_order - b.pin_order;
    }
    if (a.archived !== b.archived) return a.archived ? 1 : -1;
    const aTs = a.latest_event?.timestamp_millis ?? 0;
    const bTs = b.latest_event?.timestamp_millis ?? 0;
    if (aTs !== bTs) return bTs - aTs;
    return (a.name ?? '').localeCompare(b.name ?? '');
  });
}

/** Room-list preview of one timeline item; day dividers carry no preview. */
export function previewOf(item: TimelineItemDto): TimelineItemPreview | null {
  const base = { sender: item.sender, timestamp_millis: item.timestamp_millis };
  switch (item.content.kind) {
    case 'TextMessage':
      return { ...base, body: item.content.data.body };
    case 'Media':
      return { ...base, body: item.content.data.body };
    case 'Location':
      return { ...base, body: item.content.data.description ?? 'Location' };
    case 'Deleted':
      return { ...base, body: 'Message deleted' };
    case 'System':
      return { ...base, body: item.content.data.text };
    case 'DayDivider':
      return null;
  }
}

/** Latest preview of a timeline, skipping the day dividers the engine interleaves. */
export function latestPreview(items: TimelineItemDto[]): TimelineItemPreview | null {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    const preview = previewOf(items[i]);
    if (preview !== null) return preview;
  }
  return null;
}

/** A date separator for the day `millis` falls on, at local midnight. */
export function dayDivider(millis: number): TimelineItemDto {
  const date = new Date(millis);
  const midnight = new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  return {
    internal_id: stableId('divider', String(midnight)),
    event_id: null,
    sender: '',
    sender_display_name: null,
    sender_avatar: null,
    timestamp_millis: midnight,
    content: { kind: 'DayDivider', data: { timestamp_millis: midnight } },
    send_state: { status: 'Sent', data: { event_id: null } },
    is_own: false,
    reply_to: null,
    read_by: [],
    reactions: [],
    edited: false,
    pinned: false,
    transaction_id: null,
  };
}

/** Inserts a divider before the first item of every local day, oldest first. */
export function withDayDividers(items: TimelineItemDto[]): TimelineItemDto[] {
  const out: TimelineItemDto[] = [];
  let day: string | null = null;
  for (const item of items) {
    const itemDay = new Date(item.timestamp_millis).toDateString();
    if (itemDay !== day) {
      out.push(dayDivider(item.timestamp_millis));
      day = itemDay;
    }
    out.push(item);
  }
  return out;
}

export interface SvgPalette {
  skyTop: string;
  skyMid: string;
  skyLow: string;
  ground: string;
  sun: string;
}

const DEFAULT_PALETTE: SvgPalette = {
  skyTop: '#2b3a55',
  skyMid: '#d98c5f',
  skyLow: '#f2c078',
  ground: '#1d2b3a',
  sun: '#f8e0b0',
};

/** Computes downscaled thumbnail dimensions within `maxEdge`, always smaller than the full image. */
export function thumbnailDimensions(
  width: number,
  height: number,
  maxEdge = DEMO_THUMBNAIL_MAX_EDGE,
): { width: number; height: number } {
  const longEdge = Math.max(width, height);
  const scale = longEdge > maxEdge ? maxEdge / longEdge : 0.5;
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

/** An inline SVG picture: demo media the webview can render without an asset protocol. */
export function svgImageDataUrl(
  title: string,
  width: number,
  height: number,
  palette: SvgPalette = DEFAULT_PALETTE,
): string {
  const safeTitle = title
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
  const horizon = Math.round(height * 0.62);
  const minEdge = Math.min(width, height);
  const padX = Math.max(16, Math.round(minEdge * 0.06));
  const padY = Math.max(20, Math.round(minEdge * 0.07));
  const fontSize = Math.max(16, Math.round(minEdge * 0.055));
  const svg = [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">`,
    '<defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">',
    `<stop offset="0" stop-color="${palette.skyTop}"/><stop offset="0.55" stop-color="${palette.skyMid}"/>`,
    `<stop offset="1" stop-color="${palette.skyLow}"/></linearGradient></defs>`,
    `<rect width="${width}" height="${height}" fill="url(#sky)"/>`,
    `<rect y="${horizon}" width="${width}" height="${height - horizon}" fill="${palette.ground}"/>`,
    `<circle cx="${Math.round(width * 0.72)}" cy="${Math.round(horizon * 0.52)}" r="${Math.round(minEdge * 0.08)}" fill="${palette.sun}"/>`,
    `<text x="${padX}" y="${height - padY}" font-family="system-ui, sans-serif" font-size="${fontSize}" fill="#f5efe6">${safeTitle}</text>`,
    '</svg>',
  ].join('');
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

/** Calm monogram avatar SVG used for demo user/room avatars (no emoji, ADR 0001). */
export function svgAvatarDataUrl(
  initials: string,
  size: number,
  background: string,
  foreground = '#f5f5f2',
): string {
  const safe = initials
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
  const fontSize = Math.round(size * 0.38);
  const svg = [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}">`,
    `<rect width="${size}" height="${size}" fill="${background}"/>`,
    `<circle cx="${Math.round(size * 0.5)}" cy="${Math.round(size * 0.5)}" r="${Math.round(size * 0.42)}" fill="none" stroke="${foreground}" stroke-opacity="0.22" stroke-width="${Math.max(2, Math.round(size * 0.03))}"/>`,
    `<text x="50%" y="53%" dominant-baseline="middle" text-anchor="middle" font-family="system-ui, sans-serif" font-weight="600" font-size="${fontSize}" fill="${foreground}">${safe}</text>`,
    '</svg>',
  ].join('');
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

/** Registers both full-size and bounded-thumbnail variants of a seeded image (guards kind-aware GetMedia). */
export function registerDemoImage(
  media: Map<string, DemoMediaEntry>,
  mediaId: string,
  title: string,
  width: number,
  height: number,
  palette?: SvgPalette,
): { file: string; thumbnail: string; thumbWidth: number; thumbHeight: number } {
  const file = svgImageDataUrl(title, width, height, palette);
  const thumb = thumbnailDimensions(width, height);
  const thumbnail = svgImageDataUrl(title, thumb.width, thumb.height, palette);
  media.set(mediaId, { file, thumbnail });
  return { file, thumbnail, thumbWidth: thumb.width, thumbHeight: thumb.height };
}

/** Registers a full-size (1024 px) and thumbnail (128 px) avatar pair so avatars honour GetMedia kind. */
function registerDemoAvatar(
  media: Map<string, DemoMediaEntry>,
  label: string,
  initials: string,
  background: string,
  foreground = '#f5f5f2',
): MediaSource {
  const mediaId = stableId('avatar', label);
  media.set(mediaId, {
    file: svgAvatarDataUrl(initials, 1_024, background, foreground),
    thumbnail: svgAvatarDataUrl(initials, 128, background, foreground),
  });
  return { media_id: mediaId };
}

/** A plain-text file as a data URL; the file row's download works in a browser dev build. */
export function textFileDataUrl(body: string): string {
  return `data:text/plain;charset=utf-8,${encodeURIComponent(body)}`;
}

/**
 * A silent WAV voice note of `millis` (capped at eight seconds) as a data URL.
 *
 * The demo has no microphone recording to upload, so a voice message has to carry real audio
 * bytes the player can decode; silence at 8 kHz mono is a few kilobytes.
 */
export function wavDataUrl(millis: number): string {
  const rate = 8_000;
  const frames = Math.max(1, Math.min(Math.round((rate * millis) / 1_000), rate * 8));
  const bytes = new Uint8Array(44 + frames);
  const view = new DataView(bytes.buffer);
  const ascii = (offset: number, text: string): void => {
    for (let i = 0; i < text.length; i += 1) view.setUint8(offset + i, text.charCodeAt(i));
  };
  ascii(0, 'RIFF');
  view.setUint32(4, 36 + frames, true);
  ascii(8, 'WAVE');
  ascii(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, rate, true);
  view.setUint32(28, rate, true);
  view.setUint16(32, 1, true);
  view.setUint16(34, 8, true);
  ascii(36, 'data');
  view.setUint32(40, frames, true);
  bytes.fill(128, 44);
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return `data:audio/wav;base64,${btoa(binary)}`;
}

interface TextInit {
  formatted_body?: string | null;
  reply_to?: TimelineItemDto | null;
  read_by?: UserId[];
  reactions?: TimelineItemDto['reactions'];
  edited?: boolean;
  pinned?: boolean;
}

interface MediaInit {
  mime_type: string;
  body: string;
  media_kind: string;
  size_bytes: number;
  width?: number | null;
  height?: number | null;
  duration_ms?: number | null;
  voice?: boolean;
  read_by?: UserId[];
}

interface StickerLibrarySeed {
  packs: StickerPackDto[];
  recent: StickerDto[];
}

function registerStickerMedia(
  media: Map<string, DemoMediaEntry>,
  id: string,
  file: string,
  thumbnail?: string,
): string {
  media.set(id, thumbnail === undefined ? { file } : { file, thumbnail });
  return id;
}

function buildStickerLibrary(
  media: Map<string, DemoMediaEntry>,
  scenarios: ReadonlySet<PreviewScenario>,
): StickerLibrarySeed {
  const staticMedia = (label: string, asset: string, thumbnail: string): string =>
    registerStickerMedia(media, stableId('media', `sticker-${label}`), asset, thumbnail);
  const lottieMedia = (label: string): string =>
    registerStickerMedia(
      media,
      stableId('media', `sticker-${label}`),
      TGS_STICKER_DATA_URL,
      COPPER_STAR_STICKER_THUMB_DATA_URL
    );
  const videoMedia = (label: string): string =>
    registerStickerMedia(
      media,
      stableId('media', `sticker-${label}`),
      WEBM_STICKER_DATA_URL,
      COPPER_BADGE_STICKER_THUMB_DATA_URL
    );

  // Hostile volume scenario: 200 generated packs x 120 stickers = 24 000 stickers. They share
  // three media entries so the preview's memory stays bounded while every sticker id is unique.
  if (scenarios.has('sticker-library-200')) {
    const staticAsset = staticMedia(
      'library-static',
      COPPER_STAR_STICKER_DATA_URL,
      COPPER_STAR_STICKER_THUMB_DATA_URL
    );
    const lottieAsset = lottieMedia('library-lottie');
    const videoAsset = videoMedia('library-video');
    const emojis = ['⭐', '✨', '🌟', '💫', '🪙', '☕'];
    const packs: StickerPackDto[] = [];
    for (let packIndex = 0; packIndex < 200; packIndex += 1) {
      const packId = stableId('sticker-pack', `copper-library-${packIndex}`);
      const stickers: StickerDto[] = [];
      for (let stickerIndex = 0; stickerIndex < 120; stickerIndex += 1) {
        const format = stickerIndex % 3 === 0 ? 'static' : stickerIndex % 3 === 1 ? 'lottie' : 'video';
        const size = format === 'video' ? 160 : 512;
        stickers.push({
          id: stableId('sticker', `copper-library-${packIndex}-${stickerIndex}`),
          pack_id: packId,
          emoji: emojis[(packIndex + stickerIndex) % emojis.length],
          format,
          width: size,
          height: size,
          media_id: format === 'static' ? staticAsset : format === 'lottie' ? lottieAsset : videoAsset,
          file_path: null,
          converted: false,
        });
      }
      packs.push({
        id: packId,
        kind: 'telegram_set',
        title:
          packIndex === 0
            ? DEMO_STICKER_PACK_TITLE.longTitle
            : `Copper Pack ${String(packIndex + 1).padStart(3, '0')}`,
        stickers,
      });
    }
    return { packs, recent: packs[0].stickers.slice(0, 3).map((sticker) => ({ ...sticker })) };
  }

  // Saved pack: 2 static and 1 animated. Saved files live in the local sticker folder (file_path);
  // the animated one is already converted, so its file_path is the still and its media holds motion.
  const savedPack: StickerPackDto = {
    id: DEMO_STICKER_PACK.saved,
    kind: 'saved',
    title: DEMO_STICKER_PACK_TITLE.saved,
    stickers: [
      {
        id: stableId('sticker', 'saved-copper-badge'),
        pack_id: DEMO_STICKER_PACK.saved,
        emoji: '☕',
        format: 'static',
        width: 512,
        height: 512,
        media_id: null,
        file_path: COPPER_BADGE_STICKER_DATA_URL,
        converted: false,
      },
      {
        id: stableId('sticker', 'saved-copper-star'),
        pack_id: DEMO_STICKER_PACK.saved,
        emoji: '⭐',
        format: 'static',
        width: 512,
        height: 512,
        media_id: null,
        file_path: COPPER_STAR_STICKER_DATA_URL,
        converted: false,
      },
      {
        id: DEMO_STICKER.savedAnimated,
        pack_id: DEMO_STICKER_PACK.saved,
        emoji: '✨',
        format: 'lottie',
        width: 512,
        height: 512,
        media_id: lottieMedia('saved-copper-pulse'),
        file_path: COPPER_STAR_STICKER_DATA_URL,
        converted: true,
      },
    ],
  };

  const lottiePack: StickerPackDto = {
    id: DEMO_STICKER_PACK.lottie,
    kind: 'telegram_set',
    title: DEMO_STICKER_PACK_TITLE.lottie,
    stickers: ['⭐', '✨', '🌟', '💫'].map((emoji, index) => ({
      id: stableId('sticker', `lottie-copper-${index}`),
      pack_id: DEMO_STICKER_PACK.lottie,
      emoji,
      format: 'lottie',
      width: 512,
      height: 512,
      media_id: lottieMedia(`lottie-copper-${index}`),
      file_path: null,
      converted: false,
    })),
  };

  const videoSpecs: Array<{ key: string; emoji: string; id?: string }> = [
    { key: 'video-copper-pulse', emoji: '🔁' },
    { key: 'video-copper-failing', emoji: '🪙', id: DEMO_STICKER.failingSend },
    { key: 'video-copper-shine', emoji: '🌟' },
    { key: 'video-copper-still-only', emoji: '🎞️', id: DEMO_STICKER.stillOnly },
  ];
  const videoPack: StickerPackDto = {
    id: DEMO_STICKER_PACK.video,
    kind: 'telegram_set',
    title: DEMO_STICKER_PACK_TITLE.video,
    stickers: videoSpecs.map((spec) => ({
      id: spec.id ?? stableId('sticker', spec.key),
      pack_id: DEMO_STICKER_PACK.video,
      emoji: spec.emoji,
      format: 'video',
      width: 160,
      height: 160,
      media_id: videoMedia(spec.key),
      file_path: null,
      converted: false,
    })),
  };

  // Hostile title: 300 characters with RTL text and emoji, so truncation and layout are visible.
  const longTitlePack: StickerPackDto = {
    id: DEMO_STICKER_PACK.longTitle,
    kind: 'telegram_set',
    title: DEMO_STICKER_PACK_TITLE.longTitle,
    stickers: [
      {
        id: stableId('sticker', 'long-title-badge'),
        pack_id: DEMO_STICKER_PACK.longTitle,
        emoji: '🌙',
        format: 'static',
        width: 512,
        height: 512,
        media_id: staticMedia(
          'long-title-badge',
          COPPER_BADGE_STICKER_DATA_URL,
          COPPER_BADGE_STICKER_THUMB_DATA_URL
        ),
        file_path: null,
        converted: false,
      },
      {
        id: stableId('sticker', 'long-title-star'),
        pack_id: DEMO_STICKER_PACK.longTitle,
        emoji: '✨',
        format: 'static',
        width: 512,
        height: 512,
        media_id: staticMedia(
          'long-title-star',
          COPPER_STAR_STICKER_DATA_URL,
          COPPER_STAR_STICKER_THUMB_DATA_URL
        ),
        file_path: null,
        converted: false,
      },
    ],
  };

  const packs = [savedPack, lottiePack, videoPack, longTitlePack];
  const recent = [videoPack.stickers[0], lottiePack.stickers[0], savedPack.stickers[0]].map((sticker) => ({
    ...sticker,
  }));
  return { packs, recent };
}

/** Builds one seeded demo state. Call once per `MockTransport`. */
export function seedDemo(options: SeedOptions = {}): DemoState {
  const now = Date.now();
  const scenarios = new Set(options.scenarios ?? []);
  const media = new Map<string, DemoMediaEntry>();
  const people: Record<UserId, string> = {
    [TG_MARA]: 'Mara Vogel',
    [TG_JONAS]: 'Jonas Weber',
    [TG_PRIYA]: 'Priya Nair',
    [TG_SAM]: 'Sam Oduya',
    [TG_KAI]: 'Kai Moreno',
    [TG_RUST_WEEKLY]: 'Rust Weekly',
    [FB_MARA]: 'Mara Vogel',
    [FB_LENA]: 'Lena Fischer',
    [FB_MINH]: 'Minh Tran',
    [FB_TOMAS]: 'Tomás Rivera',
    [FB_IVY]: 'Ivy Chen',
  };

  // Seeded avatars registered with both full (1024px) and bounded thumbnail (128px) entries
  // — guards GetMedia kind handling and the dev oversized-thumbnail check on Avatar surfaces.
  const avatarDev = registerDemoAvatar(media, 'room-dev-circle', 'DC', '#2b4c7e');
  const avatarJonas = registerDemoAvatar(media, 'user-jonas', 'JW', '#3a6b5c');
  const avatarPriya = registerDemoAvatar(media, 'user-priya', 'PN', '#7a4b6e');
  const avatarKai = registerDemoAvatar(media, 'user-kai', 'KM', '#475569');
  const avatarLena = registerDemoAvatar(media, 'user-lena', 'LF', '#8c5a3c');
  const avatarMinh = registerDemoAvatar(media, 'user-minh', 'MT', '#355c7d');
  const avatarIvy = registerDemoAvatar(media, 'user-ivy', 'IC', '#5c6b3a');

  const peopleAvatars: Record<UserId, MediaSource> = {
    [TG_JONAS]: avatarJonas,
    [TG_PRIYA]: avatarPriya,
    [TG_KAI]: avatarKai,
    [FB_LENA]: avatarLena,
    [FB_MINH]: avatarMinh,
    [FB_IVY]: avatarIvy,
  };

  const text = (
    room: RoomId,
    me: UserId,
    key: string,
    sender: UserId,
    minutesAgo: number,
    body: string,
    init: TextInit = {}
  ): TimelineItemDto => {
    const eventId = stableId(`event:${room}`, key);
    const timestamp = now - minutesAgo * 60_000;
    return {
      internal_id: eventId,
      event_id: eventId,
      sender,
      sender_display_name: people[sender] ?? null,
      sender_avatar: peopleAvatars[sender] ?? null,
      timestamp_millis: timestamp,
      content: {
        kind: 'TextMessage',
        data: { body, formatted_body: init.formatted_body ?? null, html_sanitized: true },
      },
      send_state: { status: 'Sent', data: { event_id: eventId } },
      is_own: sender === me,
      reply_to: init.reply_to ?? null,
      read_by: init.read_by ?? [],
      edited: init.edited ?? false,
      reactions: init.reactions ?? [],
      pinned: init.pinned ?? false,
      transaction_id: null,
    };
  };

  const mediaItem = (
    room: RoomId,
    me: UserId,
    key: string,
    sender: UserId,
    minutesAgo: number,
    source: MediaSource,
    init: MediaInit
  ): TimelineItemDto => {
    const eventId = stableId(`event:${room}`, key);
    return {
      internal_id: eventId,
      event_id: eventId,
      sender,
      sender_display_name: people[sender] ?? null,
      sender_avatar: peopleAvatars[sender] ?? null,
      timestamp_millis: now - minutesAgo * 60_000,
      content: {
        kind: 'Media',
        data: {
          source,
          mime_type: init.mime_type,
          size_bytes: init.size_bytes,
          body: init.body,
          media_kind: init.media_kind,
          width: init.width ?? null,
          height: init.height ?? null,
          duration_ms: init.duration_ms ?? null,
          voice: init.voice ?? false,
        },
      },
      send_state: { status: 'Sent', data: { event_id: eventId } },
      is_own: sender === me,
      reply_to: null,
      read_by: init.read_by ?? [],
      edited: false,
      reactions: [],
      pinned: false,
      transaction_id: null,
    };
  };

  // === Telegram: Dev Circle ===
  const dev = DEMO_ROOM.telegramDev;
  const devSchemaId = stableId('media', 'telegram-store-schema');
  // The row shows the file's own byte length; the stored data URL is a longer encoding of it.
  const devSchemaSource =
    'CREATE TABLE accounts (account_id TEXT PRIMARY KEY, network TEXT NOT NULL);\n' +
    'CREATE TABLE chats (chat_id TEXT PRIMARY KEY, account_id TEXT NOT NULL);\n' +
    'CREATE TABLE messages (message_id TEXT PRIMARY KEY, chat_id TEXT NOT NULL);\n';
  media.set(devSchemaId, { file: textFileDataUrl(devSchemaSource) });
  const devReview = text(
    dev,
    TG_MARA,
    'dev-4',
    TG_PRIYA,
    380,
    'Morning. The room-list projector is pushed; pinned rows keep their position.'
  );
  const devMerged = text(dev, TG_MARA, 'dev-6', TG_JONAS, 355, 'Merged. CI is green on all five targets.', {
    reactions: [{ key: '👍', count: 1, senders: [TG_PRIYA], by_me: false }],
    pinned: true,
  });

  // Guards formatted Telegram messages losing literal newlines in `.body.html` when grammers emits
  // `generate_html_message` output for mention/hashtag entities (the #42 checklist regression).
  const devFormattedChecklistBody =
    'Release checklist:\n' +
    '- Timeline rendering\n' +
    '  - Keep line breaks in formatted messages\n' +
    '  - Keep indented sub-items aligned\n' +
    '\n' +
    '- Maintenance ( @Kai Moreno and @jonasw )\n' +
    '  - Verify reply quotes and previews stay single-line\n' +
    '\n' +
    'Branch: fix/formatted-newlines#42';
  // Exact output of `grammers_client::parsers::generate_html_message` for MentionName (`@Kai Moreno`),
  // Mention (`@jonasw` — no wrapper tag), and Hashtag (`#42` — no wrapper tag) with literal `\n`.
  const devFormattedChecklistHtml =
    'Release checklist:\n' +
    '- Timeline rendering\n' +
    '  - Keep line breaks in formatted messages\n' +
    '  - Keep indented sub-items aligned\n' +
    '\n' +
    `- Maintenance ( <a href="tg://user?id=${TG_KAI_NUMERIC_ID}">@Kai Moreno</a> and @jonasw )\n` +
    '  - Verify reply quotes and previews stay single-line\n' +
    '\n' +
    'Branch: fix/formatted-newlines#42';
  const devFormattedChecklist = text(dev, TG_MARA, 'dev-8', TG_MARA, 345, devFormattedChecklistBody, {
    formatted_body: devFormattedChecklistHtml,
    read_by: [TG_JONAS, TG_KAI],
  });

  // Guards rich Telegram HTML entities (bold, italic, link, inline code, multi-line pre and
  // multi-line blockquote) keeping literal newlines through `sanitizeHtml` and `.body.html`.
  const devRichBody =
    'Notes from the parser pass:\n' +
    'Keep bold headings, italic caveats, the grammers HTML parser, and inline sanitizeHtml() calls readable.\n' +
    '\n' +
    'fn clamp_edge(w: u32, h: u32) -> u32 {\n' +
    '    let edge = w.max(h);\n' +
    '    edge.min(800)\n' +
    '}\n' +
    '\n' +
    'Line one of the quoted note.\n' +
    'Line two keeps its break.';
  const devRichHtml =
    'Notes from the parser pass:\n' +
    'Keep <b>bold headings</b>, <i>italic caveats</i>, the <a href="https://docs.rs/grammers-client">grammers HTML parser</a>, and inline <code>sanitizeHtml()</code> calls readable.\n' +
    '\n' +
    '<pre><code class="language-rust">fn clamp_edge(w: u32, h: u32) -> u32 {\n' +
    '    let edge = w.max(h);\n' +
    '    edge.min(800)\n' +
    '}</code></pre>\n' +
    '\n' +
    '<blockquote>Line one of the quoted note.\n' +
    'Line two keeps its break.</blockquote>';

  // Guards Telegram `@username` mention pills highlighting and opening the member's profile card.
  const devMentionBody = 'Hey @maravogel and @priyanair, can you check the diff before we tag?';

  const devTimeline = withDayDividers([
    text(dev, TG_MARA, 'dev-1', TG_JONAS, 1_470, 'Store migration landed: accounts, chats and messages are all in SQLite now.'),
    text(dev, TG_MARA, 'dev-2', TG_PRIYA, 1_460, 'Did the full-text index survive the schema bump?'),
    text(dev, TG_MARA, 'dev-3', TG_JONAS, 1_450, 'It did. Search across all chats stays under 20 ms on the 10k fixture.'),
    devReview,
    // Guards compact in-bubble reply quotes for plain messages.
    text(dev, TG_MARA, 'dev-5', TG_SAM, 375, 'Reviewed it. One note: the archived filter belongs in the projection, not the row.', {
      reply_to: devReview,
    }),
    devMerged,
    mediaItem(dev, TG_MARA, 'dev-7', TG_MARA, 352, { media_id: devSchemaId }, {
      mime_type: 'text/plain',
      body: 'store-schema-v1.sql',
      media_kind: 'file',
      size_bytes: new TextEncoder().encode(devSchemaSource).length,
      read_by: [TG_JONAS],
    }),
    devFormattedChecklist,
    text(dev, TG_MARA, 'dev-9', TG_PRIYA, 340, devRichBody, {
      formatted_body: devRichHtml,
    }),
    text(dev, TG_MARA, 'dev-10', TG_KAI, 336, devMentionBody, {
      formatted_body: devMentionBody,
    }),
    // Guards compact in-bubble reply quote clamping a multi-line formatted message with mentions.
    text(dev, TG_MARA, 'dev-11', TG_JONAS, 332, 'Looks clean — both mentions resolve and the quote stays compact.', {
      reply_to: devFormattedChecklist,
    }),
  ]);

  // === Telegram: Jonas Weber (direct) ===
  const jonas = DEMO_ROOM.telegramJonas;
  // Guards animated `.webm` and `.tgs` sticker rendering and bounded sticker thumbnails.
  const webmStickerId = stableId('media', 'telegram-sticker-webm');
  media.set(webmStickerId, {
    file: WEBM_STICKER_DATA_URL,
    thumbnail: svgImageDataUrl('WebM sticker', 160, 160),
  });
  const tgsStickerId = stableId('media', 'telegram-sticker-tgs');
  media.set(tgsStickerId, {
    file: TGS_STICKER_DATA_URL,
    thumbnail: svgImageDataUrl('TGS sticker', 256, 256),
  });
  const jonasTimeline = withDayDividers([
    text(jonas, TG_MARA, 'jonas-1', TG_JONAS, 1_980, 'Do you have a minute for the release checklist tomorrow?'),
    text(jonas, TG_MARA, 'jonas-2', TG_MARA, 1_975, 'Yes, after 10. I will bring the Android package names.', {
      read_by: [TG_JONAS],
    }),
    text(jonas, TG_MARA, 'jonas-3', TG_JONAS, 500, 'Great. The nightly build needs the new signing key before it can publish.'),
    text(jonas, TG_MARA, 'jonas-4', TG_MARA, 480, 'Rotating it now; I will ping you when the artifacts are up.', {
      read_by: [TG_JONAS],
    }),
    mediaItem(jonas, TG_MARA, 'jonas-sticker-webm', TG_JONAS, 476, { media_id: webmStickerId }, {
      mime_type: 'video/webm',
      body: 'pulse-sticker.webm',
      media_kind: 'sticker',
      size_bytes: WEBM_STICKER_BYTES,
      width: 160,
      height: 160,
    }),
    mediaItem(jonas, TG_MARA, 'jonas-sticker-tgs', TG_MARA, 474, { media_id: tgsStickerId }, {
      mime_type: 'application/x-tgsticker',
      body: 'star-sticker.tgs',
      media_kind: 'sticker',
      size_bytes: TGS_STICKER_BYTES,
      width: 512,
      height: 512,
      read_by: [TG_JONAS],
    }),
    text(jonas, TG_MARA, 'jonas-5', TG_JONAS, 470, 'Did you get the build logs? I can send the full trace.'),
  ]);

  // === Telegram: Priya Nair (direct) ===
  const priya = DEMO_ROOM.telegramPriya;
  const priyaTimeline = withDayDividers([
    text(priya, TG_MARA, 'priya-1', TG_MARA, 1_600, 'Sent the fixture list, all five networks covered.', {
      read_by: [TG_PRIYA],
    }),
    text(priya, TG_MARA, 'priya-2', TG_PRIYA, 1_590, 'Perfect, that unblocks the connector tests.'),
  ]);

  // === Telegram: Rust Weekly (channel, archived) ===
  const weekly = DEMO_ROOM.telegramWeekly;
  const weeklyTimeline = withDayDividers([
    text(
      weekly,
      TG_MARA,
      'weekly-1',
      TG_RUST_WEEKLY,
      1_700,
      'Issue 412 — async traits on stable, cargo profiles for release builds, and a new sampling profiler.'
    ),
  ]);

  // === Telegram: Sam Oduya (direct, muted) ===
  const sam = DEMO_ROOM.telegramSam;
  const samTimeline = withDayDividers([
    text(sam, TG_MARA, 'sam-1', TG_SAM, 1_260, 'Ping when the nightly is out. I want to test the Android build on the old tablet.'),
  ]);

  // === Messenger: Lena Fischer (direct) ===
  const lena = DEMO_ROOM.messengerLena;
  const coastId = stableId('media', 'messenger-coast-photo');
  // Guards GetMedia returning a downscaled thumbnail instead of the full 1200×800 image.
  const coast = registerDemoImage(media, coastId, 'Coast at dusk', 1_200, 800);
  const lenaTimeline = withDayDividers([
    text(lena, FB_MARA, 'lena-1', FB_LENA, 1_740, 'Are you still in town this weekend?'),
    text(lena, FB_MARA, 'lena-2', FB_MARA, 1_735, 'Yes, until Sunday evening.', { read_by: [FB_LENA] }),
    mediaItem(lena, FB_MARA, 'lena-3', FB_LENA, 320, { media_id: coastId }, {
      mime_type: 'image/svg+xml',
      body: 'Coast at dusk',
      media_kind: 'image',
      size_bytes: coast.file.length,
      width: 1_200,
      height: 800,
    }),
    text(lena, FB_MARA, 'lena-4', FB_LENA, 315, 'The photos from the coast are up, the light was unreal.'),
  ]);

  // === Messenger: Minh Tran (direct, encrypted — large photos with no server preview) ===
  // Guards encrypted Messenger chats shipping full-resolution photos (3024×4032, 4032×3024,
  // 2048×1536, 2400×3200) without previews: thumbnails must stay bounded (<= 640 px) while full
  // files open at full resolution in the lightbox.
  const minh = DEMO_ROOM.messengerMinh;
  const minhPhoto1Id = stableId('media', 'messenger-minh-photo-1');
  const minhPhoto2Id = stableId('media', 'messenger-minh-photo-2');
  const minhPhoto3Id = stableId('media', 'messenger-minh-photo-3');
  const minhPhoto4Id = stableId('media', 'messenger-minh-photo-4');
  const minhPhoto1 = registerDemoImage(media, minhPhoto1Id, 'Ridge sunrise 3024x4032', 3_024, 4_032, {
    skyTop: '#1f2d46',
    skyMid: '#c47b5a',
    skyLow: '#f0c48b',
    ground: '#24303c',
    sun: '#fde6b0',
  });
  const minhPhoto2 = registerDemoImage(media, minhPhoto2Id, 'Valley overlook 4032x3024', 4_032, 3_024, {
    skyTop: '#243b55',
    skyMid: '#5b8ea8',
    skyLow: '#c5dbe3',
    ground: '#253b2f',
    sun: '#f4efe6',
  });
  const minhPhoto3 = registerDemoImage(media, minhPhoto3Id, 'Harbour fog 2048x1536', 2_048, 1_536, {
    skyTop: '#2c3540',
    skyMid: '#738290',
    skyLow: '#cbd4dc',
    ground: '#1d2630',
    sun: '#eef2f5',
  });
  const minhPhoto4 = registerDemoImage(media, minhPhoto4Id, 'Cedar trail 2400x3200', 2_400, 3_200, {
    skyTop: '#1c332d',
    skyMid: '#4c7c69',
    skyLow: '#a9ccb7',
    ground: '#182620',
    sun: '#e6f4ea',
  });
  const minhTimeline = withDayDividers([
    text(
      minh,
      FB_MARA,
      'minh-1',
      FB_MINH,
      365,
      'Sending the raw camera photos from the encrypted Messenger chat — no small previews from the server.'
    ),
    mediaItem(minh, FB_MARA, 'minh-2', FB_MINH, 362, { media_id: minhPhoto1Id }, {
      mime_type: 'image/svg+xml',
      body: 'Ridge sunrise (3024×4032)',
      media_kind: 'image',
      size_bytes: minhPhoto1.file.length,
      width: 3_024,
      height: 4_032,
    }),
    // Consecutive captionless photos within 60 s group into an album grid and populate Room info.
    mediaItem(minh, FB_MARA, 'minh-3', FB_MINH, 358, { media_id: minhPhoto2Id }, {
      mime_type: 'image/svg+xml',
      body: 'IMG_4032.jpg',
      media_kind: 'image',
      size_bytes: minhPhoto2.file.length,
      width: 4_032,
      height: 3_024,
    }),
    mediaItem(minh, FB_MARA, 'minh-4', FB_MINH, 357.8, { media_id: minhPhoto3Id }, {
      mime_type: 'image/svg+xml',
      body: 'IMG_2048.jpg',
      media_kind: 'image',
      size_bytes: minhPhoto3.file.length,
      width: 2_048,
      height: 1_536,
    }),
    mediaItem(minh, FB_MARA, 'minh-5', FB_MINH, 357.6, { media_id: minhPhoto4Id }, {
      mime_type: 'image/svg+xml',
      body: 'IMG_3200.jpg',
      media_kind: 'image',
      size_bytes: minhPhoto4.file.length,
      width: 2_400,
      height: 3_200,
    }),
    text(minh, FB_MARA, 'minh-6', FB_MARA, 356, 'Got all four — thumbnails stay crisp and full size opens in the lightbox.', {
      read_by: [FB_MINH],
    }),
  ]);

  // === Messenger: Flat 4B (group) ===
  const flat = DEMO_ROOM.messengerFlat;
  // One outgoing message stays in the outbox's failed state so the retry and cancel rows are
  // visible in the demo without waiting for a network fault.
  const flatFailed = text(flat, FB_MARA, 'flat-5', FB_MARA, 700, 'I will pick up the parcel at six.');
  flatFailed.event_id = null;
  flatFailed.send_state = { status: 'Failed', data: { error: 'Network unavailable', can_retry: true } };
  flatFailed.transaction_id = 'txn_demo_failed';
  const flatTimeline = withDayDividers([
    text(flat, FB_MARA, 'flat-1', FB_TOMAS, 1_300, 'The plumber comes at nine on Friday.'),
    text(flat, FB_MARA, 'flat-2', FB_IVY, 1_290, 'I can let him in, I am working from home.'),
    text(flat, FB_MARA, 'flat-3', FB_TOMAS, 800, 'Thanks Ivy.'),
    text(flat, FB_MARA, 'flat-4', FB_IVY, 760, 'Bin night is Thursday this week, the schedule moved.'),
    flatFailed,
  ]);

  // === Messenger: Tomás Rivera (direct, voice note) ===
  const tomas = DEMO_ROOM.messengerTomas;
  const voiceId = stableId('media', 'messenger-tomas-voice');
  const voice = wavDataUrl(3_400);
  media.set(voiceId, { file: voice });
  const tomasTimeline = withDayDividers([
    mediaItem(tomas, FB_MARA, 'tomas-1', FB_TOMAS, 2_160, { media_id: voiceId }, {
      mime_type: 'audio/wav',
      body: 'Voice message',
      media_kind: 'voice',
      size_bytes: voice.length,
      duration_ms: 3_400,
      voice: true,
    }),
    text(tomas, FB_MARA, 'tomas-2', FB_MARA, 2_155, 'Got it. Saturday at ten works.', { read_by: [FB_TOMAS] }),
  ]);

  // === Messenger: Weekend Cycling (group) ===
  const cycling = DEMO_ROOM.messengerCycling;
  const cyclingTimeline = withDayDividers([
    text(
      cycling,
      FB_MARA,
      'cycling-1',
      FB_LENA,
      1_620,
      'Route for Saturday, 62 km, coffee at the halfway point: https://example.org/routes/valley-loop'
    ),
    text(cycling, FB_MARA, 'cycling-2', FB_TOMAS, 1_610, 'That climb after the bridge is brutal, but fine.'),
  ]);

  // === Messenger: Ivy Chen (direct, plain/unencrypted: stickers arrive as photos) ===
  // Guards the sticker panel's "stickers arrive here as photos" note for unencrypted chats.
  const ivy = DEMO_ROOM.messengerIvy;
  const ivyTimeline = withDayDividers([
    text(
      ivy,
      FB_MARA,
      'ivy-1',
      FB_IVY,
      540,
      'Ping me when the sticker panel lands, I want to try it in this unencrypted chat.'
    ),
    text(ivy, FB_MARA, 'ivy-2', FB_MARA, 535, 'Will do. Stickers here arrive as photos, the panel says so first.'),
  ]);

  // === Telegram: Rust Forum (forum with topics) ===
  const forumGeneral = DEMO_ROOM.telegramForumGeneral;
  const forumReleases = DEMO_ROOM.telegramForumReleases;
  const forumOffTopic = DEMO_ROOM.telegramForumOffTopic;
  const forumGeneralTimeline = withDayDividers([
    text(forumGeneral, TG_MARA, 'forum-general-1', TG_RUST_WEEKLY, 300, 'Welcome to the Rust Forum. Introduce yourself in Off-topic.'),
    text(forumGeneral, TG_MARA, 'forum-general-2', TG_SAM, 240, 'Is the async trait stabilisation in the next release?'),
    text(forumGeneral, TG_MARA, 'forum-general-3', TG_MARA, 200, 'Yes, it landed in this cycle. Notes are in Release notes.'),
  ]);
  const forumReleasesTimeline = withDayDividers([
    text(forumReleases, TG_MARA, 'forum-releases-1', TG_JONAS, 180, 'Release notes for 1.92 are up: async traits, cargo profiles, sampling profiler.'),
    text(forumReleases, TG_MARA, 'forum-releases-2', TG_PRIYA, 120, 'Checked the profiler section. The flamegraph output matches the docs now.'),
    text(forumReleases, TG_MARA, 'forum-releases-3', TG_MARA, 60, 'Good. I will tag the patch release once CI is green.'),
  ]);
  const forumOffTopicTimeline = withDayDividers([
    text(forumOffTopic, TG_MARA, 'forum-off-topic-1', TG_PRIYA, 90, 'Anyone else going to the meetup on Thursday?'),
    text(forumOffTopic, TG_MARA, 'forum-off-topic-2', TG_SAM, 30, 'I am in. Bringing the tablet with the Android build.'),
  ]);

  const timelines = new Map<RoomId, TimelineItemDto[]>([
    [dev, devTimeline],
    [jonas, jonasTimeline],
    [priya, priyaTimeline],
    [weekly, weeklyTimeline],
    [sam, samTimeline],
    [lena, lenaTimeline],
    [minh, minhTimeline],
    [flat, flatTimeline],
    [tomas, tomasTimeline],
    [cycling, cyclingTimeline],
    [ivy, ivyTimeline],
    [forumGeneral, forumGeneralTimeline],
    [forumReleases, forumReleasesTimeline],
    [forumOffTopic, forumOffTopicTimeline],
  ]);

  const members = new Map<RoomId, RoomMemberDto[]>([
    [
      dev,
      [
        { user_id: TG_MARA, display_name: 'Mara Vogel', username: 'maravogel', avatar: null, role: 'owner' },
        { user_id: TG_JONAS, display_name: 'Jonas Weber', username: 'jonasw', avatar: avatarJonas, role: 'admin' },
        { user_id: TG_PRIYA, display_name: 'Priya Nair', username: 'priyanair', avatar: avatarPriya, role: null },
        { user_id: TG_SAM, display_name: 'Sam Oduya', username: 'samoduya', avatar: null, role: null },
        // Member with no username — exercises Telegram `tg://user?id=...` display-name mentions.
        { user_id: TG_KAI, display_name: 'Kai Moreno', username: null, avatar: avatarKai, role: null },
      ],
    ],
    [jonas, [
      { user_id: TG_MARA, display_name: 'Mara Vogel', username: 'maravogel', avatar: null, role: null },
      { user_id: TG_JONAS, display_name: 'Jonas Weber', username: 'jonasw', avatar: avatarJonas, role: null },
    ]],
    [priya, [
      { user_id: TG_MARA, display_name: 'Mara Vogel', username: 'maravogel', avatar: null, role: null },
      { user_id: TG_PRIYA, display_name: 'Priya Nair', username: 'priyanair', avatar: avatarPriya, role: null },
    ]],
    [weekly, [
      { user_id: TG_MARA, display_name: 'Mara Vogel', username: 'maravogel', avatar: null, role: null },
      { user_id: TG_RUST_WEEKLY, display_name: 'Rust Weekly', avatar: null, role: 'owner' },
    ]],
    [sam, [
      { user_id: TG_MARA, display_name: 'Mara Vogel', username: 'maravogel', avatar: null, role: null },
      { user_id: TG_SAM, display_name: 'Sam Oduya', username: 'samoduya', avatar: null, role: null },
    ]],
    [lena, [
      { user_id: FB_MARA, display_name: 'Mara Vogel', avatar: null, role: null },
      { user_id: FB_LENA, display_name: 'Lena Fischer', avatar: avatarLena, role: null },
    ]],
    [minh, [
      { user_id: FB_MARA, display_name: 'Mara Vogel', avatar: null, role: null },
      { user_id: FB_MINH, display_name: 'Minh Tran', avatar: avatarMinh, role: null },
    ]],
    [flat, [
      { user_id: FB_MARA, display_name: 'Mara Vogel', avatar: null, role: null },
      { user_id: FB_TOMAS, display_name: 'Tomás Rivera', avatar: null, role: 'admin' },
      { user_id: FB_IVY, display_name: 'Ivy Chen', avatar: null, role: null },
    ]],
    [tomas, [
      { user_id: FB_MARA, display_name: 'Mara Vogel', avatar: null, role: null },
      { user_id: FB_TOMAS, display_name: 'Tomás Rivera', avatar: null, role: null },
    ]],
    [cycling, [
      { user_id: FB_MARA, display_name: 'Mara Vogel', avatar: null, role: null },
      { user_id: FB_LENA, display_name: 'Lena Fischer', avatar: null, role: null },
      { user_id: FB_TOMAS, display_name: 'Tomás Rivera', avatar: null, role: null },
      { user_id: FB_IVY, display_name: 'Ivy Chen', avatar: null, role: null },
    ]],
    [ivy, [
      { user_id: FB_MARA, display_name: 'Mara Vogel', avatar: null, role: null },
      { user_id: FB_IVY, display_name: 'Ivy Chen', avatar: avatarIvy, role: null },
    ]],
  ]);

  const tags: RoomTagDef[] = [
    { id: DEMO_TAG.work, name: 'Work', colour: 'blue' },
    { id: DEMO_TAG.friends, name: 'Friends', colour: 'violet' },
    { id: DEMO_TAG.home, name: 'Home', colour: 'green' },
  ];

  const drafts = new Map<RoomId, { text: string; reply_to: EventId | null }>([
    [jonas, { text: 'Checking the logs now, the last step timed out on the signing job…', reply_to: null }],
  ]);

  const draftPreview = (roomId: RoomId): string | null => {
    const draft = drafts.get(roomId);
    return draft && draft.text.trim() !== '' ? draft.text.slice(0, 80) : null;
  };

  interface RoomInit {
    id: RoomId;
    account: AccountId;
    network: RoomSummary['network'];
    name: string;
    avatar?: MediaSource | null;
    kind: ChatKind;
    unread: NotificationCount;
    pinned?: boolean;
    pin_order?: number | null;
    archived?: boolean;
    muted_until?: number | null;
    marked_unread?: boolean;
    tags?: string[];
    /** The forum a topic belongs to (the forum's room id). */
    parent_id?: RoomId | null;
    /** This room is a forum: a container whose topics are the conversations. */
    is_forum?: boolean;
    /** Plain Messenger chat: the network delivers stickers as photos, not stickers. */
    stickers_as_photos?: boolean;
  }

  const room = (init: RoomInit): RoomSummary => ({
    id: init.id,
    account_id: init.account,
    network: init.network,
    name: init.name,
    avatar: init.avatar ?? null,
    kind: init.kind,
    is_direct: init.kind === 'direct',
    unread_notifications: init.unread,
    stickers_as_photos: init.stickers_as_photos ?? false,
    latest_event: latestPreview(timelines.get(init.id) ?? []),
    pinned: init.pinned ?? false,
    pin_order: init.pin_order ?? null,
    archived: init.archived ?? false,
    muted_until: init.muted_until ?? null,
    marked_unread: init.marked_unread ?? false,
    tags: init.tags ?? [],
    draft: draftPreview(init.id),
    parent_id: init.parent_id ?? null,
    is_forum: init.is_forum ?? false,
  });

  const rooms = sortRoomList([
    room({
      id: dev,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Dev Circle',
      avatar: avatarDev,
      kind: 'group',
      unread: { highlight_count: 0, notification_count: 2 },
      pinned: true,
      pin_order: 0,
      tags: [DEMO_TAG.work],
    }),
    room({
      id: jonas,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Jonas Weber',
      avatar: avatarJonas,
      kind: 'direct',
      unread: { highlight_count: 1, notification_count: 3 },
    }),
    room({
      id: priya,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Priya Nair',
      avatar: avatarPriya,
      kind: 'direct',
      unread: { highlight_count: 0, notification_count: 0 },
    }),
    room({
      id: weekly,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Rust Weekly',
      kind: 'channel',
      unread: { highlight_count: 0, notification_count: 4 },
      archived: true,
    }),
    room({
      id: sam,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Sam Oduya',
      kind: 'direct',
      unread: { highlight_count: 0, notification_count: 1 },
      muted_until: now + 2 * 3_600_000,
      tags: [DEMO_TAG.friends],
    }),
    room({
      id: lena,
      account: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      name: 'Lena Fischer',
      avatar: avatarLena,
      kind: 'direct',
      unread: { highlight_count: 1, notification_count: 2 },
    }),
    room({
      id: minh,
      account: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      name: 'Minh Tran',
      avatar: avatarMinh,
      kind: 'direct',
      unread: { highlight_count: 0, notification_count: 0 },
    }),
    room({
      id: flat,
      account: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      name: 'Flat 4B',
      kind: 'group',
      unread: { highlight_count: 0, notification_count: 0 },
      marked_unread: true,
      tags: [DEMO_TAG.home],
    }),
    room({
      id: tomas,
      account: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      name: 'Tomás Rivera',
      kind: 'direct',
      unread: { highlight_count: 0, notification_count: 0 },
    }),
    room({
      id: ivy,
      account: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      name: 'Ivy Chen',
      avatar: avatarIvy,
      kind: 'direct',
      unread: { highlight_count: 0, notification_count: 0 },
      // Plain (unencrypted) Messenger chat: the panel's photo note shows here.
      stickers_as_photos: true,
    }),
    room({
      id: cycling,
      account: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      name: 'Weekend Cycling',
      kind: 'group',
      unread: { highlight_count: 0, notification_count: 5 },
      tags: [DEMO_TAG.friends],
    }),
    room({
      id: DEMO_ROOM.telegramForum,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Rust Forum',
      kind: 'group',
      unread: { highlight_count: 0, notification_count: 0 },
      is_forum: true,
    }),
    room({
      id: forumGeneral,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'General',
      kind: 'group',
      unread: { highlight_count: 0, notification_count: 1 },
      parent_id: DEMO_ROOM.telegramForum,
    }),
    room({
      id: forumReleases,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Release notes',
      kind: 'group',
      unread: { highlight_count: 1, notification_count: 2 },
      parent_id: DEMO_ROOM.telegramForum,
    }),
    room({
      id: forumOffTopic,
      account: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      name: 'Off-topic',
      kind: 'group',
      unread: { highlight_count: 0, notification_count: 0 },
      parent_id: DEMO_ROOM.telegramForum,
    }),
  ]);

  const accounts: Account[] = [
    {
      id: DEMO_ACCOUNT.telegram,
      network: 'telegram',
      remote_user_id: TG_MARA,
      display_name: 'Mara Vogel',
      avatar: null,
      state: 'active',
      capabilities: { ...TELEGRAM_CAPABILITIES },
    },
    {
      id: DEMO_ACCOUNT.messenger,
      network: 'messenger',
      remote_user_id: FB_MARA,
      display_name: 'Mara Vogel',
      avatar: null,
      state: 'active',
      capabilities: { ...MESSENGER_CAPABILITIES },
    },
  ];

  const stickerLibrary = buildStickerLibrary(media, scenarios);

  return {
    accounts,
    rooms,
    members,
    timelines,
    tags,
    drafts,
    notes: new Map<RoomId, string>(),
    media,
    people,
    peopleAvatars,
    stickerPacks: stickerLibrary.packs,
    recentStickers: stickerLibrary.recent,
  };
}
