import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { Component } from 'svelte';
import { resetThumbnailGuardForTests } from '../common/thumbnailGuard.js';

const fixture = vi.hoisted(() => ({
  media: [
    {
      event_id: 'm-over',
      sender: 'u-minh',
      sender_display_name: 'Minh Tran',
      kind: 'image',
      body: 'Ridge sunrise',
      timestamp_millis: 1_700_000_000_000,
      size_bytes: 2_000_000,
      mime_type: 'image/svg+xml',
      source: { media_id: 'grid-oversized' },
      width: 3_024,
      height: 4_032,
      urls: [],
    },
    {
      event_id: 'm-ok',
      sender: 'u-minh',
      sender_display_name: 'Minh Tran',
      kind: 'image',
      body: 'Bounded photo',
      timestamp_millis: 1_700_000_001_000,
      size_bytes: 50_000,
      mime_type: 'image/svg+xml',
      source: { media_id: 'grid-bounded' },
      width: 640,
      height: 480,
      urls: [],
    },
  ],
}));

const engine = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock('$lib/ipc', () => ({ client: { invoke: engine.invoke } }));
vi.mock('$lib/ipc/index.js', () => ({ client: { invoke: engine.invoke } }));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/profileCard.svelte', () => ({ profileCard: { open: vi.fn() } }));
vi.mock('$lib/stores/roomInfo.svelte', () => ({
  roomInfo: {
    details: () => null,
    note: () => '',
    error: () => null,
    saving: () => false,
    load: async () => {},
    saveNote: async () => {},
  },
}));
vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    rooms: [{ id: 'r1', network: 'messenger', account_id: 'a1', latest_event: null }],
    accounts: [],
    active: null,
  },
  networkName: () => 'Messenger',
}));
vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: {
    membersOf: () => [],
    loadMembers: async () => {},
    displayNameOf: () => null,
  },
  memberLabel: (m: { display_name: string | null; user_id: string }) => m.display_name ?? m.user_id,
}));
vi.mock('$lib/stores/roomMedia.svelte', () => ({
  roomMedia: {
    view: (_roomId: string, kind: string) => ({
      items: kind === 'Media' ? fixture.media : [],
      loading: false,
      done: true,
      error: null,
    }),
    load: async () => {},
    loadMore: async () => {},
    refresh: async () => {},
  },
}));
vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    roomId: 'r1',
    items: [],
    jumpToEvent: async () => true,
  },
}));
vi.mock('$lib/components/timeline/ReplyQuote.svelte', () => ({
  quote: () => '',
}));

import RoomInfoPanel from './RoomInfoPanel.svelte';

let mounted: { target: HTMLElement; app: Record<string, unknown> } | null = null;

function stubNaturalSize(img: HTMLImageElement, width: number, height: number): void {
  Object.defineProperty(img, 'naturalWidth', { configurable: true, value: width });
  Object.defineProperty(img, 'naturalHeight', { configurable: true, value: height });
}

beforeEach(() => {
  resetThumbnailGuardForTests();
  vi.stubGlobal('IntersectionObserver', class {
    observe() {}
    disconnect() {}
  });
  engine.invoke.mockResolvedValue({
    type: 'Media',
    payload: { path: 'data:image/svg+xml;charset=utf-8,%3Csvg/%3E' },
  });
});

afterEach(async () => {
  if (mounted) {
    await unmount(mounted.app);
    mounted.target.remove();
    mounted = null;
  }
  resetThumbnailGuardForTests();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  engine.invoke.mockReset();
});

describe('RoomInfoPanel shared media thumbnail guard', () => {
  it('warns and sets data-oversized on oversized tiles and leaves bounded tiles untouched', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const target = document.createElement('div');
    document.body.append(target);
    const app = mount(RoomInfoPanel as unknown as Component<Record<string, unknown>>, {
      target,
      props: { roomId: 'r1', onclose: () => {}, initialTab: 'media' },
    });
    mounted = { target, app };
    flushSync();

    const imgs = await vi.waitFor(() => {
      const found = [...target.querySelectorAll<HTMLImageElement>('.tiles img')];
      expect(found).toHaveLength(2);
      return found;
    });

    stubNaturalSize(imgs[0], 3_024, 4_032);
    imgs[0].dispatchEvent(new Event('load'));
    expect(imgs[0].hasAttribute('data-oversized')).toBe(true);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0]).toContain('grid-oversized');
    expect(warn.mock.calls[0][0]).toContain('3024x4032');

    stubNaturalSize(imgs[1], 640, 480);
    imgs[1].dispatchEvent(new Event('load'));
    expect(imgs[1].hasAttribute('data-oversized')).toBe(false);
    expect(warn).toHaveBeenCalledTimes(1);
  });
});
