import { describe, expect, it } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';

/**
 * Guard test (WCAG 2.2 SC 2.5.3 Label in Name):
 * Flags `<button>` / `<Button>` elements that combine `aria-label` with visible text
 * children. Overriding visible text with `aria-label` breaks voice-control activation
 * when the accessible name drifts from the visible label. Prefer deriving the name from
 * visible DOM content plus `.sr-only` context instead.
 *
 * Reviewed exceptions are keyed by "relative/path.svelte:line" with a brief justification.
 */
const ALLOWLIST: Record<string, string> = {
  'components/common/Button.svelte:44':
    'shared Button primitive forwards optional ariaLabel prop for icon-only callers',
  'components/common/ContextMenu.svelte:750':
    'aria-label matches visible t("common-more") label identically',
  'components/common/EmojiPicker.svelte:430':
    'emoji-only glyph button; aria-label provides the emoji name',
  'components/common/EmojiPicker.svelte:499':
    'skin-tone swatch glyph button; aria-label names the tone',
  'components/common/QuickReactions.svelte:25':
    'emoji-only quick-reaction glyph button; aria-label names the reaction',
  'components/common/SegmentedControl.svelte:72':
    'aria-label matches visible {opt.label} identically',
  'components/common/Select.svelte:112':
    'aria-label includes both field label and visible {selectedLabel}',
  'components/composer/Composer.svelte:1165':
    'attachment preview aria-label includes fallback visible {item.name}',
  'components/settings/controls/SettingQuickReactions.svelte:38':
    'emoji-only quick-reaction glyph button; aria-label names the slot',
  'components/shell/MobileTabBar.svelte:29':
    'aria-label starts with visible "Chats" label and appends unread count',
  'components/shell/MobileTabBar.svelte:45':
    'aria-label matches visible t("common-settings") label identically',
  'components/shell/TopicsRail.svelte:151':
    'labelOf() starts with visible topic {name} and appends unread/mute state',
  'components/timeline/MediaView.svelte:230':
    'media frame button renders image/placeholder snippet, not visible button text',
  'components/timeline/MessageRow.svelte:947':
    'reaction chip aria-label includes both visible emoji {r.key} and {r.count}',
};

const UI_ROOT = path.resolve(__dirname, '..', '..', 'src', 'lib');
const OPEN_TAG = /<(button|Button)(?=[\s>/])/g;
const ARIA_LABEL_ATTR = /\s(?:aria-label|ariaLabel)=/;
const ARIA_HIDDEN_TRUE = /\saria-hidden\s*=\s*(?:"true"|'true'|\{\s*true\s*\})/;

function findSvelteFiles(dir: string): string[] {
  let results: string[] = [];
  for (const entry of fs.readdirSync(dir)) {
    const full = path.join(dir, entry);
    if (fs.statSync(full).isDirectory()) {
      results = results.concat(findSvelteFiles(full));
    } else if (entry.endsWith('.svelte') && !entry.includes('.test.')) {
      results.push(full);
    }
  }
  return results;
}

