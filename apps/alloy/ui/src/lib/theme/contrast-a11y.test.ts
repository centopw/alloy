import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { flushSync, mount, unmount, type ComponentProps } from 'svelte';
import { describe, expect, it } from 'vitest';

import Avatar from '$lib/components/common/Avatar.svelte';
import {
  AVATAR_INK,
  AVATAR_WHITE,
  contrastRatio,
  parseCssColor,
  pickAvatarOnColor,
  relativeLuminance,
  type RgbColor
} from '$lib/identity/userColor';
import { mixOver, parseThemes, themeColor, themeRatio, themeToken } from '$lib/theme/themeCss';

/**
 * Wave-2 accessibility contrast guards (audit `docs/audits/a11y-2026-10.md`, A11Y-01/09/10/11/12/
 * 13/14/20; decision 0015).
 *
 * The Rust resolver is the source of truth and the theme generator refuses to report `passes_aa`
 * when one of these pairs regresses. This test independently measures the *generated* CSS the app
 * actually loads, and pins the UI-side derivations (`tokens.css`) to the same formulas, so a CSS or
 * component change cannot quietly reopen an audit finding.
 */

const read = (path: string) => readFileSync(resolve(process.cwd(), path), 'utf8');

const themesCss = read('src/lib/theme/generated/themes.css');
const tokensCss = read('src/lib/tokens.css');
const themesManifest = JSON.parse(read('src/lib/theme/generated/themes.json')) as Array<{
  id: string;
  mode: string;
}>;

const THEMES = parseThemes(themesCss);
const THEME_IDS = [...THEMES.keys()].sort();
const MODES = new Map(themesManifest.map((entry) => [entry.id, entry.mode]));

const token = (theme: string, name: string) => themeToken(THEMES, theme, name);
const color = (theme: string, name: string) => themeColor(THEMES, theme, name);
const ratio = (theme: string, foreground: string, background: string) =>
  themeRatio(THEMES, theme, foreground, background);
const mix = mixOver;

function toHex(value: RgbColor): string {
  return `#${[value.r, value.g, value.b]
    .map((channel) => Math.round(channel).toString(16).padStart(2, '0'))
    .join('')}`;
}

/** Fail with the measured ratios, not just a boolean. */
function expectAllPass(failures: string[]): void {
  expect(failures, `pairs below 4.5:1:\n${failures.join('\n')}`).toEqual([]);
}

describe('theme palettes are present', () => {
  it('measures all twelve compiled themes', () => {
    expect(THEME_IDS).toEqual([
      'alloy-amoled',
      'alloy-dark',
      'alloy-light',
      'catppuccin-mocha',
      'cyber-amoled',
      'dracula-night',
      'emerald-forest',
      'midnight-ocean',
      'nord-frost',
      'rose-pine',
      'solarized-sand',
      'tokyo-sunset'
    ]);
    for (const theme of THEME_IDS) {
      for (let index = 1; index <= 12; index += 1) {
        expect(parseCssColor(token(theme, `user-${index}`))).not.toBeNull();
      }
    }
  });
});

