import { describe, expect, it } from 'vitest';
import type { RoomSummary, RoomTagDef } from '../generated/index.js';
import { groupRoomsByTag, sortForGroupToggle, sortRooms, type RoomSortContext } from './roomSort.js';

function room(
  id: string,
  p: { title?: string; tags?: string[]; ts?: number; unread?: number; activity?: number } = {},
): RoomSummary {
  return {
    id,
    account_id: 'acc-1',
    network: 'telegram',
    name: p.title ?? id,
    avatar: null,
    kind: 'group',
    is_direct: false,
    unread_notifications: { highlight_count: 0, notification_count: p.unread ?? 0 },
    stickers_as_photos: false,
    latest_event:
      p.ts === undefined ? null : { sender: 'user-a', timestamp_millis: p.ts, body: '' },
    last_activity_millis: p.activity ?? null,
    pinned: false,
    pin_order: null,
    archived: false,
    muted_until: null,
    tags: p.tags ?? [],
  };
}

function ctxWith(tagOrder: string[] = []): RoomSortContext {
  return {
    unreadOf: (r) => r.unread_notifications.notification_count,
    titleOf: (r) => r.name ?? '',
    tagOrder,
  };
}

const ids = (rooms: RoomSummary[]) => rooms.map((r) => r.id);

describe('sortRooms', () => {
  const rooms = [
    room('a', { title: 'Bravo', ts: 100, unread: 0 }),
    room('b', { title: 'Alpha', ts: 300, unread: 2 }),
    room('c', { title: 'Charlie', ts: 200, unread: 5 }),
    room('d', { title: 'Delta', ts: 200, unread: 0 }),
  ];

  it('orders by newest activity, breaking ties by title', () => {
    expect(ids(sortRooms(rooms, 'activity', ctxWith()))).toEqual(['b', 'c', 'd', 'a']);
  });

  it('ranks a chat by its network clock when this device holds no preview', () => {
    const mixed = [
      room('stale', { title: 'Stale', ts: 500 }),
      room('never-opened', { title: 'Never opened', activity: 900 }),
      room('seen', { title: 'Seen', ts: 700 }),
    ];
    expect(ids(sortRooms(mixed, 'activity', ctxWith()))).toEqual(['never-opened', 'seen', 'stale']);
  });

  it('prefers the activity clock to a preview when the two disagree', () => {
    // A stored preview can be older than the network's last-activity time; the documented sort
    // field wins, and the preview only fills a gap.
    const clocks = [
      room('local-preview', { title: 'Local preview', ts: 4000 }),
      room('network-clock', { title: 'Network clock', ts: 1000, activity: 5000 }),
    ];
    expect(ids(sortRooms(clocks, 'activity', ctxWith()))).toEqual(['network-clock', 'local-preview']);
  });

  it('uses the same activity clock in the unread and tag tie-breaks', () => {
    const tied = [
      room('preview', { ts: 4000, unread: 1 }),
      room('network', { activity: 5000, unread: 1 }),
    ];
    expect(ids(sortRooms(tied, 'unread', ctxWith()))).toEqual(['network', 'preview']);
    expect(ids(sortRooms(tied, 'tag', ctxWith()))).toEqual(['network', 'preview']);
  });

  it('orders by title', () => {
    expect(ids(sortRooms(rooms, 'name', ctxWith()))).toEqual(['b', 'a', 'c', 'd']);
  });

  it('orders by unread count, then activity', () => {
    expect(ids(sortRooms(rooms, 'unread', ctxWith()))).toEqual(['c', 'b', 'd', 'a']);
  });

  it('orders by catalogue position of the first tag, untagged last, then activity', () => {
    const tagged = [
      room('x', { ts: 1 }),
      room('y', { tags: ['work'], ts: 1 }),
      room('z', { tags: ['home', 'work'], ts: 9 }),
      room('w', { tags: ['home'], ts: 5 }),
    ];
    expect(ids(sortRooms(tagged, 'tag', ctxWith(['home', 'work'])))).toEqual(['z', 'w', 'y', 'x']);
  });

  it('does not mutate its input', () => {
    const before = ids(rooms);
    sortRooms(rooms, 'name', ctxWith());
    expect(ids(rooms)).toEqual(before);
  });
});

describe('groupRoomsByTag', () => {
  const defs: RoomTagDef[] = [
    { id: 'work', name: 'Work', colour: 'blue' },
    { id: 'home', name: 'Home', colour: 'green' },
    { id: 'empty', name: 'Empty', colour: 'grey' },
  ];

  it('groups in catalogue order, files a multi-tag room under its first tag, drops empty groups', () => {
    const rooms = [room('h', { tags: ['home'] }), room('w', { tags: ['work', 'home'] }), room('n')];
    const groups = groupRoomsByTag(rooms, defs);
    expect(groups.map((g) => g.tag?.id ?? null)).toEqual(['work', 'home', null]);
    expect(groups.map((g) => ids(g.rooms))).toEqual([['w'], ['h'], ['n']]);
  });

  it('omits the untagged group when every room is tagged', () => {
    const groups = groupRoomsByTag([room('w', { tags: ['work'] })], defs);
    expect(groups.map((g) => g.tag?.id ?? null)).toEqual(['work']);
  });
});

describe('sortForGroupToggle', () => {
  it('turns grouping on from whatever sort is active', () => {
    expect(sortForGroupToggle('name', null)).toBe('tag');
    expect(sortForGroupToggle('unread', 'name')).toBe('tag');
  });

  it('restores the sort that was active before grouping, never a hard-coded default', () => {
    // Name -> Group -> Group off used to land in Activity and overwrite the saved preference.
    expect(sortForGroupToggle('tag', 'name')).toBe('name');
    expect(sortForGroupToggle('tag', 'unread')).toBe('unread');
  });

  it('falls back to the default only when nothing was remembered', () => {
    expect(sortForGroupToggle('tag', null)).toBe('activity');
  });
});
