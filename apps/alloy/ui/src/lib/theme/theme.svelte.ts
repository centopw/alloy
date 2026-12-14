/**
 * Theme management system for Alloy.
 *
 * Features:
 * - Reactive runes store: activeTheme, themeMode, density, followSystem
 * - localStorage persistence (alloy.theme.v1)
 * - System preference tracking (prefers-color-scheme, prefers-contrast, prefers-reduced-motion)
 * - Custom theme injection via loadCustomTheme(css)
 * - Automatic <html> attribute application (data-theme, data-theme-mode, data-density, data-reduced-motion)
 *
 * Usage:
 *   import { themeStore } from '$lib/theme/theme.svelte';
 *
 *   // In a Svelte component
 *   <script>
 *     import { themeStore } from '$lib/theme/theme.svelte';
 *
 *     $effect(() => {
 *       console.log("Current theme:", themeStore.activeTheme);
 *     });
 *   </script>
 */

import themesManifest from "./generated/themes.json";

export type Theme =
  | "alloy-light"
  | "solarized-sand"
  | "alloy-dark"
  | "midnight-ocean"
  | "nord-frost"
  | "dracula-night"
  | "catppuccin-mocha"
  | "rose-pine"
  | "emerald-forest"
  | "tokyo-sunset"
  | "alloy-amoled"
  | "cyber-amoled";
export type ThemeMode = "light" | "dark" | "amoled";
export type Density = "compact" | "normal" | "cozy";

const DEFAULT_DARK_THEME: Theme = "alloy-dark";
const DEFAULT_LIGHT_THEME: Theme = "alloy-light";
const DEFAULT_AMOLED_THEME: Theme = "alloy-amoled";

const VALID_THEMES: readonly Theme[] = themesManifest.map((entry) => entry.id as Theme);
const THEME_MODES: Readonly<Record<string, ThemeMode>> = Object.fromEntries(
  themesManifest.map((entry) => [entry.id, entry.mode as ThemeMode]),
);
const VALID_DENSITIES: readonly Density[] = ["compact", "normal", "cozy"];

function isValidTheme(value: unknown): value is Theme {
  return typeof value === "string" && Object.prototype.hasOwnProperty.call(THEME_MODES, value);
}

export function getThemeMode(theme: Theme): ThemeMode {
  return THEME_MODES[theme] ?? "dark";
}

const STORAGE_KEY = "alloy.theme.v1";

// Preferences from system
type SystemPreferences = {
  colorScheme: "light" | "dark";
  contrastPreference: "no-preference" | "less" | "more";
  prefersReducedMotion: boolean;
};

function getSystemPreferences(): SystemPreferences {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return {
      colorScheme: "dark",
      contrastPreference: "no-preference",
      prefersReducedMotion: false,
    };
  }

  const prefersDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
  const prefersLight = !prefersDark && window.matchMedia("(prefers-color-scheme: light)").matches;

  return {
    colorScheme: prefersLight ? "light" : "dark",
    contrastPreference: window.matchMedia("(prefers-contrast: more)").matches
      ? "more"
      : window.matchMedia("(prefers-contrast: less)").matches
        ? "less"
        : "no-preference",
    prefersReducedMotion: window.matchMedia("(prefers-reduced-motion: reduce)")
      .matches,
  };
}

// Persisted preferences
interface StoredPreferences {
  theme?: Theme;
  lastDarkTheme?: Theme;
  lastLightTheme?: Theme;
  lastAmoledTheme?: Theme;
  density?: Density;
  followSystem?: boolean;
  prefersReducedMotion?: boolean;
}

interface UserPreferences {
  prefersReducedMotion: boolean;
}

function loadStoredPreferences(): StoredPreferences {
  if (typeof window === "undefined") {
    return {};
  }

  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored) {
      return JSON.parse(stored) as StoredPreferences;
    }
  } catch (e) {
    console.warn("Failed to load theme preferences from localStorage", e);
  }
  return {};
}

function saveStoredPreferences(prefs: StoredPreferences): void {
  if (typeof window === "undefined") {
    return;
  }

  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
  } catch (e) {
    console.warn("Failed to save theme preferences to localStorage", e);
  }
}

