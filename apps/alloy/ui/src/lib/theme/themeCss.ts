/**
 * Parsing and colour maths shared by the contrast guards. They measure the generated theme CSS the
 * app actually loads, and three suites had each grown their own copy of the parse and the sRGB
 * compositing; the maths now reuses `contrastRatio` from the identity palette.
 */
import { contrastRatio, parseCssColor, type RgbColor } from '$lib/identity/userColor';

/** `theme id -> custom property -> declared value`, in declaration order. */
export type ThemeVars = Map<string, Map<string, string>>;

/** Parse every `[data-theme="id"] { --alloy-…: value; }` block of the generated theme CSS. */
export function parseThemes(css: string): ThemeVars {
  const themes: ThemeVars = new Map();
  const block = /\[data-theme="([^"]+)"\]\s*\{([\s\S]*?)\n\}/g;
  let match: RegExpExecArray | null;
  while ((match = block.exec(css)) !== null) {
    const vars = new Map<string, string>();
    for (const line of match[2].split('\n')) {
      const declaration = /^\s*(--alloy-[a-z0-9-]+)\s*:\s*(.+?);\s*$/.exec(line);
      if (declaration) vars.set(declaration[1], declaration[2].trim());
    }
    themes.set(match[1], vars);
  }
  return themes;
}

/** A theme's `--alloy-color-<name>` declaration verbatim. */
export function themeToken(themes: ThemeVars, theme: string, name: string): string {
  const value = themes.get(theme)?.get(`--alloy-color-${name}`);
  if (value === undefined) throw new Error(`missing --alloy-color-${name} in theme ${theme}`);
  return value;
}

/** A theme's `--alloy-color-<name>` as sRGB; a missing or unparseable token fails the guard. */
export function themeColor(themes: ThemeVars, theme: string, name: string): RgbColor {
  const value = themeToken(themes, theme, name);
  const parsed = parseCssColor(value);
  if (!parsed) throw new Error(`unparseable --alloy-color-${name} '${value}' in theme ${theme}`);
  return parsed;
}

/** WCAG contrast ratio between two theme tokens (`text.muted` -> `--alloy-color-text-muted`). */
export function themeRatio(themes: ThemeVars, theme: string, foreground: string, background: string): number {
  return contrastRatio(themeColor(themes, theme, foreground), themeColor(themes, theme, background));
}

/** `color-mix(in srgb, fg N%, bg)` as it composites when painted over an opaque background. */
export function mixOver(fg: RgbColor, bg: RgbColor, amount: number): RgbColor {
  return {
    r: fg.r * amount + bg.r * (1 - amount),
    g: fg.g * amount + bg.g * (1 - amount),
    b: fg.b * amount + bg.b * (1 - amount)
  };
}
