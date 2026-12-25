import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { RoomSummary } from '$lib/generated';

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

window.matchMedia ??= (() => ({
  matches: false,
  media: '',
  onchange: null,
  addListener() {},
  removeListener() {},
  addEventListener() {},
  removeEventListener() {},
  dispatchEvent: () => false,
})) as unknown as typeof window.matchMedia;

HTMLElement.prototype.scrollIntoView ??= () => {};

vi.mock('$lib/ipc', () => ({
  client: { invoke: vi.fn(async () => ({ accounts: [] })) },
  applyDiff: vi.fn(),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('$lib/platform/notify', () => ({ isTauriShell: () => false }));
vi.mock('$lib/platform/backstack', () => ({ pushBack: () => () => {} }));
vi.mock('$lib/platform/contextmenu', () => ({ contextmenu: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/pullToRefresh', () => ({ pullToRefresh: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/swipe', () => ({ swipe: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/shortcuts', () => ({ shortcutLabel: (key: string) => key }));
vi.mock('$lib/stores/connectivity.svelte', () => ({
  connectivity: {
    offline: false,
    disconnectedAccounts: [],
    start: () => () => {},
    onReconnect: () => () => {},
  },
}));
vi.mock('$lib/stores/notifier.svelte', () => ({ notifier: { start: () => {}, stop: () => {} } }));
vi.mock('$lib/stores/updates.svelte', () => ({
  updatesStore: {
    pending: null,
    busy: false,
    changelogOpen: false,
    start: () => () => {},
  },
}));
vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: {
    roomSort: 'activity',
    roomListPreviews: true,
    typeToFocus: false,
    enterToSend: true,
    sendTyping: false,
    showTyping: true,
    announceMessages: false,
    jumpToBottomOnSend: true,
    messageLayout: 'bubbles',
    timeFormat: '24h',
    showReadReceipts: true,
    bigEmoji: false,
    quickReactions: [],
    backgroundFor: () => null,
    load: vi.fn(async () => {}),
    set: vi.fn(),
  },
  backgroundUrl: vi.fn(async () => null),
  installPrefsEffects: () => () => {},
  registerFlushHandler: vi.fn(),
}));
vi.mock('$lib/stores/tags.svelte', () => ({
  tags: {
    defs: [],
    error: null,
    load: vi.fn(async () => {}),
    reset: vi.fn(),
  },
}));
vi.mock('$lib/stores/drafts.svelte', () => ({
  draftsStore: {
    previewOf: () => null,
    loadAll: vi.fn(),
    load: vi.fn(async () => null),
    save: vi.fn(),
    flush: vi.fn(),
    flushPending: vi.fn(),
  },
}));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: vi.fn(async () => null) }));
vi.mock('$lib/stores/muteTimer.svelte', () => ({
  startMuteTimer: () => () => {},
  muteRoom: vi.fn(),
  unmuteRoom: vi.fn(),
}));
vi.mock('$lib/stores/refresh.svelte', () => ({ refreshStore: { busy: false, error: null, run: vi.fn() } }));
vi.mock('$lib/stores/globalSearch.svelte', () => ({
  globalSearch: { hits: [], error: null, loading: false, schedule: vi.fn(), open: vi.fn() },
  isSearchable: () => false,
}));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));

import { layout, LAYOUT_LIMITS, SIDEBAR_RAIL_WIDTH } from '$lib/stores/layout.svelte';
import { roomsStore } from '$lib/stores/rooms.svelte';
import { stickerPanel } from '$lib/stores/stickerPanel.svelte';
import { timelineStore } from '$lib/stores/timeline.svelte';
import { ui } from '$lib/stores/ui.svelte';
import { uploadsStore } from '$lib/stores/uploads.svelte';
import { viewport } from '$lib/stores/viewport.svelte';
import AdaptiveShell from './AdaptiveShell.svelte';

const ROOM = {
  id: 'r1',
  account_id: 'a1',
  network: 'telegram',
  name: 'Dev Circle',
  unread_notifications: { highlight_count: 0, notification_count: 2 },
  archived: false,
  marked_unread: false,
  muted_until: null,
  pinned: true,
  pin_order: 0,
  parent_id: null,
  stickers_as_photos: false,
  latest_event: null,
  tags: [],
} as unknown as RoomSummary;

