import { describe, it, expect } from 'vitest';
import type { RoomMemberDto } from '../generated/index.js';
import {
  activeMention,
  mentionOptionId,
  mentionSegments,
  mentionsAny,
  rankMembers,
  telegramMentionUserId,
  type MentionSegment,
} from './mentions.js';

function member(
  user_id: string,
  display_name: string | null,
  role: string | null = null,
  username: string | null = null
): RoomMemberDto {
  return { user_id, display_name, username, avatar: null, role };
}

describe('activeMention', () => {
  it('detects a query mid-text up to the caret', () => {
    expect(activeMention('hi @bob there', 7)).toEqual({ start: 3, query: 'bob' });
  });

  it('returns null once the caret leaves the token', () => {
    expect(activeMention('hi @bob there', 13)).toBeNull();
  });

  it('opens with an empty query on a bare @', () => {
    expect(activeMention('@', 1)).toEqual({ start: 0, query: '' });
  });

  it('accepts an @ after a newline', () => {
    expect(activeMention('x\n@ann', 6)).toEqual({ start: 2, query: 'ann' });
  });

  it('ignores an @ inside an email address', () => {
    expect(activeMention('mail me@bob.com', 16)).toBeNull();
  });

  it('closes when whitespace follows the query', () => {
    expect(activeMention('@ann x', 6)).toBeNull();
  });

  it('rejects out-of-range carets', () => {
    expect(activeMention('@ann', -1)).toBeNull();
    expect(activeMention('@ann', 9)).toBeNull();
  });
});

describe('rankMembers', () => {
  const alice = member('u-alice', 'Alice');
  const alicia = member('u-alicia', 'Alicia');

  it('matches case-insensitively on display name', () => {
    expect(rankMembers([alice], 'ALI', 8)).toEqual([alice]);
  });

  it('matches on user id when the display name does not match', () => {
    const zed = member('zed-9', null);
    expect(rankMembers([zed], 'zed', 8)).toEqual([zed]);
  });

  it('ranks name-prefix matches above substring matches', () => {
    const prefix = member('u-alex', 'Alex');
    const substring = member('u-bob', 'Bob Alex');
    expect(rankMembers([substring, prefix], 'al', 8).map((m) => m.user_id)).toEqual([
      'u-alex',
      'u-bob'
    ]);
  });

  it('surfaces a name match before a user-id-only match', () => {
    const byId = member('al-in-the-id', 'Zoe');
    expect(rankMembers([byId, alice], 'al', 8).map((m) => m.user_id)).toEqual([
      'u-alice',
      'al-in-the-id'
    ]);
  });

  it('returns every member for an empty query, sorted by label', () => {
    const b = member('u-b', 'Bea');
    const a = member('u-a', 'Ann');
    expect(rankMembers([b, a], '', 8).map((m) => m.user_id)).toEqual(['u-a', 'u-b']);
  });

  it('skips members that do not match', () => {
    expect(rankMembers([alice, alicia], 'zz', 8)).toEqual([]);
  });

  it('caps the result at the limit', () => {
    const many = Array.from({ length: 12 }, (_, i) => member(`u${i}`, `User ${i}`));
    expect(rankMembers(many, '', 8)).toHaveLength(8);
  });
});

describe('mentionsAny', () => {
  it('matches a display name typed as an @Label token', () => {
    expect(mentionsAny('hey @Mara Vogel, ping', ['Mara Vogel'])).toBe(true);
  });

  it('requires a whole token: a longer name or a prefixed word does not count', () => {
    expect(mentionsAny('@Mara Vogels hi', ['Mara Vogel'])).toBe(false);
    expect(mentionsAny('mail@Mara Vogel', ['Mara Vogel'])).toBe(false);
  });

  it('reports nothing without a name', () => {
    expect(mentionsAny('@Mara hi', [])).toBe(false);
    expect(mentionsAny('@Mara hi', [''])).toBe(false);
  });
});