// Reactive state via runes
export class ThemeStore {
  activeTheme = $state<Theme>(DEFAULT_DARK_THEME);
  lastDarkTheme = $state<Theme>(DEFAULT_DARK_THEME);
  lastLightTheme = $state<Theme>(DEFAULT_LIGHT_THEME);
  lastAmoledTheme = $state<Theme>(DEFAULT_AMOLED_THEME);
  density = $state<Density>("normal");
  followSystem = $state<boolean>(true);
  preferences = $state<UserPreferences>({ prefersReducedMotion: false });
  systemPreferences = $state<SystemPreferences>(getSystemPreferences());

  get themeMode(): ThemeMode {
    return getThemeMode(this.activeTheme);
  }

  constructor() {
    // Load from localStorage
    const stored = loadStoredPreferences();
    if (isValidTheme(stored.theme)) {
      this.activeTheme = stored.theme;
      const storedMode = getThemeMode(stored.theme);
      if (storedMode === "dark") this.lastDarkTheme = stored.theme;
      else if (storedMode === "light") this.lastLightTheme = stored.theme;
      else if (storedMode === "amoled") this.lastAmoledTheme = stored.theme;
    }
    if (isValidTheme(stored.lastDarkTheme) && getThemeMode(stored.lastDarkTheme) === "dark") {
      this.lastDarkTheme = stored.lastDarkTheme;
    }
    if (isValidTheme(stored.lastLightTheme) && getThemeMode(stored.lastLightTheme) === "light") {
      this.lastLightTheme = stored.lastLightTheme;
    }
    if (isValidTheme(stored.lastAmoledTheme) && getThemeMode(stored.lastAmoledTheme) === "amoled") {
      this.lastAmoledTheme = stored.lastAmoledTheme;
    }
    if (stored.density && (VALID_DENSITIES as readonly string[]).includes(stored.density)) {
      this.density = stored.density;
    }
    if (typeof stored.followSystem === "boolean") this.followSystem = stored.followSystem;
    if (typeof stored.prefersReducedMotion === "boolean") {
      this.preferences.prefersReducedMotion = stored.prefersReducedMotion;
    }

    // While following the system, the system owns the theme: resolve it before the first paint so
    // startup does not flash the last explicit choice.
    if (this.followSystem) {
      this.activeTheme = this.systemTheme();
    }

    // Initialize in browser
    if (typeof window !== "undefined") {
      this.applyToDOM();
      this.setupListeners();
    }
  }

  /** The theme that satisfies the current system colour scheme. */
  private systemTheme(): Theme {
    return this.systemPreferences.colorScheme === "light"
      ? this.lastLightTheme
      : this.lastDarkTheme;
  }

  /** Write a theme without changing the follow-system preference. */
  private commitTheme(theme: Theme, rememberMode = false): void {
    this.activeTheme = theme;
    const mode = getThemeMode(theme);
    if (rememberMode) {
      if (mode === "dark") this.lastDarkTheme = theme;
      else if (mode === "light") this.lastLightTheme = theme;
      else if (mode === "amoled") this.lastAmoledTheme = theme;
    }
    if (typeof document !== "undefined") {
      document.documentElement.setAttribute("data-theme", theme);
      document.documentElement.setAttribute("data-theme-mode", mode);
    }
    const stored = loadStoredPreferences();
    const nextStored: StoredPreferences = { ...stored, theme };
    if (rememberMode) {
      nextStored.lastDarkTheme = this.lastDarkTheme;
      nextStored.lastLightTheme = this.lastLightTheme;
      nextStored.lastAmoledTheme = this.lastAmoledTheme;
    }
    saveStoredPreferences(nextStored);
  }

  applyToDOM(): void {
    if (typeof document === "undefined") return;

    const html = document.documentElement;
    html.setAttribute("data-theme", this.activeTheme);
    html.setAttribute("data-theme-mode", getThemeMode(this.activeTheme));
    html.setAttribute("data-density", this.density);
    html.setAttribute(
      "data-reduced-motion",
      String(this.preferences.prefersReducedMotion || this.systemPreferences.prefersReducedMotion),
    );
  }