describe('A11Y-01: avatar initials clear 4.5:1 on every user palette entry', () => {
  it('fails before the fix: white initials on the light dark-theme pastels', () => {
    // Evidence from the audit: #fbbf24 = 1.67:1, #4ade80 = 1.74:1, #22d3ee = 1.81:1.
    for (const fill of ['#fbbf24', '#4ade80', '#22d3ee']) {
      const parsed = parseCssColor(fill);
      expect(parsed).not.toBeNull();
      expect(contrastRatio(parseCssColor(AVATAR_WHITE) as RgbColor, parsed as RgbColor)).toBeLessThan(4.5);
    }
  });

  it('passes for all 12 palette entries in all twelve themes', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      for (let index = 1; index <= 12; index += 1) {
        const fill = token(theme, `user-${index}`);
        const chosen = pickAvatarOnColor(fill);
        const measured = contrastRatio(parseCssColor(chosen) as RgbColor, parseCssColor(fill) as RgbColor);
        if (measured < 4.5) failures.push(`${theme} user-${index} ${fill} on ${chosen}: ${measured.toFixed(3)}`);
      }
    }
    expectAllPass(failures);
  });

  it('chooses near-black on the light palettes and white on the dark one', () => {
    for (const theme of THEME_IDS) {
      const picks = new Set<string>();
      for (let index = 1; index <= 12; index += 1) picks.add(pickAvatarOnColor(token(theme, `user-${index}`)));
      if (MODES.get(theme) === 'light') {
        expect([...picks]).toEqual([AVATAR_WHITE]);
      } else {
        expect([...picks]).toEqual([AVATAR_INK]);
      }
    }
  });

  it('falls back to white for unparseable fills instead of throwing', () => {
    expect(pickAvatarOnColor(null)).toBe(AVATAR_WHITE);
    expect(pickAvatarOnColor('')).toBe(AVATAR_WHITE);
    expect(pickAvatarOnColor('transparent')).toBe(AVATAR_WHITE);
    expect(pickAvatarOnColor('rgb(17, 17, 17)')).toBe(AVATAR_WHITE);
    expect(pickAvatarOnColor('#fbbf24')).toBe(AVATAR_INK);
  });

  it('matches the WCAG luminance of a known pair', () => {
    // #777777 on #ffffff measured 4.48:1 in the WCAG reference tools.
    const grey = parseCssColor('#777777') as RgbColor;
    const white = parseCssColor('#ffffff') as RgbColor;
    expect(relativeLuminance(white)).toBeCloseTo(1, 5);
    expect(relativeLuminance(parseCssColor('#000000') as RgbColor)).toBeCloseTo(0, 5);
    expect(contrastRatio(grey, white)).toBeCloseTo(4.478, 2);
  });
});

describe('A11Y-09: error text clears 4.5:1 on every surface, destructive fill keeps its label', () => {
  const surfaces = ['canvas', 'subtle', 'panel', 'elevated', 'hover'];

  it('error text passes on every surface in every theme', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      for (const surface of surfaces) {
        const measured = ratio(theme, 'status-error', `surface-${surface}`);
        if (measured < 4.5) failures.push(`${theme} error on ${surface}: ${measured.toFixed(3)}`);
      }
    }
    expectAllPass(failures);
  });

  it('filled error controls use the derived danger fill, not the text-tuned status.error', () => {
    for (const path of [
      'src/lib/components/common/Button.svelte',
      'src/lib/components/timeline/Timeline.svelte'
    ]) {
      expect(read(path), `${path} must paint filled destructive controls with --alloy-danger-fill`).toContain(
        'var(--alloy-danger-fill'
      );
    }
  });

  it('the destructive button keeps a 4.5:1 label on the derived danger fill', () => {
    const failures: string[] = [];
    const dangerLabel = parseCssColor('#ffffff') as RgbColor;
    for (const theme of THEME_IDS) {
      // tokens.css: color-mix(in srgb, status.error 70%, black); mirrored by the theme checker.
      const danger = mix(color(theme, 'status-error'), { r: 0, g: 0, b: 0 }, 0.7);
      const measured = contrastRatio(dangerLabel, danger);
      if (measured < 4.5) failures.push(`${theme} danger label on ${toHex(danger)}: ${measured.toFixed(3)}`);
    }
    expectAllPass(failures);
    expect(tokensCss).toMatch(
      /--alloy-danger-fill:\s*color-mix\(in srgb, var\(--alloy-color-status-error\) 70%, black\)/
    );
    expect(tokensCss).toMatch(/--alloy-danger-text:\s*#ffffff/i);
  });
});

