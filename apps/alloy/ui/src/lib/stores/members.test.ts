import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { RoomMemberDto, TimelineItemDto } from '$lib/generated';

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock('../ipc/index.js', () => ({
  client: {
    invoke: ipc.invoke,
    subscribe: () => () => {},
    unsubscribe: vi.fn().mockResolvedValue(undefined),
  },
  applyDiff: vi.fn(),
}));
vi.mock('./rooms.svelte.js', () => ({ roomsStore: { markRead: vi.fn(), activeCapabilities: null } }));
vi.mock('./uploads.svelte.js', () => ({ uploadsStore: { begin: vi.fn(), end: vi.fn() } }));

import { membersStore } from './members.svelte';
import { timelineStore } from './timeline.svelte';
import UserName from '../components/common/UserName.svelte';
import ReplyQuote from '../components/timeline/ReplyQuote.svelte';

const member = (userId: string, displayName: string | null): RoomMemberDto =>
  ({ user_id: userId, display_name: displayName }) as RoomMemberDto;

/** Counts indexed reads of the member array so O(1) lookup is counted, never timed. */
function counted(members: RoomMemberDto[]) {
  const reads = { entries: 0 };
  const proxy = new Proxy(members, {
    get(target, key, receiver) {
      if (typeof key === 'string' && /^\d+$/.test(key)) reads.entries += 1;
      return Reflect.get(target, key, receiver);
    },
  });
  return { proxy: proxy as RoomMemberDto[], reads };
}

function makeQuoteItem(eventId: string, sender: string, body = 'hello'): TimelineItemDto {
  return {
    internal_id: `int-${eventId}`,
    event_id: eventId,
    sender,
    sender_display_name: null,
    sender_avatar: null,
    timestamp_millis: 1000,
    content: { kind: 'TextMessage', data: { body, formatted_body: null, html_sanitized: true } },
    send_state: { status: 'Sent', data: { event_id: eventId } },
    is_own: false,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    pinned: false,
    transaction_id: null,
  } as unknown as TimelineItemDto;
}

describe('membersStore.displayNameOf', () => {
  beforeEach(() => {
    ipc.invoke.mockReset();
    membersStore.reset();
  });

  it('builds the index once per room and answers subsequent lookups in O(1)', async () => {
    const { proxy, reads } = counted([
      member('@u1:x', 'Alice'),
      member('@u2:x', 'Bob'),
      member('@u3:x', null),
      member('@u4:x', 'Dana'),
    ]);
    ipc.invoke.mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: proxy } });

    await membersStore.loadMembers('room-1');

    expect(membersStore.displayNameOf('room-1', '@u2:x')).toBe('Bob');
    const afterFirst = reads.entries;
    expect(afterFirst).toBe(4);

    // Subsequent lookups hit the WeakMap-cached Map without touching the array again.
    expect(membersStore.displayNameOf('room-1', '@u1:x')).toBe('Alice');
    expect(membersStore.displayNameOf('room-1', '@u4:x')).toBe('Dana');
    expect(membersStore.displayNameOf('room-1', '@u3:x')).toBeNull();
    expect(membersStore.displayNameOf('room-1', '@missing:x')).toBeNull();
    expect(reads.entries).toBe(afterFirst);
  });

  it('keeps independent per-room indexes without thrashing across multiple rooms', async () => {
    const roomA = counted([member('@a1:x', 'Alpha'), member('@a2:x', 'Beta')]);
    const roomB = counted([member('@b1:x', 'Gamma'), member('@b2:x', 'Delta'), member('@b3:x', 'Epsilon')]);

    ipc.invoke
      .mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: roomA.proxy } })
      .mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: roomB.proxy } });

    await membersStore.loadMembers('room-a');
    await membersStore.loadMembers('room-b');

    expect(membersStore.displayNameOf('room-a', '@a1:x')).toBe('Alpha');
    expect(membersStore.displayNameOf('room-b', '@b2:x')).toBe('Delta');
    const readsA = roomA.reads.entries;
    const readsB = roomB.reads.entries;
    expect(readsA).toBe(2);
    expect(readsB).toBe(3);

    // Interleaved lookups across both rooms must not re-walk either array.
    for (let i = 0; i < 10; i++) {
      expect(membersStore.displayNameOf('room-a', '@a2:x')).toBe('Beta');
      expect(membersStore.displayNameOf('room-b', '@b3:x')).toBe('Epsilon');
      expect(membersStore.displayNameOf('room-a', '@a1:x')).toBe('Alpha');
      expect(membersStore.displayNameOf('room-b', '@b1:x')).toBe('Gamma');
    }
    expect(roomA.reads.entries).toBe(readsA);
    expect(roomB.reads.entries).toBe(readsB);
  });

  it('rebuilds the index when a room member list is refreshed and clears on reset', async () => {
    ipc.invoke
      .mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: [member('@u1:x', 'Old Name')] } })
      .mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: [member('@u1:x', 'New Name')] } });

    await membersStore.loadMembers('room-1');
    expect(membersStore.displayNameOf('room-1', '@u1:x')).toBe('Old Name');

    await membersStore.loadMembers('room-1', true);
    expect(membersStore.displayNameOf('room-1', '@u1:x')).toBe('New Name');

    membersStore.reset();
    expect(membersStore.displayNameOf('room-1', '@u1:x')).toBeNull();
  });

  it('returns null for missing roomId, missing userId, or unloaded rooms', () => {
    expect(membersStore.displayNameOf(null, '@u1:x')).toBeNull();
    expect(membersStore.displayNameOf(undefined, '@u1:x')).toBeNull();
    expect(membersStore.displayNameOf('room-1', null)).toBeNull();
    expect(membersStore.displayNameOf('room-1', '')).toBeNull();
    expect(membersStore.displayNameOf('unloaded', '@u1:x')).toBeNull();
  });
});

