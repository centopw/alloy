import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  createLazyCatalog,
  formatMessage,
  LOCALE_STORAGE_KEY,
} from './core';

describe('createLazyCatalog', () => {
  const enSource = [
    'greeting = Hello',
    'fallback-only = English fallback',
    'count-msg = { $count } items',
  ].join('\n');

  const viSource = [
    'greeting = Xin chào',
  ].join('\n');

  it('keeps en and rtl available synchronously without calling non-default loaders', () => {
    const viLoader = vi.fn(async () => viSource);
    const catalog = createLazyCatalog(enSource, { vi: viLoader });

    expect(catalog.has('en')).toBe(true);
    expect(catalog.has('rtl')).toBe(true);
    expect(catalog.has('vi')).toBe(false);
    expect(viLoader).not.toHaveBeenCalled();

    expect(formatMessage(catalog.get('en'), 'en', 'greeting')).toBe('Hello');
    expect(formatMessage(catalog.get('rtl'), 'rtl', 'greeting')).toBe('⟦Hello⟧');
    // Unloaded non-default locale falls back to English instead of returning raw keys.
    expect(formatMessage(catalog.get('vi'), 'vi', 'greeting')).toBe('Hello');
  });

  it('loads a non-default locale once, caches it, and falls back to English for missing keys', async () => {
    const viLoader = vi.fn(async () => viSource);
    const catalog = createLazyCatalog(enSource, { vi: viLoader });

    const [first, second] = await Promise.all([catalog.load('vi'), catalog.load('vi')]);
    expect(first).toBe(second);
    expect(viLoader).toHaveBeenCalledTimes(1);
    expect(catalog.has('vi')).toBe(true);

    // Subsequent calls hit the cache without re-invoking the loader.
    await catalog.load('vi');
    expect(viLoader).toHaveBeenCalledTimes(1);

    expect(formatMessage(catalog.get('vi'), 'vi', 'greeting')).toBe('Xin chào');
    expect(formatMessage(catalog.get('vi'), 'vi', 'fallback-only')).toBe('English fallback');
    expect(formatMessage(catalog.get('vi'), 'vi', 'count-msg', { count: 3 })).toBe('3 items');
  });

  it('allows retrying after a failed locale load while keeping English fallback intact', async () => {
    let attempts = 0;
    const viLoader = vi.fn(async () => {
      attempts += 1;
      if (attempts === 1) throw new Error('network error');
      return viSource;
    });
    const catalog = createLazyCatalog(enSource, { vi: viLoader });

    await expect(catalog.load('vi')).rejects.toThrow('network error');
    expect(catalog.has('vi')).toBe(false);
    expect(formatMessage(catalog.get('vi'), 'vi', 'greeting')).toBe('Hello');

    await catalog.load('vi');
    expect(catalog.has('vi')).toBe(true);
    expect(formatMessage(catalog.get('vi'), 'vi', 'greeting')).toBe('Xin chào');
    expect(viLoader).toHaveBeenCalledTimes(2);
  });
});

describe('i18n.svelte.ts lazy locale loading', () => {
  afterEach(() => {
    window.localStorage.removeItem(LOCALE_STORAGE_KEY);
    vi.resetModules();
  });

  it('starts with vi from localStorage, loads vi.ftl on demand, and renders Vietnamese copy', async () => {
    window.localStorage.setItem(LOCALE_STORAGE_KEY, 'vi');
    vi.resetModules();

    const i18n = await import('./i18n.svelte');
    expect(i18n.currentLocale()).toBe('vi');

    await i18n.ensureLocaleLoaded();
    expect(i18n.isLocaleLoaded('vi')).toBe(true);
    expect(i18n.t('common-settings')).toBe('Cài đặt');
    expect(document.documentElement.lang).toBe('vi');
    expect(document.documentElement.dataset.locale).toBe('vi');
  });

  it('switches to vi at runtime via setLocale and persists to localStorage', async () => {
    window.localStorage.removeItem(LOCALE_STORAGE_KEY);
    vi.resetModules();

    const i18n = await import('./i18n.svelte');
    expect(i18n.currentLocale()).toBe('en');
    expect(i18n.isLocaleLoaded('en')).toBe(true);
    expect(i18n.isLocaleLoaded('vi')).toBe(false);
    expect(i18n.t('common-settings')).toBe('Settings');

    await i18n.setLocale('vi');
    expect(i18n.currentLocale()).toBe('vi');
    expect(i18n.isLocaleLoaded('vi')).toBe(true);
    expect(i18n.t('common-settings')).toBe('Cài đặt');
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('vi');

    await i18n.setLocale('en');
    expect(i18n.currentLocale()).toBe('en');
    expect(i18n.t('common-settings')).toBe('Settings');
  });
});