describe('A11Y-10: midnight-ocean muted text clears 4.5:1 on every surface', () => {
  const surfaces = ['canvas', 'subtle', 'panel', 'elevated', 'hover', 'bubble-other'];

  it('muted text passes in every theme, on every surface', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      for (const surface of surfaces) {
        const background = surface === 'bubble-other' ? 'bubble-other-background' : `surface-${surface}`;
        const measured = ratio(theme, 'text-muted', background);
        if (measured < 4.5) failures.push(`${theme} muted on ${surface}: ${measured.toFixed(3)}`);
      }
    }
    expectAllPass(failures);
  });

  it('the audited midnight-ocean value is gone and would still fail', () => {
    const old = parseCssColor('#64748b') as RgbColor;
    const canvas = color('midnight-ocean', 'surface-canvas');
    expect(contrastRatio(old, canvas)).toBeLessThan(4.5);
    expect(token('midnight-ocean', 'text-muted').toLowerCase()).not.toBe('#64748b');
  });
});

describe('A11Y-11: the unread badge clears 4.5:1 in every theme', () => {
  it('on-accent text passes on the mention fill, which backs the unread badge', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const measured = ratio(theme, 'text-on-accent', 'status-mention');
      if (measured < 4.5) failures.push(`${theme} badge text on mention: ${measured.toFixed(3)}`);
    }
    expectAllPass(failures);
  });

  it('tokens.css keeps one unread-badge source and Badge / MobileTabBar use it', () => {
    expect(tokensCss).toMatch(/--alloy-unread-badge:\s*var\(--alloy-color-status-mention\)/);
    const badge = read('src/lib/components/common/Badge.svelte');
    expect(badge).toContain('var(--alloy-unread-badge');
    expect(badge).not.toContain('var(--alloy-color-status-mention)');
    const tabBar = read('src/lib/components/shell/MobileTabBar.svelte');
    expect(tabBar).toContain('<Badge');
    expect(tabBar).not.toContain('background: var(--alloy-color-status-mention);');
  });
});

describe('A11Y-12: link text clears 4.5:1 on every surface', () => {
  it('link passes on canvas, subtle, panel, elevated and hover', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      for (const surface of ['canvas', 'subtle', 'panel', 'elevated', 'hover']) {
        const measured = ratio(theme, 'text-link', `surface-${surface}`);
        if (measured < 4.5) failures.push(`${theme} link on ${surface}: ${measured.toFixed(3)}`);
      }
    }
    expectAllPass(failures);
  });

  it('raw copper and the old audited blue are not used as light link text', () => {
    const rawCopper = parseCssColor('#e8a66a') as RgbColor;
    expect(contrastRatio(rawCopper, color('alloy-light', 'surface-hover'))).toBeLessThan(4.5);
    const link = token('alloy-light', 'text-link').toLowerCase();
    expect(link).not.toBe('#2563eb');
    expect(link).not.toBe('#e8a66a');
  });
});

describe('A11Y-13: the derived own-bubble meta clears 4.5:1', () => {
  it('82% of the own text over the own fill passes in every theme', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const background = color(theme, 'bubble-own-background');
      const meta = mix(color(theme, 'bubble-own-text'), background, 0.82);
      const measured = contrastRatio(meta, background);
      if (measured < 4.5) failures.push(`${theme} own meta ${toHex(meta)}: ${measured.toFixed(3)}`);
    }
    expectAllPass(failures);
    expect(tokensCss).toMatch(/--alloy-bubble-own-meta:[\s\S]*?var\(--alloy-color-bubble-own-text\) 82%/);
  });

  it('the audited midnight-ocean pair is gone and would still fail', () => {
    const oldText = parseCssColor('#d1e7f2') as RgbColor;
    const oldFill = parseCssColor('#0077b6') as RgbColor;
    expect(contrastRatio(oldText, oldFill)).toBeLessThan(4.5);
    expect(token('midnight-ocean', 'bubble-own-background').toLowerCase()).not.toBe('#0077b6');
  });
});