describe('membersStore.loadForMentions', () => {
  beforeEach(() => {
    ipc.invoke.mockReset();
    membersStore.reset();
  });

  it('loads a group chat roster at most once per session and never forces a reload', async () => {
    ipc.invoke.mockResolvedValue({ type: 'RoomMembers', payload: { members: [member('u1', 'Ada')] } });

    await membersStore.loadForMentions('grp-1', true);
    await membersStore.loadForMentions('grp-1', true);

    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(ipc.invoke).toHaveBeenCalledWith({ action: 'GetRoomMembers', params: { room_id: 'grp-1' } });
    expect(membersStore.membersOf('grp-1')).toHaveLength(1);
  });

  it('does not retry a failed group roster load within the same session', async () => {
    ipc.invoke.mockRejectedValueOnce(new Error('offline'));

    await membersStore.loadForMentions('grp-err', true);
    await membersStore.loadForMentions('grp-err', true);

    expect(ipc.invoke).toHaveBeenCalledTimes(1);
  });

  it('skips non-group chats and already-loaded rooms', async () => {
    ipc.invoke.mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: [member('u2', 'Bea')] } });

    await membersStore.loadMembers('grp-cached');
    expect(ipc.invoke).toHaveBeenCalledTimes(1);

    await membersStore.loadForMentions('dm-1', false);
    await membersStore.loadForMentions('ch-1', false);
    await membersStore.loadForMentions('grp-cached', true);
    await membersStore.loadForMentions(null, true);

    expect(ipc.invoke).toHaveBeenCalledTimes(1);
  });
});

describe('UserName and ReplyQuote indexed lookups', () => {
  const mounted: Array<ReturnType<typeof mount>> = [];

  beforeEach(async () => {
    ipc.invoke.mockReset();
    membersStore.reset();
    await timelineStore.close();
  });

  afterEach(async () => {
    while (mounted.length > 0) unmount(mounted.pop()!);
    document.body.replaceChildren();
    membersStore.reset();
    await timelineStore.close();
  });

  it('resolves display names in O(1) across multiple rooms for mounted UserName and ReplyQuote', async () => {
    const roomA = counted([member('@a1:x', 'Alice A'), member('@a2:x', 'Bob A'), member('@a3:x', 'Cara A')]);
    const roomB = counted([member('@b1:x', 'Dan B'), member('@b2:x', 'Eve B')]);

    ipc.invoke
      .mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: roomA.proxy } })
      .mockResolvedValueOnce({ type: 'RoomMembers', payload: { members: roomB.proxy } });

    await membersStore.loadMembers('room-a');
    await membersStore.loadMembers('room-b');

    const container = document.createElement('div');
    document.body.appendChild(container);

    const mountInto = <P extends Record<string, unknown>>(Component: any, props: P) => {
      const target = document.createElement('div');
      container.appendChild(target);
      const comp = mount(Component, { target, props });
      mounted.push(comp);
      return target;
    };

    const u1 = mountInto(UserName, { userId: '@a1:x', roomId: 'room-a' });
    const u2 = mountInto(UserName, { userId: '@b1:x', roomId: 'room-b' });
    const u3 = mountInto(UserName, { userId: '@a2:x', roomId: 'room-a' });
    const q1 = mountInto(ReplyQuote, { replyTo: makeQuoteItem('$e1', '@a3:x'), roomId: 'room-a' });
    const q2 = mountInto(ReplyQuote, { replyTo: makeQuoteItem('$e2', '@b2:x'), roomId: 'room-b' });
    flushSync();

    expect(u1.textContent?.trim()).toBe('Alice A');
    expect(u2.textContent?.trim()).toBe('Dan B');
    expect(u3.textContent?.trim()).toBe('Bob A');
    expect(q1.querySelector('.sender')?.textContent).toBe('Cara A');
    expect(q2.querySelector('.sender')?.textContent).toBe('Eve B');

    // Each room's member array was scanned exactly once despite multiple interleaved components.
    expect(roomA.reads.entries).toBe(3);
    expect(roomB.reads.entries).toBe(2);
  });

  it('updates ReplyQuote interactivity reactively as target events are paginated in and cleared on close', async () => {
    const target = document.createElement('div');
    document.body.appendChild(target);

    const quoteItem = makeQuoteItem('$older', '@a1:x', 'original message');
    const comp = mount(ReplyQuote, { target, props: { replyTo: quoteItem, roomId: 'room-a' } });
    mounted.push(comp);
    flushSync();

    // Target event is not loaded yet -> non-interactive div.
    expect(target.querySelector('button.reply-quote.interactive')).toBeNull();
    expect(target.querySelector('div.reply-quote')).not.toBeNull();

    // Backward pagination loads the target event -> becomes interactive button.
    timelineStore.items = [quoteItem, makeQuoteItem('$newer', '@a2:x', 'reply')];
    flushSync();
    expect(target.querySelector('button.reply-quote.interactive')).not.toBeNull();

    // Closing the room clears eventIds -> returns to non-interactive div.
    await timelineStore.close();
    flushSync();
    expect(target.querySelector('button.reply-quote.interactive')).toBeNull();
  });
});
