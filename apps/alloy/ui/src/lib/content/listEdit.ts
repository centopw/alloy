/**
 * Pure list-editing helpers for the message composer.
 *
 * Alloy sends plain text messages rendered with `white-space: pre-wrap` (there is no client-side
 * markdown-to-HTML list renderer in `src/lib/content`), so one indent level is two spaces — the
 * standard CommonMark minimum for `- ` nesting and compact enough for narrow chat bubbles.
 */

export const LIST_INDENT = '  ';

export type ListKind = 'bullet' | 'ordered';

export interface ListEditResult {
  text: string;
  /** Selection start after the edit. */
  start: number;
  /** Selection end after the edit. */
  end: number;
}

/**
 * Matches a Markdown list item line: optional leading spaces, an unordered bullet (`-`, `*`, `+`)
 * or ordered marker (`1.`, `1)`), at least one space, and the item body.
 */
const LIST_LINE = /^( *)(?:([-*+])|(\d+)([.)]))( +)(.*)$/;

interface ParsedListLine {
  indent: string;
  bullet: string | undefined;
  number: string | undefined;
  delimiter: string | undefined;
  /** Character offset within the line where the item content begins (right after marker + spaces). */
  contentOffset: number;
  content: string;
}

function parseListLine(line: string): ParsedListLine | null {
  const match = LIST_LINE.exec(line);
  if (!match) return null;
  const [, indent, bullet, number, delimiter, spaces, content] = match;
  const markerLen = bullet ? bullet.length : (number?.length ?? 0) + (delimiter?.length ?? 0);
  return {
    indent,
    bullet,
    number,
    delimiter,
    contentOffset: indent.length + markerLen + spaces.length,
    content,
  };
}

/** How much a single prefix replacement at `origLineStart` shifts an original offset `origPos`. */
function offsetDelta(origPos: number, origLineStart: number, deleted: number, inserted: number): number {
  if (origPos < origLineStart) return 0;
  if (origPos <= origLineStart + deleted) return origLineStart + inserted - origPos;
  return inserted - deleted;
}

/**
 * Indents or outdents every list line touched by `start`..`end` by one level (2 spaces).
 *
 * Returns `null` when no line changes — either no touched line is a list item, or `direction` is
 * `'outdent'` and every touched list line is already at level 0. Callers let the key fall through
 * to normal focus movement in that case, avoiding a keyboard trap when the caret sits on a level-0
 * list item. Mixed selections with at least one indented list line still outdent.
 */
export function indentListLines(
  text: string,
  start: number,
  end: number,
  direction: 'indent' | 'outdent',
): ListEditResult | null {
  const from = Math.max(0, Math.min(start, end));
  const to = Math.min(text.length, Math.max(start, end));

  const blockStart = text.lastIndexOf('\n', from - 1) + 1;
  // A selection ending right after a newline stops on the previous line; it does not touch the next line.
  const blockEnd =
    to > from && text[to - 1] === '\n'
      ? to - 1
      : (() => {
          const nl = text.indexOf('\n', to);
          return nl === -1 ? text.length : nl;
        })();

  const lines = text.slice(blockStart, blockEnd).split('\n');
  let changed = false;
  let cursor = blockStart;
  let deltaFrom = 0;
  let deltaTo = 0;

  const updated = lines.map((line) => {
    const origLineStart = cursor;
    cursor += line.length + 1; // +1 for the '\n' separator
    const parsed = parseListLine(line);
    if (!parsed) return line;

    if (direction === 'indent') {
      changed = true;
      deltaFrom += offsetDelta(from, origLineStart, 0, LIST_INDENT.length);
      deltaTo += offsetDelta(to, origLineStart, 0, LIST_INDENT.length);
      return LIST_INDENT + line;
    }

    const remove = Math.min(parsed.indent.length, LIST_INDENT.length);
    if (remove === 0) return line;
    changed = true;
    deltaFrom += offsetDelta(from, origLineStart, remove, 0);
    deltaTo += offsetDelta(to, origLineStart, remove, 0);
    return line.slice(remove);
  });

  if (!changed) return null;

  const nextText = text.slice(0, blockStart) + updated.join('\n') + text.slice(blockEnd);
  return {
    text: nextText,
    start: from + deltaFrom,
    end: to + deltaTo,
  };
}

/**
 * Toggles a bulleted (`- `) or numbered (`1. `) list prefix on every line touched by `start`..`end`.
 *
 * - If every target line already uses `kind`, its list marker is removed (indentation stays).
 * - If a target line uses the other list kind, its marker is converted in place.
 * - Multi-line selections leave blank lines untouched; a single empty line starts a new item so
 *   the user can begin typing right after the marker.
 */
