import { describe, expect, it, vi } from 'vitest';
import {
  clampLayoutWidth,
  LAYOUT_LIMITS,
  LAYOUT_STORAGE_KEY,
  LEGACY_LAYOUT_STORAGE_KEY,
  LayoutStore,
  type LayoutStorage,
} from './layout.svelte';

function memoryStorage(initial: Record<string, string> = {}): LayoutStorage & {
  data: Map<string, string>;
} {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value);
    },
    removeItem: (key) => {
      data.delete(key);
    },
  };
}

describe('clampLayoutWidth', () => {
  it('uses the Copper Fluent chat list limits (280..440, default 348)', () => {
    expect(LAYOUT_STORAGE_KEY).toBe('alloy.layout.v2');
    expect(LEGACY_LAYOUT_STORAGE_KEY).toBe('alloy.layout.v1');
    expect(LAYOUT_LIMITS.sidebarWidth).toEqual({ min: 280, max: 440, default: 348 });
  });

  it('clamps to limits and rounds to whole pixels', () => {
    expect(clampLayoutWidth('sidebarWidth', 10)).toBe(LAYOUT_LIMITS.sidebarWidth.min);
    expect(clampLayoutWidth('sidebarWidth', 240)).toBe(LAYOUT_LIMITS.sidebarWidth.min);
    expect(clampLayoutWidth('sidebarWidth', 9999)).toBe(LAYOUT_LIMITS.sidebarWidth.max);
    expect(clampLayoutWidth('sidebarWidth', 350.6)).toBe(351);
    expect(clampLayoutWidth('detailsWidth', 380.6)).toBe(381);
  });

  it('falls back to the default for non-finite values', () => {
    expect(clampLayoutWidth('sidebarWidth', Number.NaN)).toBe(LAYOUT_LIMITS.sidebarWidth.default);
    expect(clampLayoutWidth('detailsWidth', Number.NaN)).toBe(LAYOUT_LIMITS.detailsWidth.default);
    expect(clampLayoutWidth('detailsWidth', Number.POSITIVE_INFINITY)).toBe(
      LAYOUT_LIMITS.detailsWidth.default,
    );
  });
});

