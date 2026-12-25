import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { Component } from 'svelte';

const fixture = vi.hoisted(() => ({
  room: {
    id: 'r1',
    network: 'telegram',
    account_id: 'a1',
    name: 'Dev Circle',
    kind: 'group',
    is_direct: false,
    muted_until: null as number | null,
    tags: [] as string[],
    latest_event: null,
  },
  details: null as Record<string, unknown> | null,
  members: [
    { user_id: 'u-report', display_name: 'Report Bot', role: 'member' },
    { user_id: 'u-bob', display_name: 'Bob', role: 'member' },
  ] as Array<{ user_id: string; display_name: string | null; role: string | null }>,
  media: [] as Array<Record<string, unknown>>,
  files: [
    {
      event_id: 'f1',
      kind: 'file',
      body: 'report.pdf',
      timestamp_millis: 1,
      size_bytes: 2048,
      mime_type: null,
      source: null,
      urls: [],
    },
  ] as Array<Record<string, unknown>>,
  links: [
    {
      event_id: 'l1',
      kind: 'link',
      body: 'Alloy report',
      timestamp_millis: 2,
      size_bytes: null,
      mime_type: null,
      source: null,
      urls: ['https://alloy.example/report'],
    },
  ] as Array<Record<string, unknown>>,
  openProfile: vi.fn(),
  loadMedia: vi.fn(async () => {}),
  setMuted: vi.fn(async (_roomId: string, _until: number | null) => {}),
}));

const engine = vi.hoisted(() => ({ invoke: vi.fn() }));
const timeline = vi.hoisted(() => ({
  roomId: 'r1' as string | null,
  items: [] as unknown[],
  jump: vi.fn(async () => true),
}));

vi.mock('$lib/ipc/index.js', () => ({ client: { invoke: engine.invoke } }));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/profileCard.svelte', () => ({
  profileCard: { open: fixture.openProfile },
}));
vi.mock('$lib/stores/roomInfo.svelte', () => ({
  roomInfo: {
    details: () => fixture.details,
    note: () => '',
    error: () => null,
    saving: () => false,
    load: async () => {},
    saveNote: async () => {},
  },
}));
vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    get rooms() {
      return [fixture.room];
    },
    accounts: [],
    active: null,
    setMuted: fixture.setMuted,
  },
  networkName: () => 'Telegram',
}));
vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: {
    membersOf: () => fixture.members,
    loadMembers: async () => {},
    displayNameOf: () => null,
  },
  memberLabel: (m: { display_name: string | null; user_id: string }) => m.display_name ?? m.user_id,
}));
vi.mock('$lib/stores/roomMedia.svelte', () => ({
  roomMedia: {
    view: (_roomId: string, kind: string) => ({
      items:
        kind === 'Media'
          ? fixture.media
          : kind === 'Files'
            ? fixture.files
            : kind === 'Links'
              ? fixture.links
              : [],
      loading: false,
      done: true,
      error: null,
    }),
    load: fixture.loadMedia,
    loadMore: async () => {},
    refresh: async () => {},
  },
}));
vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    get roomId() {
      return timeline.roomId;
    },
    get items() {
      return timeline.items;
    },
    jumpToEvent: timeline.jump,
  },
}));
vi.mock('$lib/components/timeline/ReplyQuote.svelte', () => ({
  quote: (item: { body?: string | null }) => item.body ?? '',
}));

import { t } from '$lib/i18n';
import { roomSearch } from '$lib/stores/roomSearch.svelte';
import RoomInfoPanel from './RoomInfoPanel.svelte';

const searchHit = {
  event_id: '$1',
  sender: 'u-bob',
  sender_display_name: 'Bob',
  timestamp_millis: 1_700_000_000_000,
  body: 'report ready',
};

interface Rendered {
  target: HTMLElement;
  app: Record<string, unknown>;
}

let mounted: Rendered | null = null;

function renderOnce(props: Record<string, unknown> = {}): Rendered {
  const target = document.createElement('div');
  document.body.append(target);
  const app = mount(RoomInfoPanel as unknown as Component<Record<string, unknown>>, {
    target,
    props: { roomId: 'r1', onclose: () => {}, ...props },
  });
  flushSync();
  mounted = { target, app };
  return mounted;
}

function searchField(target: HTMLElement): HTMLInputElement {
  const input = target.querySelector<HTMLInputElement>('input[type="search"]');
  if (!input) throw new Error('search field missing');
  return input;
}

async function settle() {
  for (let i = 0; i < 5; i++) await Promise.resolve();
}

