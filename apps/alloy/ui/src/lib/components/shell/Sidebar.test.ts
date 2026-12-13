import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { RoomSummary } from '$lib/generated';

/**
 * The room list's two top rows, mounted against the real stores: row one is the network switcher,
 * row two the search field with its filter control. Only IPC-backed stores and DOM plumbing are
 * stubbed, so a click here writes the same store field the app writes.
 */

// RoomSwipe measures its row; jsdom has no ResizeObserver and nothing here asserts on the swipe.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

const mocks = vi.hoisted(() => ({ openAddAccount: vi.fn(), onsettings: vi.fn() }));

vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/session.svelte', () => ({ session: { openAddAccount: mocks.openAddAccount } }));
vi.mock('$lib/stores/refresh.svelte', () => ({ refreshStore: { busy: false, error: null, run: vi.fn() } }));
vi.mock('$lib/stores/connectivity.svelte', () => ({ connectivity: { offline: false } }));
vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: { roomSort: 'activity', roomListPreviews: true, set: vi.fn() },
}));
vi.mock('$lib/stores/drafts.svelte', () => ({ draftsStore: { previewOf: () => null, loadAll: vi.fn() } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: () => null }));
vi.mock('$lib/stores/updates.svelte', () => ({ updatesStore: { pending: null, busy: false } }));
vi.mock('$lib/stores/globalSearch.svelte', () => ({
  globalSearch: { hits: [], error: null, loading: false, schedule: vi.fn(), open: vi.fn() },
  isSearchable: () => false,
}));
vi.mock('$lib/stores/tags.js', () => ({ displayTags: () => [], TAG_COLOUR_VARS: {}, TAG_COLOURS: ['grey'] }));
vi.mock('$lib/stores/tags.svelte', () => ({ tags: { defs: [], error: null } }));

vi.mock('$lib/platform/contextmenu', () => ({ contextmenu: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/pullToRefresh', () => ({ pullToRefresh: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/swipe', () => ({ swipe: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/shortcuts', () => ({ shortcutLabel: (key: string) => key }));
vi.mock('$lib/platform/rovingFocus', () => ({ rovingTabStop: () => null, rovingTargetIndex: () => null }));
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
import { contextMenu, type MenuAction, type MenuItem } from '$lib/stores/contextmenu.svelte';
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
  latest_event: null,
  tags: [],
} as unknown as RoomSummary;

const menuRows = (items: MenuItem[]): MenuAction[] =>
  items.filter((item): item is MenuAction => item.separator !== true);

function render() {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(Sidebar, { target, props: { onsettings: mocks.onsettings } });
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
  roomsStore.rooms = [ROOM];
  roomsStore.filter = 'all';
  roomsStore.networkFilter = null;
  roomsStore.accountFilter = null;
  roomsStore.query = '';
  (viewport as { isPhone: boolean }).isPhone = false;
  (refreshStore as { busy: boolean }).busy = false;
});

describe('sidebar top rows', () => {
  it('makes row one the network switcher and leaves the title to the phone heading', () => {
    const { target, component } = render();
    const nets = [...target.querySelectorAll<HTMLButtonElement>('.head .network')];
    expect(nets.map((b) => b.getAttribute('aria-label'))).toEqual(['All', 'Telegram', 'Messenger']);
    expect(nets[0].querySelector('svg.alloy-mark')).not.toBeNull();
    expect(nets[1].querySelector('svg.network-icon')).not.toBeNull();
    expect(target.querySelector('h1, h2')).toBeNull();
    dispose(component, target);
  });

  it('scopes the list to one network, clears the account scope and moves aria-pressed', () => {
    const { target, component } = render();
    roomsStore.accountFilter = 'account-9';
    press(target, '.head .network[data-network="telegram"]');
    expect(roomsStore.networkFilter).toBe('telegram');
    expect(roomsStore.accountFilter).toBeNull();
    expect([...target.querySelectorAll('.head .network')].map((b) => b.getAttribute('aria-pressed'))).toEqual([
      'false',
      'true',
      'false',
    ]);
    dispose(component, target);
  });

  it('paints the short placeholder under the full accessible name', () => {
    const { target, component } = render();
    const input = target.querySelector('.search input');
    expect(input?.getAttribute('placeholder')).toBe('Search');
    expect(input?.getAttribute('aria-label')).toBe('Search rooms and messages');
    expect(target.querySelectorAll('.search-row .filter-open')).toHaveLength(1);
    dispose(component, target);
  });

  it('relabels the switcher and the sort menu on a live locale switch', async () => {
    const { target, component } = render();
    await setLocale('vi');
    flushSync();
    expect(target.querySelector('.search input')?.getAttribute('placeholder')).toBe('Tìm kiếm');
    expect([...target.querySelectorAll('.head .network')].map((b) => b.getAttribute('aria-label'))).toEqual([
      'Tất cả',
      'Telegram',
      'Messenger',
    ]);
    press(target, '.search-row .filter-open');
    const submenu = menuRows(contextMenu.items).find((item) => item.id === 'sort')?.submenu;
    const sortItems = (typeof submenu?.items === 'function' ? submenu.items() : submenu?.items) ?? [];
    expect(menuRows(sortItems).map((item) => item.label)).toContain('Theo nhãn');
    await setLocale('en');
    flushSync();
    dispose(component, target);
  });

  it('names the active filter and widens it back to all in one press', () => {
    roomsStore.filter = 'unread';
    const { target, component } = render();
    expect(target.querySelector('.filter-context-label')?.textContent?.trim()).toBe('Unread');
    press(target, '.filter-reset');
    expect(roomsStore.filter).toBe('all');
    dispose(component, target);
  });

  it('keeps the unread count on the filter row it belongs to', () => {
    const { target, component } = render();
    press(target, '.search-row .filter-open');
    expect(menuRows(contextMenu.items).find((item) => item.id === 'filter-unread')?.label).toBe('Unread (1)');
    dispose(component, target);
  });

  it('moves refresh, add account and settings into the one overflow menu', () => {
    const { target, component } = render();
    press(target, '.head .pane-more');
    expect(menuRows(contextMenu.items).map((item) => item.id)).toEqual(['refresh', 'add-account', 'settings']);
    const [refresh, addAccount, settings] = menuRows(contextMenu.items);
    expect(refresh.label).toBe('Refresh (R)');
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

  it('keeps the phone heading readable without painting it', () => {
    (viewport as { isPhone: boolean }).isPhone = true;
    const { target, component } = render();
    const heading = target.querySelector('h1');
    expect(heading?.textContent?.trim()).toBe('Chats');
    expect(heading?.classList.contains('visually-hidden')).toBe(true);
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
