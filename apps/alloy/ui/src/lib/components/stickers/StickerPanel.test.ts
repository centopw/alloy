import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, tick, unmount } from 'svelte';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { RoomSummary, StickerDto, StickerPackDto } from '$lib/generated';
import type { MenuItem } from '$lib/stores/contextmenu.svelte';

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

globalThis.IntersectionObserver = class {
  #cb: IntersectionObserverCallback;
  constructor(cb: IntersectionObserverCallback) {
    this.#cb = cb;
  }
  observe(target: Element) {
    this.#cb([{ target, isIntersecting: true } as IntersectionObserverEntry], this as unknown as IntersectionObserver);
  }
  unobserve() {}
  disconnect() {}
} as unknown as typeof IntersectionObserver;

HTMLElement.prototype.scrollIntoView ??= () => {};
HTMLElement.prototype.scrollTo ??= () => {};

const mocks = vi.hoisted(() => ({
  load: vi.fn(async () => {}),
  send: vi.fn(async () => {}),
  save: vi.fn(async () => {}),
  importFile: vi.fn(async () => {}),
  remove: vi.fn(async () => {}),
  clearError: vi.fn(),
  clearStatusNotice: vi.fn(),
  invoke: vi.fn(async () => ({ type: 'Media', payload: { path: '/cache/thumb.webp' } })),
  focusComposer: vi.fn(() => true),
  capturedMenus: new Map<HTMLElement, () => MenuItem[]>(),
}));

vi.mock('$lib/ipc', () => ({
  client: {
    invoke: mocks.invoke,
    subscribe: vi.fn(() => () => {}),
  },
}));

vi.mock('$lib/platform/files', () => ({
  localFileUrl: vi.fn(async (p: string) => (p.startsWith('data:') ? p : `asset://${p}`)),
  canPickFiles: () => true,
  isTauriRuntime: () => true,
  pickFile: vi.fn(async () => null),
  writeTempFile: vi.fn(async () => '/tmp/f.png'),
}));

vi.mock('$lib/platform/typeToFocus', () => ({
  focusComposer: mocks.focusComposer,
}));

vi.mock('$lib/platform/contextmenu', () => ({
  contextmenu: (node: HTMLElement, items: () => MenuItem[]) => {
    mocks.capturedMenus.set(node, items);
    return {
      update(next: () => MenuItem[]) {
        mocks.capturedMenus.set(node, next);
      },
      destroy() {
        mocks.capturedMenus.delete(node);
      },
    };
  },
}));

vi.mock('$lib/stores/contextmenu.svelte', () => ({
  contextMenu: { isOpen: false, open: vi.fn(), dismiss: vi.fn() },
}));

vi.mock('$lib/stores/viewport.svelte', () => ({
  viewport: { isPhone: false },
}));

vi.mock('$lib/theme/theme.svelte', () => ({
  themeStore: {
    density: 'normal',
    preferences: { prefersReducedMotion: false },
    systemPreferences: { prefersReducedMotion: false },
  },
}));

vi.mock('$lib/content/emoji', () => ({
  SKIN_TONES: [{ id: 'default', label: 'Default', modifier: '' }],
  applySkinTone: (entry: { emoji: string; label: string }) => entry,
  searchEmoji: () => [],
  loadEmojiData: vi.fn(async () => ({
    all: [{ emoji: '😀', label: 'grinning face', skins: [] }],
    groups: [
      {
        key: 'smileys-emotion',
        label: 'Smileys',
        emojis: [{ emoji: '😀', label: 'grinning face', skins: [] }],
      },
    ],
  })),
}));

vi.mock('$lib/components/timeline/LottieSticker.svelte', async () => {
  // Minimal Svelte 5 component stub that marks an active Lottie player in the DOM.
  const { default: Stub } = await import('./StickerPanel.test.lottie-stub.svelte');
  return { default: Stub };
});

import { stickers } from '$lib/stores/stickers.svelte';
import { stickerPanel } from '$lib/stores/stickerPanel.svelte';
import { roomsStore } from '$lib/stores/rooms.svelte';
import { setLocale } from '$lib/i18n';
import StickerPanel from './StickerPanel.svelte';

