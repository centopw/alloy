import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, it, expect, beforeEach, afterEach } from "vitest";
import themesManifest from "./generated/themes.json";
import { ThemeStore, themeStore, loadCustomTheme, getThemeMode, type Theme } from "./theme.svelte";

interface MockMediaQueryList {
  media: string;
  matches: boolean;
  addEventListener: (event: string, listener: (e: { matches: boolean; media: string }) => void) => void;
  removeEventListener: (event: string, listener: (e: { matches: boolean; media: string }) => void) => void;
  dispatch: (matches: boolean) => void;
}

function createMatchMediaMock(initialMatches: Record<string, boolean> = {}) {
  const state: Record<string, boolean> = { ...initialMatches };
  const queries = new Map<string, MockMediaQueryList>();

  function getOrCreate(media: string): MockMediaQueryList {
    let mql = queries.get(media);
    if (!mql) {
      const listeners = new Set<(e: { matches: boolean; media: string }) => void>();
      mql = {
        media,
        get matches() {
          return Boolean(state[media]);
        },
        set matches(val: boolean) {
          state[media] = val;
        },
        addEventListener(_event, listener) {
          listeners.add(listener);
        },
        removeEventListener(_event, listener) {
          listeners.delete(listener);
        },
        dispatch(nextMatches: boolean) {
          state[media] = nextMatches;
          for (const listener of listeners) {
            listener({ matches: nextMatches, media });
          }
        },
      };
      queries.set(media, mql);
    }
    return mql;
  }

  const matchMedia = (media: string) => getOrCreate(media) as unknown as MediaQueryList;

  return {
    matchMedia,
    setMatches(media: string, matches: boolean) {
      getOrCreate(media).dispatch(matches);
    },
    setColorScheme(scheme: "light" | "dark") {
      state["(prefers-color-scheme: dark)"] = scheme === "dark";
      state["(prefers-color-scheme: light)"] = scheme === "light";
      getOrCreate("(prefers-color-scheme: dark)").dispatch(scheme === "dark");
      getOrCreate("(prefers-color-scheme: light)").dispatch(scheme === "light");
    },
  };
}

function extractBootstrapScript(): string {
  const html = readFileSync(resolve(process.cwd(), "src/app.html"), "utf8");
  const match = /<script>([\s\S]*?)<\/script>/.exec(html);
  if (!match) {
    throw new Error("Could not find inline bootstrap <script> in src/app.html");
  }
  return match[1];
}

