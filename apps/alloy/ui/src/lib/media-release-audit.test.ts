import { describe, expect, it } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';

/**
 * Guard test (WebKit media memory):
 * Flags `<video>` / `<audio>` opening tags in `.svelte` files that lack `use:releaseMedia`.
 * WebKit keeps a media element's decoder and buffers alive after the element leaves the page
 * until the JS garbage collector runs, which in practice never happens inside Alloy's WKWebView.
 * The timeline is virtualized, so every scroll past a video leaks its memory unless the element
 * is paused, its `src` removed and `load()` called on destroy.
 *
 * Reviewed exceptions are keyed by "relative/path.svelte:line" with a brief justification.
 */
const ALLOWLIST: Record<string, string> = {};

const UI_ROOT = path.resolve(__dirname, '..', '..', 'src', 'lib');
const RELEASE_ACTION = /(?:^|\s)use:releaseMedia(?=[\s/>]|$)/;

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

/**
 * Blanks out HTML comments, `<script>` and `<style>` blocks while keeping newlines so reported
 * line numbers still match the source file.
 */
function maskNonMarkup(src: string): string {
  return src.replace(
    /<!--[\s\S]*?-->|<script\b[\s\S]*?<\/script>|<style\b[\s\S]*?<\/style>/gi,
    (block) => block.replace(/[^\n]/g, ' '),
  );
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

/** Skips a `{...}` Svelte expression, respecting quoted strings. Returns the index after `}`. */
function skipBraces(src: string, start: number): number {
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
      depth--;
      if (depth === 0) return i + 1;
    }
  }
  return src.length;
}

function lineAt(src: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index; i++) {
    if (src[i] === '\n') line++;
  }
  return line;
}

/**
 * Walks the template looking for real opening `<video>` / `<audio>` tags. HTML comments,
 * script/style blocks, quoted attributes and Svelte expressions are skipped, so `<video` in a
 * comment, JS string, attribute value or expression is not reported; multiline tags and
 * attributes in any order are inspected as one tag.
 */
export function findUnreleasedMediaTags(src: string): Array<{ line: number; tag: string; text: string }> {
  const masked = maskNonMarkup(src);
  const found: Array<{ line: number; tag: string; text: string }> = [];
  let i = 0;
  while (i < masked.length) {
    const ch = masked[i];
    if (ch === '{') {
      i = skipBraces(masked, i);
      continue;
    }
    if (ch !== '<') {
      i++;
      continue;
    }
    const nameMatch = /^<([A-Za-z][\w:-]*)/.exec(masked.slice(i));
    if (!nameMatch) {
      i++;
      continue;
    }
    const end = findOpeningTagEnd(masked, i + 1 + nameMatch[1].length);
    if (end < 0) break;
    const tagName = nameMatch[1].toLowerCase();
    if (tagName === 'video' || tagName === 'audio') {
      const tagText = masked.slice(i, end + 1);
      if (!RELEASE_ACTION.test(tagText)) {
        found.push({
          line: lineAt(src, i),
          tag: tagName,
          text: src.slice(i, end + 1).replace(/\s+/g, ' ').trim(),
        });
      }
    }
    i = end + 1;
  }
  return found;
}

describe('media-release-audit: every media element releases its decoder on destroy', () => {
  it('flags synthetic <video> and <audio> tags lacking use:releaseMedia', () => {
    const sample = `
      <video src={a} controls></video>
      <audio
        src={b}
        use:releaseMedia
      ></audio>
      <VIDEO src={c}></VIDEO>
      <video use:releaseMedia src={d}></video>
    `;
    const hits = findUnreleasedMediaTags(sample);
    expect(hits.map((hit) => `${hit.line}:${hit.tag}`)).toEqual(['2:video', '7:video']);
  });

  it('catches a tag split across lines with attributes in any order', () => {
    const sample = `
      <video
        controls
        src={a}
        class="x"
      ></video>
      <video
        controls
        use:releaseMedia
        src={b}
      ></video>
      <audio
        preload="metadata"
        use:releaseMedia
        src={c}
      ></audio>
      <audio
        src={d}
        controls
      ></audio>
      <video src={e} use:releaseMedia controls></video>
      <audio use:releaseMedia src={f}></audio>
    `;
    const hits = findUnreleasedMediaTags(sample);
    expect(hits.map((hit) => `${hit.line}:${hit.tag}`)).toEqual(['2:video', '17:audio']);
  });

  it('ignores <video and <audio text inside comments, strings and expressions', () => {
    const sample = `
      <!-- <video src={a} controls></video> -->
      <!--
        <audio src={b}></audio>
      -->
      <script lang="ts">
        const html = '<video src="boom.mp4" controls></video>';
        const tpl = \`<audio src="boom.wav"></audio>\`;
      </script>
      <style>
        /* <video> */
      </style>
      <div title="<video src=x>"></div>
      <div data-x='<audio src=y>'></div>
      {'<video src="expr.mp4"></video>'}
      {condition ? '<audio src="expr.wav">' : ''}
      <video use:releaseMedia src={ok}></video>
    `;
    expect(findUnreleasedMediaTags(sample)).toEqual([]);
  });

  it('no unallowlisted <video> or <audio> tag lacks use:releaseMedia', () => {
    const violations: string[] = [];

    for (const file of findSvelteFiles(UI_ROOT)) {
      const rel = path.relative(UI_ROOT, file);
      const src = fs.readFileSync(file, 'utf8');
      for (const hit of findUnreleasedMediaTags(src)) {
        const key = `${rel}:${hit.line}`;
        if (key in ALLOWLIST) continue;
        violations.push(`${key}  <${hit.tag}>  ${hit.text}`);
      }
    }

    expect(
      violations,
      `Found ${violations.length} media element(s) without use:releaseMedia.\n${violations.join('\n')}`,
    ).toEqual([]);
  });
});
