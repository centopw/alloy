import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { RoomSummary } from '$lib/generated';

/**
 * The room list's top chrome, mounted against the real stores: quiet top bar with the overflow
 * menu, and the search row carrying the Alloy icon mark, search field and unified
 * filter/network/sort menu. Only IPC-backed stores and DOM plumbing are stubbed, so a click here
 * writes the same store field the app writes.
 */

// RoomSwipe measures its row; jsdom has no ResizeObserver and nothing here asserts on the swipe.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

const mocks = vi.hoisted(() => ({
  openAddAccount: vi.fn(),
  onsettings: vi.fn(),
  onselect: vi.fn(),
  onexpand: vi.fn(),
  onsearch: vi.fn(),
  contextMenus: new WeakMap<HTMLElement, () => unknown[]>(),
  resolveAvatar: vi.fn(async (src?: { media_id: string } | null) => (src ? `asset://${src.media_id}` : null)),
  tagDefs: [] as Array<{ id: string; name: string; colour: 'grey' | 'blue' | 'green'; order: number }>,
}));

vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/session.svelte', () => ({ session: { openAddAccount: mocks.openAddAccount } }));
vi.mock('$lib/stores/refresh.svelte', () => ({ refreshStore: { busy: false, error: null, run: vi.fn() } }));
vi.mock('$lib/stores/connectivity.svelte', () => ({ connectivity: { offline: false } }));
vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: { roomSort: 'activity', roomListPreviews: true, set: vi.fn() },
}));
vi.mock('$lib/stores/drafts.svelte', () => ({ draftsStore: { previewOf: () => null, loadAll: vi.fn() } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: mocks.resolveAvatar }));
vi.mock('$lib/stores/updates.svelte', () => ({ updatesStore: { pending: null, busy: false } }));
vi.mock('$lib/stores/globalSearch.svelte', () => ({
  globalSearch: { hits: [], error: null, loading: false, schedule: vi.fn(), open: vi.fn() },
  isSearchable: () => false,
}));
vi.mock('$lib/stores/tags.js', () => ({
  displayTags: () => mocks.tagDefs,
  TAG_COLOUR_VARS: { grey: '#888', blue: '#3b82f6', green: '#10b981' },
  TAG_COLOURS: ['grey', 'blue', 'green'],
}));
vi.mock('$lib/stores/tags.svelte', () => ({
  tags: {
    get defs() {
      return mocks.tagDefs;
    },
    error: null,
  },
}));

vi.mock('$lib/platform/contextmenu', () => ({
  contextmenu: (node: HTMLElement, getter: () => unknown[]) => {
    mocks.contextMenus.set(node, getter);
    return {
      update(next: () => unknown[]) {
        mocks.contextMenus.set(node, next);
      },
      destroy() {
        mocks.contextMenus.delete(node);
      },
    };
  },
}));
vi.mock('$lib/platform/pullToRefresh', () => ({ pullToRefresh: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/swipe', () => ({ swipe: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/shortcuts', () => ({ shortcutLabel: (key: string) => key }));
vi.mock('$lib/platform/shellFocus', () => ({ roomRowSelector: (id: string) => `[data-room-id="${id}"]` }));

// The chat menus pull in the clipboard and the background picker; only the menu this component
// builds matters here, and it lands in the real context-menu store. Imported inside the factory
// because `vi.mock` hoists above this file's static imports (still in the TDZ when it runs).
vi.mock('./roomMenus', async () => {
  const { contextMenu } = await import('$lib/stores/contextmenu.svelte');
  return {
    backgroundItems: () => [],
    copyItems: () => [],
    notifyItems: () => [],
    openMenuFrom: (_from: EventTarget | null, items: never[]) => contextMenu.open(items, { x: 0, y: 0 }),
  };
});

import { setLocale } from '$lib/i18n';
import { accessibleName, tooltipText } from '$lib/platform/tooltip';
import { contextMenu, type MenuAction, type MenuItem } from '$lib/stores/contextmenu.svelte';
import { prefs } from '$lib/stores/prefs.svelte';
import { refreshStore } from '$lib/stores/refresh.svelte';
import { roomsStore } from '$lib/stores/rooms.svelte';
import { viewport } from '$lib/stores/viewport.svelte';
import Sidebar from './Sidebar.svelte';

const ROOM = {
  id: 'r-unread',
  account_id: 'a1',
  network: 'telegram',
  name: 'Dev circle',
  unread_notifications: { highlight_count: 0, notification_count: 3 },
  archived: false,
  marked_unread: false,
  muted_until: null,
  pinned: false,
  parent_id: null,
  stickers_as_photos: false,
  latest_event: null,
  tags: [],
} as unknown as RoomSummary;

const menuRows = (items: MenuItem[]): MenuAction[] =>
  items.filter((item): item is MenuAction => item.separator !== true);

function render(extraProps: { compact?: boolean; onselect?: (roomId: string) => void; onexpand?: () => void; onsearch?: () => void } = {}) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(Sidebar, {
    target,
    props: {
      onsettings: mocks.onsettings,
      onselect: mocks.onselect,
      onexpand: mocks.onexpand,
      onsearch: mocks.onsearch,
      ...extraProps,
    },
  });
  flushSync();
  return { target, component };
}

function press(root: ParentNode, selector: string, index = 0): void {
  root.querySelectorAll<HTMLButtonElement>(selector)[index]?.click();
  flushSync();
}

function dispose(component: Record<string, unknown>, target: HTMLElement): void {
  unmount(component);
  target.remove();
}

beforeEach(() => {
  vi.clearAllMocks();
  contextMenu.close();
  mocks.tagDefs = [];
  (prefs as { roomSort: string }).roomSort = 'activity';
  roomsStore.rooms = [ROOM];
  roomsStore.accounts = [];
  roomsStore.activeRoomId = null;
  roomsStore.filter = 'all';
  roomsStore.networkFilter = null;
  roomsStore.accountFilter = null;
  roomsStore.query = '';
  (viewport as { isPhone: boolean }).isPhone = false;
  (refreshStore as { busy: boolean }).busy = false;
});

/** The name a browser computes from content: text outside aria-hidden subtrees, collapsed. */
function visibleName(el: HTMLElement): string {
  const parts: string[] = [];
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      parts.push(node.textContent ?? '');
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const element = node as Element;
    if (element.getAttribute('aria-hidden') === 'true') return;
    for (const child of element.childNodes) walk(child);
  };
  for (const child of el.childNodes) walk(child);
  return parts.join(' ').replace(/\s+/g, ' ').trim();
}

