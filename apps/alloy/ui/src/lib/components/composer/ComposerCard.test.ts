import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * The composer is a card, not a panel (ADR 0025 §1, §5): the same 20px radius and the same surface
 * as the conversation card above it, with no rim and no shadow, so the two read as one column and
 * depth comes from the surface alone.
 *
 * Measured live in Chrome at 1440x900 and 390x844 before the fix: `.chat` resolved
 * `border-radius: 20px; box-shadow: none`, while the composer directly below it resolved
 * `border-radius: 12px` (`--alloy-radii-lg`) and `box-shadow: rgba(23, 25, 28, 0.06) 0 1px 2px`.
 * jsdom has no cascade for a stylesheet inside a component, so this pins the declarations the
 * browser resolved rather than a computed style.
 */

const composerSource = readFileSync(
  resolve(process.cwd(), 'src/lib/components/composer/Composer.svelte'),
  'utf8'
);

/** The declarations of one rule's block, comments stripped. */
function ruleBlock(selector: string): string {
  const source = composerSource.replace(/\/\*[\s\S]*?\*\//g, '');
  const start = source.indexOf(`\n  ${selector} {`);
  expect(start, `${selector} exists`).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf('}', start));
}

describe('composer card', () => {
  it('uses the conversation card radius and surface, with no rim and no shadow', () => {
    const card = ruleBlock('.composer:not(.expanded)');
    expect(card).toMatch(/border-radius:\s*var\(--alloy-card-radius\)/);
    expect(card).toMatch(/background:\s*var\(--alloy-card-surface\)/);
    expect(card).toMatch(/border:\s*0;/);
    expect(card).toMatch(/box-shadow:\s*none;/);
    // A rim or an elevation would make the composer read as a floating panel beside the card above.
    expect(card).not.toMatch(/--alloy-chat-rim/);
    expect(card).not.toMatch(/--alloy-elevation/);
  });

  it('shows keyboard focus as a ring, never as elevation', () => {
    const focus = ruleBlock('.composer:not(.expanded):focus-within');
    expect(focus).toMatch(/box-shadow:\s*0 0 0 2px var\(--alloy-focus-ring-quiet\);/);
    expect(focus).not.toMatch(/--alloy-elevation/);
  });

  it('rounds the expanded overlay with the same card radius', () => {
    const surface = ruleBlock('.composer.expanded .composer-surface');
    expect(surface).toMatch(/border-radius:\s*0 0 var\(--alloy-card-radius\) var\(--alloy-card-radius\)/);
    const scrim = ruleBlock('.expanded-scrim');
    expect(scrim).toMatch(/border-radius:\s*0 0 var\(--alloy-card-radius\) var\(--alloy-card-radius\)/);
  });
});
