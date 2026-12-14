import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Guard tests: form fields and buttons must use design-system common controls
 * (Select, TextField, TextArea, Button, IconButton) rather than raw browser controls.
 *
 * Scope: every `.svelte` file under `src/lib` and `src/routes`.
 *
 * Fails on:
 * - Any <select> outside Select.svelte
 * - Any <textarea> outside FORM_ALLOWLIST
 * - Any <input> outside FORM_ALLOWLIST unless its type is a literal non-text type (see NON_TEXT_INPUT_TYPES).
 *   A missing or dynamic type (type={...}) cannot be proven non-text, so it fails.
 * - Any <button> outside `src/lib/components/common/` and BUTTON_ALLOWLIST.
 */

const FORM_ALLOWLIST: Record<string, true> = {
  'TextField.svelte': true,
  'TextArea.svelte': true,
  'Composer.svelte': true,
  'CommandPalette.svelte': true,
  'Sidebar.svelte': true,
};

/**
 * Reviewed non-common files that legitimately render raw `<button>` elements (structural list rows,
 * reaction chips, tab items, media frames, backdrop scrims, etc.) rather than standard `Button` /
 * `IconButton` primitives. Keys are paths relative to `apps/alloy/ui/src/`.
 */
const BUTTON_ALLOWLIST: Record<string, string> = {
  'lib/components/composer/AttachmentPreview.svelte':
    'media preview carousel navigation, header controls, and thumbnail selectors',
  'lib/components/composer/Composer.svelte':
    'composer toolbar actions and attachment preview/remove controls',
  'lib/components/composer/FormatToolbar.svelte':
    'rich-text formatting toggle buttons in floating selection toolbar',
  'lib/components/composer/VoiceRecorder.svelte':
    'voice recording transport and send/delete controls',
  'lib/components/dev/Hud.svelte':
    'developer diagnostic HUD overlay controls',
  'lib/components/onboarding/Onboarding.svelte':
    'structural network selection cards and sticky overlay dismiss control',
  'lib/components/settings/SettingsDialog.svelte':
    'structural settings navigation list rows',
  'lib/components/settings/controls/SettingQuickReactions.svelte':
    'emoji quick-reaction slot buttons and reset control',
  'lib/components/settings/sections/Appearance.svelte':
    'theme preview swatch cards',
  'lib/components/shell/ChatHeader.svelte':
    'chat header navigation/toolbar buttons and room title trigger',
  'lib/components/shell/CommandPalette.svelte':
    'mobile back button inside quick-switcher header',
  'lib/components/shell/InboxStart.svelte':
    'inbox jump-to-chat trigger and shortcut row',
  'lib/components/shell/MobileTabBar.svelte':
    'bottom navigation tab bar items',
  'lib/components/shell/ProfileCardHost.svelte':
    'modal backdrop scrim dismiss button',
  'lib/components/shell/RoomInfoPanel.svelte':
    'inspector tab items, editable private note row, shared media tiles, and member rows',
  'lib/components/shell/RoomSearchPanel.svelte':
    'structural search result rows and inline retry action',
  'lib/components/shell/RoomSwipe.svelte':
    'swipe-reveal room row action buttons',
  'lib/components/shell/Sidebar.svelte':
    'filter tabs, room list rows, search result rows, and rail controls',
  'lib/components/shell/TopicsRail.svelte':
    'structural topic list rows',
  'lib/components/shell/UserPanel.svelte':
    'user panel footer settings trigger',
  'lib/components/tags/TagChip.svelte':
    'toggleable tag filter chip',
  'lib/components/tags/TagEditDialog.svelte':
    'tag colour swatch selector buttons',
  'lib/components/timeline/AudioPlayer.svelte':
    'audio playback, speed toggle, and retry controls',
  'lib/components/timeline/LocationCard.svelte':
    'location card open-in-maps trigger',
  'lib/components/timeline/MediaLightbox.svelte':
    'full-screen backdrop scrim dismiss button',
  'lib/components/timeline/MediaView.svelte':
    'interactive media frame button and retry trigger',
  'lib/components/timeline/MessageRow.svelte':
    'selection mark, avatar trigger, reaction chips, quick-action bar, and delivery-state actions',
  'lib/components/timeline/PinnedBar.svelte':
    'pinned message banner trigger and dismiss control',
  'lib/components/timeline/ReactionsSheet.svelte':
    'reaction filter tabs and remove action',
  'lib/components/timeline/ReplyQuote.svelte':
    'jump-to-replied-message quote button',
  'lib/components/timeline/Timeline.svelte':
    'floating scroll-to-mention and scroll-to-bottom FABs',
  'lib/components/updates/UpdateNotice.svelte':
    'clickable update banner body and inline action',
};

const NON_TEXT_INPUT_TYPES: Record<string, true> = {
  checkbox: true,
  radio: true,
  file: true,
  range: true,
  hidden: true,
  button: true,
  submit: true,
  reset: true,
  image: true,
};

const SRC_ROOT = path.resolve(__dirname, '..');

/**
 * Reads every `.svelte` component under `src/lib` and `src/routes` from disk at runtime rather
 * than through `import.meta.glob`, avoiding stale Vite module caches.
 */