  private setupListeners(): void {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;

    // Watch system color-scheme preference
    const darkSchemeQuery = window.matchMedia("(prefers-color-scheme: dark)");
    const lightSchemeQuery = window.matchMedia("(prefers-color-scheme: light)");
    const updateColorScheme = () => {
      this.systemPreferences.colorScheme = darkSchemeQuery.matches
        ? "dark"
        : lightSchemeQuery.matches
          ? "light"
          : "dark";
      if (this.followSystem) {
        this.commitTheme(this.systemTheme());
      }
    };
    darkSchemeQuery.addEventListener("change", updateColorScheme);
    lightSchemeQuery.addEventListener("change", updateColorScheme);

    // Watch contrast preference
    const contrastMoreQuery = window.matchMedia("(prefers-contrast: more)");
    const contrastLessQuery = window.matchMedia("(prefers-contrast: less)");
    const updateContrast = () => {
      this.systemPreferences.contrastPreference = contrastMoreQuery.matches
        ? "more"
        : contrastLessQuery.matches
          ? "less"
          : "no-preference";
    };
    contrastMoreQuery.addEventListener("change", updateContrast);
    contrastLessQuery.addEventListener("change", updateContrast);

    // Watch reduced-motion preference
    const reducedMotionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
    reducedMotionQuery.addEventListener("change", (e) => {
      this.systemPreferences.prefersReducedMotion = e.matches;
      if (typeof document !== "undefined") {
        document.documentElement.setAttribute(
          "data-reduced-motion",
          String(this.preferences.prefersReducedMotion || this.systemPreferences.prefersReducedMotion),
        );
      }
    });
  }

  /** An explicit choice: it takes the theme back from the system. */
  setTheme(theme: Theme): void {
    if (!isValidTheme(theme)) return;
    this.commitTheme(theme, true);
    if (this.followSystem) this.setFollowSystem(false);
  }

  setDarkMode(on: boolean): void {
    this.setTheme(on ? this.lastDarkTheme : this.lastLightTheme);
  }

  setAmoledMode(on: boolean): void {
    this.setTheme(on ? this.lastAmoledTheme : this.lastDarkTheme);
  }

  setReducedMotion(reduced: boolean): void {
    this.preferences.prefersReducedMotion = reduced;
    if (typeof document !== "undefined") {
      document.documentElement.setAttribute(
        "data-reduced-motion",
        String(this.preferences.prefersReducedMotion || this.systemPreferences.prefersReducedMotion),
      );
    }
    const stored = loadStoredPreferences();
    saveStoredPreferences({ ...stored, prefersReducedMotion: reduced });
  }

  setDensity(density: Density): void {
    this.density = density;
    if (typeof document !== "undefined") {
      document.documentElement.setAttribute("data-density", density);
    }
    const stored = loadStoredPreferences();
    saveStoredPreferences({ ...stored, density });
  }

  setFollowSystem(follow: boolean): void {
    this.followSystem = follow;
    // Turning the follow on takes effect at once, rather than waiting for the next OS change.
    if (follow) this.commitTheme(this.systemTheme());
    const stored = loadStoredPreferences();
    saveStoredPreferences({ ...stored, followSystem: follow });
  }

  cycleTheme(): void {
    const currentIndex = VALID_THEMES.indexOf(this.activeTheme);
    const nextTheme = VALID_THEMES[(currentIndex + 1) % VALID_THEMES.length];
    this.setTheme(nextTheme);
  }

  /**
   * Load and inject a custom user theme CSS.
   * Injects a <style id="alloy-user-theme"> element into the document head.
   * This is used when the engine returns a user-defined theme CSS.
   *
   * @param css - Raw CSS text containing --alloy-* variables
   */
  loadCustomTheme(css: string): void {
    if (typeof document === "undefined") return;

    // Remove existing custom theme if any
    const existing = document.getElementById("alloy-user-theme");
    if (existing) {
      existing.remove();
    }

    // Insert new custom theme style
    const style = document.createElement("style");
    style.id = "alloy-user-theme";
    style.textContent = css;
    document.head.appendChild(style);
  }
}

// Export singleton instance
export const themeStore = new ThemeStore();

/**
 * Standalone API to load and inject custom user theme CSS.
 * Injects a <style id="alloy-user-theme"> element into the document head.
 * This is used when the engine returns a user-defined theme CSS.
 *
 * @param css - Raw CSS text containing --alloy-* variables
 */
export function loadCustomTheme(css: string): void {
  if (typeof document === "undefined") return;

  const existing = document.getElementById("alloy-user-theme");
  if (existing) {
    existing.remove();
  }
  const style = document.createElement("style");
  style.id = "alloy-user-theme";
  style.textContent = css;
  document.head.appendChild(style);
}
