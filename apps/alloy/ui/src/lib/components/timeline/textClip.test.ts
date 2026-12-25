import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Guards the two glyph-level defects a screenshot review found in the conversation.
 *
 * 1. Single-line labels that draw their own ellipsis (`overflow: hidden`) clip at the line box, not
 *    at the glyphs: a 1.15 line on 13px type shaves the descenders of g, j, p, q and y, and a
 *    Vietnamese stacked mark (ế, ộ, ữ) far more. Every one of those labels must keep enough line
 *    height for the ink, which is why this checks the ratio the app actually resolves.
 * 2. The sender name in a bubble head must keep its 44px touch target on phones without occupying
 *    44px of layout: the height goes to an overlay, so the name sits as close to the text as on
 *    desktop. This checks the arithmetic of that box.
 *
 * What jsdom cannot prove: there is no font engine, so it cannot rasterise a glyph and look for a
 * clipped descender. The ink extents are measured in a real browser; this test pins the layout facts
 * those extents depend on.
 */

const read = (path: string) => readFileSync(resolve(process.cwd(), path), 'utf8');
const tokensCss = read('src/lib/tokens.css');

interface Rule {
  selectors: string[];
  media: string;
  body: string;
}

/** Every style rule in a component, flattened out of at-rules with their condition kept. */
function rulesOf(source: string): Rule[] {
  const style = (/<style[^>]*>([\s\S]*?)<\/style>/.exec(source)?.[1] ?? '').replace(
    /\/\*[\s\S]*?\*\//g,
    ''
  );
  const rules: Rule[] = [];
  const walk = (css: string, media: string): void => {
    let index = 0;
    let preludeStart = 0;
    while (index < css.length) {
      if (css[index] !== '{') {
        index += 1;
        continue;
      }
      const prelude = css.slice(preludeStart, index).trim();
      let depth = 1;
      let end = index + 1;
      for (; end < css.length; end += 1) {
        if (css[end] === '{') depth += 1;
        else if (css[end] === '}') {
          depth -= 1;
          if (depth === 0) break;
        }
      }
      const body = css.slice(index + 1, end).trim();
      if (prelude.startsWith('@media')) {
        const condition = prelude.slice('@media'.length).trim();
        walk(body, [media, condition].filter(Boolean).join(' and '));
      } else if (!prelude.startsWith('@')) {
        rules.push({ selectors: prelude.split(',').map((s) => s.trim()), media, body });
      }
      index = end + 1;
      preludeStart = index;
    }
  };
  walk(style, '');
  return rules;
}

/** The numeric value of a `--alloy-*` token, from the default scope in tokens.css. */
function tokenNumber(name: string): number {
  const match = new RegExp(`${name}:\\s*([\\d.]+)`).exec(tokensCss);
  expect(match, `tokens.css defines ${name}`).not.toBeNull();
  return Number(match![1]);
}

/** The `line-height` a rule resolves to, as a multiple of its font size. */
function lineHeightRatio(body: string): number {
  const declared = /line-height:\s*([^;]+);/.exec(body)?.[1].trim();
  expect(declared, 'the rule declares its line height').toBeDefined();
  const token = /var\((--alloy-typography-line-height-[a-z]+)\)/.exec(declared!);
  return token ? tokenNumber(token[1]) : Number(declared);
}

/** The `line-height` a rule resolves to, in px for one of the typography size tokens. */
function lineHeightPx(body: string, sizeToken: string): number {
  return tokenNumber(sizeToken) * 16 * lineHeightRatio(body);
}

function findRule(rules: Rule[], selector: string): Rule | undefined {
  return rules.find((r) => r.selectors.includes(selector));
}

