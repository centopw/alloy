import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const source = readFileSync(
  resolve(process.cwd(), 'src/lib/components/settings/SettingsDialog.svelte'),
  'utf8'
);

/** The desktop page rule, taken from the component's own stylesheet. */
function surfaceRule(): string {
  const match = source.match(/\.settings-surface \{([\s\S]*?)\n {2}\}/);
  expect(match).not.toBeNull();
  return match![1];
}

describe('SettingsDialog page', () => {
  it('starts after the shell grid’s rail column instead of under the rail’s active pill', () => {
    const rule = surfaceRule();

    // Window margin (safe area + shell gap) then the rail's own column width: the same tokens
    // AdaptiveShell gives its first grid column, so the two can never drift apart.
    expect(rule).toMatch(
      /left: calc\(\s*var\(--alloy-safe-area-left\) \+ var\(--alloy-shell-gap\) \+ var\(--alloy-layout-rail-width\)\s*\);/
    );
    // A bare rail width would put the page 6px inside the rail's 76px pill (x=88 of a pill to 94).
    expect(rule).not.toMatch(/left: var\(--alloy-layout-rail-width\);/);
  });

  it('keeps the phone drill-down full screen', () => {
    expect(source).toMatch(/@media \(max-width: 899px\) \{\s*\.settings-surface \{\s*left: 0;/);
  });
});