describe('A11Y-14 & ADR 0023: flat opaque surfaces, source text, selection and state tints read', () => {
  it('primary, secondary, muted and link text pass on flat opaque chrome (panel) and chat (canvas)', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const surfaces = {
        chrome: color(theme, 'surface-panel'),
        chat: color(theme, 'surface-canvas')
      };
      for (const [surfaceName, surface] of Object.entries(surfaces)) {
        for (const [label, foreground] of [
          ['primary', 'text-primary'],
          ['secondary', 'text-secondary'],
          ['muted', 'text-muted'],
          ['link', 'text-link']
        ] as const) {
          const measured = contrastRatio(color(theme, foreground), surface);
          if (measured < 4.5) {
            failures.push(`${theme} ${label} on ${surfaceName} ${toHex(surface)}: ${measured.toFixed(3)}`);
          }
        }
      }
    }
    expectAllPass(failures);
  });

  it('floating layers are opaque elevated surfaces with a dark scrim and readable text', () => {
    const modal = read('src/lib/components/common/Modal.svelte');
    expect(modal).toContain('background: var(--alloy-color-surface-elevated);');
    expect(tokensCss).toMatch(/--alloy-chrome-surface:\s*var\(--alloy-card-surface\)/);
    expect(tokensCss).toMatch(/--alloy-chat-surface:\s*var\(--alloy-card-surface\)/);
    expect(tokensCss).toMatch(/--alloy-card-surface:\s*var\(--alloy-color-surface-panel\)/);
    expect(tokensCss).toMatch(/--alloy-shell-canvas:\s*var\(--alloy-color-surface-canvas\)/);
    expect(tokensCss).toMatch(/--alloy-canvas-art:\s*var\(--alloy-shell-canvas\)/);

    const scrimRaw = token('alloy-light', 'scrim');
    const scrimAlpha = scrimRaw.length === 9 ? Number.parseInt(scrimRaw.slice(7, 9), 16) / 255 : 1;
    expect(scrimAlpha).toBeGreaterThan(0.5);

    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const elevated = color(theme, 'surface-elevated');
      for (const [label, foreground] of [
        ['primary', 'text-primary'],
        ['secondary', 'text-secondary'],
        ['muted', 'text-muted'],
        ['link', 'text-link'],
        ['error', 'status-error']
      ] as const) {
        const measured = contrastRatio(color(theme, foreground), elevated);
        if (measured < 4.5) {
          failures.push(`${theme} ${label} on elevated: ${measured.toFixed(3)}`);
        }
      }
    }
    expectAllPass(failures);
  });

  it('brand source text, selected rows and message state tints pass AA in every theme', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      for (const src of ['source-telegram-text', 'source-messenger-text'] as const) {
        for (const bg of ['surface-canvas', 'surface-panel'] as const) {
          const measured = ratio(theme, src, bg);
          if (measured < 4.5) failures.push(`${theme} ${src} on ${bg}: ${measured.toFixed(3)}`);
        }
      }
      const selectedRatio = ratio(theme, 'text-primary', 'accent-subtle');
      if (selectedRatio < 4.5) {
        failures.push(`${theme} text-primary on accent-subtle: ${selectedRatio.toFixed(3)}`);
      }
      for (const stateBg of ['status-draft-bg', 'status-sending-bg', 'status-failed-bg', 'status-sent-bg'] as const) {
        const measured = ratio(theme, 'text-primary', stateBg);
        if (measured < 4.5) failures.push(`${theme} text-primary on ${stateBg}: ${measured.toFixed(3)}`);
      }
    }
    expectAllPass(failures);
  });
});