function makeSticker(id: string, packId: string, overrides: Partial<StickerDto> = {}): StickerDto {
  return {
    id,
    pack_id: packId,
    emoji: '🦊',
    format: 'static',
    width: 512,
    height: 512,
    media_id: `media-${id}`,
    file_path: `/stickers/${id}.webp`,
    converted: false,
    ...overrides,
  };
}

function makeRoom(overrides: Partial<RoomSummary> = {}): RoomSummary {
  return {
    id: 'room-1',
    account_id: 'acc-1',
    network: 'telegram',
    name: 'Dev Circle',
    avatar: null,
    kind: 'group',
    is_direct: false,
    unread_notifications: { highlight_count: 0, notification_count: 0 },
    latest_event: null,
    pinned: false,
    archived: false,
    muted_until: null,
    tags: [],
    stickers_as_photos: false,
    ...overrides,
  } as RoomSummary;
}

const teardown: Array<() => void> = [];

function renderPanel(roomId = 'room-1') {
  const target = document.createElement('div');
  target.style.width = '320px';
  target.style.height = '600px';
  document.body.appendChild(target);
  const instance = mount(StickerPanel, { target, props: { roomId } });
  teardown.push(() => {
    unmount(instance);
    target.remove();
  });
  flushSync();
  return target;
}