/** The filter/sort menu lives in the pane's overflow menu now that the rail owns the filters. */
function openOptions(target: HTMLElement): MenuAction[] {
  press(target, '.head .pane-more');
  const submenu = menuRows(contextMenu.items).find((item) => item.id === 'options')?.submenu;
  const items = (typeof submenu?.items === 'function' ? submenu.items() : submenu?.items) ?? [];
  return menuRows(items as MenuItem[]);
}

describe('sidebar top rows', () => {
  it('names the view, counts its chats and keeps the search row free of the old strip', () => {
    const { target, component } = render();
    expect(target.querySelectorAll('.head .network')).toHaveLength(0);
    expect(target.querySelector('.head .pane-more')).not.toBeNull();

    // BUILD.md (Copper Fluent) replaces the quiet bar with a big heading and a count.
    const heading = target.querySelector<HTMLElement>('.head .view-title')!;
    expect(heading.textContent?.trim()).toBe('Chats');
    expect(heading.tagName).toBe('H1');
    expect(target.querySelector('.head .chat-count')?.textContent?.trim()).toBe('1 chat');
    expect(target.querySelector('.head .sort-open')?.getAttribute('aria-label')).toBe('Sort chats');

    // The rail carries the Alloy mark; the list card has one search field and no filter glyph.
    const searchRow = target.querySelector<HTMLElement>('.search-row')!;
    expect(searchRow).not.toBeNull();
    expect([...searchRow.children].map((el) => el.classList[0])).toEqual(['search']);
    expect(target.querySelector('.brand-mark')).toBeNull();
    expect(target.querySelector('.filter-open')).toBeNull();
    expect(target.querySelector('.filter-context')).toBeNull();
    expect(target.querySelector('.tag-filter')).toBeNull();
    dispose(component, target);
  });

  it('puts the network filter inside the options menu and shows the choice as a removable chip', () => {
    const { target, component } = render();
    roomsStore.accountFilter = 'account-9';

    const networkItems = openOptions(target).filter((item) => item.id.startsWith('network-'));
    expect(networkItems.map((item) => item.id)).toEqual(['network-all', 'network-telegram', 'network-messenger']);
    expect(networkItems.map((item) => item.label)).toEqual(['All networks', 'Telegram', 'Messenger']);

    networkItems.find((item) => item.id === 'network-telegram')?.onselect?.();
    flushSync();

    expect(roomsStore.networkFilter).toBe('telegram');
    expect(roomsStore.accountFilter).toBeNull();

    const chip = target.querySelector<HTMLButtonElement>('.filter-chips .filter-chip')!;
    expect(chip.querySelector('.chip-label')?.textContent?.trim()).toBe('Telegram');
    // The visible name stays the accessible name; the hover text names the action.
    expect(chip.getAttribute('data-tooltip')).toBe('Remove filter Telegram');
    expect(accessibleName(chip)).toContain('Telegram');

    // Reopening the menu shows Telegram checked in the network group.
    const reopened = openOptions(target).filter((item) => item.id.startsWith('network-'));
    expect(reopened.map((item) => item.selected)).toEqual([false, true, false]);

    // The view lives in the rail, so clearing the chip leaves the view and the list untouched.
    roomsStore.filter = 'unread';
    flushSync();
    expect(target.querySelectorAll('.filter-chips .filter-chip')).toHaveLength(1);
    chip.click();
    flushSync();
    expect(roomsStore.networkFilter).toBeNull();
    expect(roomsStore.accountFilter).toBeNull();
    expect(roomsStore.filter).toBe('unread');
    dispose(component, target);
  });

  it('paints the short placeholder under the full accessible name', () => {
    const { target, component } = render();
    const input = target.querySelector('.search input');
    expect(input?.getAttribute('placeholder')).toBe('Search');
    expect(input?.getAttribute('aria-label')).toBe('Search rooms and messages');
    expect(target.querySelectorAll('.head .sort-open')).toHaveLength(1);
    dispose(component, target);
  });

  it('relabels the options menu network group and sort menu on a live locale switch', async () => {
    const { target, component } = render();
    try {
      await setLocale('vi');
      flushSync();
      expect(target.querySelector('.search input')?.getAttribute('placeholder')).toBe('Tìm kiếm');
      const items = openOptions(target);
      const networkItems = items.filter((item) => item.id.startsWith('network-'));
      expect(networkItems.map((item) => item.label)).toEqual(['Tất cả mạng', 'Telegram', 'Messenger']);
      const submenu = items.find((item) => item.id === 'sort')?.submenu;
      const sortItems = (typeof submenu?.items === 'function' ? submenu.items() : submenu?.items) ?? [];
      expect(menuRows(sortItems).map((item) => item.label)).toContain('Theo nhãn');
    } finally {
      await setLocale('en');
      flushSync();
      dispose(component, target);
    }
  });

  it('names the active filter on a chip and clears it in one press', () => {
    roomsStore.networkFilter = 'telegram';
    const { target, component } = render();
    const chip = target.querySelector<HTMLButtonElement>('.filter-chip')!;
    expect(chip.querySelector('.chip-label')?.textContent?.trim()).toBe('Telegram');
    chip.click();
    flushSync();
    expect(roomsStore.networkFilter).toBeNull();
    expect(target.querySelector('.filter-chip')).toBeNull();
    dispose(component, target);
  });

  it('tells a screen reader the chip removes its own filter, not every filter at once', () => {
    roomsStore.filter = 'unread';
    roomsStore.networkFilter = 'telegram';
    roomsStore.accounts = [
      { id: 'a1', network: 'telegram', display_name: 'Mara' },
    ] as unknown as typeof roomsStore.accounts;
    const { target, component } = render();

    const chips = [...target.querySelectorAll<HTMLButtonElement>('.filter-chips .filter-chip')];
    expect(chips.map((c) => c.querySelector('.chip-label')?.textContent?.trim())).toEqual([
      'Telegram',
    ]);
    for (const chip of chips) {
      // "Clear filters" (plural) promised more than the one press does; the X removes this chip.
      expect(visibleName(chip)).toBe('Telegram Remove');
      expect(visibleName(chip)).not.toContain('Clear filters');
    }
    // The empty view still offers the one control that does clear everything.
    roomsStore.networkFilter = null;
    roomsStore.accountFilter = 'a1';
    flushSync();
    expect(target.querySelector('.filter-chips .filter-chip .chip-label')?.textContent?.trim()).toBe('Mara');
    roomsStore.filter = 'all';
    roomsStore.query = 'nothing-matches-this';
    flushSync();
    expect(target.querySelector('.filter-empty button')?.textContent).toContain('Clear filters');
    dispose(component, target);
  });

  it('offers Clear filters when the view and filters match nothing', () => {
    roomsStore.filter = 'archive';
    roomsStore.networkFilter = 'telegram';
    const { target, component } = render();
    const empty = target.querySelector<HTMLElement>('.filter-empty')!;
    expect(empty.querySelector('.empty')?.textContent?.trim()).toBe('No chats match these filters');
    empty.querySelector('button')!.click();
    flushSync();
    expect(roomsStore.filter).toBe('all');
    expect(roomsStore.networkFilter).toBeNull();
    dispose(component, target);
  });

  it('keeps the unread count on the filter row it belongs to', () => {
    const { target, component } = render();
    const items = openOptions(target);
    expect(items.find((item) => item.id === 'filter-unread')?.label).toBe('Unread (1)');
    dispose(component, target);
  });

  it('moves refresh, add account and settings into the one overflow menu', () => {
    const { target, component } = render();
    press(target, '.head .pane-more');
    expect(menuRows(contextMenu.items).map((item) => item.id)).toEqual([
      'refresh',
      'options',
      'add-account',
      'settings',
    ]);
    const [, , addAccount, settings] = menuRows(contextMenu.items);
    expect(menuRows(contextMenu.items)[0].label).toBe('Refresh (R)');
    addAccount.onselect?.();
    settings.onselect?.();
    expect(mocks.openAddAccount).toHaveBeenCalledOnce();
    expect(mocks.onsettings).toHaveBeenCalledOnce();
    dispose(component, target);
  });

  it('disables refresh while a refresh runs', () => {
    (refreshStore as { busy: boolean }).busy = true;
    const { target, component } = render();
    press(target, '.head .pane-more');
    expect(menuRows(contextMenu.items)[0].disabled).toBe(true);
    dispose(component, target);
  });

  it('paints the phone heading and the view segments the rail cannot offer', () => {
    (viewport as { isPhone: boolean }).isPhone = true;
    const { target, component } = render();
    const heading = target.querySelector('h1');
    expect(heading?.textContent?.trim()).toBe('Chats');
    expect(heading?.classList.contains('visually-hidden')).toBe(false);
    const segments = [...target.querySelectorAll<HTMLButtonElement>('.view-segments .segment')];
    expect(segments.map((b) => b.textContent?.trim())).toEqual([
      'All',
      'Unread',
      'Direct',
      'Groups',
      'Archive',
    ]);
    expect(segments[0].getAttribute('aria-current')).toBe('page');
    dispose(component, target);
  });

  it('offers networks, tags and Group on one phone chip row and skips the duplicate filter row', () => {
    (viewport as { isPhone: boolean }).isPhone = true;
    roomsStore.accounts = [
      { id: 'a1', network: 'telegram', display_name: 'TG' },
      { id: 'a2', network: 'messenger', display_name: 'FB' },
    ] as unknown as typeof roomsStore.accounts;
    mocks.tagDefs = [
      { id: 'work', name: 'Work', colour: 'blue', order: 0 },
      { id: 'family', name: 'Family', colour: 'green', order: 1 },
    ];
    roomsStore.rooms = [{ ...ROOM, tags: ['work'] }];
    const { target, component } = render();

    // Two filter rows above the list, not three: the view segments and one merged chip strip.
    expect(target.querySelectorAll('.view-segments')).toHaveLength(1);
    expect(target.querySelectorAll('.tag-filter')).toHaveLength(1);
    expect(target.querySelectorAll('.filter-chips')).toHaveLength(0);

    const strip = target.querySelector<HTMLElement>('.tag-filter')!;
    expect(strip.getAttribute('role')).toBe('toolbar');
    expect(strip.getAttribute('aria-label')).toBe('Networks and tags');
    // The glyph is decoration behind the chip's own label; read the visible label here.
    expect(
      [...strip.querySelectorAll('button')].map((b) =>
        (b.querySelector('.chip-label')?.textContent ?? b.textContent)?.replace(/\s+/g, ' ').trim()
      )
    ).toEqual(['Telegram', 'Messenger', 'Work 1', 'Family 0', 'Group']);

    // The strip's own chip carries the pressed state, so no removable network chip repeats it.
    press(strip, '.filter-chip', 0);
    expect(roomsStore.networkFilter).toBe('telegram');
    expect(target.querySelectorAll('.filter-chips')).toHaveLength(0);
    expect(target.querySelector('.tag-filter .filter-chip')?.getAttribute('aria-pressed')).toBe(
      'true'
    );

    // An account filter has no chip in the strip, so the removable row still names and clears it.
    roomsStore.networkFilter = null;
    roomsStore.accountFilter = 'a2';
    flushSync();
    const accountRow = target.querySelector<HTMLElement>('.filter-chips');
    expect(accountRow?.textContent).toContain('FB');
    dispose(component, target);
  });

  it('names a phone network chip once, not once from the glyph and once from the label', () => {
    (viewport as { isPhone: boolean }).isPhone = true;
    roomsStore.accounts = [
      { id: 'a1', network: 'telegram', display_name: 'TG' },
      { id: 'a2', network: 'messenger', display_name: 'FB' },
    ] as unknown as typeof roomsStore.accounts;
    const { target, component } = render();

    const chips = [...target.querySelectorAll<HTMLButtonElement>('.tag-filter .filter-chip')];
    expect(chips.map((c) => c.querySelector('.chip-label')?.textContent?.trim())).toEqual([
      'Telegram',
      'Messenger',
    ]);
    // The glyph carries its own role=img name, so it must be hidden or every chip announces twice.
    for (const chip of chips) {
      expect(chip.querySelector('svg[role="img"]')?.closest('[aria-hidden="true"]')).not.toBeNull();
      expect(visibleName(chip)).toBe(chip.querySelector('.chip-label')?.textContent?.trim());
    }
    dispose(component, target);
  });
});

