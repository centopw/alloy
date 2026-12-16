import { gunzipSync } from 'node:zlib';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import {
  DEMO_ACCOUNT,
  DEMO_ROOM,
  DEMO_THUMBNAIL_MAX_EDGE,
  seedDemo,
} from './seed.js';
import { MockTransport } from '../ipc/mock.js';
import { applyDiff } from '../ipc/client.js';
import { sanitizeHtml } from '../content/html.js';
import { THUMBNAIL_MAX_EDGE } from '../components/common/thumbnailGuard.js';
import type { EngineResponse, TimelineItemDto } from '../generated/index.js';

const mocks = vi.hoisted(() => ({
  openProfile: vi.fn(),
  invoke: vi.fn(),
  roomId: '' as string,
  rooms: [] as Array<{ id: string; kind: 'direct' | 'group' | 'channel'; is_direct: boolean }>,
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    get roomId() {
      return mocks.roomId;
    },
    capabilities: { read_receipts: true, reactions: true, replies: true, edit: true, delete: true },
    readers: new Map<string, string[]>(),
    highlightedEventId: null,
    selectedIdSet: new Set<string>(),
    selecting: false,
    lastOwnEventId: null,
    retry: vi.fn(),
    cancel: vi.fn(),
    toggleReaction: vi.fn(),
    startReply: vi.fn(),
    startEdit: vi.fn(),
    setPinned: vi.fn(),
    beginSelect: vi.fn(),
    toggleSelect: vi.fn(),
    hasEvent: () => true,
    jumpTo: vi.fn(),
    pendingDelete: null,
  },
  canDeleteForEveryone: () => false,
  canEditItem: () => false,
  isPending: () => false,
  transactionIdOf: () => null,
}));

vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    get active() {
      return mocks.rooms.find((r) => r.id === mocks.roomId) ?? null;
    },
    get rooms() {
      return mocks.rooms;
    },
  },
}));

vi.mock('$lib/stores/prefs.svelte', () => ({
  registerFlushHandler: vi.fn(),
  prefs: {
    messageLayout: 'bubbles',
    timeFormat: '24h',
    showReadReceipts: true,
    bigEmoji: false,
    quickReactions: [],
    reducedMotion: true,
  },
}));

