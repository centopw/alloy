import type { RoomMemberDto } from '../generated/index.js';
import { memberLabel } from './members.svelte.js';

/** An `@` token being typed: `start` indexes the `@`, `query` is the text after it. */
export interface ActiveMention {
  start: number;
  query: string;
}

/** Most suggestions the picker shows at once. */
export const MENTION_LIMIT = 8;

// `@` at the start of the text or after whitespace, followed by non-space characters up to the caret.
// The `@` in `a@b.com` is preceded by a letter, so it never matches.
const TOKEN_AT_CARET = /(^|\s)@(\S*)$/;

/** The `@query` token ending at `caret`, or null when the caret is not inside one. */
export function activeMention(text: string, caret: number): ActiveMention | null {
  if (caret < 0 || caret > text.length) return null;
  const match = TOKEN_AT_CARET.exec(text.slice(0, caret));
  if (!match) return null;
  return { start: match.index + match[1].length, query: match[2] };
}

/** 0 = name starts with the query, 1 = name contains it, 2 = user id contains it. */
function matchRank(member: RoomMemberDto, query: string): number | null {
  if (query === '') return 0;
  const label = memberLabel(member).toLowerCase();
  if (label.startsWith(query)) return 0;
  if (label.includes(query)) return 1;
  if (member.user_id.toLowerCase().includes(query)) return 2;
  return null;
}