async function type(target: HTMLElement, value: string) {
  const input = searchField(target);
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
  await vi.advanceTimersByTimeAsync(250);
  await settle();
  flushSync();
}

function tabNames(target: HTMLElement): string[] {
  return [...target.querySelectorAll('[role="tab"]')].map((el) => el.textContent?.trim() ?? '');
}

function section(target: HTMLElement, label: string): HTMLElement | null {
  return target.querySelector<HTMLElement>(`section[aria-label="${label}"]`);
}

describe('RoomInfoPanel search', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    engine.invoke.mockReset();
    fixture.openProfile.mockReset();
    fixture.loadMedia.mockClear();
    fixture.setMuted.mockClear();
    fixture.details = null;
    fixture.room = {
      id: 'r1',
      network: 'telegram',
      account_id: 'a1',
      name: 'Dev Circle',
      kind: 'group',
      is_direct: false,
      muted_until: null,
      tags: [],
      latest_event: null,
    };
    fixture.members = [
      { user_id: 'u-report', display_name: 'Report Bot', role: 'member' },
      { user_id: 'u-bob', display_name: 'Bob', role: 'member' },
    ];
    fixture.media = [];
    fixture.files = [
      {
        event_id: 'f1',
        kind: 'file',
        body: 'report.pdf',
        timestamp_millis: 1,
        size_bytes: 2048,
        mime_type: null,
        source: null,
        urls: [],
      },
    ];
    fixture.links = [
      {
        event_id: 'l1',
        kind: 'link',
        body: 'Alloy report',
        timestamp_millis: 2,
        size_bytes: null,
        mime_type: null,
        source: null,
        urls: ['https://alloy.example/report'],
      },
    ];
    timeline.roomId = 'r1';
    timeline.items = [];
    engine.invoke.mockImplementation(async ({ action }: { action: string }) => {
      if (action === 'SearchRoomMessages') {
        return { type: 'RoomSearchResults', payload: { hits: [searchHit] } };
      }
      if (action === 'GetRoomMedia') {
        return { type: 'RoomMedia', payload: { items: [], next: null } };
      }
      throw new Error(`unexpected engine action ${action}`);
    });
  });

  afterEach(() => {
    if (mounted) unmount(mounted.app);
    mounted = null;
    roomSearch.clear();
    vi.useRealTimers();
  });

  it('shows Details, Members and Shared as the only tabs', () => {
    const { target } = renderOnce();
    expect(tabNames(target)).toEqual([
      t('room-info-panel-details'),
      t('room-info-panel-members-2'),
      t('room-info-panel-shared'),
    ]);
    expect(tabNames(target)).not.toContain(t('common-search'));
  });

  it('keeps the one search field above the tabs on every tab', () => {
    const { target } = renderOnce({ initialTab: 'members' });
    expect(searchField(target)).toBeTruthy();
    for (const tab of [...target.querySelectorAll<HTMLButtonElement>('[role="tab"]')]) {
      tab.click();
      flushSync();
      expect(searchField(target)).toBeTruthy();
      expect(searchField(target).getAttribute('aria-label')).toBe(
        t('room-info-panel-search-this-room')
      );
    }
  });

  it('replaces the tab with people, messages and shared files that match', async () => {
    const { target } = renderOnce();
    await type(target, 'report');

    const people = section(target, t('room-info-panel-search-people'));
    expect(people).not.toBeNull();
    expect(people?.textContent).toContain('Report Bot');
    expect(people?.textContent).not.toContain('Bob');

    const messages = section(target, t('room-info-panel-search-messages'));
    expect(messages?.querySelector('button.hit')?.textContent).toContain('report ready');

    const shared = section(target, t('room-info-panel-search-files-and-links'));
    expect(shared?.textContent).toContain('report.pdf');
    expect(shared?.textContent).toContain('alloy.example');

    // The active tab's own content is replaced while the field has a value.
    expect(section(target, t('room-info-panel-about'))).toBeNull();
  });

  it('announces the number of results', async () => {
    const { target } = renderOnce();
    await type(target, 'report');
    const status = [...target.querySelectorAll('[role="status"]')].map((el) =>
      el.textContent?.trim()
    );
    expect(status).toContain(t('room-info-panel-search-results-count', { count: 4 }));
  });

  it('offers exactly one clear control, and it sits inside the field', async () => {
    const { target } = renderOnce();
    await type(target, 'report');

    const clears = target.querySelectorAll<HTMLButtonElement>(
      `button[title="${t('room-info-panel-search-clear')}"]`
    );
    expect(clears).toHaveLength(1);
    // Inside the field's own row: no second × beside it doing the same job.
    // Both the field and the × sit in the field's own box, so no second control is a sibling of it.
    const box = searchField(target).closest('.search-box');
    expect(box).not.toBeNull();
    expect(clears[0].closest('.search-box')).toBe(box);
    expect(target.querySelectorAll('.search-row > *')).toHaveLength(1);
  });

  it('returns to the tab when the field is cleared', async () => {
    const onsearchclear = vi.fn();
    const { target } = renderOnce({ onsearchclear });
    await type(target, 'report');

    const clear = target.querySelector<HTMLButtonElement>(
      `button[title="${t('room-info-panel-search-clear')}"]`
    );
    expect(clear).not.toBeNull();
    clear?.click();
    flushSync();

    expect(searchField(target).value).toBe('');
    expect(section(target, t('room-info-panel-about'))).not.toBeNull();
    expect(roomSearch.mode).toBe('idle');
    expect(onsearchclear).toHaveBeenCalledTimes(1);
  });

  it('clears the field on Escape and leaves Escape on an empty field to the panel', async () => {
    const onclose = vi.fn();
    const { target } = renderOnce({ onclose });
    await type(target, 'report');

    searchField(target).dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })
    );
    flushSync();
    expect(searchField(target).value).toBe('');
    expect(section(target, t('room-info-panel-about'))).not.toBeNull();
    expect(onclose).not.toHaveBeenCalled();

    searchField(target).dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })
    );
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(1);
  });

  it('focuses the field when the shell asks for it', () => {
    const { target } = renderOnce({ searchFocusRequest: 1 });
    expect(document.activeElement).toBe(searchField(target));
  });

  it('lists a chosen sender’s messages while the field is empty', async () => {
    timeline.items = [
      {
        event_id: '$2',
        sender: 'u-bob',
        sender_display_name: 'Bob',
        timestamp_millis: 2,
        body: 'from bob',
      },
    ];
    const { target } = renderOnce();
    roomSearch.setSender('u-bob');
    flushSync();

    expect(searchField(target).value).toBe('');
    const messages = section(target, t('room-info-panel-search-messages'));
    expect(messages?.querySelector('button.hit')?.textContent).toContain('from bob');
  });

  it('opens the profile card from a people result', async () => {
    const { target } = renderOnce();
    await type(target, 'report');
    const row = section(target, t('room-info-panel-search-people'))?.querySelector('button');
    row?.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }));
    flushSync();
    expect(fixture.openProfile).toHaveBeenCalledWith('u-report', 'r1', { x: 0, y: 0 });
  });

  it('moves focus between result rows with the arrow keys', async () => {
    const { target } = renderOnce();
    await type(target, 'report');

    const people = section(target, t('room-info-panel-search-people'))?.querySelector<HTMLButtonElement>(
      'button.member'
    );
    const message = section(target, t('room-info-panel-search-messages'))?.querySelector<HTMLButtonElement>(
      'button.hit'
    );
    const shared = section(
      target,
      t('room-info-panel-search-files-and-links')
    )?.querySelector<HTMLButtonElement>('button.tile');
    people?.focus();
    people?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    flushSync();
    expect(document.activeElement).toBe(message);
    message?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    flushSync();
    expect(document.activeElement).toBe(shared);
  });
});