describe('A11Y-20: avatar presence is in the name and announced once', () => {
  function renderAvatar(props: ComponentProps<typeof Avatar>) {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(Avatar, { target, props });
    flushSync();
    return { target, component };
  }

  it('puts presence in the accessible name and keeps the inner image decorative', () => {
    const { target, component } = renderAvatar({
      userId: '@mai:example.org',
      displayName: 'Mai',
      presence: 'online',
      src: 'https://example.org/avatar.png'
    });

    const root = target.querySelector('[role="img"]');
    expect(root).not.toBeNull();
    const label = root?.getAttribute('aria-label') ?? '';
    expect(label).toContain('Mai');
    expect(label).toContain('online');
    // The name is announced once, not repeated by a child alt text.
    expect(label.match(/Mai/g)).toHaveLength(1);
    expect(target.querySelector('img')?.getAttribute('alt')).toBe('');
    expect(target.querySelector('[role="img"] img')?.getAttribute('aria-label')).toBeNull();

    const dot = target.querySelector('[data-presence="online"]');
    expect(dot).not.toBeNull();
    expect(dot?.getAttribute('aria-hidden')).toBe('true');
    expect(dot?.getAttribute('aria-label')).toBeNull();

    unmount(component);
    target.remove();
  });

  it('has no presence suffix when no presence is rendered', () => {
    const { target, component } = renderAvatar({ displayName: 'Mai' });
    expect(target.querySelector('[role="img"]')?.getAttribute('aria-label')).toBe('Mai');
    expect(target.querySelector('[data-presence]')).toBeNull();
    unmount(component);
    target.remove();
  });

  it('keeps the initials colour resolved from the rendered fill', () => {
    const source = read('src/lib/components/common/Avatar.svelte');
    expect(source).toContain('pickAvatarOnColor(resolveAvatarFill(rootEl))');
    expect(source).toContain('void themeStore.activeTheme;');
    expect(source).not.toContain('color: var(--alloy-color-text-on-accent);');
  });
});

/** Extract `--alloy-*: value;` declarations from every block matching `selectorRegex` in CSS. */
function parseCssBlocks(css: string, selectorRegex: RegExp): Map<string, string> {
  const vars = new Map<string, string>();
  const globalRe = new RegExp(
    selectorRegex.source,
    selectorRegex.flags.includes('g') ? selectorRegex.flags : `${selectorRegex.flags}g`
  );
  let match: RegExpExecArray | null;
  while ((match = globalRe.exec(css)) !== null) {
    const body = match[1].replace(/\/\*[\s\S]*?\*\//g, '');
    for (const decl of body.split(';')) {
      const m = /^\s*(--alloy-[a-z0-9-]+)\s*:\s*([\s\S]+?)\s*$/.exec(decl);
      if (m) vars.set(m[1], m[2].replace(/\s+/g, ' ').trim());
    }
  }
  return vars;
}

/** Build the effective `--alloy-*` map for a theme by cascading themes.css + tokens.css blocks. */
function effectiveVarsForTheme(theme: string): Map<string, string> {
  const vars = new Map<string, string>(THEMES.get(theme) ?? []);
  // Merge plain `:root { ... }` blocks from tokens.css in document order.
  for (const [k, v] of parseCssBlocks(tokensCss, /(?:^|\n):root\s*\{([\s\S]*?)\n\}/g)) {
    vars.set(k, v);
  }
  const mode = MODES.get(theme);
  if (mode) {
    const modeRe = new RegExp(`:root\\[data-theme-mode="${mode}"\\]\\s*\\{([\\s\\S]*?)\\n\\}`, 'g');
    for (const [k, v] of parseCssBlocks(tokensCss, modeRe)) {
      vars.set(k, v);
    }
  }
  const themeRe = new RegExp(`:root\\[data-theme="${theme}"\\]\\s*\\{([\\s\\S]*?)\\n\\}`, 'g');
  for (const [k, v] of parseCssBlocks(tokensCss, themeRe)) {
    vars.set(k, v);
  }
  return vars;
}

/** Split top-level comma-separated arguments inside a CSS function call. */
function splitCssArgs(inner: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < inner.length; i += 1) {
    const ch = inner[i];
    if (ch === '(') depth += 1;
    else if (ch === ')') depth -= 1;
    else if (ch === ',' && depth === 0) {
      parts.push(inner.slice(start, i).trim());
      start = i + 1;
    }
  }
  parts.push(inner.slice(start).trim());
  return parts;
}

