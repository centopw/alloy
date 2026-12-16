import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { RoomSummary } from '$lib/generated';

const mocks = vi.hoisted(() => ({
  visible: [] as RoomSummary[],
  draftOf: vi.fn((room: RoomSummary) => room.draft ?? null),
  resolveAvatar: vi.fn(async (source: { media_id: string } | null | undefined) =>
    source ? `asset://avatar-${source.media_id}` : null
  ),
  onjump: vi.fn(),
  onpick: vi.fn(),
}));

vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    get visible() {
      return mocks.visible;
    },
    draftOf: mocks.draftOf,
  },
  roomTitle: (room: RoomSummary) => room.name ?? room.id,
  networkName: (network: string) =>
    network === 'telegram' ? 'Telegram' : network === 'messenger' ? 'Messenger' : network,
}));

vi.mock('$lib/stores/avatars.svelte', () => ({
  resolveAvatar: mocks.resolveAvatar,
}));

import InboxStart from './InboxStart.svelte';

function room(overrides: Partial<RoomSummary> = {}): RoomSummary {
  return {
    id: 'chat-a',
    account_id: 'account-1',
    network: 'telegram',
    name: 'Chat',
    avatar: null,
    kind: 'direct',
    is_direct: true,
    unread_notifications: { highlight_count: 0, notification_count: 0 },
    stickers_as_photos: false,
    latest_event: null,
    pinned: false,
    pin_order: null,
    archived: false,
    muted_until: null,
    tags: [],
    draft: null,
    ...overrides,
  };
}

function activity(at: number) {
  return { sender: 'me', timestamp_millis: at, body: 'last message' };
}

let target: HTMLElement | null = null;
let teardown: (() => void) | null = null;

function render() {
  target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(InboxStart, {
    target,
    props: { onjump: mocks.onjump, onpick: mocks.onpick },
  });
  teardown = () => unmount(component);
  flushSync();
  return target;
}

function pickIds(root: HTMLElement): string[] {
  return [...root.querySelectorAll<HTMLElement>('.pick')].map((el) => el.dataset.roomId ?? '');
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.visible.length = 0;
  teardown?.();
  teardown = null;
  target?.remove();
  target = null;
});