describe('RoomInfoPanel Copper Fluent cards & real-use conditions', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );
    engine.invoke.mockReset();
    fixture.openProfile.mockReset();
    fixture.loadMedia.mockClear();
    fixture.setMuted.mockClear();
    fixture.details = null;
    fixture.room = {
      id: 'r1',
      network: 'telegram',
      account_id: 'a1',
      name: 'Dev Circle',
      kind: 'group',
      is_direct: false,
      muted_until: null,
      tags: [],
      latest_event: null,
    };
    fixture.members = [
      { user_id: 'u-1', display_name: 'Alice', role: 'owner' },
      { user_id: 'u-2', display_name: 'Bob', role: 'member' },
    ];
    fixture.media = [];
    fixture.files = [];
    fixture.links = [];
  });

  afterEach(() => {
    if (mounted) unmount(mounted.app);
    mounted = null;
    roomSearch.clear();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it('omits empty coloured media and file cards and keeps direct chats free of members cards', () => {
    fixture.room = { ...fixture.room, is_direct: true, kind: 'direct', name: 'Lena Fischer' };
    const { target } = renderOnce();

    expect(target.querySelector('.card--identity')).not.toBeNull();
    expect(target.querySelector('.card--media')).toBeNull();
    expect(target.querySelector('.card--files')).toBeNull();
    expect(target.querySelector('.card--members')).toBeNull();
    expect(tabNames(target)).toEqual([
      t('room-info-panel-details'),
      t('room-info-panel-shared'),
    ]);
  });

  it('draws the identity avatar as a circle, groups included, like the chat header', () => {
    const { target } = renderOnce();

    expect(target.querySelector('.card--identity .alloy-avatar')?.getAttribute('data-shape')).toBe(
      'circle'
    );
  });

  it('renders a plain card rather than a coloured card when a shared sub-view is empty', () => {
    const { target } = renderOnce({ initialTab: 'media' });
    expect(target.querySelector('.card--media')).toBeNull();
    expect(target.querySelector('.card--plain')).not.toBeNull();
    expect(target.textContent).toContain(t('room-info-panel-no-shared-media-yet'));
  });

  it('paginates a 5,000-member group cleanly and searches all 5,000 members', async () => {
    fixture.members = Array.from({ length: 5000 }, (_, i) => ({
      user_id: `u-${i}`,
      display_name: i === 4999 ? 'Zara Needle' : `Member ${i}`,
      role: i === 0 ? 'owner' : null,
    }));
    fixture.details = {
      room_id: 'r1',
      account_id: 'a1',
      network: 'telegram',
      name: 'Massive Group',
      avatar: null,
      kind: 'group',
      is_direct: false,
      member_count: 5000,
      note: null,
      capabilities: {},
    };

    const { target } = renderOnce();
    // Overview shows preview of 5 members and formatted total count.
    expect(target.querySelectorAll('.card--members .member')).toHaveLength(5);
    expect(target.querySelector('.card--members .card-count')?.textContent?.trim()).toBe(
      (5000).toLocaleString()
    );

    // Members tab bounds DOM to first 100 rows and offers Load more.
    const membersTab = [...target.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(
      (el) => el.textContent?.trim() === t('room-info-panel-members-2')
    );
    membersTab!.click();
    flushSync();
    expect(target.querySelectorAll('.member')).toHaveLength(100);

    const loadMore = [...target.querySelectorAll<HTMLButtonElement>('button')].find(
      (el) => el.textContent?.trim() === t('room-info-panel-load-more')
    );
    expect(loadMore).toBeTruthy();
    loadMore!.click();
    flushSync();
    expect(target.querySelectorAll('.member')).toHaveLength(200);

    // Searching still finds member #4999.
    engine.invoke.mockResolvedValue({ type: 'RoomSearchResults', payload: { hits: [] } });
    await type(target, 'Zara Needle');
    expect(section(target, t('room-info-panel-search-people'))?.textContent).toContain(
      'Zara Needle'
    );
  });

  it('handles 300-character unspaced and RTL room and member names with dir="auto"', () => {
    const longName = 'A'.repeat(300);
    const rtlName = 'مجموعة العمل الهندسي للتطوير السريع للمحادثات الفورية';
    fixture.room = { ...fixture.room, name: `${longName} ${rtlName}` };
    fixture.members = [{ user_id: 'u-rtl', display_name: rtlName, role: 'admin' }];

    const { target } = renderOnce();
    const heading = target.querySelector<HTMLElement>('.identity-name');
    expect(heading?.getAttribute('dir')).toBe('auto');
    expect(heading?.textContent).toContain(longName);
    expect(heading?.textContent).toContain(rtlName);

    const memberName = target.querySelector<HTMLElement>('.member-name');
    expect(memberName?.getAttribute('dir')).toBe('auto');
    expect(memberName?.textContent?.trim()).toBe(rtlName);
  });

  it('falls back to a kind icon when a media thumbnail fails to fetch or fails to decode', async () => {
    fixture.media = [
      {
        event_id: 'm-ipc-fail',
        kind: 'image',
        body: 'broken-ipc.jpg',
        timestamp_millis: 1000,
        size_bytes: 1024,
        mime_type: 'image/jpeg',
        source: { media_id: 'bad-1' },
        urls: [],
      },
      {
        event_id: 'm-img-fail',
        kind: 'image',
        body: 'corrupt-img.jpg',
        timestamp_millis: 2000,
        size_bytes: 2048,
        mime_type: 'image/jpeg',
        source: { media_id: 'bad-2' },
        urls: [],
      },
    ];
    engine.invoke.mockImplementation(async ({ params }: { params?: { source?: { media_id: string } } }) => {
      if (params?.source?.media_id === 'bad-1') throw new Error('network dropped');
      return { type: 'Media', payload: { path: 'data:image/jpeg;base64,corrupt' } };
    });

    const { target } = renderOnce();
    await settle();
    flushSync();

    // Sky card renders because media items exist.
    expect(target.querySelector('.card--media')).not.toBeNull();
    // IPC-failed tile shows icon placeholder, not <img>.
    const tiles = [...target.querySelectorAll<HTMLButtonElement>('.card--media .tile')];
    expect(tiles).toHaveLength(2);
    expect(tiles[0].querySelector('img')).toBeNull();
    expect(tiles[0].querySelector('.tile-icon')).not.toBeNull();

    // Second tile got a URL; dispatching error replaces broken <img> with .tile-icon.
    const img = tiles[1].querySelector<HTMLImageElement>('img');
    expect(img).not.toBeNull();
    img!.dispatchEvent(new Event('error'));
    flushSync();
    expect(tiles[1].querySelector('img')).toBeNull();
    expect(tiles[1].querySelector('.tile-icon')).not.toBeNull();
  });

  it('keeps a pastel tinted hover on tiles instead of a neutral grey wash', () => {
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/RoomInfoPanel.svelte'),
      'utf8'
    );

    // `.card--media .tile` (tint) and `.tile:hover` (grey) are both (0,2,0), so declaration order
    // decides: the pastel cards need their own hover rule, after the generic one, or a grey box
    // flashes on the sky and coral cards in every theme.
    const grey = source.indexOf('.tile:hover {\n      background: var(--alloy-color-surface-hover);');
    expect(grey, 'generic tile hover').toBeGreaterThanOrEqual(0);
    const sky = source.indexOf(
      '.card--media .tile:hover {\n      background: color-mix(in srgb, var(--alloy-tint-sky-text) 6%, var(--alloy-tint-sky-control));'
    );
    const coral = source.indexOf(
      '.card--files .tile:hover {\n      background: color-mix(in srgb, var(--alloy-tint-coral-text) 6%, var(--alloy-tint-coral-control));'
    );
    expect(sky, 'sky tile hover').toBeGreaterThan(grey);
    expect(coral, 'coral tile hover').toBeGreaterThan(grey);
    // Pressing a tile has to keep the same tint as hovering it, for the same reason.
    expect(source).toMatch(
      /\.card--media \.tile:active \{\s*background: color-mix\(in srgb, var\(--alloy-tint-sky-text\) 6%, var\(--alloy-tint-sky-control\)\);/
    );
    expect(source).toMatch(
      /\.card--files \.tile:active \{\s*background: color-mix\(in srgb, var\(--alloy-tint-coral-text\) 6%, var\(--alloy-tint-coral-control\)\);/
    );
    const greyActive = source.indexOf('.file-row:active {\n    background: var(--alloy-color-surface-hover);');
    expect(source.indexOf('.card--media .tile:active {')).toBeGreaterThan(greyActive);
    expect(source.indexOf('.card--files .tile:active {')).toBeGreaterThan(greyActive);
  });

  it('keeps the panel canvas and padding on phones only, not desktop touchscreens', () => {
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/RoomInfoPanel.svelte'),
      'utf8'
    );
    // A desktop touchscreen (>= 900px) is still a side column: it must not gain the phone's canvas
    // background and double gutter on top of the shell grid.
    expect(source).not.toMatch(
      /@media \(max-width: 899px\), \(pointer: coarse\) \{\s*\.panel \{\s*background: var\(--alloy-shell-canvas\);/
    );
    expect(source).toMatch(
      /@media \(max-width: 899px\) \{\s*\.panel \{\s*background: var\(--alloy-shell-canvas\);\s*padding: var\(--alloy-shell-gap\);/
    );
  });

  it('toggles notifications mute from the identity card switch', () => {
    const { target } = renderOnce();
    const sw = target.querySelector<HTMLButtonElement>('.card--identity [role="switch"]');
    expect(sw).not.toBeNull();
    expect(sw?.getAttribute('aria-checked')).toBe('false');
    sw!.click();
    flushSync();
    expect(fixture.setMuted).toHaveBeenCalledTimes(1);
    expect(fixture.setMuted.mock.calls[0][0]).toBe('r1');
    expect(fixture.setMuted.mock.calls[0][1]).toBeGreaterThan(0);
  });
});