describe('single-line labels keep room for their glyphs', () => {
  // Below this the ink of a descender or a stacked Vietnamese mark leaves the line box and the
  // ellipsis clip cuts it. Both labels now use the 1.5 normal line height.
  const MIN_RATIO = 1.35;

  it('gives the pinned bar sender and preview a line box their glyphs fit in', () => {
    const preview = findRule(rulesOf(read('src/lib/components/timeline/PinnedBar.svelte')), '.preview');
    expect(preview, 'the pinned bar styles its preview').toBeDefined();
    expect(preview!.selectors).toContain('.sender');
    expect(preview!.body).toContain('overflow: hidden');
    expect(lineHeightRatio(preview!.body)).toBeGreaterThanOrEqual(MIN_RATIO);
  });

  it('gives the reply quote sender the same headroom', () => {
    const sender = findRule(rulesOf(read('src/lib/components/timeline/ReplyQuote.svelte')), '.sender');
    expect(sender, 'the reply quote overrides its sender leading').toBeDefined();
    expect(lineHeightRatio(sender!.body)).toBeGreaterThanOrEqual(MIN_RATIO);
  });

  it('gives the bubble sender name the normal line box and takes the extra leading back', () => {
    // A real browser measures the sender name's ink 2.2px outside the bubbles head's 1.15 line on
    // Vietnamese marks, and `overflow: hidden` cuts exactly that much off.
    const rules = rulesOf(read('src/lib/components/timeline/MessageRow.svelte'));
    const name = rules.find((rule) => rule.selectors.includes(".row[data-layout='bubbles'] .head :global(.alloy-user-name)"));
    expect(name, 'the bubbles head styles the sender name').toBeDefined();
    expect(lineHeightRatio(name!.body)).toBeGreaterThanOrEqual(MIN_RATIO);

    // The head keeps its own tight leading: a taller name box may not inflate the bubble.
    const head = findRule(rules, ".row[data-layout='bubbles'] .head")!;
    const tight = lineHeightPx(head.body, '--alloy-typography-size-sm');
    const normal = tokenNumber('--alloy-typography-size-sm') * 16 * lineHeightRatio(name!.body);
    expect(normal).toBeGreaterThan(tight);

    // Negative margins of (normal - tight) / 2 leave exactly the tight line in the layout.
    const margin = /margin-block:\s*(-?[\d.]+)px/.exec(name!.body);
    expect(margin, 'the extra leading is cancelled with vertical margins').not.toBeNull();
    expect(normal - Math.abs(Number(margin![1])) * 2).toBeCloseTo(tight, 1);
  });
});

describe('phone sender name: 44px target, text-height box', () => {
  it('keeps the touch target and cancels its height out of the head', () => {
    const rules = rulesOf(read('src/lib/components/timeline/MessageRow.svelte'));
    const phones = rules.filter((rule) => rule.media.includes('pointer: coarse'));
    const box = phones.find((rule) => rule.selectors.some((selector) => selector.endsWith('button.alloy-user-name)')));
    expect(box, 'the phone override targets the sender name button').toBeDefined();
    // The target itself stays: the global 44px rule is restated, and one line is centred in it.
    expect(box!.body).toMatch(/min-height:\s*var\(--alloy-touch-target\)/);
    expect(box!.body).toMatch(/line-height:\s*var\(--alloy-touch-target\)/);

    // The head's own leading: one line of `size-sm` at the bubbles head's tight ratio.
    const head = findRule(rules, ".row[data-layout='bubbles'] .head");
    expect(head, 'the bubbles head declares its leading').toBeDefined();
    const line = lineHeightPx(head!.body, '--alloy-typography-size-sm');
    expect(line).toBeLessThan(20);

    // Negative margins of (target - line) / 2 give the head back exactly one text line.
    const mobileCss = read('src/lib/mobile.css');
    const target = Number(/--alloy-touch-target:\s*(\d+)px/.exec(mobileCss)?.[1]);
    expect(target, 'mobile.css declares the touch target').toBeGreaterThanOrEqual(44);
    const margin = /margin-block:\s*(-?[\d.]+)px/.exec(box!.body);
    expect(margin, 'the height is cancelled with vertical margins').not.toBeNull();
    const cancelled = Math.abs(Number(margin![1])) * 2;
    expect(target - cancelled).toBeCloseTo(line, 0);
  });
});
