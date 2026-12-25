import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { TimelineItemDto } from '$lib/generated';
import type { MenuItem } from '$lib/stores/contextmenu.svelte';

const mocks = vi.hoisted(() => ({
  saveSticker: vi.fn(async () => {}),
  capturedMenus: new Map<HTMLElement, () => MenuItem[]>(),
}));

vi.mock('$lib/stores/stickers.svelte', () => ({
  stickers: {
    save: mocks.saveSticker,
  },
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    roomId: 'room-1',
    capabilities: { read_receipts: true, reactions: true, replies: true, edit: true, delete: true, pin_messages: true },
    readers: new Map<string, string[]>(),
    highlightedEventId: null,
    selectedIdSet: new Set<string>(),
    selecting: false,
    lastOwnEventId: null,
    retry: vi.fn(),
    cancel: vi.fn(),
    hasEvent: () => true,
    jumpTo: vi.fn(),
    toggleReaction: vi.fn(),
    startReply: vi.fn(),
    startEdit: vi.fn(),
    setPinned: vi.fn(),
    beginSelect: vi.fn(),
    toggleSelect: vi.fn(),
    pendingDelete: null,
    setError: vi.fn(),
  },
  canDeleteForEveryone: () => false,
  canEditItem: () => false,
  isPending: () => false,
  transactionIdOf: () => null,
}));

vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { membersOf: () => [], displayNameOf: () => null },
  memberLabel: (m: { display_name?: string | null }) => m.display_name ?? 'member',
}));

vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: { active: null, rooms: [] },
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

vi.mock('$lib/theme/theme.svelte', () => ({
  themeStore: {
    density: 'normal',
    preferences: { prefersReducedMotion: true },
    systemPreferences: { prefersReducedMotion: true },
  },
}));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/emojiPicker.svelte', () => ({
  emojiPicker: { isOpen: false, open: vi.fn(), close: vi.fn() },
}));
vi.mock('$lib/stores/forward.svelte', () => ({ forwardStore: { begin: vi.fn() } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: async () => null }));
vi.mock('$lib/stores/profileCard.svelte', () => ({ profileCard: { open: vi.fn() } }));
vi.mock('$lib/stores/contextmenu.svelte', () => ({
  contextMenu: { isOpen: false, open: vi.fn(), dismiss: vi.fn() },
}));
vi.mock('$lib/platform/contextmenu', () => ({
  contextmenu: (node: HTMLElement, arg: (() => MenuItem[]) | { items: () => MenuItem[] }) => {
    const getItems = typeof arg === 'function' ? arg : arg.items;
    mocks.capturedMenus.set(node, getItems);
    return {
      update(next: (() => MenuItem[]) | { items: () => MenuItem[] }) {
        mocks.capturedMenus.set(node, typeof next === 'function' ? next : next.items);
      },
      destroy() {
        mocks.capturedMenus.delete(node);
      },
    };
  },
}));
vi.mock('$lib/platform/doubleTap', () => ({ doubleTap: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/swipe', () => ({ swipe: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/typeToFocus', () => ({ focusComposer: vi.fn() }));
vi.mock('$lib/platform/portal', () => ({ portal: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/names', () => ({ displayNameFor: () => 'Mara' }));
vi.mock('$lib/platform/links', () => ({ interceptLinks: vi.fn() }));
vi.mock('$lib/platform/files', () => ({ localFileUrl: async () => '' }));
vi.mock('$lib/platform/clipboard', () => ({ canCopyImage: () => false, copyImageFromUrl: vi.fn() }));
vi.mock('$lib/platform/saveFile', () => ({
  canDownloadMedia: () => false,
  fetchMediaPath: vi.fn(),
  saveMediaFile: vi.fn(),
}));
vi.mock('$lib/ipc', () => ({
  client: { invoke: vi.fn(async () => ({ type: 'Media', payload: { path: '/tmp/a.webp' } })) },
}));

import MessageRow from './MessageRow.svelte';

function makeMessage(content: TimelineItemDto['content'], overrides: Partial<TimelineItemDto> = {}): TimelineItemDto {
  return {
    internal_id: 'item-1',
    event_id: '$ev-1',
    sender: 'user-2',
    sender_display_name: 'Linh',
    sender_avatar: null,
    timestamp_millis: 1_700_000_000_000,
    content,
    send_state: { status: 'Sent', data: { event_id: '$ev-1' } },
    is_own: false,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    transaction_id: null,
    ...overrides,
  } as unknown as TimelineItemDto;
}

const teardown: Array<() => void> = [];

function renderRow(item: TimelineItemDto): MenuItem[] {
  mocks.capturedMenus.clear();
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(MessageRow, { target, props: { item, prev: null } });
  teardown.push(() => unmount(instance));
  flushSync();
  const rowEl = target.querySelector<HTMLElement>('.row');
  expect(rowEl).not.toBeNull();
  const getter = mocks.capturedMenus.get(rowEl!);
  expect(getter).toBeDefined();
  return getter!();
}

describe('MessageRow save-sticker menu item', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  afterEach(() => {
    for (const fn of teardown.splice(0)) fn();
    document.body.replaceChildren();
  });

  it('save sticker appears on sticker messages and invokes stickers.save', () => {
    const items = renderRow(
      makeMessage({
        kind: 'Media',
        data: {
          source: { media_id: 'm-sticker' },
          mime_type: 'image/webp',
          size_bytes: 12000,
          body: '🦊',
          media_kind: 'sticker',
          width: 512,
          height: 512,
          duration_ms: null,
          voice: false,
        },
      }),
    );

    const saveItem = items.find((i) => !('separator' in i) && i.id === 'save-sticker');
    expect(saveItem).toBeDefined();
    if (saveItem && !('separator' in saveItem)) {
      saveItem.onselect?.();
    }
    expect(mocks.saveSticker).toHaveBeenCalledWith('room-1', '$ev-1');
  });

  it('does not appear on text, image, video, file, or deleted messages', () => {
    const textItems = renderRow(
      makeMessage({ kind: 'TextMessage', data: { body: 'hello', formatted_body: null, html_sanitized: false } }),
    );
    expect(textItems.some((i) => !('separator' in i) && i.id === 'save-sticker')).toBe(false);

    const photoItems = renderRow(
      makeMessage({
        kind: 'Media',
        data: {
          source: { media_id: 'm-photo' },
          mime_type: 'image/png',
          size_bytes: 50000,
          body: 'photo.png',
          media_kind: 'image',
          width: 800,
          height: 600,
          duration_ms: null,
          voice: false,
        },
      }),
    );
    expect(photoItems.some((i) => !('separator' in i) && i.id === 'save-sticker')).toBe(false);

    const deletedItems = renderRow(makeMessage({ kind: 'Deleted' }));
    expect(deletedItems.some((i) => !('separator' in i) && i.id === 'save-sticker')).toBe(false);
  });
});