const mounted: Array<{ component: Record<string, unknown>; target: HTMLElement }> = [];

function renderShell(width = 1280) {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: width });
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(AdaptiveShell, { target });
  flushSync();
  mounted.push({ component, target });
  return { target, component };
}

beforeEach(() => {
  vi.spyOn(roomsStore, 'start').mockResolvedValue();
  vi.spyOn(roomsStore, 'stop').mockResolvedValue();
  vi.spyOn(timelineStore, 'open').mockResolvedValue();
  vi.spyOn(timelineStore, 'close').mockResolvedValue();
  vi.spyOn(timelineStore, 'loadPinned').mockResolvedValue();
  roomsStore.rooms = [ROOM];
  roomsStore.activeRoomId = null;
  roomsStore.filter = 'all';
  roomsStore.networkFilter = null;
  roomsStore.accountFilter = null;
  roomsStore.query = '';
  layout.reset();
  ui.closeRoomInfo();
  stickerPanel.close();
  (viewport as { isPhone: boolean }).isPhone = false;
});

afterEach(() => {
  while (mounted.length > 0) {
    const entry = mounted.pop()!;
    unmount(entry.component);
    entry.target.remove();
  }
  vi.restoreAllMocks();
});

describe('AdaptiveShell collapsed sidebar rail', () => {
  it('renders the compact rail instead of hiding the list when collapsed on desktop', () => {
    layout.setSidebarCollapsed(true);
    const { target } = renderShell(1280);

    const shell = target.querySelector<HTMLElement>('.shell')!;
    expect(shell.dataset.layout).toBe('wide');
    expect(shell.dataset.sidebar).toBe('collapsed');
    expect(shell.style.getPropertyValue('--sidebar-rail-width')).toBe(`${SIDEBAR_RAIL_WIDTH}px`);

    // Sidebar renders in compact rail mode with the same room avatar & unread badge.
    expect(target.querySelector('.nav .sidebar.compact')).not.toBeNull();
    expect(target.querySelector('.nav .search-row')).toBeNull();
    expect(target.querySelector('button.row.compact-row[data-room-id="r1"]')).not.toBeNull();
    expect(target.querySelector('button.row.compact-row[data-room-id="r1"] .alloy-badge')?.textContent?.trim()).toBe('2');
    // Skip-to-room-list link remains available because the rail stays on screen.
    expect(target.querySelector('a.skip-link[href="#room-list"]')).not.toBeNull();

    // Splitter reports the rail width and Compact state.
    const splitter = target.querySelector<HTMLElement>('.split-sidebar [role="separator"]')!;
    expect(splitter.getAttribute('aria-valuenow')).toBe(String(SIDEBAR_RAIL_WIDTH));
    expect(splitter.getAttribute('aria-valuetext')).toBe('Compact');

    // Stylesheet no longer hides `.nav` when collapsed.
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/AdaptiveShell.svelte'),
      'utf8',
    );
    expect(source).not.toMatch(/\[data-sidebar='collapsed'\]\s+\.nav\s*\{[^}]*display:\s*none/);

    // Clicking the rail's expand button restores the full sidebar.
    target.querySelector<HTMLButtonElement>('.head .rail-expand')!.click();
    flushSync();
    expect(layout.sidebarCollapsed).toBe(false);
    expect(target.querySelector('.nav .sidebar.compact')).toBeNull();
    expect(target.querySelector('.nav .search-row')).not.toBeNull();
  });

  it('collapses to the rail when dragged past the threshold and expands when dragged out from the rail', () => {
    const { target } = renderShell(1280);
    const handle = target.querySelector<HTMLElement>('.split-sidebar [role="separator"]')!;
    handle.setPointerCapture = vi.fn();

    // BUILD.md moved the chat list to 280-440 with a 348 default, so the collapse threshold
    // (min - 40) is now 240: drag left from 348 below it to reach the compact avatar rail.
    handle.dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientX: 400, pointerId: 1, bubbles: true }));
    handle.dispatchEvent(new PointerEvent('pointermove', { clientX: 200, pointerId: 1, bubbles: true }));
    handle.dispatchEvent(new PointerEvent('pointerup', { clientX: 200, pointerId: 1, bubbles: true }));
    flushSync();

    expect(layout.sidebarCollapsed).toBe(true);
    expect(layout.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.default);
    expect(target.querySelector('.nav .sidebar.compact')).not.toBeNull();

    // Drag right from the rail edge past the threshold -> expands again.
    handle.dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientX: SIDEBAR_RAIL_WIDTH, pointerId: 2, bubbles: true }));
    // Small drag inside threshold stays collapsed.
    handle.dispatchEvent(new PointerEvent('pointermove', { clientX: 120, pointerId: 2, bubbles: true }));
    flushSync();
    expect(layout.sidebarCollapsed).toBe(true);

    // Past threshold expands and tracks width.
    handle.dispatchEvent(new PointerEvent('pointermove', { clientX: 320, pointerId: 2, bubbles: true }));
    handle.dispatchEvent(new PointerEvent('pointerup', { clientX: 320, pointerId: 2, bubbles: true }));
    flushSync();

    expect(layout.sidebarCollapsed).toBe(false);
    expect(layout.sidebarWidth).toBe(320);
    expect(target.querySelector('.nav .sidebar.compact')).toBeNull();
  });

  it('keeps phone / narrow layouts unchanged even when sidebarCollapsed is stored true', () => {
    layout.setSidebarCollapsed(true);
    (viewport as { isPhone: boolean }).isPhone = true;
    const { target } = renderShell(600);

    expect(target.querySelector<HTMLElement>('.shell')!.dataset.layout).toBe('narrow');
    expect(target.querySelector('.nav .sidebar.compact')).toBeNull();
    expect(target.querySelector('.nav .search-row')).not.toBeNull();
  });

  it('reaches the collapsed rail and expanded list states with details closed and open', () => {
    roomsStore.activeRoomId = ROOM.id;
    const { target } = renderShell(1280);
    const shell = target.querySelector<HTMLElement>('.shell')!;

    expect(shell.dataset.sidebar).toBe('expanded');
    expect(shell.dataset.side).toBe('none');
    expect(target.querySelector('.nav .sidebar.compact')).toBeNull();
    expect(target.querySelector('button.row:not(.compact-row)[data-room-id="r1"]')).not.toBeNull();

    // Collapse with details closed.
    layout.setSidebarCollapsed(true);
    flushSync();
    expect(shell.dataset.sidebar).toBe('collapsed');
    expect(target.querySelector('.nav .sidebar.compact')).not.toBeNull();
    expect(target.querySelector('button.row.compact-row[data-room-id="r1"]')).not.toBeNull();

    // Expand via rail button.
    target.querySelector<HTMLButtonElement>('.head .rail-expand')!.click();
    flushSync();
    expect(shell.dataset.sidebar).toBe('expanded');
    expect(target.querySelector('.nav .sidebar.compact')).toBeNull();
    expect(target.querySelector('.nav .search-row')).not.toBeNull();

    // Repeat with the details column open.
    ui.openRoomInfo('info');
    flushSync();
    expect(shell.dataset.side).toBe('column');

    layout.setSidebarCollapsed(true);
    flushSync();
    expect(shell.dataset.sidebar).toBe('collapsed');
    expect(shell.dataset.side).toBe('column');
    expect(target.querySelector('.nav .sidebar.compact')).not.toBeNull();
    expect(target.querySelector('button.row.compact-row[data-room-id="r1"]')).not.toBeNull();

    target.querySelector<HTMLButtonElement>('.head .rail-expand')!.click();
    flushSync();
    expect(shell.dataset.sidebar).toBe('expanded');
    expect(shell.dataset.side).toBe('column');
    expect(target.querySelector('.nav .sidebar.compact')).toBeNull();
    expect(target.querySelector('button.row:not(.compact-row)[data-room-id="r1"]')).not.toBeNull();
  });

  it('sets data-resizing on .shell during sidebar and details resize drags and clears it afterwards', () => {
    roomsStore.activeRoomId = ROOM.id;
    const { target } = renderShell(1280);
    const shell = target.querySelector<HTMLElement>('.shell')!;
    const sidebarHandle = target.querySelector<HTMLElement>('.split-sidebar [role="separator"]')!;
    sidebarHandle.setPointerCapture = vi.fn();

    expect(shell.hasAttribute('data-resizing')).toBe(false);

    // Non-primary pointer button does not enter resizing state.
    sidebarHandle.dispatchEvent(new PointerEvent('pointerdown', { button: 2, clientX: 240, pointerId: 1, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(false);

    // Sidebar handle drag: data-resizing is set on pointerdown, kept on move, cleared on pointerup.
    sidebarHandle.dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientX: 240, pointerId: 2, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(true);

    sidebarHandle.dispatchEvent(new PointerEvent('pointermove', { clientX: 280, pointerId: 2, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(true);
    // BUILD.md replaces the old 240 default with 348; the drag adds its 40px delta to that.
    expect(layout.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.default + 40);

    sidebarHandle.dispatchEvent(new PointerEvent('pointerup', { clientX: 280, pointerId: 2, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(false);

    // pointercancel also clears data-resizing.
    sidebarHandle.dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientX: 280, pointerId: 3, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(true);
    sidebarHandle.dispatchEvent(new PointerEvent('pointercancel', { pointerId: 3, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(false);

    // Details column handle drag: data-resizing is set during drag and cleared on pointerup.
    ui.openRoomInfo('info');
    flushSync();
    const detailsHandle = target.querySelector<HTMLElement>('.split-details [role="separator"]')!;
    detailsHandle.setPointerCapture = vi.fn();

    detailsHandle.dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientX: 900, pointerId: 4, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(true);

    detailsHandle.dispatchEvent(new PointerEvent('pointermove', { clientX: 880, pointerId: 4, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(true);

    detailsHandle.dispatchEvent(new PointerEvent('pointerup', { clientX: 880, pointerId: 4, bubbles: true }));
    flushSync();
    expect(shell.hasAttribute('data-resizing')).toBe(false);
  });
});

describe('AdaptiveShell conversation card and composer placement', () => {
  it('keeps header and timeline in the desktop .chat card and docks uploads and composer below it, outside the card', () => {
    roomsStore.activeRoomId = ROOM.id;
    vi.spyOn(uploadsStore, 'inRoom').mockReturnValue([
      { txnId: 'u-1', roomId: ROOM.id, name: 'diagram.png', sent: 50, total: 100 },
    ] as unknown as ReturnType<typeof uploadsStore.inRoom>);
    const { target } = renderShell(1280);

    const pane = target.querySelector<HTMLElement>('#conversation')!;
    const card = pane.querySelector<HTMLElement>('.chat')!;
    const dock = pane.querySelector<HTMLElement>(':scope > .composer-dock');

    expect(card.querySelector('header.head')).not.toBeNull();
    expect(card.querySelector('section.timeline')).not.toBeNull();
    // The card frames only the conversation; the composer sits outside it on the window chrome.
    expect(card.querySelector('.composer')).toBeNull();
    expect(card.querySelector('.uploads')).toBeNull();
    expect(dock).not.toBeNull();
    expect(pane.lastElementChild).toBe(dock);
    expect(card.compareDocumentPosition(dock!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const uploads = dock!.querySelector<HTMLElement>('.uploads');
    const composer = dock!.querySelector<HTMLElement>('.composer');
    expect(uploads).not.toBeNull();
    expect(composer).not.toBeNull();
    expect(composer!.querySelector('[data-composer-field]')).not.toBeNull();
    expect(uploads!.compareDocumentPosition(composer!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('docks the composer below .chat on phones when a chat is opened', () => {
    (viewport as { isPhone: boolean }).isPhone = true;
    const { target } = renderShell(390);

    // Open the room from the phone list so the shell switches to the chat pane.
    target.querySelector<HTMLButtonElement>('button[data-room-id="r1"]')!.click();
    flushSync();

    const shell = target.querySelector<HTMLElement>('.shell')!;
    const pane = target.querySelector<HTMLElement>('#conversation')!;
    const card = pane.querySelector<HTMLElement>('.chat')!;
    const dock = pane.querySelector<HTMLElement>(':scope > .composer-dock');
    expect(shell.dataset.layout).toBe('narrow');
    expect(shell.dataset.pane).toBe('chat');
    expect(card.querySelector('header.head')).not.toBeNull();
    expect(card.querySelector('section.timeline')).not.toBeNull();
    expect(card.querySelector('.composer')).toBeNull();
    expect(dock?.querySelector('[data-composer-field]')).not.toBeNull();
    expect(pane.lastElementChild).toBe(dock);
  });

  it('mounts the details column and its resize handle beside the conversation on wide desktop, and switches to overlay on medium', () => {
    roomsStore.activeRoomId = ROOM.id;
    const { target } = renderShell(1280);
    const shell = target.querySelector<HTMLElement>('.shell')!;
    expect(shell.dataset.side).toBe('none');
    expect(target.querySelector('.side')).toBeNull();
    expect(target.querySelector('.split-details')).toBeNull();

    ui.openRoomInfo('info');
    flushSync();

    expect(shell.dataset.side).toBe('column');
    const pane = target.querySelector<HTMLElement>('#conversation')!;
    const split = target.querySelector<HTMLElement>('.split-details');
    const side = target.querySelector<HTMLElement>('.side');
    expect(split).not.toBeNull();
    expect(side).not.toBeNull();
    expect(pane.compareDocumentPosition(split!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(split!.compareDocumentPosition(side!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // Narrowing into the medium breakpoint turns details into an overlay without a column splitter.
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1000 });
    window.dispatchEvent(new Event('resize'));
    flushSync();
    expect(shell.dataset.layout).toBe('medium');
    expect(shell.dataset.side).toBe('overlay');
    expect(target.querySelector('.split-details')).toBeNull();
    expect(target.querySelector('.side')).not.toBeNull();
  });

  it('keeps the topics rail beside the conversation inside .chat and docks the composer below the whole card', () => {
    const forum = { ...ROOM, id: 'forum-1', name: 'Engineering Forum', is_forum: true } as unknown as RoomSummary;
    const topic = { ...ROOM, id: 'topic-1', name: 'Build Pipeline', parent_id: 'forum-1', is_forum: false } as unknown as RoomSummary;
    roomsStore.rooms = [forum, topic];
    roomsStore.activeRoomId = topic.id;
    const { target } = renderShell(1280);

    const pane = target.querySelector<HTMLElement>('#conversation')!;
    const card = pane.querySelector<HTMLElement>('.chat')!;
    const rail = card.querySelector<HTMLElement>('nav.rail');
    const conversation = card.querySelector<HTMLElement>('.conversation')!;
    const dock = pane.querySelector<HTMLElement>(':scope > .composer-dock');

    expect(pane.classList.contains('with-topics-rail')).toBe(true);
    expect(rail).not.toBeNull();
    expect(rail!.compareDocumentPosition(conversation) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // Topics keep the composer outside the card too, spanning under the rail and the messages.
    expect(card.querySelector('.composer')).toBeNull();
    expect(dock?.querySelector('.composer')).not.toBeNull();
    expect(pane.lastElementChild).toBe(dock);
  });

  it('takes the list, conversation and details out of reach while Settings covers them', () => {
    roomsStore.activeRoomId = ROOM.id;
    const { target } = renderShell(1280);
    ui.openRoomInfo('info');
    flushSync();

    const rail = target.querySelector<HTMLElement>('.nav-rail')!;
    const nav = target.querySelector<HTMLElement>('.nav')!;
    const chat = target.querySelector<HTMLElement>('.chat-pane')!;
    const side = target.querySelector<HTMLElement>('.side')!;

    // With Settings closed nothing is inert, and the rail is always reachable. Svelte writes the
    // property (and leaves it unset while false), which jsdom keeps without an attribute; real
    // browsers expose both, so the property is what the test reads.
    const inertness = (el: HTMLElement) => Boolean((el as HTMLElement & { inert?: boolean }).inert);
    expect(inertness(nav)).toBe(false);
    expect(inertness(chat)).toBe(false);
    expect(inertness(side)).toBe(false);
    expect(inertness(rail)).toBe(false);

    // Opening Settings leaves only the rail live: the covered panes drop out of the Tab order
    // and the accessibility tree, and the rail's Settings entry can still close the view.
    target.querySelector<HTMLButtonElement>('[data-rail-settings]')!.click();
    flushSync();
    expect(inertness(nav)).toBe(true);
    expect(inertness(chat)).toBe(true);
    expect(inertness(side)).toBe(true);
    expect(inertness(rail)).toBe(false);
    // The rail keeps its Settings entry live so the view can be closed from where it was opened.
    expect(rail.querySelector('[data-rail-settings]')).not.toBeNull();
  });

  it('gives the details overlay an opaque canvas and the window gap around it', () => {
    // At medium width the details panel floats over the chat card; painted transparent, the
    // chat's bubbles and timestamps showed through the 12px gaps between its own cards.
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/AdaptiveShell.svelte'),
      'utf8',
    );
    const overlay = /\.shell\[data-side='overlay'\] \.side \{[^}]*\}/.exec(source)?.[0] ?? '';
    expect(overlay).toMatch(/background:\s*var\(--alloy-shell-canvas\)/);
    expect(overlay).toMatch(/padding:\s*var\(--alloy-shell-gap\)/);
    // The sticker panel draws its own card, so the overlay rule must not wash it into the canvas.
    expect(/\.shell\[data-side='overlay'\] \.side\.sticker-card \{[^}]*\}/.exec(source)?.[0]).toMatch(
      /background:\s*var\(--alloy-card-surface\)/,
    );
  });

  it('keeps a bottom gutter under the composer card on a phone chat', () => {
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/AdaptiveShell.svelte'),
      'utf8',
    );
    // The list screen leaves the shell gap at the bottom; the chat screen matched it only with the
    // safe-area inset, so without one the composer sat flush to the window edge.
    expect(source).toMatch(
      /\.shell\[data-layout='narrow'\]\[data-pane='chat'\] \{\s*padding-bottom:\s*calc\(\s*var\(--alloy-safe-area-bottom\) \+ var\(--alloy-shell-gap\)\s*\);/,
    );
  });

  it('omits the composer for a forum container with no topic', () => {
    const forum = { ...ROOM, id: 'forum-1', name: 'Engineering Forum', is_forum: true } as unknown as RoomSummary;
    roomsStore.rooms = [forum];
    roomsStore.activeRoomId = forum.id;
    const { target } = renderShell(1280);

    const card = target.querySelector<HTMLElement>('.chat')!;
    expect(card.querySelector('.forum-empty')).not.toBeNull();
    expect(target.querySelector('#conversation [data-composer-field]')).toBeNull();
  });
});

describe('AdaptiveShell sticker side panel', () => {
  it('opening room info closes the sticker panel and back, and stays open across room switches', () => {
    const room2 = { ...ROOM, id: 'r2', name: 'Design Chat' } as unknown as RoomSummary;
    roomsStore.rooms = [ROOM, room2];
    roomsStore.activeRoomId = ROOM.id;
    const { target } = renderShell(2560);
    const shell = target.querySelector<HTMLElement>('.shell')!;

    expect(shell.dataset.side).toBe('none');

    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    flushSync();
    expect(shell.dataset.side).toBe('column');
    expect(ui.roomInfoOpen).toBe(false);
    expect(stickerPanel.isOpen).toBe(true);
    expect(target.querySelector('.side')).not.toBeNull();

    // Switching rooms keeps the sticker panel open (unlike RoomInfoPanel).
    roomsStore.select(room2.id);
    flushSync();
    expect(stickerPanel.isOpen).toBe(true);
    expect(shell.dataset.side).toBe('column');

    // Opening room info closes the sticker panel.
    ui.openRoomInfo('info');
    flushSync();
    expect(ui.roomInfoOpen).toBe(true);
    expect(stickerPanel.isOpen).toBe(false);
    expect(shell.dataset.side).toBe('column');

    // Opening sticker panel closes room info.
    stickerPanel.open({ tab: 'emoji', onEmoji: vi.fn() });
    flushSync();
    expect(ui.roomInfoOpen).toBe(false);
    expect(stickerPanel.isOpen).toBe(true);
    expect(shell.dataset.side).toBe('column');
  });

  it('opens the sticker panel in a BottomSheet at 390px phone width instead of the desktop side column', () => {
    (viewport as { isPhone: boolean }).isPhone = true;
    roomsStore.rooms = [ROOM];
    roomsStore.activeRoomId = ROOM.id;
    const { target } = renderShell(390);
    // Open chat pane on phone.
    target.querySelector<HTMLButtonElement>('button[data-room-id="r1"]')!.click();
    flushSync();

    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    flushSync();

    const shell = target.querySelector<HTMLElement>('.shell')!;
    expect(shell.dataset.side).toBe('none');
    expect(document.body.querySelector('.sheet[role="dialog"]')).not.toBeNull();
  });
});