describe('InboxStart', () => {
  it('opens a chat from its row and the command palette from the search control', () => {
    mocks.visible.push(
      room({ id: 'chat-a', name: 'Alpha', pinned: true }),
      room({ id: 'chat-b', name: 'Beta', pinned: true })
    );

    const root = render();
    const jump = root.querySelector<HTMLButtonElement>('button.jump');
    expect(jump).not.toBeNull();

    jump!.click();
    flushSync();
    expect(mocks.onjump).toHaveBeenCalledTimes(1);
    expect(mocks.onpick).not.toHaveBeenCalled();

    root.querySelector<HTMLButtonElement>('[data-room-id="chat-b"]')!.click();
    flushSync();
    expect(mocks.onpick).toHaveBeenCalledWith('chat-b');
  });

  it('lists draft chats before pins, once each, and stops at four', () => {
    mocks.visible.push(
      room({ id: 'pinned-a', pinned: true }),
      room({ id: 'pinned-b', pinned: true }),
      room({ id: 'pinned-c', pinned: true }),
      room({ id: 'draft-a', draft: 'half a thought' }),
      room({ id: 'both', pinned: true, draft: 'started here' })
    );

    const root = render();

    // Drafts first in list order, then the remaining pins; a pinned draft appears once.
    expect(pickIds(root)).toEqual(['draft-a', 'both', 'pinned-a', 'pinned-b']);
    expect(root.querySelectorAll('.pick')).toHaveLength(4);
    expect(root.querySelector('.resume-title')?.textContent?.trim()).toBe('Continue');
  });

  it('names each chat’s network with its glyph, and keeps unknown networks named', () => {
    mocks.visible.push(
      room({ id: 'tg', name: 'Telegram chat', network: 'telegram', draft: 'unsent' }),
      room({ id: 'fb', name: 'Messenger chat', network: 'messenger', pinned: true }),
      room({ id: 'other', name: 'Other chat', network: 'fake' as RoomSummary['network'], pinned: true })
    );

    const root = render();

    expect(root.querySelector('[data-room-id="tg"] .pick-network')?.textContent?.trim()).toBe(
      'Telegram'
    );
    // The source tokens are selected by this attribute, the same way the sidebar's list dot is.
    expect(
      root.querySelector('[data-room-id="tg"] .pick-source')?.getAttribute('data-network')
    ).toBe('telegram');
    expect(root.querySelector('[data-room-id="tg"] .pick-source svg')).not.toBeNull();
    expect(root.querySelector('[data-room-id="fb"] .pick-source svg')).not.toBeNull();
    // No glyph exists for this network, but its identity never disappears.
    expect(root.querySelector('[data-room-id="other"] .pick-network')?.textContent?.trim()).toBe(
      'fake'
    );
    expect(root.querySelector('[data-room-id="other"] .pick-source svg')).toBeNull();
  });

  it('renders the picture a chat’s avatar media id resolves to', async () => {
    mocks.visible.push(room({ id: 'chat', avatar: { media_id: 'pic-1' } }));

    const root = render();
    await Promise.resolve();
    flushSync();

    expect(mocks.resolveAvatar).toHaveBeenCalledWith({ media_id: 'pic-1' }, 36);
    expect(root.querySelector<HTMLImageElement>('[data-room-id="chat"] img')?.getAttribute('src')).toBe(
      'asset://avatar-pic-1'
    );
  });

  it('shows why a chat is listed, or when it last moved', () => {
    mocks.visible.push(
      room({ id: 'draft', draft: 'unsent' }),
      room({ id: 'pinned', pinned: true }),
      room({ id: 'recent', latest_event: activity(Date.now()) })
    );

    const root = render();

    expect(root.querySelector('[data-room-id="draft"] .pick-meta')?.textContent?.trim()).toBe(
      'Draft'
    );
    expect(root.querySelector('[data-room-id="pinned"] .pick-meta')?.textContent?.trim()).toBe(
      'Pinned'
    );
    // A pin fills the list before recent chats do, so the time appears only in the fallback.
    expect(root.querySelector('[data-room-id="recent"]')).toBeNull();
  });

  it('leaves archived chats out even under the archive filter, and never pads a resume list', () => {
    mocks.visible.push(
      room({ id: 'archived', archived: true, draft: 'old draft' }),
      room({ id: 'live-draft', draft: 'unsent' }),
      room({ id: 'unrelated', pinned: false })
    );

    const root = render();

    expect(pickIds(root)).toEqual(['live-draft']);
    expect(root.textContent).not.toContain('unrelated');
    expect(root.textContent).not.toContain('archived');
  });

  it('falls back to the four most recently active chats when nothing is drafted or pinned', () => {
    mocks.visible.push(
      room({ id: 'oldest', latest_event: activity(1000) }),
      room({ id: 'newest', latest_event: activity(4000) }),
      room({ id: 'middle', latest_event: activity(3000) }),
      room({ id: 'quiet' }),
      room({ id: 'second', latest_event: activity(2000) })
    );

    const root = render();

    expect(root.querySelector('.resume-title')?.textContent?.trim()).toBe('Recent chats');
    expect(pickIds(root)).toEqual(['newest', 'middle', 'second', 'oldest']);
  });

  it('ranks a chat by its network clock when this device holds no history', () => {
    mocks.visible.push(
      room({ id: 'quiet-local', latest_event: activity(2000) }),
      room({ id: 'fresh-network', last_activity_millis: 5000 }),
      room({ id: 'stale', latest_event: activity(3000) })
    );

    const root = render();

    expect(root.querySelector('.resume-title')?.textContent?.trim()).toBe('Recent chats');
    expect(pickIds(root)).toEqual(['fresh-network', 'stale', 'quiet-local']);
  });

  it('dates a row by the network clock, and leaves a row with no clock undated', () => {
    const at = Date.now() - 5 * 60_000;
    mocks.visible.push(
      room({ id: 'network-only', last_activity_millis: at }),
      room({ id: 'stored', latest_event: activity(at) }),
      room({ id: 'undated' })
    );

    const root = render();
    const meta = (id: string) =>
      root.querySelector(`[data-room-id="${id}"] .pick-meta`)?.textContent?.trim();

    // One instant, two sources: the row reads the same whether or not this device stored it.
    expect(meta('network-only')).not.toBe('');
    expect(meta('network-only')).toBe(meta('stored'));
    expect(meta('undated')).toBe('');
  });

  it('keeps the wordmark, the search control and nothing else while the list is empty', () => {
    const root = render();

    expect(root.querySelector('h1')?.textContent?.trim()).toBe('Alloy');
    expect(root.querySelector('button.jump')).not.toBeNull();
    expect(root.querySelector('.resume')).toBeNull();
  });
});