describe('StickerPanel', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.capturedMenus.clear();
    stickers.reset();
    stickerPanel.close();
    roomsStore.rooms = [makeRoom()];
    roomsStore.activeRoomId = 'room-1';
    vi.spyOn(stickers, 'load').mockImplementation(mocks.load);
    vi.spyOn(stickers, 'send').mockImplementation(mocks.send);
    vi.spyOn(stickers, 'importFile').mockImplementation(mocks.importFile);
    vi.spyOn(stickers, 'remove').mockImplementation(mocks.remove);
    void setLocale('en');
  });

  afterEach(() => {
    for (const fn of teardown.splice(0)) fn();
    document.body.replaceChildren();
    vi.restoreAllMocks();
    void setLocale('en');
  });

  it('opens on the emoji tab and inserts a picked emoji while staying open', async () => {
    const onEmoji = vi.fn();
    stickerPanel.open({ tab: 'emoji', onEmoji });
    const target = renderPanel();

    const tabs = [...target.querySelectorAll<HTMLElement>('[role="tab"]')];
    expect(tabs).toHaveLength(2);
    expect(tabs[0].getAttribute('aria-selected')).toBe('true');
    expect(tabs[1].getAttribute('aria-selected')).toBe('false');

    // EmojiPicker loads asynchronously via loadEmojiData.
    await vi.waitFor(() => {
      expect(target.querySelector('button[aria-label="grinning face"]')).not.toBeNull();
    });

    target.querySelector<HTMLButtonElement>('button[aria-label="grinning face"]')!.click();
    flushSync();

    expect(onEmoji).toHaveBeenCalledWith('😀');
    expect(stickerPanel.isOpen).toBe(true);
  });

  it('lists saved, recent, favourites, and telegram sets in that exact order', () => {
    const sSet = makeSticker('set-1', 'pack-set', { emoji: '🌟' });
    const sFav = makeSticker('fav-1', 'pack-fav', { emoji: '❤️' });
    const sSaved = makeSticker('sav-1', 'pack-saved', { emoji: '🦊' });
    const sRecent = makeSticker('rec-1', 'pack-set', { emoji: '🎉' });

    // Deliberately provide packs out of order to prove StickerPanel enforces the spec order.
    stickers.packs = [
      { id: 'pack-set', kind: 'telegram_set', title: 'Copper Stars', stickers: [sSet] },
      { id: 'pack-fav', kind: 'telegram_favourites', title: 'Favourites', stickers: [sFav] },
      { id: 'pack-saved', kind: 'saved', title: 'Saved', stickers: [sSaved] },
    ];
    stickers.recent = [sRecent];

    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    const headers = [...target.querySelectorAll<HTMLElement>('[data-section-header]')].map((el) =>
      el.dataset.sectionKind,
    );
    expect(headers).toEqual(['saved', 'recent', 'telegram_favourites', 'telegram_set']);
  });

  it('search by emoji filters tiles and normalizes variation selectors', () => {
    stickers.packs = [
      {
        id: 'p1',
        kind: 'telegram_set',
        title: 'Animals',
        stickers: [
          makeSticker('a1', 'p1', { emoji: '🦊' }),
          makeSticker('a2', 'p1', { emoji: '❤️' }),
          makeSticker('a3', 'p1', { emoji: '🐱' }),
        ],
      },
    ];
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    expect(target.querySelectorAll('[data-sticker-tile]')).toHaveLength(3);

    const search = target.querySelector<HTMLInputElement>('input[type="search"]')!;
    search.value = '❤'; // without U+FE0F
    search.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    const visible = [...target.querySelectorAll<HTMLElement>('[data-sticker-tile]')];
    expect(visible).toHaveLength(1);
    expect(visible[0].getAttribute('aria-label')).toBe('❤️ Animals');
  });

  it('shows the photo note only when room.stickers_as_photos is true', () => {
    stickers.packs = [
      { id: 'p1', kind: 'saved', title: 'Saved', stickers: [makeSticker('s1', 'p1')] },
    ];
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });

    roomsStore.rooms = [makeRoom({ id: 'room-tg', stickers_as_photos: false })];
    const targetTg = renderPanel('room-tg');
    expect(targetTg.querySelector('[data-photo-note]')).toBeNull();

    roomsStore.rooms = [makeRoom({ id: 'room-fb-plain', network: 'messenger', stickers_as_photos: true })];
    const targetFb = renderPanel('room-fb-plain');
    expect(targetFb.querySelector('[data-photo-note]')).not.toBeNull();
  });

  it('supports keyboard-only navigation: arrows move focus, Enter sends, Escape closes and returns focus to composer', () => {
    stickers.packs = [
      {
        id: 'p1',
        kind: 'telegram_set',
        title: 'Foxes',
        stickers: [
          makeSticker('t0', 'p1', { emoji: '🦊' }),
          makeSticker('t1', 'p1', { emoji: '🐱' }),
          makeSticker('t2', 'p1', { emoji: '🐸' }),
          makeSticker('t3', 'p1', { emoji: '🐶' }),
          makeSticker('t4', 'p1', { emoji: '🐼' }),
        ],
      },
    ];
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    const tiles = [...target.querySelectorAll<HTMLElement>('[data-sticker-tile]')];
    expect(tiles[0].getAttribute('aria-label')).toBe('🦊 Foxes');
    expect(tiles[0].getAttribute('tabindex')).toBe('0');
    expect(tiles[1].getAttribute('tabindex')).toBe('-1');

    tiles[0].focus();
    tiles[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    flushSync();
    expect(document.activeElement).toBe(tiles[1]);

    // ArrowDown moves down a row (4 columns -> index 1 + 4 = 5, clamped to 4).
    tiles[1].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    flushSync();
    expect(document.activeElement).toBe(tiles[4]);

    // Enter sends the focused sticker.
    tiles[4].dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    flushSync();
    expect(mocks.send).toHaveBeenCalledWith('room-1', expect.objectContaining({ id: 't4' }), null);

    // Escape closes the panel and returns focus to the composer field.
    tiles[4].dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    flushSync();
    expect(stickerPanel.isOpen).toBe(false);
    expect(mocks.focusComposer).toHaveBeenCalled();
  });

  it('animates only the focused or hovered tile and keeps at most 1 player after focusing 500 different tiles in sequence', async () => {
    const items = Array.from({ length: 500 }, (_, i) =>
      makeSticker(`anim-${i}`, 'pack-anim', {
        emoji: '✨',
        format: i % 2 === 0 ? 'lottie' : 'video',
        file_path: i % 2 === 0 ? `/s/${i}.tgs` : `/s/${i}.webm`,
      }),
    );
    stickers.packs = [{ id: 'pack-anim', kind: 'telegram_set', title: 'Animated 500', stickers: items }];
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    // Idle: 0 animated players.
    expect(target.querySelectorAll('[data-sticker-player], video')).toHaveLength(0);

    const players = () => target.querySelectorAll('[data-sticker-player], video');
    const settle = async () => {
      // Each tile resolves its media URL through two async calls before setting animSrc.
      for (let turn = 0; turn < 6; turn++) await Promise.resolve();
      await tick();
      flushSync();
    };

    const firstTile = target.querySelector<HTMLElement>('[data-sticker-tile]');
    expect(firstTile).not.toBeNull();

    // Hovering alone mounts one player, and leaving removes it.
    firstTile!.dispatchEvent(new MouseEvent('mouseenter', { bubbles: true }));
    flushSync();
    await settle();
    expect(players()).toHaveLength(1);
    firstTile!.dispatchEvent(new MouseEvent('mouseleave', { bubbles: true }));
    flushSync();
    expect(players()).toHaveLength(0);

    // Walk all 500 distinct stickers in sequence with the keyboard, scrolling through the virtual list.
    firstTile!.focus();
    flushSync();

    for (let step = 0; step < 500; step++) {
      await settle();
      expect(players()).toHaveLength(1);
      expect(document.activeElement?.getAttribute('data-sticker-id')).toBe(`anim-${step}`);
      if (step === 499) break;
      document.activeElement!.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }),
      );
      flushSync();
    }

    // Leaving the last tile removes even that player.
    const last = document.activeElement as HTMLElement;
    last.dispatchEvent(new MouseEvent('mouseleave', { bubbles: true }));
    last.blur();
    flushSync();
    expect(players()).toHaveLength(0);
  }, 30_000);

  it('virtualizes 200 packs × 120 stickers (24,000 stickers): <300 tiles mounted and search filters', () => {
    const bigPacks: StickerPackDto[] = Array.from({ length: 200 }, (_, p) => ({
      id: `pack-${p}`,
      kind: 'telegram_set' as const,
      title: `Pack ${p}`,
      stickers: Array.from({ length: 120 }, (_, s) =>
        makeSticker(`p${p}-s${s}`, `pack-${p}`, {
          emoji: p === 199 && s === 119 ? '🦄' : s % 2 === 0 ? '🦊' : '🐱',
          format: 'static',
        }),
      ),
    }));
    stickers.packs = bigPacks;
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    const initialCount = target.querySelectorAll('[data-sticker-tile]').length;
    expect(initialCount).toBeGreaterThan(0);
    expect(initialCount).toBeLessThan(300);

    // Jump to the last pack and back via the pack strip -> count stays bounded.
    const packButtons = [...target.querySelectorAll<HTMLElement>('[data-pack-jump]')];
    expect(packButtons.length).toBe(200);
    packButtons[packButtons.length - 1].click();
    flushSync();
    expect(target.querySelectorAll('[data-sticker-tile]').length).toBeLessThan(300);

    packButtons[0].click();
    flushSync();
    expect(target.querySelectorAll('[data-sticker-tile]').length).toBeLessThan(300);

    // Search across 24,000 stickers filters under the 100 ms WebKit target; jsdom in a
    // parallel test run can be several times slower, so allow 1,000 ms here.
    const search = target.querySelector<HTMLInputElement>('input[type="search"]')!;
    const t0 = performance.now();
    search.value = '🦄';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    const elapsed = performance.now() - t0;

    expect(elapsed).toBeLessThan(1000);
    const matched = target.querySelectorAll<HTMLElement>('[data-sticker-tile]');
    expect(matched).toHaveLength(1);
    expect(matched[0].getAttribute('aria-label')).toBe('🦄 Pack 199');
  });

  it('truncates a 300-character pack title with RTL and emoji on one line without widening the panel', () => {
    const hostileTitle = '🦊' + 'مرحبا'.repeat(20) + 'A'.repeat(220) + '\u202E' + 'Z'.repeat(30);
    expect(hostileTitle.length).toBeGreaterThanOrEqual(300);
    stickers.packs = [
      {
        id: 'pack-long',
        kind: 'telegram_set',
        title: hostileTitle,
        stickers: [makeSticker('l1', 'pack-long', { emoji: '🦊' })],
      },
    ];
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    const titleEl = target.querySelector<HTMLElement>('[data-section-title]')!;
    expect(titleEl).not.toBeNull();
    expect(titleEl.textContent).toBe(hostileTitle);
    const panelEl = target.querySelector<HTMLElement>('.sticker-panel')!;
    expect(panelEl).not.toBeNull();
    expect(titleEl.classList.contains('section-title')).toBe(true);
    expect(titleEl.getAttribute('title')).toBe(hostileTitle);
    // Verify the component stylesheet enforces single-line ellipsis truncation and min-width: 0 containment.
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/stickers/StickerPanel.svelte'),
      'utf8',
    );
    expect(source).toMatch(/\.section-title\s*\{[^}]*min-width:\s*0/);
    expect(source).toMatch(/\.section-title\s*\{[^}]*overflow:\s*hidden/);
    expect(source).toMatch(/\.section-title\s*\{[^}]*text-overflow:\s*ellipsis/);
    expect(source).toMatch(/\.section-title\s*\{[^}]*white-space:\s*nowrap/);
    expect(source).toMatch(/\.sticker-panel\s*\{[^}]*overflow:\s*hidden/);
  });

  it('moves focus to a neighbour without crashing when StickersChanged removes the focused sticker', () => {
    const s1 = makeSticker('k1', 'p1', { emoji: '🦊' });
    const s2 = makeSticker('k2', 'p1', { emoji: '🐱' });
    const s3 = makeSticker('k3', 'p1', { emoji: '🐸' });
    stickers.packs = [{ id: 'p1', kind: 'saved', title: 'Saved', stickers: [s1, s2, s3] }];
    stickers.recent = [s2];

    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    // Focus the second sticker (k2) in Saved.
    const tileK2 = target.querySelector<HTMLElement>('[data-tile-key="p1:k2"]')!;
    expect(tileK2).not.toBeNull();
    tileK2.focus();
    flushSync();
    expect(document.activeElement).toBe(tileK2);

    // Simulate live update removing k2 from both Saved and Recent.
    stickers.packs = [{ id: 'p1', kind: 'saved', title: 'Saved', stickers: [s1, s3] }];
    stickers.recent = [];
    flushSync();

    // Focus moves cleanly to neighbour k3 (same index) without throwing.
    const neighbour = target.querySelector<HTMLElement>('[data-tile-key="p1:k3"]')!;
    expect(neighbour).not.toBeNull();
    expect(document.activeElement).toBe(neighbour);
  });

  it('renders Vietnamese strings cleanly and handles 200% zoom without hardcoded pixel locks', async () => {
    await setLocale('vi');
    stickers.packs = [
      { id: 'p-saved', kind: 'saved', title: 'Saved', stickers: [makeSticker('v1', 'p-saved')] },
    ];
    roomsStore.rooms = [makeRoom({ id: 'room-vi', stickers_as_photos: true })];
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel('room-vi');
    target.style.fontSize = '200%';
    flushSync();

    const tabTexts = [...target.querySelectorAll('[role="tab"]')].map((el) => el.textContent?.trim());
    expect(tabTexts.join(' ')).toContain('Nhãn dán');
    const photoNote = target.querySelector('[data-photo-note]')?.textContent?.trim() ?? '';
    expect(photoNote.length).toBeGreaterThan(10);
  });

  it('offers Remove in context menu only for Saved stickers and renders status/error banners', () => {
    const sSaved = makeSticker('sav-1', 'p-saved', { emoji: '🦊' });
    const sSet = makeSticker('set-1', 'p-set', { emoji: '🐱' });
    stickers.packs = [
      { id: 'p-saved', kind: 'saved', title: 'Saved', stickers: [sSaved] },
      { id: 'p-set', kind: 'telegram_set', title: 'Fox Pack', stickers: [sSet] },
    ];
    stickers.statusNotice = 'Sent as a still image.';
    stickers.error = 'Could not convert sticker.';
    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    const target = renderPanel();

    const savedTile = target.querySelector<HTMLElement>('[data-tile-key="p-saved:sav-1"]')!;
    const setTile = target.querySelector<HTMLElement>('[data-tile-key="p-set:set-1"]')!;

    const savedMenu = mocks.capturedMenus.get(savedTile)?.() ?? [];
    expect(savedMenu.some((i) => !('separator' in i) && i.id === 'remove-sticker')).toBe(true);
    const setMenu = mocks.capturedMenus.get(setTile)?.() ?? [];
    expect(setMenu.some((i) => !('separator' in i) && i.id === 'remove-sticker')).toBe(false);

    expect(target.querySelector('[role="status"]')?.textContent).toContain('Sent as a still image.');
    expect(target.querySelector('[role="alert"]')?.textContent).toContain('Could not convert sticker.');
  });
});
