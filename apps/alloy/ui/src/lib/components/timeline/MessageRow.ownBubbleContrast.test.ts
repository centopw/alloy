import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { contrastRatio, type RgbColor } from '$lib/identity/userColor';
import { mixOver, parseThemes, themeColor } from '$lib/theme/themeCss';

/**
 * Regression guard for critic finding #29: the message body used to hard-code
 * `color: var(--alloy-color-text-primary)`, which painted near-white ink on the copper own-bubble
 * fill in dark themes (1.89:1 in Alloy Dark, 2.21:1 in Solarized Sand). Own-bubble text now
 * inherits `--alloy-color-bubble-own-text`; links, time, reply quotes, files and audio all read
 * that pair or its 82% meta derivation. Code plates keep their explicit foreground on
 * `--alloy-color-surface-subtle`.
 *
 * The measured colours come from the generated theme CSS the app actually loads, not from
 * committed expectations.
 */

const read = (path: string) => readFileSync(resolve(process.cwd(), path), 'utf8');

const tokensCss = read('src/lib/tokens.css');
const rowSource = read('src/lib/components/timeline/MessageRow.svelte');
const layoutCss = read('src/lib/layout.css');

const THEMES = parseThemes(read('src/lib/theme/generated/themes.css'));

const color = (theme: string, name: string) => themeColor(THEMES, theme, name);
/** `color-mix(in srgb, fg N%, transparent)` composited over `bg`, and its WCAG ratio. */
const ratio = contrastRatio;

/** The declarations of a selector's first block. */
function ruleBlock(source: string, selector: string): string {
  const start = source.indexOf(selector);
  expect(start, `${selector} exists`).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf('}', start));
}

