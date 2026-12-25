import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { Account, RoomSummary } from '$lib/generated';
import { ROOM_FILTERS, roomsStore, type RoomFilter } from './rooms.svelte';
import { currentLocale, setLocale } from '$lib/i18n';

function makeRoom(overrides: Partial<RoomSummary> & { id: string }): RoomSummary {
  return {
    account_id: 'acc-tg',
    network: 'telegram',
    name: overrides.id,
    avatar: null,
    is_direct: false,
    is_forum: false,
    parent_id: null,
    archived: false,
    pinned: false,
    pin_order: null,
    marked_unread: false,
    muted_until: null,
    stickers_as_photos: false,
    unread_notifications: { highlight_count: 0, notification_count: 0 },
    latest_event: null,
    last_activity_millis: 1_700_000_000_000,
    draft: null,
    tags: [],
    ...overrides,
  } as unknown as RoomSummary;
}

function makeAccount(id: string, network: Account['network'], displayName: string): Account {
  return {
    id,
    network,
    remote_user_id: id,
    display_name: displayName,
    avatar: null,
    state: 'active',
    capabilities: {} as Account['capabilities'],
  };
}

describe('ROOM_FILTERS', () => {
  it('lists every room filter exactly once, in Copper Fluent rail order', () => {
    const values = ROOM_FILTERS.map((f) => f.value);
    const all: RoomFilter[] = ['all', 'unread', 'direct', 'rooms', 'archive'];
    expect(values).toEqual(all);
    expect(new Set(values).size).toBe(values.length);
  });

  it('labels the Groups view for the rooms filter', () => {
    expect(ROOM_FILTERS.map((f) => f.label)).toEqual(['All', 'Unread', 'Direct', 'Groups', 'Archive']);
  });

  it('relabels every view on a live locale switch', async () => {
    const original = currentLocale();
    try {
      await setLocale('vi');
      expect(ROOM_FILTERS.map((f) => f.label)).toEqual([
        'Tất cả',
        'Chưa đọc',
        'Trực tiếp',
        'Nhóm',
        'Lưu trữ',
      ]);
      await setLocale('en');
      expect(ROOM_FILTERS.map((f) => f.label)).toEqual(['All', 'Unread', 'Direct', 'Groups', 'Archive']);
    } finally {
      await setLocale(original);
    }
  });
});

