import {
  createLazyCatalog,
  DEFAULT_LOCALE,
  direction,
  formatMessage,
  isLocale,
  LOCALE_STORAGE_KEY,
  resolveLocale,
  type Locale,
  type MessageArgs,
} from './core';
import en from './en.ftl?raw';

const catalog = createLazyCatalog(en, {
  vi: () => import('./vi.ftl?raw').then((mod) => mod.default),
});

/** `?locale=` is a QA/verification override (used for the RTL pseudo-locale), dev builds only. */
function queryLocale(): string | null {
  if (!import.meta.env.DEV || typeof window === 'undefined') return null;
  return new URLSearchParams(window.location.search).get('locale');
}

function readStoredLocale(): string | null {
  if (typeof window === 'undefined') return null;
  try {
    return window.localStorage.getItem(LOCALE_STORAGE_KEY);
  } catch {
    return null;
  }
}

function browserLanguages(): readonly string[] {
  if (typeof navigator === 'undefined') return [];
  return navigator.languages?.length ? navigator.languages : [navigator.language];
}

function initialLocale(): Locale {
  if (typeof window === 'undefined') return 'en';
  const override = queryLocale();
  if (override && isLocale(override)) return override;
  return resolveLocale({ stored: readStoredLocale(), languages: browserLanguages() });
}

const state = $state<{ locale: Locale; revision: number }>({
  locale: initialLocale(),
  revision: 0,
});

/**
 * Applies the locale to the document. `dir` and `lang` are read by CSS (`[dir='rtl']`) and by
 * assistive tech, and are the only place the locale touches the DOM directly.
 */
function applyToDocument(locale: Locale) {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  root.lang = locale === 'rtl' ? 'en' : locale;
  root.dir = direction(locale);
  root.dataset.locale = locale;
}

applyToDocument(state.locale);

/** True when the catalog for `locale` (defaulting to the active locale) is already loaded. */
export function isLocaleLoaded(locale: Locale = state.locale): boolean {
  return catalog.has(locale);
}

/**
 * Loads the catalog for `locale` (defaulting to the active locale) if it is not yet cached, and
 * bumps the reactive revision so templates re-render once translations arrive.
 */
export async function ensureLocaleLoaded(locale: Locale = state.locale): Promise<void> {
  if (catalog.has(locale)) return;
  try {
    await catalog.load(locale);
    state.revision += 1;
  } catch (err) {
    console.warn(`[i18n] failed to load locale "${locale}", falling back to "${DEFAULT_LOCALE}"`, err);
  }
}

// Start fetching a non-default startup locale immediately so it resolves alongside session boot.
if (typeof window !== 'undefined' && !catalog.has(state.locale)) {
  void ensureLocaleLoaded(state.locale);
}

/** Current locale. Reading it inside a template makes the template re-render on a switch. */
export function currentLocale(): Locale {
  return state.locale;
}

export function localeDirection(): 'ltr' | 'rtl' {
  return direction(state.locale);
}

let latestSwitch = 0;

/**
 * Switches the locale live: loads the target catalog on demand if needed, then updates reactive
 * state so every message already on screen re-renders. When the target catalog is already cached
 * (`en`, `rtl`, or a previously loaded locale), the switch applies synchronously.
 */
export async function setLocale(locale: Locale): Promise<void> {
  const switchId = ++latestSwitch;
  if (!catalog.has(locale)) {
    try {
      await catalog.load(locale);
    } catch (err) {
      console.warn(`[i18n] failed to load locale "${locale}", falling back to "${DEFAULT_LOCALE}"`, err);
    }
  }
  if (switchId !== latestSwitch) return;
  state.locale = locale;
  state.revision += 1;
  applyToDocument(locale);
  try {
    window.localStorage.setItem(LOCALE_STORAGE_KEY, locale);
  } catch {
    // Storage can be unavailable (private mode, embedded webview); the switch still applies.
  }
}

/** Formats a message id for the current locale. */
export function t(id: string, args?: MessageArgs): string {
  void state.revision;
  return formatMessage(catalog.get(state.locale), state.locale, id, args);
}

/** Exposed for tests and for scripts that pre-format a batch outside a component. */
export function formatFor(locale: Locale, id: string, args?: MessageArgs): string {
  void state.revision;
  return formatMessage(catalog.get(locale), locale, id, args);
}