/** Resolve a CSS colour expression (hex, rgb/rgba, var(--alloy-*), or color-mix(in srgb, ...)). */
function resolveCssColorExpr(vars: Map<string, string>, raw: string, depth = 0): RgbColor {
  if (depth > 12) throw new Error(`cyclic CSS colour expression: ${raw}`);
  const expr = raw.trim();

  const varMatch = /^var\(\s*(--alloy-[a-z0-9-]+)\s*(?:,\s*([\s\S]+))?\)$/.exec(expr);
  if (varMatch) {
    const next = vars.get(varMatch[1]);
    if (next !== undefined) return resolveCssColorExpr(vars, next, depth + 1);
    if (varMatch[2] !== undefined) return resolveCssColorExpr(vars, varMatch[2], depth + 1);
    throw new Error(`unresolved token ${varMatch[1]}`);
  }

  const mixMatch = /^color-mix\(\s*in\s+srgb\s*,([\s\S]+)\)$/.exec(expr);
  if (mixMatch) {
    const args = splitCssArgs(mixMatch[1]);
    if (args.length !== 2) throw new Error(`unexpected color-mix args: ${expr}`);
    const parseMixStop = (part: string): { expr: string; pct?: number } => {
      const pctMatch = /^([\s\S]+?)\s+(\d+(?:\.\d+)?)%$/.exec(part);
      if (pctMatch) return { expr: pctMatch[1].trim(), pct: Number.parseFloat(pctMatch[2]) / 100 };
      return { expr: part.trim() };
    };
    const a = parseMixStop(args[0]);
    const b = parseMixStop(args[1]);
    const alpha = a.pct ?? (b.pct !== undefined ? 1 - b.pct : 0.5);
    return mix(
      resolveCssColorExpr(vars, a.expr, depth + 1),
      resolveCssColorExpr(vars, b.expr, depth + 1),
      alpha
    );
  }

  const parsed = parseCssColor(expr);
  if (!parsed) throw new Error(`unparseable CSS colour expression: '${expr}'`);
  return parsed;
}

function resolveTokenColor(vars: Map<string, string>, name: string): RgbColor {
  const raw = vars.get(name);
  if (raw === undefined) throw new Error(`missing token ${name}`);
  return resolveCssColorExpr(vars, raw);
}

