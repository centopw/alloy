import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { Component } from 'svelte';

const fixture = vi.hoisted(() => ({
  members: [
    { user_id: 'u-report', display_name: 'Report Bot', role: 'member' },
    { user_id: 'u-bob', display_name: 'Bob', role: 'member' },
  ],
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
  ],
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
  ],
  openProfile: vi.fn(),
  loadMedia: vi.fn(async () => {}),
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
    rooms: [{ id: 'r1', network: 'telegram', account_id: 'a1', latest_event: null }],
    accounts: [],
    active: null,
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
      items: kind === 'Files' ? fixture.files : kind === 'Links' ? fixture.links : [],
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