describe('own-bubble ink (critic #29)', () => {
  it('measures all twelve compiled themes', () => {
    expect([...THEMES.keys()].sort()).toHaveLength(12);
  });

  it('draws own-bubble body text on the own-bubble text/background pair, never on text-primary', () => {
    const body = ruleBlock(rowSource, '  .body {');
    // The old rule was `color: var(--alloy-color-text-primary)`. Only inheritance from the bubble
    // may set the body's ink, so received, own and failed bubbles each keep their own pair.
    expect(body).not.toMatch(/color:\s*var\(--alloy-color-text-primary\)/);
    expect(body).toMatch(/color:\s*inherit;/);

    expect(rowSource).toMatch(
      /\.row\.own\[data-layout='bubbles'\] \.bubble\s*\{[^}]*color:\s*var\(--alloy-color-bubble-own-text\)/
    );
    // Links and the reply quote follow the own bubble instead of reinstating a global text token.
    expect(rowSource).toMatch(
      /\.row\.own\[data-layout='bubbles'\] \.bubble:not\(\.failed\) \.body\.html :global\(a:not\(\.alloy-pill\)\) \{\s*color: inherit;/
    );
    expect(layoutCss).toMatch(/\.alloy-quote--own \.alloy-quote-sender \{\s*color: var\(--alloy-color-bubble-own-text\)/);
  });

  it('keeps code plates on their explicit surface foreground', () => {
    const pre = ruleBlock(rowSource, '  .body.html :global(pre) {');
    expect(pre).toMatch(/background:\s*var\(--alloy-color-surface-subtle\)/);
    expect(pre).toMatch(/color:\s*var\(--alloy-color-text-primary\)/);
  });

  it('clears 4.5:1 for body, meta, reply excerpt and audio on every theme', () => {
    expect(tokensCss).toMatch(
      /--alloy-bubble-own-meta:\s*color-mix\(\s*in srgb,\s*var\(--alloy-color-bubble-own-text\) 82%,/
    );
    expect(rowSource).toMatch(/--audio-meta:\s*var\(--alloy-bubble-own-meta\)/);
    expect(layoutCss).toMatch(
      /\.alloy-quote--own \.alloy-quote-excerpt \{\s*color: color-mix\(in srgb, var\(--alloy-color-bubble-own-text\) 82%, transparent\)/
    );
    expect(rowSource).toMatch(
      /\.row\.own\[data-layout='bubbles'\] \.bubble:not\(\.failed\) \.bubble-time \.tick,[\s\S]*?color:\s*var\(--alloy-color-bubble-own-text\)/
    );
    // File rows inherit the bubble through the file variables instead of a fixed text token.
    expect(rowSource).toMatch(
      /\.row\.bare\.own:not\(\.failed\)\[data-layout='bubbles'\] \.bubble \{[^}]*--file-color:\s*var\(--alloy-color-bubble-own-text\)/
    );

    // Resolve the ink the body actually cascade-inherits: `inherit` takes the bubble's own-text
    // pair, while a hard-coded token (the old `text-primary`) is measured as written. This is why
    // the old rule failed here with 1.89:1 in Alloy Dark and 2.21:1 in Solarized Sand.
    const body = ruleBlock(rowSource, '  .body {');
    const bodyColor = /color:\s*([^;]+);/.exec(body)?.[1].trim() ?? '';
    function bodyInk(theme: string): RgbColor {
      if (bodyColor === 'inherit') return color(theme, 'bubble-own-text');
      const token = /^var\(--alloy-color-([a-z0-9-]+)\)$/.exec(bodyColor)?.[1];
      if (token) return color(theme, token);
      throw new Error(`unexpected .body colour '${bodyColor}'`);
    }

    const failures: string[] = [];
    for (const theme of THEMES.keys()) {
      const ink = color(theme, 'bubble-own-text');
      const fill = color(theme, 'bubble-own-background');
      const meta = mixOver(ink, fill, 0.82);
      const pairs: Array<[string, RgbColor, RgbColor]> = [
        ['body, links, file and audio text', bodyInk(theme), fill],
        ['time, ticks and audio meta', meta, fill],
        ['reply excerpt', mixOver(ink, fill, 0.82), fill]
      ];
      for (const [label, fg, bg] of pairs) {
        const measured = ratio(fg, bg);
        if (measured < 4.5) failures.push(`${theme} ${label}: ${measured.toFixed(3)}`);
      }
    }
    expect(failures, `own-bubble pairs below 4.5:1:\n${failures.join('\n')}`).toEqual([]);
  });

  it('keeps the failed-bubble status line readable on the failed surface in every theme', () => {
    // ADR 0025 §3: the failure line lives inside the pale-red bubble, so its three inks
    // (`--alloy-color-status-error` for the label and Retry, `--alloy-color-text-secondary` for
    // Discard) are measured on `--alloy-color-status-failed-bg`, not on the card.
    const line = ruleBlock(rowSource, '  .send-failed {');
    expect(line).toMatch(/color:\s*var\(--alloy-color-text-muted\)/);
    expect(ruleBlock(rowSource, '  .send-failed-label {')).toMatch(
      /color:\s*var\(--alloy-color-status-error\)/
    );
    expect(ruleBlock(rowSource, '  .send-failed .send-failed-retry {')).toMatch(
      /color:\s*var\(--alloy-color-status-error\)/
    );
    expect(ruleBlock(rowSource, '  .send-failed button {')).toMatch(
      /color:\s*var\(--alloy-color-text-secondary\)/
    );

    const failures: string[] = [];
    for (const theme of THEMES.keys()) {
      const fill = color(theme, 'status-failed-bg');
      const pairs: Array<[string, RgbColor]> = [
        ['label and Retry', color(theme, 'status-error')],
        ['Discard', color(theme, 'text-secondary')],
        ['status text', color(theme, 'text-muted')]
      ];
      for (const [label, fg] of pairs) {
        const measured = ratio(fg, fill);
        if (measured < 4.5) failures.push(`${theme} ${label}: ${measured.toFixed(3)}`);
      }
    }
    expect(failures, `failed-bubble line below 4.5:1:\n${failures.join('\n')}`).toEqual([]);
  });
});
