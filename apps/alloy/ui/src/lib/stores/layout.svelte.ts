/**
 * Persisted widths for the resizable columns of the main layout. Widths are clamped to fixed
 * limits on every write and on every load, so a stale or hand-edited value cannot break the layout.
 */

export const LEGACY_LAYOUT_STORAGE_KEY = 'alloy.layout.v1';
export const LAYOUT_STORAGE_KEY = 'alloy.layout.v2';

export const LAYOUT_LIMITS = {
  sidebarWidth: { min: 280, max: 440, default: 348 },
  detailsWidth: { min: 320, max: 420, default: 380 },
} as const;

/** Width of the desktop chat list when collapsed into its compact avatar rail. */
export const SIDEBAR_RAIL_WIDTH = 72;

export type LayoutKey = keyof typeof LAYOUT_LIMITS;

export interface LayoutStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** Clamp a width to its limits and round it to whole pixels. Non-finite input yields the default. */
export function clampLayoutWidth(name: LayoutKey, value: number): number {
  const { min, max, default: fallback } = LAYOUT_LIMITS[name];
  if (!Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, Math.round(value)));
}

function defaultStorage(): LayoutStorage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export class LayoutStore {
  #storage: LayoutStorage | null;

  sidebarWidth = $state<number>(LAYOUT_LIMITS.sidebarWidth.default);
  detailsWidth = $state<number>(LAYOUT_LIMITS.detailsWidth.default);
  /** Desktop shows the compact avatar rail while collapsed; the stored width survives for expanding. */
  sidebarCollapsed = $state(false);

  constructor(storage: LayoutStorage | null = defaultStorage()) {
    this.#storage = storage;
    this.#load();
  }

  /** Set one width, clamped to its limits, and persist the layout. */
  set(name: LayoutKey, value: number): void {
    this[name] = clampLayoutWidth(name, value);
    this.#write();
  }

  /** Collapse the room list to its rail or expand it back, keeping its width for when it comes back. */
  setSidebarCollapsed(collapsed: boolean): void {
    this.sidebarCollapsed = collapsed;
    this.#write();
  }

  toggleSidebar(): void {
    this.setSidebarCollapsed(!this.sidebarCollapsed);
  }

  /** Restore the default widths and show the room list again; forget the stored layout. */
  reset(): void {
    this.sidebarWidth = LAYOUT_LIMITS.sidebarWidth.default;
    this.detailsWidth = LAYOUT_LIMITS.detailsWidth.default;
    this.sidebarCollapsed = false;
    try {
      this.#storage?.removeItem(LAYOUT_STORAGE_KEY);
      this.#storage?.removeItem(LEGACY_LAYOUT_STORAGE_KEY);
    } catch (err) {
      console.warn('[layout] could not clear stored layout', err);
    }
  }

  #load(): void {
    const raw = this.#read(LAYOUT_STORAGE_KEY);
    if (raw !== null) {
      const data = this.#parse(raw);
      if (!data) return;
      this.sidebarWidth = clampLayoutWidth(
        'sidebarWidth',
        typeof data.sidebarWidth === 'number' ? data.sidebarWidth : Number.NaN,
      );
      this.detailsWidth = clampLayoutWidth(
        'detailsWidth',
        typeof data.detailsWidth === 'number' ? data.detailsWidth : Number.NaN,
      );
      this.sidebarCollapsed = data.sidebarCollapsed === true;
      return;
    }

    // Carry over detailsWidth and sidebarCollapsed from v1 while upgrading the old narrow chat
    // list width to the Copper Fluent default.
    const legacyRaw = this.#read(LEGACY_LAYOUT_STORAGE_KEY);
    if (legacyRaw === null) return;
    const legacy = this.#parse(legacyRaw);
    if (!legacy) return;
    this.sidebarWidth = LAYOUT_LIMITS.sidebarWidth.default;
    this.detailsWidth = clampLayoutWidth(
      'detailsWidth',
      typeof legacy.detailsWidth === 'number' ? legacy.detailsWidth : Number.NaN,
    );
    this.sidebarCollapsed = legacy.sidebarCollapsed === true;
    this.#write();
  }

  #parse(raw: string): Partial<Record<LayoutKey | 'sidebarCollapsed', unknown>> | null {
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      console.warn('[layout] ignoring corrupt stored layout');
      return null;
    }
    if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
      console.warn('[layout] ignoring corrupt stored layout');
      return null;
    }
    return parsed as Partial<Record<LayoutKey | 'sidebarCollapsed', unknown>>;
  }

  #read(key: string): string | null {
    try {
      return this.#storage?.getItem(key) ?? null;
    } catch (err) {
      console.warn('[layout] could not read stored layout', err);
      return null;
    }
  }

  #write(): void {
    const data = {
      sidebarWidth: this.sidebarWidth,
      detailsWidth: this.detailsWidth,
      sidebarCollapsed: this.sidebarCollapsed,
    };
    try {
      this.#storage?.setItem(LAYOUT_STORAGE_KEY, JSON.stringify(data));
    } catch (err) {
      console.warn('[layout] could not persist layout', err);
    }
  }
}

export const layout = new LayoutStore();