function collectSvelteSources(): Array<[relPath: string, content: string]> {
  const results: Array<[string, string]> = [];
  for (const subdir of ['lib', 'routes']) {
    const dir = path.join(SRC_ROOT, subdir);
    if (!fs.existsSync(dir)) continue;
    for (const entry of fs.readdirSync(dir, { recursive: true, encoding: 'utf8' })) {
      if (!entry.endsWith('.svelte')) continue;
      const full = path.join(dir, entry);
      const rel = `${subdir}/${entry.split(path.sep).join('/')}`;
      results.push([rel, fs.readFileSync(full, 'utf8')]);
    }
  }
  return results.sort(([a], [b]) => a.localeCompare(b));
}

/** Returns the index of the '>' closing the opening tag, skipping quoted and braced content. */
function findOpeningTagEnd(src: string, start: number): number {
  let depth = 0;
  let quote: string | null = null;
  for (let i = start; i < src.length; i++) {
    const ch = src[i];
    if (quote) {
      if (ch === quote && src[i - 1] !== '\\') quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '{') {
      depth++;
    } else if (ch === '}') {
      depth--;
    } else if (ch === '>' && depth === 0) {
      return i;
    }
  }
  return -1;
}

describe('controls-audit: form fields and buttons use common design system controls', () => {
  const sources = collectSvelteSources();

  it('prohibits raw select outside Select.svelte', () => {
    const violations: string[] = [];

    for (const [file, content] of sources) {
      const base = file.split('/').pop() ?? file;
      if (base === 'Select.svelte') continue;

      const regex = /<select(?=[\s>/])/g;
      let match: RegExpExecArray | null;
      while ((match = regex.exec(content)) !== null) {
        const line = content.slice(0, match.index).split('\n').length;
        violations.push(`${file}:${line} - raw <select> used instead of Select`);
      }
    }

    expect(
      violations,
      `Found unauthorized <select> tags:\n${violations.join('\n')}`,
    ).toEqual([]);
  });

  it('prohibits raw textarea outside allowlist', () => {
    const violations: string[] = [];

    for (const [file, content] of sources) {
      const base = file.split('/').pop() ?? file;
      if (FORM_ALLOWLIST[base]) continue;

      const regex = /<textarea(?=[\s>/])/g;
      let match: RegExpExecArray | null;
      while ((match = regex.exec(content)) !== null) {
        const line = content.slice(0, match.index).split('\n').length;
        violations.push(`${file}:${line} - raw <textarea> used instead of TextArea`);
      }
    }

    expect(
      violations,
      `Found unauthorized <textarea> tags:\n${violations.join('\n')}`,
    ).toEqual([]);
  });

  it('prohibits raw text-like inputs outside allowlist', () => {
    const violations: string[] = [];

    for (const [file, content] of sources) {
      const base = file.split('/').pop() ?? file;
      if (FORM_ALLOWLIST[base]) continue;

      const regex = /<input(?=[\s>/])/g;
      let match: RegExpExecArray | null;
      while ((match = regex.exec(content)) !== null) {
        const end = findOpeningTagEnd(content, match.index);
        const tag = end !== -1 ? content.slice(match.index, end + 1) : match[0];
        const line = content.slice(0, match.index).split('\n').length;

        const typeMatch = tag.match(/\stype=(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i);
        const type = typeMatch
          ? (typeMatch[1] ?? typeMatch[2] ?? typeMatch[3]).toLowerCase()
          : null;

        // A missing or non-literal type cannot be proven non-text, so only known non-text types pass.
        if (!type || !NON_TEXT_INPUT_TYPES[type]) {
          violations.push(
            `${file}:${line} - raw <input${type ? ` type="${type}"` : ''}> used instead of TextField`,
          );
        }
      }
    }

    expect(
      violations,
      `Found unauthorized <input> tags:\n${violations.join('\n')}`,
    ).toEqual([]);
  });

  it('prohibits raw button outside common/ and documented allowlist', () => {
    const violations: string[] = [];

    for (const [file, content] of sources) {
      if (file.startsWith('lib/components/common/')) continue;
      if (file in BUTTON_ALLOWLIST) continue;

      const regex = /<button(?=[\s>/])/g;
      let match: RegExpExecArray | null;
      while ((match = regex.exec(content)) !== null) {
        const line = content.slice(0, match.index).split('\n').length;
        violations.push(
          `${file}:${line} - raw <button> used instead of Button or IconButton`,
        );
      }
    }

    expect(
      violations,
      `Found unauthorized <button> tags:\n${violations.join('\n')}`,
    ).toEqual([]);
  });

  it('keeps BUTTON_ALLOWLIST free of stale entries without raw buttons', () => {
    const byPath = new Map(sources);
    const stale: string[] = [];

    for (const file of Object.keys(BUTTON_ALLOWLIST)) {
      const content = byPath.get(file);
      if (!content || !/<button(?=[\s>/])/.test(content)) {
        stale.push(file);
      }
    }

    expect(
      stale,
      `Remove stale entries from BUTTON_ALLOWLIST:\n${stale.join('\n')}`,
    ).toEqual([]);
  });
});
