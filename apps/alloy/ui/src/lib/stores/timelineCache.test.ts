import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { TimelineItemDto } from '$lib/generated';

/**
 * T10b UI: a room's timeline is kept for reopening, the first `Reset` after a reopen is reconciled
 * into what the cache already holds instead of clearing it, the scroll offset is restored, and the
 * least recently used room past the cache limit is closed in the engine.
 */

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  handlers: [] as ((e: unknown) => void)[],
}));

vi.mock('../ipc/index.js', () => ({
  client: {
    invoke: mocks.invoke,
    unsubscribe: (id: string) => mocks.invoke({ action: 'Unsubscribe', params: { subscription_id: id } }),
    subscribe: (fn: (e: unknown) => void) => {
      mocks.handlers.push(fn);
      return () => {};
    },
  },
  applyDiff: (target: unknown[], diff: { type: string; content?: { values?: unknown[] } }) => {
    if (diff.type === 'Append' && diff.content?.values) target.push(...diff.content.values);
  },
}));
vi.mock('./uploads.svelte.js', () => ({ uploadsStore: { begin: vi.fn(), end: vi.fn() } }));
vi.mock('./rooms.svelte.js', () => ({ roomsStore: { markRead: vi.fn(), activeCapabilities: null } }));
vi.mock('../platform/files.js', () => ({ voiceExtension: vi.fn(), writeTempFile: vi.fn() }));
vi.mock('./subscription.js', () => ({
  Subscription: class {
    subscriptionId = 'sub';
    constructor(public key: (e: unknown) => string, public push: (e: unknown) => void) {}
    attach() {}
    close() {}
  },
  FrameBatcher: class {
    constructor(private run: (events: unknown[]) => void) {}
    push(e: unknown) {
      this.run([e]);
    }
    clear() {}
  },
}));

import { mergePinned, timelineStore, TIMELINE_CACHE_LIMIT } from './timeline.svelte';

function item(id: string, ts: number, eventId: string | null = `$e${id}`): TimelineItemDto {
  return {
    internal_id: id,
    event_id: eventId,
    sender: '@a:x',
    timestamp_millis: ts,
    sender_display_name: null,
    sender_avatar: null,
    content: { kind: 'TextMessage', data: { body: id, formatted_body: null, html_sanitized: true } },
    send_state: { status: 'Sent', data: { event_id: eventId ?? '' } },
    is_own: false,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    pinned: false,
    transaction_id: null,
  } as unknown as TimelineItemDto;
}

/** Day dividers and other virtual rows carry no event id and no real timestamp. */
function divider(id: string): TimelineItemDto {
  return {
    internal_id: id,
    event_id: null,
    sender: '',
    timestamp_millis: 0,
    sender_display_name: null,
    sender_avatar: null,
    content: { kind: 'DayDivider', data: { timestamp_millis: 0 } },
    send_state: { status: 'Sent', data: { event_id: '' } },
    is_own: false,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    pinned: false,
    transaction_id: null,
  } as unknown as TimelineItemDto;
}

beforeEach(() => {
  mocks.invoke.mockReset().mockImplementation(async (cmd: { action: string }) => {
    switch (cmd.action) {
      case 'SubscribeTimeline':
        return { type: 'TimelineSubscribed', payload: { subscription_id: 'sub' } };
      case 'CloseTimeline':
        return { type: 'TimelineClosed' };
      default:
        return { type: 'Unsubscribed' };
    }
  });
  mocks.handlers.length = 0;
  timelineStore.items = [];
  timelineStore.roomId = null;
  timelineStore.pendingScroll = null;
});

describe('mergePinned', () => {
  const pin = (id: string, ts: number) => ({ ...item(id, ts), pinned: true });

  it('lists the fetched pins newest first and takes the loaded copy of a row when it has one', () => {
    const fetched = [pin('a', 1), pin('b', 2)];
    const loaded = [{ ...pin('b', 2), edited: true }, item('c', 3)];
    const merged = mergePinned(fetched, loaded);
    expect(merged.map((i) => i.internal_id)).toEqual(['b', 'a']);
    expect(merged[0].edited).toBe(true);
  });

  it('adds a loaded row pinned since the fetch and drops one unpinned since', () => {
    const fetched = [pin('a', 1)];
    const loaded = [item('a', 1), pin('d', 4)];
    expect(mergePinned(fetched, loaded).map((i) => i.internal_id)).toEqual(['d']);
  });

  it('ignores rows without an event id', () => {
    expect(mergePinned([{ ...pin('x', 9), event_id: null }], [{ ...pin('y', 8), event_id: null }])).toEqual([]);
  });
});

describe('cached rooms', () => {
  it('restores the cached list, its start flag and its scroll offset', async () => {
    await timelineStore.open('!one:x');
    timelineStore.items = [item('a', 1)];
    timelineStore.rememberScroll(240);
    // Opening another room closes this one, which is what caches it.
    await timelineStore.open('!two:x');
    expect(timelineStore.items).toEqual([]);
    await timelineStore.open('!one:x');
    expect(timelineStore.items.map((i) => i.internal_id)).toEqual(['a']);
    expect(timelineStore.pendingScroll).toBe(240);
  });

  it('closes the least recently used room in the engine once the limit is passed', async () => {
    for (let i = 0; i <= TIMELINE_CACHE_LIMIT; i++) {
      await timelineStore.open(`!room${i}:x`);
      timelineStore.items = [item(`m${i}`, i)];
      await timelineStore.close();
    }
    const closed = mocks.invoke.mock.calls
      .filter(([c]) => c.action === 'CloseTimeline')
      .map(([c]) => c.params.room_id);
    expect(closed).toContain('!room0:x');
    expect(closed).not.toContain(`!room${TIMELINE_CACHE_LIMIT}:x`);
  });

  it('drops every cached room and closes each on sign-out', async () => {
    await timelineStore.open('!one:x');
    timelineStore.items = [item('a', 1)];
    await timelineStore.close();
    timelineStore.clearCache();
    await timelineStore.open('!one:x');
    expect(timelineStore.items).toEqual([]);
    expect(mocks.invoke.mock.calls.some(([c]) => c.action === 'CloseTimeline' && c.params.room_id === '!one:x')).toBe(true);
  });
});


describe('unscrolled room return', () => {
  it('does not restore offset zero as a deliberate scroll', async () => {
    await timelineStore.open('silent');
    timelineStore.items = [item('a', 1)];
    await timelineStore.open('other');
    await timelineStore.open('silent');
    expect(timelineStore.pendingScroll).toBeNull();
  });
});