describe('Copper Fluent: contrast and card distinction across all 12 themes', () => {
  const fallbackVars = parseCssBlocks(
    tokensCss,
    /:root:not\(\[data-theme\]\)\s*\{([\s\S]*?)\n\}/g
  );

  it('selected row primary and secondary text clear 4.5:1 in all 12 themes', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const vars = effectiveVarsForTheme(theme);
      const surface = resolveTokenColor(vars, '--alloy-selected-surface');
      const primary = resolveTokenColor(vars, '--alloy-selected-text');
      const secondary = resolveTokenColor(vars, '--alloy-selected-text-secondary');
      const primaryRatio = contrastRatio(primary, surface);
      const secondaryRatio = contrastRatio(secondary, surface);
      if (primaryRatio < 4.5) {
        failures.push(`${theme} selected primary ${toHex(primary)} on ${toHex(surface)}: ${primaryRatio.toFixed(3)}`);
      }
      if (secondaryRatio < 4.5) {
        failures.push(`${theme} selected secondary ${toHex(secondary)} on ${toHex(surface)}: ${secondaryRatio.toFixed(3)}`);
      }
    }
    expectAllPass(failures);
  });

  it('primary button label clears 4.5:1 on both resting and hover primary fills read from tokens.css', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const vars = effectiveVarsForTheme(theme);
      const fill = resolveTokenColor(vars, '--alloy-primary-fill');
      const hoverFill = resolveTokenColor(vars, '--alloy-primary-fill-hover');
      const label = resolveTokenColor(vars, '--alloy-primary-text');

      const restRatio = contrastRatio(label, fill);
      if (restRatio < 4.5) {
        failures.push(`${theme} primary label ${toHex(label)} on fill ${toHex(fill)}: ${restRatio.toFixed(3)}`);
      }

      const hoverRatio = contrastRatio(label, hoverFill);
      if (hoverRatio < 4.5) {
        failures.push(`${theme} primary label ${toHex(label)} on hover ${toHex(hoverFill)}: ${hoverRatio.toFixed(3)}`);
      }
    }
    expectAllPass(failures);

    // Confirm the resolver actually reads per-theme overrides rather than hardcoded values.
    const lightVars = effectiveVarsForTheme('alloy-light');
    expect(lightVars.get('--alloy-primary-fill-hover')).toBe('#2c3036');
    const mutated = new Map(lightVars);
    mutated.set('--alloy-primary-fill-hover', '#ffffff');
    expect(
      contrastRatio(
        resolveTokenColor(mutated, '--alloy-primary-text'),
        resolveTokenColor(mutated, '--alloy-primary-fill-hover')
      )
    ).toBeLessThan(4.5);
  });

  it('soft, muted and solid badge labels clear 4.5:1 in all 12 themes', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const vars = effectiveVarsForTheme(theme);
      const softRatio = contrastRatio(
        resolveTokenColor(vars, '--alloy-badge-soft-text'),
        resolveTokenColor(vars, '--alloy-badge-soft')
      );
      if (softRatio < 4.5) failures.push(`${theme} soft badge: ${softRatio.toFixed(3)}`);

      const mutedRatio = contrastRatio(
        resolveTokenColor(vars, '--alloy-color-text-secondary'),
        resolveTokenColor(vars, '--alloy-field-surface')
      );
      if (mutedRatio < 4.5) failures.push(`${theme} muted badge: ${mutedRatio.toFixed(3)}`);

      const solidRatio = contrastRatio(
        resolveTokenColor(vars, '--alloy-color-text-on-accent'),
        resolveTokenColor(vars, '--alloy-unread-badge')
      );
      if (solidRatio < 4.5) failures.push(`${theme} solid rail badge: ${solidRatio.toFixed(3)}`);
    }
    expectAllPass(failures);
  });

  it('text and secondary text clear 4.5:1 on mint, sky and coral tints in all 12 themes', () => {
    const tints = ['mint', 'sky', 'coral'] as const;
    const failures: string[] = [];

    for (const theme of THEME_IDS) {
      const vars = effectiveVarsForTheme(theme);
      for (const tint of tints) {
        expect(vars.get(`--alloy-tint-${tint}-control`), `${theme} missing --alloy-tint-${tint}-control`).toBeDefined();
        const bg = resolveTokenColor(vars, `--alloy-tint-${tint}`);
        const text = resolveTokenColor(vars, `--alloy-tint-${tint}-text`);
        const sec = resolveTokenColor(vars, `--alloy-tint-${tint}-text-secondary`);

        const textRatio = contrastRatio(text, bg);
        if (textRatio < 4.5) {
          failures.push(`${theme} tint-${tint} text ${toHex(text)} on ${toHex(bg)}: ${textRatio.toFixed(3)}`);
        }
        const secRatio = contrastRatio(sec, bg);
        if (secRatio < 4.5) {
          failures.push(`${theme} tint-${tint} secondary ${toHex(sec)} on ${toHex(bg)}: ${secRatio.toFixed(3)}`);
        }
      }
    }
    expectAllPass(failures);
  });

  it('ContextMenu keyboard focus keeps a >= 4.5:1 focus ring on elevated and hover surfaces in all 12 themes', () => {
    const menuSource = read('src/lib/components/common/ContextMenu.svelte');
    expect(menuSource).toMatch(/\.item:focus\s*\{[^}]*background:\s*var\(--alloy-color-surface-hover\)/);
    expect(menuSource).toMatch(
      /\.item:focus-visible\s*\{[^}]*outline:\s*2px solid var\(--alloy-color-text-link\)/
    );
    expect(menuSource).not.toMatch(/\.item:focus\s*\{[^}]*var\(--alloy-field-surface\)/);

    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const ring = color(theme, 'text-link');
      for (const surface of ['surface-elevated', 'surface-hover'] as const) {
        const measured = contrastRatio(ring, color(theme, surface));
        if (measured < 4.5) {
          failures.push(`${theme} menu focus ring on ${surface}: ${measured.toFixed(3)}`);
        }
      }
    }
    expectAllPass(failures);
  });

  it('sender name colours and body text clear 4.5:1 on the received bubble in all 12 themes', () => {
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const bodyRatio = ratio(theme, 'bubble-other-text', 'bubble-other-background');
      if (bodyRatio < 4.5) {
        failures.push(`${theme} received bubble body: ${bodyRatio.toFixed(3)}`);
      }
      for (let i = 1; i <= 12; i += 1) {
        const senderRatio = ratio(theme, `user-${i}`, 'bubble-other-background');
        if (senderRatio < 4.5) {
          failures.push(`${theme} sender user-${i} on received bubble: ${senderRatio.toFixed(3)}`);
        }
      }
    }
    expectAllPass(failures);
  });

  it('muted text clears 4.5:1 on card, canvas and field surfaces in all 12 themes', () => {
    expect(tokensCss).toMatch(/--alloy-field-surface:\s*var\(--alloy-color-surface-subtle\)/);
    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      for (const [label, surface] of [
        ['card', 'surface-panel'],
        ['canvas', 'surface-canvas'],
        ['field', 'surface-subtle']
      ] as const) {
        const measured = ratio(theme, 'text-muted', surface);
        if (measured < 4.5) {
          failures.push(`${theme} muted on ${label} (${surface}): ${measured.toFixed(3)}`);
        }
      }
    }
    expectAllPass(failures);
  });

  it('received bubble stays visibly distinct from the card surface in all 12 themes', () => {
    // Regression guard: the pre-Copper-Fluent alloy-dark theme painted both panel and received
    // bubble as #222427 (zero difference), making bubbles vanish once chat moved onto the card.
    const identical = parseCssColor('#222427') as RgbColor;
    expect(Math.abs(relativeLuminance(identical) - relativeLuminance(identical))).toBe(0);

    const failures: string[] = [];
    for (const theme of THEME_IDS) {
      const card = color(theme, 'surface-panel');
      const bubble = color(theme, 'bubble-other-background');
      const maxChannelDiff = Math.max(
        Math.abs(card.r - bubble.r),
        Math.abs(card.g - bubble.g),
        Math.abs(card.b - bubble.b)
      );
      const lumDiff = Math.abs(relativeLuminance(card) - relativeLuminance(bubble));
      if (maxChannelDiff < 6 || lumDiff < 0.002) {
        failures.push(
          `${theme} bubble ${toHex(bubble)} vs card ${toHex(card)}: maxChannelDiff=${maxChannelDiff}, lumDiff=${lumDiff.toFixed(4)}`
        );
      }
    }
    expect(failures, `received bubble blends into card:\n${failures.join('\n')}`).toEqual([]);
  });

  it('keeps the no-theme fallback in sync with alloy-dark and AMOLED canvases truly black', () => {
    const dark = THEMES.get('alloy-dark')!;
    for (const key of [
      '--alloy-color-surface-canvas',
      '--alloy-color-surface-subtle',
      '--alloy-color-surface-panel',
      '--alloy-color-surface-elevated',
      '--alloy-color-surface-hover',
      '--alloy-color-surface-active',
      '--alloy-color-text-primary',
      '--alloy-color-text-secondary',
      '--alloy-color-text-muted',
      '--alloy-color-bubble-own-background',
      '--alloy-color-bubble-own-text',
      '--alloy-color-bubble-other-background',
      '--alloy-color-bubble-other-text',
      '--alloy-color-border-subtle',
      '--alloy-color-border-prominent',
      '--alloy-color-border-floating',
      '--alloy-color-border-hairline'
    ]) {
      expect(fallbackVars.get(key), `fallback mismatch for ${key}`).toBe(dark.get(key));
    }

    expect(token('alloy-amoled', 'surface-canvas').toLowerCase()).toBe('#000000');
    expect(token('cyber-amoled', 'surface-canvas').toLowerCase()).toBe('#000000');
  });
});