/** Returns the index of the '>' closing an opening tag, skipping quoted and braced content. */
function findOpeningTagEnd(src: string, start: number): number {
  let depth = 0;
  let quote: string | null = null;
  for (let i = start; i < src.length; i++) {
    const ch = src[i];
    if (quote) {
      if (ch === '\\') {
        i++;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quote = ch;
    } else if (ch === '{') {
      depth++;
    } else if (ch === '}') {
      depth = Math.max(0, depth - 1);
    } else if (ch === '>' && depth === 0) {
      return i;
    }
  }
  return -1;
}

/** Finds the matching closing tag `</name>` starting after the opening tag, respecting nesting. */
function findClosingTag(src: string, tagName: string, afterOpen: number): number {
  let depth = 1;
  let i = afterOpen;
  while (i < src.length) {
    const lt = src.indexOf('<', i);
    if (lt < 0) return -1;
    if (src.startsWith('<!--', lt)) {
      const commentEnd = src.indexOf('-->', lt + 4);
      if (commentEnd < 0) return -1;
      i = commentEnd + 3;
      continue;
    }
    if (src.startsWith(`</${tagName}`, lt)) {
      const after = src[lt + 2 + tagName.length];
      if (after === '>' || /\s/.test(after ?? '')) {
        depth--;
        if (depth === 0) return lt;
        const closeEnd = src.indexOf('>', lt);
        i = closeEnd < 0 ? src.length : closeEnd + 1;
        continue;
      }
    }
    if (src.startsWith(`<${tagName}`, lt)) {
      const after = src[lt + 1 + tagName.length];
      if (after === '>' || after === '/' || /\s/.test(after ?? '')) {
        const end = findOpeningTagEnd(src, lt + 1 + tagName.length);
        if (end < 0) return -1;
        if (src[end - 1] !== '/') depth++;
        i = end + 1;
        continue;
      }
    }
    const end = findOpeningTagEnd(src, lt + 1);
    if (end < 0) return -1;
    i = end + 1;
  }
  return -1;
}

/**
 * Extracts visible text/interpolation content from a button body, ignoring comments,
 * `<svg>` elements, `aria-hidden="true"` subtrees, tags, and Svelte control blocks.
 */
export function extractVisibleBodyText(body: string): string {
  let out = '';
  let i = 0;

  while (i < body.length) {
    const ch = body[i];
    if (ch === '<') {
      if (body.startsWith('<!--', i)) {
        const commentEnd = body.indexOf('-->', i + 4);
        i = commentEnd < 0 ? body.length : commentEnd + 3;
        continue;
      }
      if (body[i + 1] === '/') {
        const closeEnd = body.indexOf('>', i + 2);
        i = closeEnd < 0 ? body.length : closeEnd + 1;
        continue;
      }
      const nameMatch = /^<([A-Za-z][A-Za-z0-9:_-]*)/.exec(body.slice(i));
      if (!nameMatch) {
        i++;
        continue;
      }
      const tagName = nameMatch[1];
      const end = findOpeningTagEnd(body, i + nameMatch[0].length);
      if (end < 0) break;
      const opening = body.slice(i, end + 1);
      const selfClosing = body[end - 1] === '/';

      if (!selfClosing && (tagName === 'svg' || ARIA_HIDDEN_TRUE.test(opening))) {
        const closeIdx = findClosingTag(body, tagName, end + 1);
        if (closeIdx >= 0) {
          const closeEnd = body.indexOf('>', closeIdx);
          i = closeEnd < 0 ? body.length : closeEnd + 1;
          continue;
        }
      }
      i = end + 1;
      continue;
    }

    if (ch === '{') {
      // Find matching '}' skipping quotes and nested braces.
      let depth = 1;
      let quote: string | null = null;
      let j = i + 1;
      for (; j < body.length && depth > 0; j++) {
        const c = body[j];
        if (quote) {
          if (c === '\\') {
            j++;
            continue;
          }
          if (c === quote) quote = null;
          continue;
        }
        if (c === '"' || c === "'" || c === '`') quote = c;
        else if (c === '{') depth++;
        else if (c === '}') depth--;
      }
      const expr = body.slice(i + 1, j - 1).trim();
      // Ignore Svelte block tags ({#if}, {:else}, {/if}, {@const}, {@render}, etc.)
      // unless it's {@html ...} or {@render ...} which renders visible content.
      if (/^[@]html\b/.test(expr) || /^[@]render\b/.test(expr)) {
        out += `{${expr}}`;
      } else if (!/^[#:/@]/.test(expr)) {
        out += `{${expr}}`;
      }
      i = j;
      continue;
    }

    out += ch;
    i++;
  }

  return out.replace(/\s+/g, ' ').trim();
}

export function findAriaLabelTextButtons(src: string): Array<{ line: number; tag: string; text: string }> {
  const found: Array<{ line: number; tag: string; text: string }> = [];
  OPEN_TAG.lastIndex = 0;

  let match: RegExpExecArray | null;
  while ((match = OPEN_TAG.exec(src)) !== null) {
    const start = match.index;
    const name = match[1];
    const end = findOpeningTagEnd(src, start + match[0].length);
    if (end < 0) continue;

    const opening = src.slice(start, end + 1);
    if (!ARIA_LABEL_ATTR.test(opening)) continue;
    if (src[end - 1] === '/') continue;

    const closeIndex = findClosingTag(src, name, end + 1);
    if (closeIndex < 0) continue;

    const body = src.slice(end + 1, closeIndex);
    const visibleText = extractVisibleBodyText(body);
    if (visibleText.length === 0) continue;

    found.push({
      line: src.slice(0, start).split('\n').length,
      tag: opening.split('\n')[0].trim().slice(0, 80),
      text: visibleText.slice(0, 80),
    });
  }
  return found;
}

describe('label-in-name-audit: buttons with visible text do not override names with aria-label', () => {
  it('flags synthetic buttons that combine aria-label with visible text and ignores icon-only buttons', () => {
    const sample = `
      <button type="button" aria-label="Override">Visible label</button>
      <button type="button" aria-label="Jump to mention">
        <Icon icon={AtSign} size={20} />
        <span class="badge" aria-hidden="true">{count}</span>
      </button>
      <button type="button">
        <span>1.5x</span>
        <span class="sr-only">Playback speed</span>
      </button>
    `;
    const hits = findAriaLabelTextButtons(sample);
    expect(hits).toHaveLength(1);
    expect(hits[0].text).toBe('Visible label');
  });

  it('no unallowlisted <button> or <Button> combines aria-label with visible text children', () => {
    const violations: string[] = [];

    for (const file of findSvelteFiles(UI_ROOT)) {
      const rel = path.relative(UI_ROOT, file);
      const src = fs.readFileSync(file, 'utf8');
      for (const hit of findAriaLabelTextButtons(src)) {
        const key = `${rel}:${hit.line}`;
        if (key in ALLOWLIST) continue;
        violations.push(`${key}  ${hit.tag}  [visible: ${hit.text}]`);
      }
    }

    expect(
      violations,
      `Found ${violations.length} button(s) combining aria-label with visible text children.\n${violations.join('\n')}`
    ).toEqual([]);
  });
});
