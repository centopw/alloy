import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Guards for the Copper Fluent inbox chrome, from the reviewer's screenshot pass:
 *
 * 1. a selected row used to paint its pin, mute bell, network glyph and count on the card's own
 *    tokens above a copper fill — the pin disappeared in dark themes and Solarized Sand;
 * 2. an unread row stamped the raw accent, which is under 4.5:1 on the card or on row hover in
 *    most themes (Midnight Ocean, Rose Pine, Tokyo Sunset, Emerald Forest were called out);
 * 3. the search field was a bordered hairline box on its own inset instead of the preview's
 *    borderless field on the same rail as the heading and the rows;
 * 4. the phone's filter rows started on three different insets and split networks from tags into
 *    separate rows with two chip shapes;
 * 5. the tab bar's copper bar touched the label and its count pill sat on the glyph.
 *
 * The measured colours come from the generated theme CSS the app actually loads.
 */

import { contrastRatio, type RgbColor } from '$lib/identity/userColor';
import { mixOver, parseThemes, themeColor } from '$lib/theme/themeCss';

const read = (path: string) => readFileSync(resolve(process.cwd(), path), 'utf8');

const tokensCss = read('src/lib/tokens.css');
const layoutCss = read('src/lib/layout.css');
const sidebarSource = read('src/lib/components/shell/Sidebar.svelte');
const tagChipSource = read('src/lib/components/tags/TagChip.svelte');
const tabBarSource = read('src/lib/components/shell/MobileTabBar.svelte');

const THEMES = parseThemes(read('src/lib/theme/generated/themes.css'));

const color = (theme: string, name: string) => themeColor(THEMES, theme, name);
const ratio = contrastRatio;

/**
 * The declarations of a top-level rule with this exact selector line. The needle starts at a line
 * break so an indented copy inside a container query cannot answer for the real rule.
 */
function ruleBlock(source: string, selector: string): string {
  const start = source.indexOf(`\n${selector}`);
  expect(start, `${selector} exists`).toBeGreaterThanOrEqual(0);
  return source.slice(start + 1, source.indexOf('}', start));
}