describe('mentionSegments', () => {
  const room = [
    member('u-lena', 'Lena Fischer'),
    member('u-lena-short', 'Lena'),
    member('u-mara', 'Mara Vogel'),
  ];

  /** The rendered text and its mention runs, in order. */
  const rendered = (segments: MentionSegment[]) =>
    segments.map((segment) => [
      segment.kind,
      segment.text,
      segment.kind === 'mention' ? segment.userId : null,
    ]);

  it('marks a whole multi-word name and keeps the text around it', () => {
    expect(rendered(mentionSegments('hey @Lena Fischer, look', room))).toEqual([
      ['text', 'hey ', null],
      ['mention', '@Lena Fischer', 'u-lena'],
      ['text', ', look', null],
    ]);
  });

  it('prefers the longest name that matches', () => {
    // "Lena" would match too; the two-word name is the one the user typed.
    const segments = mentionSegments('@Lena Fischer hi', room);
    expect(segments[0]).toEqual({ kind: 'mention', text: '@Lena Fischer', userId: 'u-lena' });
    // Alone, the short name still matches its own member.
    expect(mentionSegments('@Lena hi', room)[0]).toEqual({
      kind: 'mention',
      text: '@Lena',
      userId: 'u-lena-short',
    });
  });

  it('ends the mention at punctuation and at the end of the text', () => {
    expect(rendered(mentionSegments('@Mara Vogel!', room))).toEqual([
      ['mention', '@Mara Vogel', 'u-mara'],
      ['text', '!', null],
    ]);
    expect(rendered(mentionSegments('ping @Mara Vogel', room))).toEqual([
      ['text', 'ping ', null],
      ['mention', '@Mara Vogel', 'u-mara'],
    ]);
  });

  it('does not read an email address as a mention', () => {
    expect(rendered(mentionSegments('write to a@b.com', room))).toEqual([
      ['text', 'write to a@b.com', null],
    ]);
    expect(rendered(mentionSegments('a@Lena Fischer', room))).toEqual([
      ['text', 'a@Lena Fischer', null],
    ]);
  });

  it('requires a whole name: a longer word is not that member', () => {
    expect(rendered(mentionSegments('@LenaFischer hi', room))).toEqual([
      ['mention', '@LenaFischer', null],
      ['text', ' hi', null],
    ]);
  });

  it('colours a token that names nobody here but keeps it unclickable', () => {
    expect(rendered(mentionSegments('hey @ghost there', room))).toEqual([
      ['text', 'hey ', null],
      ['mention', '@ghost', null],
      ['text', ' there', null],
    ]);
  });

  it('colours @tokens without a userId while the room has no roster yet', () => {
    expect(rendered(mentionSegments('hey @hodtien and a@b.com', []))).toEqual([
      ['text', 'hey ', null],
      ['mention', '@hodtien', null],
      ['text', ' and a@b.com', null],
    ]);
  });

  it('matches a member by Telegram username (exact, case-insensitive)', () => {
    const tgRoom = [
      member('u101', 'Hồ Tiến', null, 'hodtien'),
      member('u102', 'Lê Sang', null, 'lngvnsang1'),
      member('u103', 'Đinh Quốc', null, 'ddinhquoc'),
    ];
    expect(rendered(mentionSegments('đúng không @hodtien', tgRoom))).toEqual([
      ['text', 'đúng không ', null],
      ['mention', '@hodtien', 'u101'],
    ]);
    expect(rendered(mentionSegments('ping @HODTIEN, and @lngvnsang1!', tgRoom))).toEqual([
      ['text', 'ping ', null],
      ['mention', '@HODTIEN', 'u101'],
      ['text', ', and ', null],
      ['mention', '@lngvnsang1', 'u102'],
      ['text', '!', null],
    ]);
    // Must be an exact username, not a prefix of a longer handle.
    expect(rendered(mentionSegments('hi @hodtien2', tgRoom))).toEqual([
      ['text', 'hi ', null],
      ['mention', '@hodtien2', null],
    ]);
    // Email with the username as domain still stays plain text.
    expect(rendered(mentionSegments('mail me@hodtien', tgRoom))).toEqual([
      ['text', 'mail me@hodtien', null],
    ]);
  });

  it('prefers a longer display name over a shorter username prefix', () => {
    const mixed = [
      member('u-full', 'Lena Fischer', null, 'lenaf'),
      member('u-handle', 'Someone Else', null, 'lena'),
    ];
    expect(mentionSegments('@Lena Fischer hi', mixed)[0]).toEqual({
      kind: 'mention',
      text: '@Lena Fischer',
      userId: 'u-full',
    });
    expect(mentionSegments('@lena hi', mixed)[0]).toEqual({
      kind: 'mention',
      text: '@lena',
      userId: 'u-handle',
    });
  });

  it('leaves a body with no @ as one text run without reading the roster', () => {
    // A body without an @ cannot name anybody, so the roster must not be touched at all: every
    // message row would otherwise build a candidate list on each reactive pass.
    const untouched = new Proxy([] as RoomMemberDto[], {
      get() {
        throw new Error('roster read for a body with no mention');
      },
    });
    expect(mentionSegments('no mentions here', untouched)).toEqual([
      { kind: 'text', text: 'no mentions here' },
    ]);
  });

  it('is case-insensitive and leaves text without an @ alone', () => {
    expect(mentionSegments('@lena fischer', room)[0]).toEqual({
      kind: 'mention',
      text: '@lena fischer',
      userId: 'u-lena',
    });
    expect(rendered(mentionSegments('no mentions here', room))).toEqual([
      ['text', 'no mentions here', null],
    ]);
    expect(mentionSegments('', room)).toEqual([]);
  });
});

describe('telegramMentionUserId', () => {
  it('maps tg://user?id=N to the engine user id uN and rejects everything else', () => {
    expect(telegramMentionUserId('tg://user?id=12345')).toBe('u12345');
    expect(telegramMentionUserId('TG://USER?ID=42')).toBe('u42');
    expect(telegramMentionUserId('tg://user?id=0')).toBeNull();
    expect(telegramMentionUserId('tg://user?id=-5')).toBeNull();
    expect(telegramMentionUserId('tg://user?id=123&extra=1')).toBeNull();
    expect(telegramMentionUserId('tg://resolve?domain=foo')).toBeNull();
    expect(telegramMentionUserId('tg://login?token=abc')).toBeNull();
    expect(telegramMentionUserId('https://t.me/foo')).toBeNull();
    expect(telegramMentionUserId('javascript:alert(1)')).toBeNull();
  });
});

describe('mentionOptionId', () => {
  it('builds stable option ids for aria-activedescendant', () => {
    expect(mentionOptionId('mentions-1', 2)).toBe('mentions-1-option-2');
  });
});