describe('sidebar room row clock', () => {
  const AT = 1_700_000_000_000;

  it('dates a row from the network clock when this device has no history for the chat', () => {
    roomsStore.rooms = [{ ...ROOM, latest_event: null, last_activity_millis: AT }];
    const { target, component } = render();
    const time = target.querySelector('.row .time');
    expect(time?.getAttribute('datetime')).toBe(new Date(AT).toISOString());
    expect(time?.textContent?.trim()).not.toBe('');
    dispose(component, target);
  });

  it('leaves the time off a row the network gives no clock for', () => {
    const { target, component } = render();
    expect(target.querySelector('.row .time')).toBeNull();
    dispose(component, target);
  });
});

describe('sidebar virtualization and pre-indexed lookups', () => {
  function makeSyntheticRooms(count: number): RoomSummary[] {
    return Array.from({ length: count }, (_, i) => ({
      ...ROOM,
      id: `room-${i}`,
      name: `Chat ${i}`,
      avatar: { media_id: `avatar-${i}`, url: null },
      is_direct: true,
      is_forum: false,
      parent_id: null,
      last_activity_millis: 1_700_000_000_000 - i * 1000,
      latest_event: { body: `Hello ${i}`, timestamp_millis: 1_700_000_000_000 - i * 1000 },
      unread_notifications: { highlight_count: 0, notification_count: i % 3 },
      tags: i < 250 ? ['work'] : ['family'],
    })) as unknown as RoomSummary[];
  }

  it('virtualizes a 500-room list and bounds initial resolveAvatar calls to mounted rows', () => {
    mocks.tagDefs = [
      { id: 'work', name: 'Work', colour: 'blue', order: 0 },
      { id: 'family', name: 'Family', colour: 'green', order: 1 },
    ];
    roomsStore.rooms = makeSyntheticRooms(500);
    // Tag chips live on the phone list now (the rail owns tags on desktop), so read them there.
    (viewport as { isPhone: boolean }).isPhone = true;
    const { target, component } = render();

    const mountedRows = target.querySelectorAll('button.row');
    expect(mountedRows.length).toBeGreaterThan(0);
    expect(mountedRows.length).toBeLessThan(50);

    // Avatar lookups only fire for mounted rows, not for all 500 rooms. The list can remeasure a
    // row once at the new density height before its first lookup settles, so allow the second pass.
    expect(mocks.resolveAvatar.mock.calls.length).toBeGreaterThanOrEqual(mountedRows.length);
    expect(mocks.resolveAvatar.mock.calls.length).toBeLessThanOrEqual(mountedRows.length * 2);

    // Pre-computed tag chip counts reflect all 500 rooms in one pass.
    const chips = [...target.querySelectorAll('.tag-filter button')].map((b) => b.textContent?.replace(/\s+/g, ' ').trim());
    expect(chips[0]).toContain('Work');
    expect(chips[0]).toContain('250');
    expect(chips[1]).toContain('Family');
    expect(chips[1]).toContain('250');

    dispose(component, target);
  });

  it('renders flattened tag headers with counts and room rows in tag-grouped mode', () => {
    mocks.tagDefs = [
      { id: 'work', name: 'Work', colour: 'blue', order: 0 },
      { id: 'family', name: 'Family', colour: 'green', order: 1 },
    ];
    (prefs as { roomSort: string }).roomSort = 'tag';
    roomsStore.rooms = [
      { ...ROOM, id: 'r1', name: 'Standup', tags: ['work'], last_activity_millis: 300 },
      { ...ROOM, id: 'r2', name: 'Design', tags: ['work'], last_activity_millis: 200 },
      { ...ROOM, id: 'r3', name: 'Dinner', tags: ['family'], last_activity_millis: 100 },
    ] as unknown as RoomSummary[];

    const { target, component } = render();
    const headers = [...target.querySelectorAll('.vlist-header h4')].map((h) => ({
      name: h.querySelector('span:first-child')?.textContent?.trim(),
      count: h.querySelector('.section-count')?.textContent?.trim(),
    }));
    expect(headers).toEqual([
      { name: 'Work', count: '2' },
      { name: 'Family', count: '1' },
    ]);
    expect(target.querySelectorAll('button.row')).toHaveLength(3);
    dispose(component, target);
  });

  it('aggregates forum unread counts and latest non-archived topic preview from the pre-indexed map', () => {
    roomsStore.rooms = [
      {
        ...ROOM,
        id: 'forum-1',
        name: 'Engineering',
        is_forum: true,
        unread_notifications: { highlight_count: 0, notification_count: 1 },
        latest_event: null,
        last_activity_millis: 1000,
      },
      {
        ...ROOM,
        id: 'topic-active',
        name: 'General',
        parent_id: 'forum-1',
        unread_notifications: { highlight_count: 0, notification_count: 4 },
        latest_event: { body: 'Latest active topic message', timestamp_millis: 500 },
        last_activity_millis: 500,
      },
      {
        ...ROOM,
        id: 'topic-archived',
        name: 'Old',
        parent_id: 'forum-1',
        archived: true,
        unread_notifications: { highlight_count: 0, notification_count: 9 },
        latest_event: { body: 'Archived topic message', timestamp_millis: 999 },
        last_activity_millis: 999,
      },
    ] as unknown as RoomSummary[];

    const { target, component } = render();
    const forumRow = target.querySelector<HTMLElement>('button.row[data-room-id="forum-1"]');
    expect(forumRow).not.toBeNull();
    expect(forumRow?.querySelector('.preview')?.textContent?.trim()).toBe('Latest active topic message');
    expect(forumRow?.querySelector('.mark')?.textContent?.trim()).toBe('5');
    dispose(component, target);
  });

  it('moves keyboard focus across rows with ArrowDown and ArrowUp', () => {
    roomsStore.rooms = [
      { ...ROOM, id: 'r1', name: 'First', last_activity_millis: 300 },
      { ...ROOM, id: 'r2', name: 'Second', last_activity_millis: 200 },
      { ...ROOM, id: 'r3', name: 'Third', last_activity_millis: 100 },
    ] as unknown as RoomSummary[];

    const { target, component } = render();
    const first = target.querySelector<HTMLButtonElement>('button.row[data-room-id="r1"]')!;
    const second = target.querySelector<HTMLButtonElement>('button.row[data-room-id="r2"]')!;
    first.focus();
    first.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
    expect(document.activeElement).toBe(second);

    second.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }));
    expect(document.activeElement).toBe(first);
    dispose(component, target);
  });
});