vi.mock('$lib/theme/theme.svelte', () => ({ themeStore: { density: 'normal' } }));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/emojiPicker.svelte', () => ({
  emojiPicker: { isOpen: false, open: vi.fn(), close: vi.fn() },
}));
vi.mock('$lib/stores/forward.svelte', () => ({ forwardStore: { begin: vi.fn() } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: async () => null }));
vi.mock('$lib/stores/profileCard.svelte', () => ({
  profileCard: { open: mocks.openProfile },
}));
vi.mock('$lib/stores/contextmenu.svelte', () => ({
  contextMenu: { isOpen: false, open: vi.fn(), dismiss: vi.fn() },
}));
vi.mock('$lib/platform/contextmenu', () => ({ contextmenu: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/doubleTap', () => ({ doubleTap: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/swipe', () => ({ swipe: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/typeToFocus', () => ({ focusComposer: vi.fn() }));
vi.mock('$lib/platform/portal', () => ({ portal: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/names', () => ({ displayNameFor: (_id: string, name: string | null) => name ?? '' }));
vi.mock('$lib/platform/links', () => ({ interceptLinks: vi.fn() }));
vi.mock('$lib/platform/files', () => ({ localFileUrl: async (path: string) => path }));
vi.mock('$lib/platform/clipboard', () => ({ canCopyImage: () => false, copyImageFromUrl: vi.fn() }));
vi.mock('$lib/platform/saveFile', () => ({
  canDownloadMedia: () => false,
  fetchMediaPath: vi.fn(),
  saveMediaFile: vi.fn(),
}));
vi.mock('$lib/ipc', () => ({ client: { invoke: mocks.invoke } }));
vi.mock('$lib/ipc/index.js', () => ({ client: { invoke: mocks.invoke } }));

import { membersStore } from '$lib/stores/members.svelte';
import MessageRow from '$lib/components/timeline/MessageRow.svelte';

const teardown: Array<() => void> = [];

function renderRow(item: TimelineItemDto): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(MessageRow, { target, props: { item, prev: null } });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

function svgDimensions(dataUrl: string): { width: number; height: number } {
  const prefix = 'data:image/svg+xml;charset=utf-8,';
  expect(dataUrl.startsWith(prefix)).toBe(true);
  const svg = decodeURIComponent(dataUrl.slice(prefix.length));
  const widthMatch = /\bwidth="(\d+)"/.exec(svg);
  const heightMatch = /\bheight="(\d+)"/.exec(svg);
  if (!widthMatch || !heightMatch) {
    throw new Error(`SVG is missing width/height attributes: ${svg.slice(0, 120)}`);
  }
  return {
    width: Number.parseInt(widthMatch[1], 10),
    height: Number.parseInt(heightMatch[1], 10),
  };
}

function expectResponse<T extends EngineResponse['type']>(
  res: EngineResponse,
  type: T,
): Extract<EngineResponse, { type: T }> {
  if (res.type !== type) throw new Error(`expected ${type}, got ${res.type}`);
  return res as Extract<EngineResponse, { type: T }>;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
  membersStore.reset();
  mocks.openProfile.mockReset();
  mocks.invoke.mockReset();
});

describe('dev preview seed scenarios', () => {
  it('seeds the multi-line formatted Telegram checklist with mentions and keeps newlines in .body.html', async () => {
    const seed = seedDemo();
    const devMembers = seed.members.get(DEMO_ROOM.telegramDev) ?? [];
    const devTimeline = seed.timelines.get(DEMO_ROOM.telegramDev) ?? [];

    // Confirm a member with a username and a member with no username both exist in Dev Circle.
    const kai = devMembers.find((m) => m.display_name === 'Kai Moreno');
    const jonas = devMembers.find((m) => m.username === 'jonasw');
    expect(kai?.username).toBeNull();
    expect(jonas?.display_name).toBe('Jonas Weber');

    const checklist = devTimeline.find(
      (item) =>
        item.is_own &&
        item.content.kind === 'TextMessage' &&
        item.content.data.formatted_body !== null &&
        item.content.data.body.includes('#42'),
    );
    expect(checklist).toBeDefined();
    if (!checklist || checklist.content.kind !== 'TextMessage' || !checklist.content.data.formatted_body) {
      return;
    }

    const { body, formatted_body } = checklist.content.data;
    expect(body).toContain('\n- ');
    expect(body).toContain('\n  - ');
    expect(body).toContain('\n\n');
    expect(body).toContain('@Kai Moreno');
    expect(body).toContain('@jonasw');
    expect(body).toContain('#42');
    // Grammers' generate_html_message wraps MentionName in tg://user?id= and leaves Mention/Hashtag literal.
    expect(formatted_body).toContain('<a href="tg://user?id=');
    expect(formatted_body).toContain('@jonasw');
    expect(formatted_body).toContain('#42');
    expect(formatted_body).not.toContain('<br');

    const originalNewlines = (body.match(/\n/g) ?? []).length;
    const sanitized = sanitizeHtml(formatted_body, devMembers);
    expect((sanitized.match(/\n/g) ?? []).length).toBe(originalNewlines);

    mocks.roomId = DEMO_ROOM.telegramDev;
    mocks.rooms = [{ id: DEMO_ROOM.telegramDev, kind: 'group', is_direct: false }];
    mocks.invoke.mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: devMembers } });
    await membersStore.loadMembers(DEMO_ROOM.telegramDev, true);

    const target = renderRow(checklist);
    const bodyEl = target.querySelector<HTMLElement>('.body.html');
    expect(bodyEl).not.toBeNull();
    expect((bodyEl!.textContent?.match(/\n/g) ?? []).length).toBe(originalNewlines);
    expect(bodyEl!.textContent).toContain('  - Keep line breaks in formatted messages');

    const pills = [...bodyEl!.querySelectorAll<HTMLButtonElement>('button.alloy-pill')];
    expect(pills.map((el) => el.textContent)).toEqual(['@Kai Moreno', '@jonasw']);
    pills[0].click();
    expect(mocks.openProfile).toHaveBeenCalledWith(kai!.user_id, DEMO_ROOM.telegramDev, { x: 0, y: 0 });
    pills[1].click();
    expect(mocks.openProfile).toHaveBeenCalledWith(jonas!.user_id, DEMO_ROOM.telegramDev, { x: 0, y: 0 });
  });

  it('seeds a received rich-formatted Telegram message with bold, italic, link, inline code, pre and blockquote', () => {
    const seed = seedDemo();
    const devMembers = seed.members.get(DEMO_ROOM.telegramDev) ?? [];
    const devTimeline = seed.timelines.get(DEMO_ROOM.telegramDev) ?? [];

    const rich = devTimeline.find(
      (item) =>
        !item.is_own &&
        item.content.kind === 'TextMessage' &&
        item.content.data.formatted_body?.includes('<blockquote>') &&
        item.content.data.formatted_body?.includes('<pre>'),
    );
    expect(rich).toBeDefined();
    if (!rich || rich.content.kind !== 'TextMessage' || !rich.content.data.formatted_body) return;

    const { formatted_body } = rich.content.data;
    expect(formatted_body).toContain('<b>');
    expect(formatted_body).toContain('<i>');
    expect(formatted_body).toContain('<a href="https://');
    expect(formatted_body).toContain('<code>');
    expect(formatted_body).toContain('<pre>');
    expect(formatted_body).toContain('<blockquote>');

    const sanitized = sanitizeHtml(formatted_body, devMembers);
    expect(sanitized).toContain('\n');

    mocks.roomId = DEMO_ROOM.telegramDev;
    mocks.rooms = [{ id: DEMO_ROOM.telegramDev, kind: 'group', is_direct: false }];
    const target = renderRow(rich);
    const bodyEl = target.querySelector<HTMLElement>('.body.html');
    expect(bodyEl?.querySelector('b')).not.toBeNull();
    expect(bodyEl?.querySelector('i')).not.toBeNull();
    expect(bodyEl?.querySelector('a[href]')).not.toBeNull();
    expect(bodyEl?.querySelector('code')).not.toBeNull();
    expect(bodyEl?.querySelector('pre')?.textContent).toContain('\n');
    expect(bodyEl?.querySelector('blockquote')?.textContent).toContain('\n');
  });

  it('seeds an encrypted Messenger direct chat with at least four high-res photos and bounded thumbnails', () => {
    const seed = seedDemo();
    const room = seed.rooms.find((r) => r.id === DEMO_ROOM.messengerMinh);
    expect(room).toBeDefined();
    expect(room?.network).toBe('messenger');
    expect(room?.kind).toBe('direct');
    expect(room?.is_direct).toBe(true);
    expect(room?.name).toBe('Minh Tran');

    const photos = (seed.timelines.get(DEMO_ROOM.messengerMinh) ?? []).filter(
      (item): item is TimelineItemDto & { content: { kind: 'Media' } } =>
        item.content.kind === 'Media' && item.content.data.media_kind === 'image',
    );
    expect(photos.length).toBeGreaterThanOrEqual(4);

    const dimensions = photos.map((p) => `${p.content.data.width}x${p.content.data.height}`);
    expect(dimensions).toContain('3024x4032');
    expect(dimensions).toContain('4032x3024');
    expect(dimensions).toContain('2048x1536');

    for (const photo of photos) {
      const entry = seed.media.get(photo.content.data.source.media_id);
      expect(entry?.file).toBeDefined();
      expect(entry?.thumbnail).toBeDefined();
      const full = svgDimensions(entry!.file);
      const thumb = svgDimensions(entry!.thumbnail!);
      expect(Math.max(full.width, full.height)).toBeGreaterThanOrEqual(2_048);
      expect(Math.max(thumb.width, thumb.height)).toBeLessThanOrEqual(DEMO_THUMBNAIL_MAX_EDGE);
      expect(Math.max(thumb.width, thumb.height)).toBeLessThanOrEqual(THUMBNAIL_MAX_EDGE);
    }
  });

  it('bounds every seeded image thumbnail and keeps full files at least as large as thumbnails', async () => {
    const seed = seedDemo();
    let imageCount = 0;

    for (const [mediaId, entry] of seed.media) {
      if (entry.file.startsWith('data:image/svg+xml')) {
        imageCount += 1;
        expect(entry.thumbnail, `seeded image ${mediaId} must register a thumbnail`).toBeDefined();
        expect(entry.thumbnail, `thumbnail for ${mediaId} must not be the full file`).not.toBe(entry.file);
        const full = svgDimensions(entry.file);
        const thumb = svgDimensions(entry.thumbnail!);
        expect(thumb.width).toBeLessThanOrEqual(DEMO_THUMBNAIL_MAX_EDGE);
        expect(thumb.height).toBeLessThanOrEqual(DEMO_THUMBNAIL_MAX_EDGE);
        expect(thumb.width).toBeLessThanOrEqual(THUMBNAIL_MAX_EDGE);
        expect(thumb.height).toBeLessThanOrEqual(THUMBNAIL_MAX_EDGE);
        expect(full.width).toBeGreaterThanOrEqual(thumb.width);
        expect(full.height).toBeGreaterThanOrEqual(thumb.height);
      } else if (entry.thumbnail?.startsWith('data:image/svg+xml')) {
        const thumb = svgDimensions(entry.thumbnail);
        expect(thumb.width).toBeLessThanOrEqual(DEMO_THUMBNAIL_MAX_EDGE);
        expect(thumb.height).toBeLessThanOrEqual(DEMO_THUMBNAIL_MAX_EDGE);
      }
    }
    // Coast photo + 4 Minh photos + seeded avatars.
    expect(imageCount).toBeGreaterThanOrEqual(10);

    // MockTransport GetMedia honours `kind: 'thumbnail'` vs `kind: 'file'`.
    const mock = new MockTransport();
    const lenaMedia = expectResponse(
      await mock.invoke({
        action: 'GetRoomMedia',
        params: { room_id: DEMO_ROOM.messengerLena, kind: 'Media', before: null, limit: 10 },
      }),
      'RoomMedia',
    ).payload.items;
    const coastSource = lenaMedia[0].source!;
    const coastThumb = expectResponse(
      await mock.invoke({ action: 'GetMedia', params: { source: coastSource, kind: 'thumbnail', mime_type: 'image/svg+xml' } }),
      'Media',
    ).payload.path;
    const coastFull = expectResponse(
      await mock.invoke({ action: 'GetMedia', params: { source: coastSource, kind: 'file', mime_type: 'image/svg+xml' } }),
      'Media',
    ).payload.path;
    expect(coastThumb).not.toBe(coastFull);
    expect(svgDimensions(coastThumb).width).toBeLessThanOrEqual(DEMO_THUMBNAIL_MAX_EDGE);
    expect(svgDimensions(coastFull)).toEqual({ width: 1_200, height: 800 });

    // Seeded avatar honours `kind` as well.
    const minhRoom = seed.rooms.find((r) => r.id === DEMO_ROOM.messengerMinh)!;
    expect(minhRoom.avatar).not.toBeNull();
    const avatarThumb = expectResponse(
      await mock.invoke({ action: 'GetMedia', params: { source: minhRoom.avatar!, kind: 'thumbnail', mime_type: null } }),
      'Media',
    ).payload.path;
    const avatarFull = expectResponse(
      await mock.invoke({ action: 'GetMedia', params: { source: minhRoom.avatar!, kind: 'file', mime_type: null } }),
      'Media',
    ).payload.path;
    expect(svgDimensions(avatarThumb)).toEqual({ width: 128, height: 128 });
    expect(svgDimensions(avatarFull)).toEqual({ width: 1_024, height: 1_024 });
  });

  it('seeds Telegram @username mentions and compact reply quotes', async () => {
    const seed = seedDemo();
    const devMembers = seed.members.get(DEMO_ROOM.telegramDev) ?? [];
    const devTimeline = seed.timelines.get(DEMO_ROOM.telegramDev) ?? [];

    const mentionMsg = devTimeline.find(
      (item) =>
        !item.is_own &&
        item.content.kind === 'TextMessage' &&
        item.content.data.body.includes('@maravogel'),
    );
    expect(mentionMsg).toBeDefined();

    const formattedReply = devTimeline.find(
      (item) =>
        item.reply_to !== null &&
        item.reply_to.content.kind === 'TextMessage' &&
        item.reply_to.content.data.formatted_body !== null,
    );
    expect(formattedReply).toBeDefined();

    mocks.roomId = DEMO_ROOM.telegramDev;
    mocks.rooms = [{ id: DEMO_ROOM.telegramDev, kind: 'group', is_direct: false }];
    mocks.invoke.mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: devMembers } });
    await membersStore.loadMembers(DEMO_ROOM.telegramDev, true);

    const mentionEl = renderRow(mentionMsg!);
    const pills = [...mentionEl.querySelectorAll<HTMLButtonElement>('.body button.alloy-pill')];
    expect(pills.map((p) => p.textContent)).toEqual(['@maravogel', '@priyanair']);
    pills[1].click();
    const priya = devMembers.find((m) => m.username === 'priyanair')!;
    expect(mocks.openProfile).toHaveBeenCalledWith(priya.user_id, DEMO_ROOM.telegramDev, { x: 0, y: 0 });

    const replyEl = renderRow(formattedReply!);
    expect(replyEl.querySelector('.bubble .reply-slot .reply-quote')).not.toBeNull();
    expect(replyEl.querySelector('.reply-quote button.alloy-pill')).toBeNull();
    expect(replyEl.querySelectorAll('.reply-quote span.alloy-pill').length).toBeGreaterThanOrEqual(1);
  });

  it('seeds valid animated .webm and .tgs stickers', () => {
    const seed = seedDemo();
    const jonasTimeline = seed.timelines.get(DEMO_ROOM.telegramJonas) ?? [];
    const stickers = jonasTimeline.filter(
      (item): item is TimelineItemDto & { content: { kind: 'Media' } } =>
        item.content.kind === 'Media' && item.content.data.media_kind === 'sticker',
    );

    const webm = stickers.find((s) => s.content.data.mime_type === 'video/webm');
    const tgs = stickers.find((s) => s.content.data.mime_type === 'application/x-tgsticker');
    expect(webm).toBeDefined();
    expect(tgs).toBeDefined();

    const webmEntry = seed.media.get(webm!.content.data.source.media_id)!;
    expect(webmEntry.file.startsWith('data:video/webm;base64,')).toBe(true);
    const webmBytes = Buffer.from(webmEntry.file.slice('data:video/webm;base64,'.length), 'base64');
    // EBML header magic 0x1A 0x45 0xDF 0xA3 and "webm" DocType.
    expect([...webmBytes.subarray(0, 4)]).toEqual([0x1a, 0x45, 0xdf, 0xa3]);
    expect(webmBytes.toString('latin1')).toContain('webm');

    const tgsEntry = seed.media.get(tgs!.content.data.source.media_id)!;
    expect(tgsEntry.file.startsWith('data:application/x-tgsticker;base64,')).toBe(true);
    const tgsBytes = Buffer.from(
      tgsEntry.file.slice('data:application/x-tgsticker;base64,'.length),
      'base64',
    );
    const lottie = JSON.parse(gunzipSync(tgsBytes).toString('utf8')) as {
      layers?: unknown[];
      assets?: Array<{ p?: string }>;
      fonts?: unknown;
      segments?: unknown;
    };
    expect(Array.isArray(lottie.layers) && lottie.layers.length > 0).toBe(true);
    expect(lottie.assets?.some((a) => a.p)).toBeFalsy();
    expect(lottie.fonts).toBeUndefined();
    expect(lottie.segments).toBeUndefined();
  });

  it('keeps timeline diffs aligned after reopening a chat that received background messages', async () => {
    const mock = new MockTransport();
    const roomId = DEMO_ROOM.telegramPriya;

    // 1. Open chat and receive initial snapshot.
    const sub1 = expectResponse(
      await mock.invoke({ action: 'SubscribeTimeline', params: { room_id: roomId, oldest_event_id: null } }),
      'TimelineSubscribed',
    ).payload.subscription_id;
    const items: TimelineItemDto[] = [];
    const unsub1 = mock.subscribe((event) => {
      if (event.type === 'TimelineDiff' && event.payload.subscription_id === sub1) {
        applyDiff(items, event.payload.diff);
      }
    });
    await vi.waitFor(() => expect(items.length).toBeGreaterThan(0));
    const beforeCount = items.length;

    // 2. Close chat and deliver background messages while unsubscribed.
    unsub1();
    await mock.invoke({ action: 'CloseTimeline', params: { room_id: roomId } });
    mock.deliverIncomingMessage(roomId, 'Background update 1');
    mock.deliverIncomingMessage(roomId, 'Background update 2');

    // 3. Reopen chat; Reset aligns the timeline with both background arrivals.
    const sub2 = expectResponse(
      await mock.invoke({ action: 'SubscribeTimeline', params: { room_id: roomId, oldest_event_id: null } }),
      'TimelineSubscribed',
    ).payload.subscription_id;
    const unsub2 = mock.subscribe((event) => {
      if (event.type === 'TimelineDiff' && event.payload.subscription_id === sub2) {
        applyDiff(items, event.payload.diff);
      }
    });
    await vi.waitFor(() => expect(items.length).toBeGreaterThanOrEqual(beforeCount + 2));

    // 4. Send a message; index-based Set diffs must advance it to Sent (never stuck Sending).
    const queued = expectResponse(
      await mock.invoke({
        action: 'SendText',
        params: { room_id: roomId, body: 'Reply after reopen', reply_to: null, txn_id: null },
      }),
      'MessageQueued',
    );
    await vi.waitFor(() => {
      const sent = items.find((item) => item.transaction_id === queued.payload.txn_id);
      expect(sent?.send_state.status).toBe('Sent');
      expect(sent?.event_id).toBeTruthy();
    });
    unsub2();
  });

  it('resolves seeded user profile avatars via GetUserProfile', async () => {
    const mock = new MockTransport();
    const profile = expectResponse(
      await mock.invoke({
        action: 'GetUserProfile',
        params: { account_id: DEMO_ACCOUNT.messenger, user_id: 'fb:100091248802' },
      }),
      'UserProfile',
    ).payload.profile;
    expect(profile.display_name).toBe('Minh Tran');
    expect(profile.avatar).not.toBeNull();
    expect(profile.dm_room_id).toBe(DEMO_ROOM.messengerMinh);
  });
});