/** Members to suggest for `query`: by match quality, then by label. */
export function rankMembers(
  members: readonly RoomMemberDto[],
  query: string,
  limit: number
): RoomMemberDto[] {
  const q = query.trim().toLowerCase();
  const ranked: Array<{ member: RoomMemberDto; rank: number; label: string }> = [];
  for (const member of members) {
    const rank = matchRank(member, q);
    if (rank === null) continue;
    ranked.push({ member, rank, label: memberLabel(member).toLowerCase() });
  }
  ranked.sort(
    (a, b) =>
      a.rank - b.rank ||
      a.label.localeCompare(b.label) ||
      a.member.user_id.localeCompare(b.member.user_id)
  );
  return ranked.slice(0, Math.max(0, limit)).map((r) => r.member);
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Whether `@label` appears as a whole mention: at a word start and not followed by more name
 * characters. Mentions are plain text on every v2 network, so the label is the only marker.
 */
export function containsMention(text: string, label: string): boolean {
  if (label === '') return false;
  const pattern = new RegExp(`(?<!\\S)@${escapeRegExp(label)}(?![\\p{L}\\p{N}_])`, 'u');
  return pattern.test(text);
}

/** Whether any of the signed-in user's names is mentioned as a whole `@Label` token. */
export function mentionsAny(text: string, labels: readonly string[]): boolean {
  return labels.some((label) => containsMention(text, label));
}

/** One run of a message body: plain text, or an `@` token. */
export type MentionSegment =
  | { kind: 'text'; text: string }
  /** `userId` is the room member the token names, or null when it names nobody here. */
  | { kind: 'mention'; text: string; userId: string | null };

// A name character: a `@Lena` token must not match inside `@LenaFischer`.
const NAME_CHAR = /[\p{L}\p{N}_]/u;
// What may not precede the `@`: the local part of an address (`a@b.com`), or a path segment.
const TOKEN_PREDECESSOR = /[\p{L}\p{N}_.%+-]/u;

interface MentionCandidate {
  userId: string;
  label: string;
  labelLower: string;
  isUsername: boolean;
}

// A room's member list is the same array for every message of that room, so the names a body can
// mention are prepared once per list rather than per body: a timeline re-renders many bodies.
const candidateLists = new WeakMap<readonly RoomMemberDto[], MentionCandidate[]>();

function mentionCandidates(members: readonly RoomMemberDto[]): MentionCandidate[] {
  const cached = candidateLists.get(members);
  if (cached) return cached;
  const candidates: MentionCandidate[] = [];
  for (const member of members) {
    const label = memberLabel(member).trim();
    const labelLower = label.toLowerCase();
    const username = member.username?.trim().replace(/^@+/, '') ?? '';
    const usernameLower = username.toLowerCase();
    if (label !== '') {
      candidates.push({
        userId: member.user_id,
        label,
        labelLower,
        isUsername: usernameLower !== '' && usernameLower === labelLower,
      });
    }
    if (username !== '' && usernameLower !== labelLower) {
      candidates.push({
        userId: member.user_id,
        label: username,
        labelLower: usernameLower,
        isUsername: true,
      });
    }
  }
  // Longest match first so a two-word display name is not cut to its first word; on a length tie,
  // an exact username beats a display name.
  candidates.sort(
    (a, b) =>
      b.label.length - a.label.length ||
      Number(b.isUsername) - Number(a.isUsername) ||
      a.label.localeCompare(b.label) ||
      a.userId.localeCompare(b.userId)
  );
  candidateLists.set(members, candidates);
  return candidates;
}

/**
 * Splits a plain body (or a formatted body's text node) into text and `@mention` runs. A token
 * names a room member when the text after `@` matches that member's display name (longest first:
 * "@Lena Fischer" over "@Lena") or Telegram username (exact, case-insensitive). Every `@token` is
 * still returned as a mention even when it names nobody or the roster has not loaded — coloured,
 * just not clickable. An `@` inside an address (`a@b.com`) is never a mention.
 */
export function mentionSegments(
  text: string,
  members: readonly RoomMemberDto[]
): MentionSegment[] {
  if (text === '') return [];
  if (!text.includes('@')) return [{ kind: 'text', text }];
  // `membersOf` hands back a fresh empty array for an unloaded room, so skip the WeakMap cache
  // when empty while still colouring `@token`s as unclickable mentions.
  const candidates = members.length === 0 ? [] : mentionCandidates(members);

  const segments: MentionSegment[] = [];
  let plain = '';
  let i = 0;
  const flush = () => {
    if (plain !== '') {
      segments.push({ kind: 'text', text: plain });
      plain = '';
    }
  };

  while (i < text.length) {
    if (text[i] !== '@' || (i > 0 && TOKEN_PREDECESSOR.test(text[i - 1]))) {
      plain += text[i];
      i += 1;
      continue;
    }
    const after = i + 1;
    // Compared slice by slice on the original so a case mapping that changes length cannot shift
    // the indices the segments are cut from.
    const hit = candidates.find((candidate) => {
      const written = text.slice(after, after + candidate.label.length);
      return (
        written.length === candidate.label.length &&
        written.toLowerCase() === candidate.labelLower &&
        !NAME_CHAR.test(text[after + candidate.label.length] ?? '')
      );
    });
    if (hit) {
      flush();
      segments.push({
        kind: 'mention',
        text: text.slice(i, i + 1 + hit.label.length),
        userId: hit.userId,
      });
      i += 1 + hit.label.length;
      continue;
    }
    const unknown = /^@[\p{L}\p{N}_]+/u.exec(text.slice(i));
    if (unknown) {
      flush();
      segments.push({ kind: 'mention', text: unknown[0], userId: null });
      i += unknown[0].length;
      continue;
    }
    plain += text[i];
    i += 1;
  }
  flush();
  return segments;
}

// Only exact positive integer user IDs from Telegram inline name mentions (`tg://user?id=N`).
const TG_USER_HREF = /^tg:\/\/user\?id=([1-9]\d*)$/i;

/**
 * Maps a Telegram inline-mention link (`tg://user?id=12345`) to the member `user_id` the engine
 * assigns (`u12345`, matching `alloy_telegram::mapping::encode_peer`). Returns null for any other
 * URL or scheme.
 */
export function telegramMentionUserId(href: string): string | null {
  const match = TG_USER_HREF.exec(href.trim());
  return match ? `u${match[1]}` : null;
}

/** DOM id of the picker option at `index`, for `aria-activedescendant`. */
export function mentionOptionId(listId: string, index: number): string {
  return `${listId}-option-${index}`;
}