describe('pinned chats visual distinction', () => {
  it('shows a muted pin glyph under the time when a pinned chat has no unread badge and names it as pinned', () => {
    roomsStore.rooms = [
      {
        ...ROOM,
        id: 'p1',
        name: 'Pinned quiet',
        pinned: true,
        pin_order: 0,
        unread_notifications: { highlight_count: 0, notification_count: 0 },
        last_activity_millis: 1_700_000_000_000,
        tags: ['work'],
      },
      {
        ...ROOM,
        id: 'u1',
        name: 'Regular chat',
        pinned: false,
        unread_notifications: { highlight_count: 0, notification_count: 0 },
        last_activity_millis: 1_700_000_000_000,
      },
    ] as unknown as RoomSummary[];

    const { target, component } = render();
    const pinnedRow = target.querySelector<HTMLButtonElement>('button.row[data-room-id="p1"]')!;
    const regularRow = target.querySelector<HTMLButtonElement>('button.row[data-room-id="u1"]')!;

    expect(pinnedRow.querySelector('.mark .pin-mark')).not.toBeNull();
    expect(pinnedRow.querySelector('.mark .alloy-badge')).toBeNull();
    expect(pinnedRow.textContent).toContain('Pinned');

    expect(regularRow.querySelector('.mark .pin-mark')).toBeNull();
    expect(regularRow.textContent).not.toContain('Pinned');
    dispose(component, target);
  });

  it('gives the unread badge priority over the pin glyph while keeping pinned in the accessible name', () => {
    roomsStore.rooms = [
      {
        ...ROOM,
        id: 'p-unread',
        name: 'Pinned unread',
        pinned: true,
        pin_order: 0,
        unread_notifications: { highlight_count: 0, notification_count: 4 },
      },
      {
        ...ROOM,
        id: 'p-marked',
        name: 'Pinned marked',
        pinned: true,
        pin_order: 1,
        marked_unread: true,
        unread_notifications: { highlight_count: 0, notification_count: 0 },
      },
    ] as unknown as RoomSummary[];

    const { target, component } = render();
    const unreadRow = target.querySelector<HTMLButtonElement>('button.row[data-room-id="p-unread"]')!;
    expect(unreadRow.querySelector('.mark .alloy-badge')?.textContent?.trim()).toBe('4');
    expect(unreadRow.querySelector('.mark .pin-mark')).toBeNull();
    expect(unreadRow.textContent).toContain('Pinned');

    const markedRow = target.querySelector<HTMLButtonElement>('button.row[data-room-id="p-marked"]')!;
    expect(markedRow.querySelector('.mark .dot.accent')).not.toBeNull();
    expect(markedRow.querySelector('.mark .pin-mark')).toBeNull();
    expect(markedRow.textContent).toContain('Pinned');
    dispose(component, target);
  });

  it('renders a hairline divider between pinned and unpinned chats, except in archive or single-section lists', () => {
    roomsStore.rooms = [
      { ...ROOM, id: 'p1', name: 'Pinned 1', pinned: true, pin_order: 0, last_activity_millis: 100 },
      { ...ROOM, id: 'u1', name: 'Regular 1', pinned: false, last_activity_millis: 200 },
    ] as unknown as RoomSummary[];

    const { target, component } = render();
    expect(target.querySelectorAll('.pin-divider')).toHaveLength(1);
    const items = [...target.querySelectorAll('.vlist-row button.row, .pin-divider')];
    expect(items.map((el) => el.getAttribute('data-room-id') ?? 'divider')).toEqual(['p1', 'divider', 'u1']);
    dispose(component, target);

    // No divider when all chats are pinned.
    roomsStore.rooms = [{ ...ROOM, id: 'p1', name: 'Only pinned', pinned: true, pin_order: 0 }] as unknown as RoomSummary[];
    const allPinned = render();
    expect(allPinned.target.querySelectorAll('.pin-divider')).toHaveLength(0);
    dispose(allPinned.component, allPinned.target);

    // No divider in the archive filter, which has no pinned block.
    roomsStore.rooms = [
      { ...ROOM, id: 'a1', name: 'Archived pinned', pinned: true, archived: true, last_activity_millis: 200 },
      { ...ROOM, id: 'a2', name: 'Archived normal', pinned: false, archived: true, last_activity_millis: 100 },
    ] as unknown as RoomSummary[];
    roomsStore.filter = 'archive';
    const archived = render();
    expect(archived.target.querySelectorAll('.pin-divider')).toHaveLength(0);
    expect(archived.target.querySelector('.pin-mark')).toBeNull();
    dispose(archived.component, archived.target);
  });
});