describe("ThemeStore", () => {
  const originalMatchMedia = window.matchMedia;

  beforeEach(() => {
    localStorage.clear();
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.removeAttribute("data-theme-mode");
    document.documentElement.removeAttribute("data-density");
    document.documentElement.removeAttribute("data-message-style");
    document.documentElement.removeAttribute("data-reduced-motion");
    themeStore.setDensity("normal");
    themeStore.setTheme("alloy-light");
    themeStore.setTheme("alloy-amoled");
    themeStore.setTheme("alloy-dark");
    themeStore.setFollowSystem(true);
    themeStore.applyToDOM();
    const customStyle = document.getElementById("alloy-user-theme");
    if (customStyle) customStyle.remove();
  });

  afterEach(() => {
    window.matchMedia = originalMatchMedia;
  });

  it("initializes with default values and applies attributes to html without data-message-style", () => {
    expect(themeStore.activeTheme).toBeDefined();
    expect(themeStore.density).toBe("normal");
    expect(themeStore.themeMode).toBe(getThemeMode(themeStore.activeTheme));

    // Attributes on <html>
    expect(document.documentElement.getAttribute("data-density")).toBe("normal");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("dark");
    expect(document.documentElement.getAttribute("data-message-style")).toBeNull();
  });

  it("persists theme change to localStorage and updates DOM including data-theme-mode", () => {
    themeStore.setTheme("alloy-light");

    expect(themeStore.activeTheme).toBe("alloy-light");
    expect(themeStore.themeMode).toBe("light");
    expect(document.documentElement.getAttribute("data-theme")).toBe("alloy-light");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("light");

    // Verify localStorage
    const stored = JSON.parse(localStorage.getItem("alloy.theme.v1") || "{}");
    expect(stored.theme).toBe("alloy-light");
    expect(stored.lastLightTheme).toBe("alloy-light");

    themeStore.setTheme("cyber-amoled");
    expect(themeStore.themeMode).toBe("amoled");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("amoled");
  });

  it("persists density change to localStorage and updates DOM", () => {
    themeStore.setDensity("compact");

    expect(themeStore.density).toBe("compact");
    expect(document.documentElement.getAttribute("data-density")).toBe("compact");

    const stored = JSON.parse(localStorage.getItem("alloy.theme.v1") || "{}");
    expect(stored.density).toBe("compact");

    themeStore.setDensity("cozy");
    expect(themeStore.density).toBe("cozy");
    expect(document.documentElement.getAttribute("data-density")).toBe("cozy");
  });

  it("cycles through all themes in themesManifest and wraps around", () => {
    const manifestIds = themesManifest.map((entry) => entry.id as Theme);
    themeStore.setTheme(manifestIds[0]);

    const visited: Theme[] = [themeStore.activeTheme];
    for (let i = 1; i < manifestIds.length; i++) {
      themeStore.cycleTheme();
      visited.push(themeStore.activeTheme);
    }
    expect(visited).toEqual(manifestIds);

    // Wraps back to first theme
    themeStore.cycleTheme();
    expect(themeStore.activeTheme).toBe(manifestIds[0]);
  });

  it("supports followSystem setting", () => {
    themeStore.setFollowSystem(false);
    expect(themeStore.followSystem).toBe(false);

    const stored = JSON.parse(localStorage.getItem("alloy.theme.v1") || "{}");
    expect(stored.followSystem).toBe(false);

    themeStore.setFollowSystem(true);
    expect(themeStore.followSystem).toBe(true);
  });

  it("drops followSystem when the user picks a theme explicitly", () => {
    themeStore.setFollowSystem(true);
    expect(themeStore.followSystem).toBe(true);

    themeStore.setTheme("alloy-light");

    expect(themeStore.followSystem).toBe(false);
    const stored = JSON.parse(localStorage.getItem("alloy.theme.v1") || "{}");
    expect(stored.followSystem).toBe(false);
    expect(stored.theme).toBe("alloy-light");
  });

  it("applies the system scheme as soon as followSystem is turned on", () => {
    themeStore.setFollowSystem(false);
    themeStore.setTheme("alloy-amoled");
    expect(themeStore.activeTheme).toBe("alloy-amoled");

    themeStore.setFollowSystem(true);

    // jsdom's matchMedia never reports a light preference, so the system reads as dark.
    expect(themeStore.activeTheme).toBe("alloy-dark");
    expect(document.documentElement.getAttribute("data-theme")).toBe("alloy-dark");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("dark");
  });

  it("preserves custom dark, light, and amoled themes across dark/AMOLED toggles", () => {
    // Pick a custom dark theme
    themeStore.setTheme("catppuccin-mocha");
    expect(themeStore.activeTheme).toBe("catppuccin-mocha");
    expect(themeStore.themeMode).toBe("dark");

    // Toggle AMOLED on -> switches to AMOLED, then off -> restores catppuccin-mocha
    themeStore.setAmoledMode(true);
    expect(themeStore.activeTheme).toBe("alloy-amoled");
    expect(themeStore.themeMode).toBe("amoled");

    themeStore.setAmoledMode(false);
    expect(themeStore.activeTheme).toBe("catppuccin-mocha");
    expect(themeStore.themeMode).toBe("dark");

    // Pick custom AMOLED theme -> toggle off -> toggle back on restores cyber-amoled
    themeStore.setTheme("cyber-amoled");
    themeStore.setAmoledMode(false);
    expect(themeStore.activeTheme).toBe("catppuccin-mocha");
    themeStore.setAmoledMode(true);
    expect(themeStore.activeTheme).toBe("cyber-amoled");

    // Toggle dark mode off -> switches to light, pick custom light theme, toggle dark on -> restores catppuccin-mocha
    themeStore.setDarkMode(false);
    expect(themeStore.activeTheme).toBe("alloy-light");
    themeStore.setTheme("solarized-sand");

    themeStore.setDarkMode(true);
    expect(themeStore.activeTheme).toBe("catppuccin-mocha");

    // Toggle dark mode off again -> restores solarized-sand
    themeStore.setDarkMode(false);
    expect(themeStore.activeTheme).toBe("solarized-sand");
  });

  it("resolves followSystem on construction and OS prefers-color-scheme changes", () => {
    const mm = createMatchMediaMock({
      "(prefers-color-scheme: dark)": false,
      "(prefers-color-scheme: light)": true,
    });
    window.matchMedia = mm.matchMedia;

    // Stored theme is stale dark, but followSystem is true and OS is light
    localStorage.setItem(
      "alloy.theme.v1",
      JSON.stringify({
        theme: "catppuccin-mocha",
        lastDarkTheme: "catppuccin-mocha",
        lastLightTheme: "solarized-sand",
        followSystem: true,
      }),
    );

    const store = new ThemeStore();
    expect(store.activeTheme).toBe("solarized-sand");
    expect(store.themeMode).toBe("light");
    expect(document.documentElement.getAttribute("data-theme")).toBe("solarized-sand");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("light");

    // Flip OS to dark -> resolves to lastDarkTheme
    mm.setColorScheme("dark");
    expect(store.activeTheme).toBe("catppuccin-mocha");
    expect(store.themeMode).toBe("dark");
    expect(document.documentElement.getAttribute("data-theme")).toBe("catppuccin-mocha");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("dark");

    // Flip OS back to light -> resolves to lastLightTheme
    mm.setColorScheme("light");
    expect(store.activeTheme).toBe("solarized-sand");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("light");
  });

  it("resets contrastPreference to no-preference when prefers-contrast toggles off", () => {
    const mm = createMatchMediaMock({
      "(prefers-contrast: more)": false,
      "(prefers-contrast: less)": false,
    });
    window.matchMedia = mm.matchMedia;

    const store = new ThemeStore();
    expect(store.systemPreferences.contrastPreference).toBe("no-preference");

    // Enable high contrast -> "more"
    mm.setMatches("(prefers-contrast: more)", true);
    expect(store.systemPreferences.contrastPreference).toBe("more");

    // Disable high contrast -> resets to "no-preference"
    mm.setMatches("(prefers-contrast: more)", false);
    expect(store.systemPreferences.contrastPreference).toBe("no-preference");

    // Enable low contrast -> "less"
    mm.setMatches("(prefers-contrast: less)", true);
    expect(store.systemPreferences.contrastPreference).toBe("less");

    // Disable low contrast -> resets to "no-preference"
    mm.setMatches("(prefers-contrast: less)", false);
    expect(store.systemPreferences.contrastPreference).toBe("no-preference");
  });

  it("bootstraps app.html without theme flash when followSystem is true", () => {
    const bootstrapScript = extractBootstrapScript();

    // Case 1: followSystem=true, stale stored dark theme, OS prefers light -> picks lastLightTheme (or alloy-light)
    const mmLight = createMatchMediaMock({
      "(prefers-color-scheme: dark)": false,
      "(prefers-color-scheme: light)": true,
    });
    window.matchMedia = mmLight.matchMedia;
    localStorage.setItem(
      "alloy.theme.v1",
      JSON.stringify({
        theme: "catppuccin-mocha",
        lastDarkTheme: "catppuccin-mocha",
        lastLightTheme: "solarized-sand",
        followSystem: true,
        density: "compact",
      }),
    );

    new Function(bootstrapScript)();
    expect(document.documentElement.getAttribute("data-theme")).toBe("solarized-sand");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("light");
    expect(document.documentElement.getAttribute("data-density")).toBe("compact");
    expect(document.documentElement.getAttribute("data-message-style")).toBeNull();

    // Case 2: OS flips to dark -> picks lastDarkTheme
    const mmDark = createMatchMediaMock({
      "(prefers-color-scheme: dark)": true,
      "(prefers-color-scheme: light)": false,
    });
    window.matchMedia = mmDark.matchMedia;
    new Function(bootstrapScript)();
    expect(document.documentElement.getAttribute("data-theme")).toBe("catppuccin-mocha");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("dark");

    // Case 3: followSystem=false -> respects explicit stored theme regardless of OS preference
    window.matchMedia = mmLight.matchMedia;
    localStorage.setItem(
      "alloy.theme.v1",
      JSON.stringify({
        theme: "cyber-amoled",
        followSystem: false,
      }),
    );
    new Function(bootstrapScript)();
    expect(document.documentElement.getAttribute("data-theme")).toBe("cyber-amoled");
    expect(document.documentElement.getAttribute("data-theme-mode")).toBe("amoled");
  });

  it("injects and replaces custom theme CSS via loadCustomTheme", () => {
    const customCss1 = ":root { --alloy-color-accent-primary: #ff00ff; }";
    loadCustomTheme(customCss1);

    let styleEl = document.getElementById("alloy-user-theme");
    expect(styleEl).not.toBeNull();
    expect(styleEl?.textContent).toBe(customCss1);

    const customCss2 = ":root { --alloy-color-accent-primary: #00ffff; }";
    loadCustomTheme(customCss2);

    const allCustomStyles = document.querySelectorAll("#alloy-user-theme");
    expect(allCustomStyles.length).toBe(1);
    expect(allCustomStyles[0].textContent).toBe(customCss2);
  });
});