describe('inbox chrome (review pass)', () => {
  it('measures all twelve compiled themes', () => {
    expect([...THEMES.keys()].sort()).toHaveLength(12);
  });

  it('stamps an unread row with the link token, which clears 4.5:1 on the card and on hover', () => {
    const stamp = ruleBlock(sidebarSource, '  .row.unread .time {');
    expect(stamp).toMatch(/color:\s*var\(--alloy-color-text-link\)/);
    // The raw accent is what the reviewer could not read; it must not come back.
    expect(sidebarSource).not.toMatch(/\.row\.unread \.time \{[^}]*var\(--alloy-color-accent-primary\)/);

    const failures: string[] = [];
    for (const theme of THEMES.keys()) {
      const card = color(theme, 'surface-panel');
      const link = color(theme, 'text-link');
      const hover = mixOver(color(theme, 'text-primary'), card, 0.05);
      for (const [where, background] of [
        ['card', card],
        ['row hover', hover]
      ] as const) {
        const measured = ratio(link, background);
        if (measured < 4.5) failures.push(`${theme} ${where}: ${measured.toFixed(3)}`);
      }
    }
    expect(failures).toEqual([]);
  });

  it('records why the raw accent could not stay: it misses AA in most themes', () => {
    const failing = [...THEMES.keys()].filter((theme) => {
      const background = color(theme, 'surface-panel');
      const accent = color(theme, 'accent-primary');
      return (
        ratio(accent, background) < 4.5 ||
        ratio(accent, mixOver(color(theme, 'text-primary'), background, 0.05)) < 4.5
      );
    });
    expect(failing.length).toBeGreaterThanOrEqual(6);
    expect(failing).toEqual(
      expect.arrayContaining(['midnight-ocean', 'rose-pine', 'tokyo-sunset', 'emerald-forest'])
    );
  });

  it('follows the selected-row token wiring the marks rely on', () => {
    expect(tokensCss).toMatch(/--alloy-selected-surface:\s*var\(--alloy-color-accent-fill\)/);
    expect(tokensCss).toMatch(/--alloy-selected-text:\s*var\(--alloy-color-text-on-accent\)/);
    expect(tokensCss).toMatch(
      /--alloy-selected-text-secondary:\s*color-mix\(\s*in srgb,\s*var\(--alloy-selected-text\) 84%/
    );
  });

  it('draws every mark in a selected row with the selected ink pair', () => {
    // One rule paints the pin, the mute bell, the marked-unread dot and the network glyph with the
    // row's own ink instead of the card's muted/secondary/brand colours they inherited before.
    expect(sidebarSource).toMatch(
      /button\.row\.active \.pin-mark,[\s\S]{0,160}button\.row\.active \.mark,[\s\S]{0,160}button\.row\.active \.dot,[\s\S]{0,160}button\.row\.active \.net \{\s*color: var\(--alloy-selected-text\)/
    );
    // The network glyph drops its card-coloured disc rather than sitting on the card surface.
    expect(sidebarSource).toMatch(
      /button\.row\.active \.net \{\s*background: var\(--alloy-selected-surface\);\s*box-shadow: 0 0 0 2px var\(--alloy-selected-surface\)/
    );
    expect(sidebarSource).not.toMatch(/button\.row\.active \.net \{[^}]*surface-elevated/);
    // The count and the Draft flag flip to an ink pill: their soft badge colours sit on the card.
    expect(sidebarSource).toMatch(
      /button\.row\.active \.draft,\s*\n\s*button\.row\.active :global\(\.alloy-badge\) \{\s*background: var\(--alloy-selected-text\);\s*color: var\(--alloy-selected-surface\)/
    );
  });

  it('paints the marked-unread dot with the row ink instead of accent on accent', () => {
    // The dot is filled, so the shared `color:` rule above never reached it: it kept the raw accent
    // and vanished on the copper fill in every theme.
    expect(sidebarSource).toMatch(
      /button\.row\.active:not\(\.compact-row\) \.dot \{\s*background: var\(--alloy-selected-text\)/
    );

    const failures: string[] = [];
    for (const theme of THEMES.keys()) {
      const ink = color(theme, 'text-on-accent');
      const accent = color(theme, 'accent-primary');
      // A 4px mark needs 3:1 against what it sits on; accent on the accent fill misses even that.
      const painted = ratio(ink, color(theme, 'accent-fill'));
      const before = ratio(accent, color(theme, 'accent-fill'));
      if (painted < 3) failures.push(`${theme} ink dot: ${painted.toFixed(3)}`);
      if (theme === 'alloy-dark' && before >= 3) failures.push(`${theme} claims the accent was legible`);
    }
    expect(failures).toEqual([]);
  });

  it('keeps the selected ink pair above 4.5:1 on the row fill in every theme', () => {
    const failures: string[] = [];
    for (const theme of THEMES.keys()) {
      const fill = color(theme, 'accent-fill');
      const ink = color(theme, 'text-on-accent');
      const secondary = mixOver(ink, fill, 0.84);
      for (const [name, foreground] of [
        ['ink', ink],
        ['secondary', secondary],
        ['ink pill numeral', fill]
      ] as const) {
        const measured = name === 'ink pill numeral' ? ratio(fill, ink) : ratio(foreground, fill);
        if (measured < 4.5) failures.push(`${theme} ${name} on the selected fill: ${measured.toFixed(3)}`);
      }
    }
    expect(failures).toEqual([]);
  });

  it('draws the search field as a borderless field on the list card one content rail', () => {
    const search = ruleBlock(sidebarSource, '  .search {');
    expect(search).toMatch(/border:\s*0;/);
    expect(search).toMatch(/background:\s*var\(--alloy-field-surface\)/);
    expect(search).not.toMatch(/#[0-9a-f]{3,6}|rgba?\(/i);

    // One inset for the heading, the search field, the phone's filter rows and the row content:
    // the groups' row inset plus the row's own padding.
    expect(sidebarSource).toMatch(
      /--sidebar-inset:\s*calc\(var\(--alloy-layout-row-inset\) \+ var\(--alloy-layout-row-pad-x\)\)/
    );
    expect(layoutCss).toMatch(/--alloy-layout-row-inset:\s*var\(--alloy-spacing-scale-2\)/);
    expect(layoutCss).toMatch(/--alloy-layout-row-pad-x:\s*var\(--alloy-spacing-scale-3\)/);
    expect(ruleBlock(sidebarSource, '  .head {')).toMatch(/padding:[^;]*var\(--sidebar-inset\)/);
    for (const selector of ['  .search-row {', '  .view-segments {', '  .filter-chips {', '  .tag-filter {']) {
      expect(ruleBlock(sidebarSource, selector), selector).toMatch(/margin:\s*0 var\(--sidebar-inset\)/);
    }
    expect(ruleBlock(sidebarSource, '  .groups {')).toMatch(/padding:\s*0 var\(--alloy-layout-row-inset\)/);
    expect(ruleBlock(sidebarSource, '  .row {')).toMatch(/padding:\s*0 var\(--alloy-layout-row-pad-x\)/);
  });

  it('gives tag chips the filled, borderless shape of the network chips', () => {
    const tagChip = ruleBlock(tagChipSource, '  .chip {');
    expect(tagChip).toMatch(/border:\s*0;/);
    expect(tagChip).toMatch(/background:\s*var\(--alloy-field-surface\)/);
    expect(ruleBlock(sidebarSource, '  .filter-chip {')).toMatch(/border:\s*0;/);
    expect(ruleBlock(sidebarSource, '  .filter-chip {')).toMatch(
      /background:\s*var\(--alloy-field-surface\)/
    );
    expect(tagChipSource).not.toMatch(/border:\s*1px solid var\(--alloy-color-surface-hover\)/);
    // A pressed tag reads exactly like a pressed network toggle.
    expect(tagChipSource).toMatch(/\.chip\.pressed \{\s*background: var\(--alloy-badge-soft\)/);
    expect(sidebarSource).toMatch(/\.filter-chip\[aria-pressed='true'\] \{\s*background: var\(--alloy-badge-soft\)/);
  });

  it('draws group avatars as circles in the list, like the chat header', () => {
    expect(sidebarSource).not.toMatch(/shape=\{r\.is_direct \? 'circle' : 'rounded'\}/);
    expect(sidebarSource.match(/shape="circle"/g)).toHaveLength(2);
  });

  it('keeps the tab bar underline under the label and its count pill off the glyph', () => {
    // The label used to pull itself up with a margin so the bar could fit; the bar now owns the
    // tab's bottom padding instead.
    const tab = ruleBlock(tabBarSource, '  .tab {');
    expect(tabBarSource).not.toMatch(/\.tab\.active \.label \{\s*margin-bottom/);
    expect(tab).toMatch(
      /padding: var\(--alloy-spacing-scale-1\) var\(--alloy-spacing-scale-2\) var\(--alloy-spacing-scale-2\)/
    );
    const indicator = ruleBlock(tabBarSource, '  .tab.active::after {');
    expect(indicator).toMatch(/height: 3px/);
    expect(indicator).toMatch(/bottom: 2px/);
    // The count pill sits beside the glyph box, never on the icon inside it.
    const badge = ruleBlock(tabBarSource, '  :global(.tab-badge) {');
    expect(badge).toMatch(/left: calc\(100% - 3px\)/);
    expect(badge).not.toMatch(/right:/);
  });
});
