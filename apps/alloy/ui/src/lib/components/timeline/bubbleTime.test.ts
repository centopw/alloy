import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const rowSource = readFileSync(
  resolve(process.cwd(), 'src/lib/components/timeline/MessageRow.svelte'),
  'utf8'
);

describe('bubble timestamp CSS inline flow', () => {
  it('uses zero per-row JS observers or layout measurement loops for timestamp placement', () => {
    expect(rowSource).not.toContain('ResizeObserver');
    expect(rowSource).not.toContain('createTreeWalker');
    expect(rowSource).not.toContain('getClientRects');
    expect(rowSource).not.toContain('document.fonts');
    expect(rowSource).not.toContain('scheduleTimeMeasure');
    expect(rowSource).not.toContain('measureTimePlacement');
    expect(rowSource).not.toContain('lastLineInk');
    expect(rowSource).not.toContain('timeTextWidth');
    expect(rowSource).not.toContain('--bubble-time-space');
  });

  it('hides the inline layout spacer from assistive technology and text selection', () => {
    const spacers = rowSource.match(/<span class="time-space"[^>]*>/g) ?? [];
    expect(spacers.length).toBe(2);
    for (const tag of spacers) {
      expect(tag).toContain('aria-hidden="true"');
    }
    const spaceRule = rowSource.match(/\n {2}\.time-space \{[^}]*\}/)?.[0];
    expect(spaceRule, '.time-space CSS rule exists').toBeTruthy();
    expect(spaceRule).toContain('display: inline-block;');
    expect(spaceRule).toContain('visibility: hidden;');
    expect(spaceRule).toContain('user-select: none;');
    expect(spaceRule).toContain('white-space: nowrap;');
    expect(spaceRule).toContain('font-variant-numeric: tabular-nums;');
  });

  it('only enables inline flow for eligible text bubbles without block-ending HTML', () => {
    const inlineBlock = rowSource.match(/const inlineTime = \$derived\(([\s\S]*?)\);/)?.[1];
    expect(inlineBlock, 'inlineTime derived exists').toBeTruthy();
    expect(inlineBlock).toContain("layout === 'bubbles'");
    expect(inlineBlock).toContain("item.content.kind === 'TextMessage'");
    expect(inlineBlock).toContain('!jumbo');
    expect(inlineBlock).toContain('!(canReact && item.reactions.length > 0)');
    expect(inlineBlock).toContain('!sending');
    expect(inlineBlock).toContain('!failed');
    expect(inlineBlock).toContain('HTML_BLOCK_END.test(html)');
  });
});