describe('roomsStore filter combinations and edge cases', () => {
  beforeEach(() => {
    roomsStore.rooms = [];
    roomsStore.accounts = [];
    roomsStore.filter = 'all';
    roomsStore.networkFilter = null;
    roomsStore.accountFilter = null;
    roomsStore.tagFilter = null;
    roomsStore.query = '';
    roomsStore.activeRoomId = null;
  });

  afterEach(() => {
    roomsStore.rooms = [];
    roomsStore.accounts = [];
    roomsStore.filter = 'all';
    roomsStore.networkFilter = null;
    roomsStore.accountFilter = null;
    roomsStore.tagFilter = null;
    roomsStore.query = '';
  });

  it('combines view + network + tag filters cleanly and never leaks archived chats into non-archive views', () => {
    roomsStore.rooms = [
      makeRoom({
        id: 'tg-dm-unread-work',
        network: 'telegram',
        is_direct: true,
        unread_notifications: { highlight_count: 0, notification_count: 2 },
        tags: ['work'],
      }),
      makeRoom({
        id: 'fb-dm-unread-work',
        account_id: 'acc-fb',
        network: 'messenger',
        is_direct: true,
        unread_notifications: { highlight_count: 0, notification_count: 3 },
        tags: ['work'],
      }),
      makeRoom({
        id: 'tg-group-read-work',
        network: 'telegram',
        is_direct: false,
        tags: ['work'],
      }),
      makeRoom({
        id: 'tg-group-unread-home',
        network: 'telegram',
        is_direct: false,
        unread_notifications: { highlight_count: 0, notification_count: 1 },
        tags: ['home'],
      }),
      makeRoom({
        id: 'tg-archived-unread-dm-work',
        network: 'telegram',
        is_direct: true,
        archived: true,
        unread_notifications: { highlight_count: 0, notification_count: 9 },
        tags: ['work'],
      }),
      makeRoom({
        id: 'fb-archived-group-work',
        account_id: 'acc-fb',
        network: 'messenger',
        is_direct: false,
        archived: true,
        marked_unread: true,
        tags: ['work'],
      }),
    ];

    // Archived chats stay out of all, unread, direct, and groups even when matching network+tag.
    for (const view of ['all', 'unread', 'direct', 'rooms'] as const) {
      roomsStore.filter = view;
      roomsStore.networkFilter = 'telegram';
      roomsStore.tagFilter = 'work';
      const ids = roomsStore.visible.map((r) => r.id);
      expect(ids).not.toContain('tg-archived-unread-dm-work');
      expect(ids).not.toContain('fb-archived-group-work');
    }

    // View + network + tag intersection.
    roomsStore.filter = 'unread';
    roomsStore.networkFilter = 'telegram';
    roomsStore.tagFilter = 'work';
    expect(roomsStore.visible.map((r) => r.id)).toEqual(['tg-dm-unread-work']);

    roomsStore.filter = 'rooms';
    roomsStore.networkFilter = 'telegram';
    roomsStore.tagFilter = 'work';
    expect(roomsStore.visible.map((r) => r.id)).toEqual(['tg-group-read-work']);

    // Archive view shows only archived chats, still honouring network + tag toggles.
    roomsStore.filter = 'archive';
    roomsStore.networkFilter = null;
    roomsStore.tagFilter = 'work';
    expect(roomsStore.visible.map((r) => r.id).sort()).toEqual([
      'fb-archived-group-work',
      'tg-archived-unread-dm-work',
    ]);

    roomsStore.networkFilter = 'messenger';
    expect(roomsStore.visible.map((r) => r.id)).toEqual(['fb-archived-group-work']);

    // Archived unread chats never inflate unreadChatCount.
    expect(roomsStore.unreadChatCount).toBe(3);
  });

  it('clears an active network or account filter when its backing account is removed', () => {
    const tg = makeAccount('acc-tg', 'telegram', 'Mara TG');
    const fb = makeAccount('acc-fb', 'messenger', 'Mara FB');
    roomsStore.setAccounts([tg, fb]);

    roomsStore.networkFilter = 'telegram';
    roomsStore.accountFilter = 'acc-tg';

    // Removing Telegram leaves only Messenger -> clears both stale filters.
    roomsStore.setAccounts([fb]);
    expect(roomsStore.networkFilter).toBeNull();
    expect(roomsStore.accountFilter).toBeNull();

    // Selecting Messenger while Messenger exists stays intact; removing the last account clears it.
    roomsStore.networkFilter = 'messenger';
    roomsStore.accountFilter = 'acc-fb';
    roomsStore.setAccounts([]);
    expect(roomsStore.networkFilter).toBeNull();
    expect(roomsStore.accountFilter).toBeNull();
  });

  it('handles thousands of chats across combined filters without leaking archived rows', () => {
    const rooms: RoomSummary[] = Array.from({ length: 3000 }, (_, i) =>
      makeRoom({
        id: `room-${i}`,
        account_id: i % 2 === 0 ? 'acc-tg' : 'acc-fb',
        network: i % 2 === 0 ? 'telegram' : 'messenger',
        name: `Chat ${i}`,
        is_direct: i % 3 === 0,
        archived: i % 11 === 0,
        unread_notifications: { highlight_count: 0, notification_count: i % 5 === 0 ? 1 : 0 },
        tags: i % 4 === 0 ? ['work'] : [],
        last_activity_millis: 1_700_000_000_000 - i * 1000,
      }),
    );
    roomsStore.rooms = rooms;
    roomsStore.filter = 'unread';
    roomsStore.networkFilter = 'telegram';
    roomsStore.tagFilter = 'work';

    const visible = roomsStore.visible;
    expect(visible.length).toBeGreaterThan(0);
    expect(visible.every((r) => !r.archived && r.network === 'telegram' && r.tags.includes('work'))).toBe(true);
  });
});
