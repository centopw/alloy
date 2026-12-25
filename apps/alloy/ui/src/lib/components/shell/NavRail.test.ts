import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { Account, RoomSummary, TagColour } from '$lib/generated';

HTMLElement.prototype.scrollIntoView ??= () => {};

const mocks = vi.hoisted(() => ({
  contextMenus: new WeakMap<HTMLElement, () => unknown[]>(),
  tagDefs: [] as Array<{ id: string; name: string; colour: TagColour; order: number }>,
  removeTag: vi.fn(async (id: string) => {
    mocks.tagDefs = mocks.tagDefs.filter((t) => t.id !== id);
    return true;
  }),
  updateTag: vi.fn(async () => true),
  moveTag: vi.fn(async () => true),
  createTag: vi.fn(async () => null),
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

vi.mock('$lib/stores/tags.svelte', () => {
  // Use a reactive Svelte-less proxy backed by a version counter via getter — we re-trigger via
  // roomsStore/props or direct state in real tests; for fine-grained reactivity let's use $state?
  // Note: vi.mock factory cannot use runes directly, so we expose a getter and mutate roomsStore/props.
  return {
    tags: {
      get defs() {
        return mocks.tagDefs;
      },
      error: null,
      remove: mocks.removeTag,
      update: mocks.updateTag,
      move: mocks.moveTag,
      create: mocks.createTag,
    },
  };
});

import type { MenuAction, MenuItem } from '$lib/stores/contextmenu.svelte';
import { roomsStore } from '$lib/stores/rooms.svelte';
import { themeStore } from '$lib/theme/theme.svelte';
import { tooltipText } from '$lib/platform/tooltip';
import NavRail from './NavRail.svelte';

const navRailSource = readFileSync(
  resolve(process.cwd(), 'src/lib/components/shell/NavRail.svelte'),
  'utf8',
);

const mounted: Array<{ component: Record<string, unknown>; target: HTMLElement }> = [];

function makeAccount(id: string, network: Account['network'], displayName: string): Account {
  return {
    id,
    network,
    remote_user_id: id,
    display_name: displayName,
    avatar: null,
    state: 'active',
    capabilities: {} as Account['capabilities'],
  };
}

function makeRoom(overrides: Partial<RoomSummary> & { id: string }): RoomSummary {
  return {
    account_id: 'acc-tg',
    network: 'telegram',
    name: overrides.id,
    avatar: null,
    is_direct: false,
    is_forum: false,
    parent_id: null,
    archived: false,
    pinned: false,
    pin_order: null,
    marked_unread: false,
    muted_until: null,
    stickers_as_photos: false,
    unread_notifications: { highlight_count: 0, notification_count: 0 },
    latest_event: null,
    last_activity_millis: 1_700_000_000_000,
    draft: null,
    tags: [],
    ...overrides,
  } as unknown as RoomSummary;
}

function render(
  props: {
    settingsOpen?: boolean;
    unreadCount?: number;
    onoverview?: () => void;
    onfilterchange?: () => void;
    onsettings?: (section?: string) => void;
  } = {},
) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(NavRail, { target, props });
  flushSync();
  mounted.push({ component, target });
  return { target, component };
}

const menuRows = (items: MenuItem[]): MenuAction[] =>
  items.filter((item): item is MenuAction => item.separator !== true);

beforeEach(() => {
  vi.clearAllMocks();
  mocks.tagDefs = [];
  roomsStore.rooms = [];
  roomsStore.accounts = [];
  roomsStore.filter = 'all';
  roomsStore.networkFilter = null;
  roomsStore.accountFilter = null;
  roomsStore.tagFilter = null;
  roomsStore.activeRoomId = null;
  themeStore.setTheme('alloy-light');
});

afterEach(() => {
  while (mounted.length > 0) {
    const entry = mounted.pop()!;
    unmount(entry.component);
    entry.target.remove();
  }
});

describe('NavRail views, badges and filter state', () => {
  it('renders All, Unread, Direct, Groups, Archive views driving roomsStore.filter with aria-current', () => {
    const onfilterchange = vi.fn();
    const { target } = render({ unreadCount: 5, onfilterchange });

    const viewButtons = [...target.querySelectorAll<HTMLButtonElement>('[data-rail-view]')];
    expect(viewButtons.map((b) => b.dataset.railView)).toEqual([
      'all',
      'unread',
      'direct',
      'rooms',
      'archive',
    ]);
    expect(viewButtons.map((b) => b.querySelector('.rail-label')?.textContent?.trim())).toEqual([
      'All',
      'Unread',
      'Direct',
      'Groups',
      'Archive',
    ]);

    expect(viewButtons[0].getAttribute('aria-current')).toBe('page');
    expect(viewButtons[1].getAttribute('aria-current')).toBeNull();

    viewButtons[3].click();
    flushSync();
    expect(roomsStore.filter).toBe('rooms');
    expect(viewButtons[3].getAttribute('aria-current')).toBe('page');
    expect(viewButtons[0].getAttribute('aria-current')).toBeNull();
    expect(onfilterchange).toHaveBeenCalledTimes(1);
  });

  it('displays unread count 0 (hidden), 1, 99, and 100 (capped at 99+) with solid badge clear of the icon', () => {
    for (const [count, expected] of [
      [0, null],
      [1, '1'],
      [99, '99'],
      [100, '99+'],
    ] as const) {
      const { target, component } = render({ unreadCount: count });
      const badge = target.querySelector('[data-rail-view="unread"] .rail-unread-badge');
      if (expected === null) {
        expect(badge).toBeNull();
      } else {
        expect(badge?.textContent?.trim()).toBe(expected);
        expect(badge?.getAttribute('data-variant')).toBe('solid');
      }
      unmount(component);
      target.remove();
      mounted.pop();
    }
    // Badge is positioned beside the 20x20 icon box so it never covers the glyph.
    expect(navRailSource).toContain('inset-inline-start: calc(100% + 2px);');
  });

  it('hides networks when the user has 0 or 1 distinct network and shows toggles when 2+ networks exist', () => {
    // Zero accounts -> hidden.
    const zero = render();
    expect(zero.target.querySelectorAll('[data-rail-network]')).toHaveLength(0);

    // Two accounts on the SAME network -> still hidden.
    roomsStore.setAccounts([
      makeAccount('tg-1', 'telegram', 'Work TG'),
      makeAccount('tg-2', 'telegram', 'Personal TG'),
    ]);
    flushSync();
    expect(zero.target.querySelectorAll('[data-rail-network]')).toHaveLength(0);

    // Telegram + Messenger -> shows both toggles that combine with the active view and toggle off on second press.
    roomsStore.setAccounts([
      makeAccount('tg-1', 'telegram', 'Mara TG'),
      makeAccount('fb-1', 'messenger', 'Mara FB'),
    ]);
    flushSync();
    const netButtons = [...zero.target.querySelectorAll<HTMLButtonElement>('[data-rail-network]')];
    expect(netButtons.map((b) => b.dataset.railNetwork)).toEqual(['telegram', 'messenger']);

    roomsStore.filter = 'unread';
    flushSync();
    netButtons[0].click();
    flushSync();
    expect(roomsStore.filter).toBe('unread');
    expect(roomsStore.networkFilter).toBe('telegram');
    expect(netButtons[0].getAttribute('aria-pressed')).toBe('true');

    // Pressing again clears the network toggle while keeping the view.
    netButtons[0].click();
    flushSync();
    expect(roomsStore.filter).toBe('unread');
    expect(roomsStore.networkFilter).toBeNull();
    expect(netButtons[0].getAttribute('aria-pressed')).toBe('false');
  });

  it('clears the active network filter and hides the network group when an account is removed', () => {
    const tg = makeAccount('tg-1', 'telegram', 'Mara TG');
    const fb = makeAccount('fb-1', 'messenger', 'Mara FB');
    roomsStore.setAccounts([tg, fb]);
    const { target } = render();

    target.querySelector<HTMLButtonElement>('[data-rail-network="telegram"]')!.click();
    flushSync();
    expect(roomsStore.networkFilter).toBe('telegram');

    // Removing the Telegram account clears networkFilter and collapses the single-network group.
    roomsStore.setAccounts([fb]);
    flushSync();
    expect(roomsStore.networkFilter).toBeNull();
    expect(target.querySelectorAll('[data-rail-network]')).toHaveLength(0);
  });
});

describe('NavRail tags, long/RTL names, 50 tags scrolling, and context menus', () => {
  it('renders 50 tags inside the scrollable middle container while keeping views and footer pinned', () => {
    mocks.tagDefs = Array.from({ length: 50 }, (_, i) => ({
      id: `tag-${i}`,
      name: `Tag ${i}`,
      colour: 'blue' as TagColour,
      order: i,
    }));
    const { target } = render();

    const middle = target.querySelector<HTMLElement>('.rail-middle')!;
    const top = target.querySelector<HTMLElement>('.rail-top')!;
    const bottom = target.querySelector<HTMLElement>('.rail-bottom')!;

    expect(middle.querySelectorAll('[data-rail-tag]')).toHaveLength(50);
    expect(top.querySelectorAll('[data-rail-view]')).toHaveLength(5);
    expect(bottom.querySelector('[data-rail-theme]')).not.toBeNull();
    expect(bottom.querySelector('[data-rail-settings]')).not.toBeNull();
    expect(navRailSource).toMatch(/\.rail-middle\s*\{[^}]*overflow-y:\s*auto/);
  });

  it('truncates 300-character and RTL tag names cleanly with full tooltip text', () => {
    const longName = 'A'.repeat(300);
    const rtlName = 'مجموعة_العمل_المشتركة_الطويلة_جدا_في_المشروع';
    mocks.tagDefs = [
      { id: 'long', name: longName, colour: 'violet', order: 0 },
      { id: 'rtl', name: rtlName, colour: 'green', order: 1 },
    ];
    const { target } = render();

    const longBtn = target.querySelector<HTMLButtonElement>('[data-rail-tag="long"]')!;
    const rtlBtn = target.querySelector<HTMLButtonElement>('[data-rail-tag="rtl"]')!;

    expect(longBtn.querySelector('.rail-label')?.textContent).toBe(longName);
    // One tooltip source only: the custom layer reads data-tooltip, and a native title would
    // double it on a long name and merely repeat the visible label on a short one.
    expect(longBtn.getAttribute('title')).toBeNull();
    expect(longBtn.getAttribute('data-tooltip')).toContain(longName);
    expect(tooltipText(longBtn)).toContain(longName);

    expect(rtlBtn.querySelector('.rail-label')?.textContent).toBe(rtlName);
    expect(rtlBtn.getAttribute('title')).toBeNull();
    expect(tooltipText(rtlBtn)).toContain(rtlName);
    expect(navRailSource).toMatch(/\.rail-label\s*\{[^}]*text-overflow:\s*ellipsis/);
  });

  it('provides right-click tag context menu (rename, colour, delete) and clears active filter on delete', async () => {
    mocks.tagDefs = [{ id: 'work', name: 'Work', colour: 'blue', order: 0 }];
    roomsStore.rooms = [makeRoom({ id: 'r1', tags: ['work'] })];
    const { target } = render();

    const tagBtn = target.querySelector<HTMLButtonElement>('[data-rail-tag="work"]')!;
    tagBtn.click();
    flushSync();
    expect(roomsStore.tagFilter).toBe('work');
    expect(tagBtn.getAttribute('aria-pressed')).toBe('true');

    // The menu action sits on the row, because Svelte components cannot carry a `use:` action;
    // a right-click on the tag button bubbles to the row that owns it.
    const tagRow = tagBtn.closest('li')!;
    const items = menuRows(mocks.contextMenus.get(tagRow)!() as MenuItem[]);
    expect(items.map((i) => i.id)).toContain('rename');
    expect(items.map((i) => i.id)).toContain('colour');
    expect(items.map((i) => i.id)).toContain('delete');

    // Trigger Delete -> opens ConfirmDialog -> confirming deletes the tag and clears tagFilter.
    items.find((i) => i.id === 'delete')?.onselect?.();
    flushSync();
    const confirmBtn = [...document.body.querySelectorAll<HTMLButtonElement>('button')].find(
      (b) => b.textContent?.trim() === 'Delete tag',
    );
    expect(confirmBtn).toBeDefined();
    confirmBtn!.click();
    await Promise.resolve();
    flushSync();

    expect(mocks.removeTag).toHaveBeenCalledWith('work');
    expect(roomsStore.tagFilter).toBeNull();
  });
});

describe('NavRail theme toggle, settings coordination, keyboard roving, and macOS titlebar', () => {
  it('toggles light and dark theme via themeStore', () => {
    themeStore.setTheme('alloy-light');
    const { target } = render();
    const themeBtn = target.querySelector<HTMLButtonElement>('[data-rail-theme]')!;

    expect(themeBtn.getAttribute('aria-pressed')).toBe('false');
    themeBtn.click();
    flushSync();
    expect(themeStore.themeMode).toBe('dark');
    expect(themeBtn.getAttribute('aria-pressed')).toBe('true');

    themeBtn.click();
    flushSync();
    expect(themeStore.themeMode).toBe('light');
    expect(themeBtn.getAttribute('aria-pressed')).toBe('false');
  });

  it('marks Settings as aria-current when open and closes settings when a view, network or tag is chosen', () => {
    mocks.tagDefs = [{ id: 'work', name: 'Work', colour: 'blue', order: 0 }];
    roomsStore.setAccounts([
      makeAccount('tg-1', 'telegram', 'Mara TG'),
      makeAccount('fb-1', 'messenger', 'Mara FB'),
    ]);
    const onfilterchange = vi.fn();
    const onsettings = vi.fn();
    const { target } = render({ settingsOpen: true, onfilterchange, onsettings });

    const settingsBtn = target.querySelector<HTMLButtonElement>('[data-rail-settings]')!;
    expect(settingsBtn.getAttribute('aria-current')).toBe('page');
    for (const viewBtn of target.querySelectorAll('[data-rail-view]')) {
      expect(viewBtn.getAttribute('aria-current')).toBeNull();
    }

    target.querySelector<HTMLButtonElement>('[data-rail-view="direct"]')!.click();
    flushSync();
    expect(roomsStore.filter).toBe('direct');
    expect(onfilterchange).toHaveBeenCalledTimes(1);

    target.querySelector<HTMLButtonElement>('[data-rail-network="messenger"]')!.click();
    flushSync();
    expect(roomsStore.networkFilter).toBe('messenger');
    expect(onfilterchange).toHaveBeenCalledTimes(2);

    target.querySelector<HTMLButtonElement>('[data-rail-tag="work"]')!.click();
    flushSync();
    expect(roomsStore.tagFilter).toBe('work');
    expect(onfilterchange).toHaveBeenCalledTimes(3);
  });

  it('uses roving tabindex so Tab enters once and ArrowDown/ArrowUp/Home/End move across rail items', () => {
    mocks.tagDefs = [{ id: 'work', name: 'Work', colour: 'blue', order: 0 }];
    roomsStore.setAccounts([
      makeAccount('tg-1', 'telegram', 'Mara TG'),
      makeAccount('fb-1', 'messenger', 'Mara FB'),
    ]);
    const { target } = render();

    // Exactly one focusable tab stop in the entire rail.
    const tabStops = [...target.querySelectorAll<HTMLButtonElement>('[tabindex="0"]')];
    expect(tabStops).toHaveLength(1);
    expect(tabStops[0].dataset.railId).toBe('view:all');

    const allBtn = tabStops[0];
    allBtn.focus();
    allBtn.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
    flushSync();
    expect((document.activeElement as HTMLElement)?.dataset.railId).toBe('view:unread');

    document.activeElement!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'End', bubbles: true, cancelable: true }),
    );
    flushSync();
    expect((document.activeElement as HTMLElement)?.dataset.railId).toBe('settings');

    document.activeElement!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Home', bubbles: true, cancelable: true }),
    );
    flushSync();
    expect((document.activeElement as HTMLElement)?.dataset.railId).toBe('brand');

    // ArrowUp wraps to the end of the rail.
    document.activeElement!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true, cancelable: true }),
    );
    flushSync();
    expect((document.activeElement as HTMLElement)?.dataset.railId).toBe('settings');
  });

  it('reserves draggable overlay titlebar clearance on macOS and drops it in fullscreen', () => {
    const { target } = render();
    const dragStrip = target.querySelector('.rail-drag-strip');
    expect(dragStrip).not.toBeNull();
    expect(dragStrip?.hasAttribute('data-tauri-drag-region')).toBe(true);
    expect(navRailSource).toContain("--alloy-titlebar-lights-inset");
    expect(navRailSource).toContain(":root[data-titlebar='overlay']:not([data-fullscreen='true'])");
  });
});