describe('LayoutStore', () => {
  it('starts from defaults when nothing is stored', () => {
    const store = new LayoutStore(memoryStorage());
    expect(store.sidebarWidth).toBe(348);
    expect(store.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.default);
    expect(store.sidebarCollapsed).toBe(false);
  });

  it('migrates v1 storage by carrying over detailsWidth and sidebarCollapsed while resetting old narrow sidebarWidth', () => {
    const storage = memoryStorage({
      [LEGACY_LAYOUT_STORAGE_KEY]: JSON.stringify({
        sidebarWidth: 240,
        detailsWidth: 405,
        sidebarCollapsed: true,
      }),
    });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(348);
    expect(store.detailsWidth).toBe(405);
    expect(store.sidebarCollapsed).toBe(true);
    // Persisted into v2 so future loads read v2 directly.
    expect(storage.data.has(LAYOUT_STORAGE_KEY)).toBe(true);
    expect(JSON.parse(storage.data.get(LAYOUT_STORAGE_KEY)!)).toEqual({
      sidebarWidth: 348,
      detailsWidth: 405,
      sidebarCollapsed: true,
    });
  });

  it('clamps out-of-range v1 detailsWidth and ignores invalid v1 sidebarCollapsed during migration', () => {
    const storage = memoryStorage({
      [LEGACY_LAYOUT_STORAGE_KEY]: JSON.stringify({
        sidebarWidth: 200,
        detailsWidth: 99999,
        sidebarCollapsed: 'yes',
      }),
    });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(348);
    expect(store.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.max);
    expect(store.sidebarCollapsed).toBe(false);
  });

  it('prefers v2 over v1 when both exist', () => {
    const storage = memoryStorage({
      [LEGACY_LAYOUT_STORAGE_KEY]: JSON.stringify({
        sidebarWidth: 220,
        detailsWidth: 330,
        sidebarCollapsed: true,
      }),
      [LAYOUT_STORAGE_KEY]: JSON.stringify({
        sidebarWidth: 410,
        detailsWidth: 360,
        sidebarCollapsed: false,
      }),
    });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(410);
    expect(store.detailsWidth).toBe(360);
    expect(store.sidebarCollapsed).toBe(false);
  });

  it('ignores corrupt v1 JSON safely and falls back to defaults', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const storage = memoryStorage({ [LEGACY_LAYOUT_STORAGE_KEY]: '{corrupt' });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(348);
    expect(store.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.default);
    expect(store.sidebarCollapsed).toBe(false);
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });

  it('ignores non-object JSON arrays in v1 and v2', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const s1 = new LayoutStore(memoryStorage({ [LAYOUT_STORAGE_KEY]: '[1,2,3]' }));
    const s2 = new LayoutStore(memoryStorage({ [LEGACY_LAYOUT_STORAGE_KEY]: 'null' }));
    expect(s1.sidebarWidth).toBe(348);
    expect(s2.sidebarWidth).toBe(348);
    warn.mockRestore();
  });

  it('persists the collapsed sidebar and restores it', () => {
    const storage = memoryStorage();
    const store = new LayoutStore(storage);
    store.setSidebarCollapsed(true);
    expect(store.sidebarCollapsed).toBe(true);

    const reloaded = new LayoutStore(storage);
    expect(reloaded.sidebarCollapsed).toBe(true);
    expect(reloaded.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.default);
  });

  it('toggles the sidebar', () => {
    const store = new LayoutStore(memoryStorage());
    store.toggleSidebar();
    expect(store.sidebarCollapsed).toBe(true);
    store.toggleSidebar();
    expect(store.sidebarCollapsed).toBe(false);
  });

  it('treats a non-boolean stored collapse value as expanded', () => {
    const storage = memoryStorage({
      [LAYOUT_STORAGE_KEY]: JSON.stringify({ sidebarCollapsed: 'yes' }),
    });
    expect(new LayoutStore(storage).sidebarCollapsed).toBe(false);
  });

  it('clamps and persists widths, and a new store reads them back', () => {
    const storage = memoryStorage();
    const store = new LayoutStore(storage);
    store.set('sidebarWidth', 9999);
    expect(store.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.max);

    const reloaded = new LayoutStore(storage);
    expect(reloaded.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.max);
    expect(reloaded.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.default);
    expect(storage.data.has(LAYOUT_STORAGE_KEY)).toBe(true);
  });

  it('clamps out-of-range stored values on load', () => {
    const storage = memoryStorage({
      [LAYOUT_STORAGE_KEY]: JSON.stringify({ sidebarWidth: 1, detailsWidth: 99999 }),
    });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.min);
    expect(store.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.max);
  });

  it('uses defaults for stored values that are not numbers', () => {
    const storage = memoryStorage({
      [LAYOUT_STORAGE_KEY]: JSON.stringify({ sidebarWidth: 'wide', detailsWidth: null }),
    });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.default);
    expect(store.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.default);
  });

  it('ignores corrupt JSON and warns', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const storage = memoryStorage({ [LAYOUT_STORAGE_KEY]: '{not json' });
    const store = new LayoutStore(storage);
    expect(store.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.default);
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
  });

  it('reset restores defaults and removes both v2 and legacy v1 stored layouts', () => {
    const storage = memoryStorage({
      [LEGACY_LAYOUT_STORAGE_KEY]: JSON.stringify({ detailsWidth: 410, sidebarCollapsed: true }),
    });
    const store = new LayoutStore(storage);
    store.set('detailsWidth', 500);
    store.setSidebarCollapsed(true);
    store.reset();
    expect(store.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.default);
    expect(store.sidebarCollapsed).toBe(false);
    expect(storage.data.has(LAYOUT_STORAGE_KEY)).toBe(false);
    expect(storage.data.has(LEGACY_LAYOUT_STORAGE_KEY)).toBe(false);
    // Reconstructing after reset does not re-migrate old v1 data.
    const reloaded = new LayoutStore(storage);
    expect(reloaded.sidebarCollapsed).toBe(false);
    expect(reloaded.detailsWidth).toBe(LAYOUT_LIMITS.detailsWidth.default);
  });

  it('keeps working in memory when storage throws', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const broken: LayoutStorage = {
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('quota');
      },
      removeItem: () => {
        throw new Error('denied');
      },
    };
    const store = new LayoutStore(broken);
    expect(store.sidebarWidth).toBe(LAYOUT_LIMITS.sidebarWidth.default);
    expect(() => store.set('sidebarWidth', 360)).not.toThrow();
    expect(store.sidebarWidth).toBe(360);
    expect(() => store.reset()).not.toThrow();
    warn.mockRestore();
  });

  it('works without storage at all', () => {
    const store = new LayoutStore(null);
    store.set('sidebarWidth', 320);
    expect(store.sidebarWidth).toBe(320);
  });
});