export function toggleListLines(
  text: string,
  start: number,
  end: number,
  kind: ListKind,
): ListEditResult {
  const from = Math.max(0, Math.min(start, end));
  const to = Math.min(text.length, Math.max(start, end));

  const blockStart = text.lastIndexOf('\n', from - 1) + 1;
  const blockEnd =
    to > from && text[to - 1] === '\n'
      ? to - 1
      : (() => {
          const nl = text.indexOf('\n', to);
          return nl === -1 ? text.length : nl;
        })();

  const lines = text.slice(blockStart, blockEnd).split('\n');
  const parsedLines = lines.map((line) => parseListLine(line));
  const targetIndices = lines
    .map((line, idx) => (lines.length === 1 || line.trim().length > 0 ? idx : -1))
    .filter((idx) => idx >= 0);

  const isTargetKind = (p: ParsedListLine | null) =>
    kind === 'bullet' ? p?.bullet !== undefined : p?.number !== undefined;
  const removing =
    targetIndices.length > 0 && targetIndices.every((idx) => isTargetKind(parsedLines[idx]));

  let cursor = blockStart;
  let deltaFrom = 0;
  let deltaTo = 0;
  let itemNum = 1;

  const updated = lines.map((line, idx) => {
    const origLineStart = cursor;
    cursor += line.length + 1;
    if (!targetIndices.includes(idx)) return line;

    const parsed = parsedLines[idx];
    if (removing && parsed) {
      const markerStart = origLineStart + parsed.indent.length;
      const markerLen = parsed.contentOffset - parsed.indent.length;
      deltaFrom += offsetDelta(from, markerStart, markerLen, 0);
      deltaTo += offsetDelta(to, markerStart, markerLen, 0);
      return parsed.indent + parsed.content;
    }

    const nextMarker = kind === 'bullet' ? '- ' : `${itemNum++}. `;
    if (parsed) {
      const markerStart = origLineStart + parsed.indent.length;
      const oldMarkerLen = parsed.contentOffset - parsed.indent.length;
      deltaFrom += offsetDelta(from, markerStart, oldMarkerLen, nextMarker.length);
      deltaTo += offsetDelta(to, markerStart, oldMarkerLen, nextMarker.length);
      return parsed.indent + nextMarker + parsed.content;
    }

    const lead = /^ */.exec(line)?.[0] ?? '';
    const insertAt = origLineStart + lead.length;
    deltaFrom += offsetDelta(from, insertAt, 0, nextMarker.length);
    deltaTo += offsetDelta(to, insertAt, 0, nextMarker.length);
    return lead + nextMarker + line.slice(lead.length);
  });

  const nextText = text.slice(0, blockStart) + updated.join('\n') + text.slice(blockEnd);
  return {
    text: nextText,
    start: from + deltaFrom,
    end: to + deltaTo,
  };
}

/**
 * Continues a list on a new line, or ends it when pressed on an empty list item.
 *
 * Returns `null` when the caret is not on a list item (or sits before the item's marker ends), so
 * callers fall back to inserting a plain newline.
 */
export function continueList(text: string, start: number, end: number): ListEditResult | null {
  const from = Math.max(0, Math.min(start, end));
  const to = Math.min(text.length, Math.max(start, end));

  const lineStart = text.lastIndexOf('\n', from - 1) + 1;
  const nl = text.indexOf('\n', from);
  const lineEnd = nl === -1 ? text.length : nl;
  const line = text.slice(lineStart, lineEnd);

  const parsed = parseListLine(line);
  if (!parsed) return null;

  // Before the marker finishes (e.g. caret at column 0 before `- item`), insert a plain newline.
  const markerEnd = lineStart + parsed.contentOffset;
  if (from < markerEnd) return null;

  // An empty list item ends the list by stripping its indent and marker instead of adding another.
  if (parsed.content.trim() === '' && to <= lineEnd) {
    return {
      text: text.slice(0, lineStart) + text.slice(lineEnd),
      start: lineStart,
      end: lineStart,
    };
  }

  const nextMarker = parsed.bullet
    ? `${parsed.indent}${parsed.bullet} `
    : `${parsed.indent}${Number.parseInt(parsed.number!, 10) + 1}${parsed.delimiter} `;
  const insert = `\n${nextMarker}`;
  const caret = from + insert.length;
  return {
    text: text.slice(0, from) + insert + text.slice(to),
    start: caret,
    end: caret,
  };
}