describe('sidebar compact avatar rail', () => {
  it('renders avatars, network badges, unread badges, active highlight and pin divider for the same rows', () => {
    mocks.tagDefs = [{ id: 'work', name: 'Work', colour: 'blue', order: 0 }];
    roomsStore.accounts = [
      { id: 'a1', network: 'telegram', display_name: 'TG' },
      { id: 'a2', network: 'messenger', display_name: 'FB' },
    ] as unknown as typeof roomsStore.accounts;
    roomsStore.rooms = [
      {
        ...ROOM,
        id: 'p1',
        account_id: 'a1',
        network: 'telegram',
        name: 'Dev Circle',
        pinned: true,
        pin_order: 0,
        unread_notifications: { highlight_count: 0, notification_count: 0 },
        last_activity_millis: 100,
      },
      {
        ...ROOM,
        id: 'u1',
        account_id: 'a2',
        network: 'messenger',
        name: 'Lena Fischer',
        pinned: false,
        unread_notifications: { highlight_count: 1, notification_count: 5 },
        last_activity_millis: 200,
      },
      {
        ...ROOM,
        id: 'u2',
        account_id: 'a2',
        network: 'messenger',
        name: 'Flat 4B',
        pinned: false,
        marked_unread: true,
        unread_notifications: { highlight_count: 0, notification_count: 0 },
        last_activity_millis: 150,
      },
    ] as unknown as RoomSummary[];
    roomsStore.activeRoomId = 'p1';

    const { target, component } = render({ compact: true });
    expect(target.querySelector('.sidebar.compact')).not.toBeNull();
    // Chrome hidden in compact mode.
    expect(target.querySelector('.brand-mark')).toBeNull();
    expect(target.querySelector('svg.alloy-mark')).toBeNull();
    expect(target.querySelector('.search-row')).toBeNull();
    expect(target.querySelector('.tag-filter')).toBeNull();
    expect(target.querySelector('.more')).toBeNull();

    // Top controls: expand and search.
    const expandBtn = target.querySelector<HTMLButtonElement>('.head .rail-expand')!;
    const searchBtn = target.querySelector<HTMLButtonElement>('.head .rail-search')!;
    expect(expandBtn).not.toBeNull();
    expect(searchBtn).not.toBeNull();
    expandBtn.click();
    searchBtn.click();
    expect(mocks.onexpand).toHaveBeenCalledOnce();
    expect(mocks.onsearch).toHaveBeenCalledOnce();

    // Same order + pin divider separating pinned from unpinned avatars.
    const sequence = [...target.querySelectorAll('button.row.compact-row, .pin-divider')];
    expect(sequence.map((el) => el.getAttribute('data-room-id') ?? 'divider')).toEqual(['p1', 'divider', 'u1', 'u2']);

    // Active highlight, avatar, network badge, unread badge, accessible name, tooltip, context menu.
    const p1Btn = target.querySelector<HTMLButtonElement>('button.row.compact-row[data-room-id="p1"]')!;
    expect(p1Btn.classList.contains('active')).toBe(true);
    expect(p1Btn.getAttribute('aria-current')).toBe('true');
    expect(accessibleName(p1Btn)).toBe('Dev Circle, Pinned');
    expect(p1Btn.getAttribute('data-tooltip')).toBe('Dev Circle');
    expect(tooltipText(p1Btn)).toBe('Dev Circle');
    expect(p1Btn.querySelector('.alloy-avatar')).not.toBeNull();
    expect(p1Btn.querySelector('.net[data-network="telegram"]')).not.toBeNull();
    expect(p1Btn.querySelector('.rail-badge')).toBeNull();
    expect(mocks.contextMenus.has(p1Btn)).toBe(true);
    const p1Menu = menuRows(mocks.contextMenus.get(p1Btn)!() as MenuItem[]);
    expect(p1Menu.map((item) => item.id)).toContain('pin');

    const u1Btn = target.querySelector<HTMLButtonElement>('button.row.compact-row[data-room-id="u1"]')!;
    expect(u1Btn.querySelector('.rail-badge .alloy-badge')?.textContent?.trim()).toBe('5');
    expect(accessibleName(u1Btn)).toBe('Lena Fischer, 5 unread');
    expect(u1Btn.getAttribute('data-tooltip')).toBe('Lena Fischer');
    expect(tooltipText(u1Btn)).toBe('Lena Fischer');
    expect(u1Btn.querySelector('.net[data-network="messenger"]')).not.toBeNull();

    const u2Btn = target.querySelector<HTMLButtonElement>('button.row.compact-row[data-room-id="u2"]')!;
    expect(u2Btn.querySelector('.rail-badge .dot.accent')).not.toBeNull();
    expect(accessibleName(u2Btn)).toBe('Flat 4B, Marked as unread');

    // Click selects the chat and notifies parent.
    u1Btn.click();
    flushSync();
    expect(roomsStore.activeRoomId).toBe('u1');
    expect(mocks.onselect).toHaveBeenCalledWith('u1');
    expect(u1Btn.classList.contains('active')).toBe(true);

    // Arrow key navigation works in compact mode too.
    p1Btn.focus();
    p1Btn.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
    expect(document.activeElement).toBe(u1Btn);

    dispose(component, target);
  });

  it('keeps filters when entering the compact rail but clears the search the rail hides', () => {
    mocks.tagDefs = [{ id: 'work', name: 'Work', colour: 'blue', order: 0 }];
    roomsStore.rooms = [
      { ...ROOM, id: 'bob', name: 'Bob', tags: ['work'], archived: true, account_id: 'a1', last_activity_millis: 300 },
      {
        ...ROOM,
        id: 'alice',
        name: 'Alice',
        tags: [],
        archived: false,
        unread_notifications: { highlight_count: 0, notification_count: 0 },
        last_activity_millis: 200,
      },
      { ...ROOM, id: 'old', name: 'Archived Chat', tags: [], archived: true, last_activity_millis: 100 },
    ] as unknown as RoomSummary[];

    // Simulate active search query, tag chip, archive filter and network filter before collapsing.
    roomsStore.query = 'bob';
    roomsStore.tagFilter = 'work';
    roomsStore.filter = 'archive';
    roomsStore.networkFilter = 'telegram';
    roomsStore.accountFilter = 'a1';

    const { target, component } = render({ compact: true });
    expect(roomsStore.query).toBe('');
    // The navigation rail shows and clears these even while the list is collapsed (BUILD.md).
    expect(roomsStore.tagFilter).toBe('work');
    expect(roomsStore.filter).toBe('archive');
    expect(roomsStore.networkFilter).toBe('telegram');
    expect(roomsStore.accountFilter).toBe('a1');

    const ids = [...target.querySelectorAll<HTMLButtonElement>('button.row.compact-row')].map(
      (b) => b.getAttribute('data-room-id'),
    );
    expect(ids).toEqual(['bob']);

    // The surviving row still gets both its accessible name and a hover tooltip.
    const bobBtn = target.querySelector<HTMLButtonElement>('button.row.compact-row[data-room-id="bob"]')!;
    expect(accessibleName(bobBtn)).toBe('Bob, 3 unread');
    expect(tooltipText(bobBtn)).toBe('Bob');
    dispose(component, target);
  });
});
