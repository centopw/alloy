import { describe, expect, it, vi } from 'vitest';
import type { TimelineItemDto } from '$lib/generated';
import { timelineStore, findRowIndexByEventId, readersByEvent, selectedRows } from './timeline.svelte';

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));
const uploads = vi.hoisted(() => ({ begin: vi.fn(), end: vi.fn() }));
vi.mock('../ipc/index.js', () => ({
  client: { invoke: ipc.invoke, subscribe: () => () => {}, unsubscribe: vi.fn().mockResolvedValue(undefined) },
  applyDiff: vi.fn(),
}));
vi.mock('./rooms.svelte.js', () => ({ roomsStore: { markRead: vi.fn(), activeCapabilities: null } }));
vi.mock('./uploads.svelte.js', () => ({ uploadsStore: { begin: uploads.begin, end: uploads.end } }));

describe('loadOlder', () => {
  it('keeps the start-of-room answer of a room the user has already left', async () => {
    const answer = Promise.withResolvers<{ type: 'Paginated'; payload: { reached_start: boolean } }>();
    ipc.invoke.mockReturnValueOnce(answer.promise);
    timelineStore.roomId = 'short-chat';
    timelineStore.reachedStart = false;
    const pending = timelineStore.loadOlder();

    timelineStore.roomId = 'long-chat';
    answer.resolve({ type: 'Paginated', payload: { reached_start: true } });
    await pending;

    expect(timelineStore.reachedStart).toBe(false);
    expect(timelineStore.paginating).toBe(false);
  });

  it('keeps the live rows and records why older history is unavailable, without paging again', async () => {
    ipc.invoke.mockReturnValueOnce(
      Promise.resolve({
        type: 'Paginated',
        payload: { reached_start: true, history: 'not_enrolled' },
      })
    );
    const live = [{ internal_id: 'live-1' }] as unknown as typeof timelineStore.items;
    timelineStore.roomId = 'archive-chat';
    timelineStore.reachedStart = false;
    timelineStore.historyLimit = null;
    timelineStore.items = live;

    await timelineStore.loadOlder();

    expect(timelineStore.reachedStart).toBe(true);
    expect(timelineStore.historyLimit).toBe('not_enrolled');
    expect(timelineStore.items.map((item) => item.internal_id)).toEqual(['live-1']);

    // Paging stopped for good: scrolling further asks the engine nothing.
    await timelineStore.loadOlder();
    expect(ipc.invoke).toHaveBeenCalledTimes(1);

    timelineStore.roomId = null;
    timelineStore.reachedStart = false;
    timelineStore.historyLimit = null;
    timelineStore.items = [];
  });
});

describe('selection membership cost', () => {
  /** A Set that reports every membership test, so the cost is counted, never timed. */
  class CountingSet<T> extends Set<T> {
    lookups = 0;
    override has(value: T): boolean {
      this.lookups += 1;
      return super.has(value);
    }
  }

  const row = (index: number) => ({ event_id: `e${index}` }) as unknown as TimelineItemDto;

  it('tests each row once, however many messages are selected', () => {
    const rows = Array.from({ length: 2000 }, (_, i) => row(i));
    const few = new CountingSet(Array.from({ length: 20 }, (_, i) => `e${i * 7}`));
    const many = new CountingSet(Array.from({ length: 400 }, (_, i) => `e${i * 5}`));

    const pickedFew = selectedRows(rows, few);
    const pickedMany = selectedRows(rows, many);

    // One membership test per row: O(rows), not O(rows x selections).
    expect(few.lookups).toBe(rows.length);
    expect(many.lookups).toBe(rows.length);
    expect(pickedFew).toHaveLength(20);
    expect(pickedMany).toHaveLength(400);
  });

  it('keeps the selected rows in timeline order and skips local echoes', () => {
    const rows = [row(0), { event_id: null } as unknown as TimelineItemDto, row(2)];
    expect(selectedRows(rows, new Set(['e2', 'e0'])).map((i) => i.event_id)).toEqual(['e0', 'e2']);
  });

  it('exposes the selection as a Set the rows test themselves', () => {
    timelineStore.items = [row(0), row(1)];
    timelineStore.selectedIds = ['e1'];
    expect(timelineStore.selectedIdSet.has('e1')).toBe(true);
    expect(timelineStore.selectedIdSet.has('e0')).toBe(false);
    expect(timelineStore.selectedItems.map((i) => i.event_id)).toEqual(['e1']);
    timelineStore.selectedIds = [];
    timelineStore.items = [];
  });
});

describe('findRowIndexByEventId', () => {
  const rows = [{ event_id: 'a' }, { event_id: null }, { event_id: 'b' }];

  it('returns the row index of a loaded event', () => {
    expect(findRowIndexByEventId(rows, 'b')).toBe(2);
  });

  it('returns -1 when the event is not loaded', () => {
    expect(findRowIndexByEventId(rows, '$missing')).toBe(-1);
  });

  it('returns -1 for a missing or empty id without matching local echoes', () => {
    expect(findRowIndexByEventId(rows, null)).toBe(-1);
    expect(findRowIndexByEventId(rows, undefined)).toBe(-1);
    expect(findRowIndexByEventId(rows, '')).toBe(-1);
  });
});

describe('upload strip lifetime across the IPC call', () => {
  const pendingRow = (transactionId: string) =>
    ({
      transaction_id: transactionId,
      send_state: { status: 'Queued', data: { transaction_id: transactionId } },
    }) as unknown as TimelineItemDto;

  it('keeps the strip after the queue call returns: the call only queues the message', async () => {
    ipc.invoke.mockReset();
    ipc.invoke.mockResolvedValueOnce({ type: 'MessageQueued', payload: { txn_id: 't1' } });
    uploads.begin.mockReset();
    uploads.end.mockReset();
    timelineStore.roomId = '!room:x';

    await timelineStore.sendFile('/tmp/plan.pdf', 'application/pdf', null);

    expect(uploads.begin).toHaveBeenCalledTimes(1);
    expect(uploads.end).not.toHaveBeenCalled();
    timelineStore.roomId = null;
  });

  it('ends the strip when the queue call itself failed, since nothing was queued', async () => {
    ipc.invoke.mockReset();
    ipc.invoke.mockRejectedValueOnce(new Error('engine is not running'));
    uploads.begin.mockReset();
    uploads.end.mockReset();
    timelineStore.roomId = '!room:x';

    await timelineStore.sendFile('/tmp/plan.pdf');

    const txnId = uploads.begin.mock.calls[0][0].txnId as string;
    expect(uploads.end).toHaveBeenCalledWith(txnId);
    timelineStore.roomId = null;
  });

  it('ends the strip when the send is cancelled', async () => {
    ipc.invoke.mockReset();
    ipc.invoke.mockResolvedValueOnce({ type: 'SendCancelled', payload: {} });
    uploads.end.mockReset();
    timelineStore.roomId = '!room:x';

    await timelineStore.cancel(pendingRow('txn_cancel'));

    expect(uploads.end).toHaveBeenCalledWith('txn_cancel');
    timelineStore.roomId = null;
  });
});

describe('readersByEvent structural sharing and stability', () => {
  const msg = (
    eventId: string | null,
    opts: { own?: boolean; sender?: string; readBy?: string[] } = {}
  ): TimelineItemDto => {
    const own = opts.own ?? false;
    const sender = opts.sender ?? (own ? '@me:x' : '@other:x');
    const readBy = opts.readBy ?? [];
    return {
      internal_id: eventId ?? `local-${Math.random()}`,
      event_id: eventId,
      is_own: own,
      sender,
      read_by: readBy,
    } as unknown as TimelineItemDto;
  };

  it('propagates readers backwards, excludes own id, skips echoes without event_id, and freezes snapshots', () => {
    const items = [
      msg('$e1', { own: true, readBy: ['@me:x'] }),
      msg(null, { own: true, readBy: ['@alice:x'] }),
      msg('$e2', { own: true, readBy: [] }),
      msg('$e3', { own: false, readBy: ['@bob:x', '@me:x'] }),
      msg('$e4', { own: true, readBy: ['@me:x'] }),
    ];

    const map = readersByEvent(items);

    expect(map.size).toBe(3);
    expect(map.get('$e4')).toEqual([]);
    expect(map.get('$e2')).toEqual(['@bob:x']);
    expect(map.get('$e1')).toEqual(['@bob:x', '@alice:x']);

    for (const arr of map.values()) {
      expect(Object.isFrozen(arr)).toBe(true);
    }
  });

  it('shares one frozen UserId[] reference across consecutive own messages with identical readers', () => {
    const items = [
      msg('$e1', { own: true, readBy: [] }),
      msg('$e2', { own: true, readBy: [] }),
      msg('$e3', { own: true, readBy: ['@alice:x'] }),
      msg('$e4', { own: true, readBy: [] }),
      msg('$e5', { own: true, readBy: [] }),
    ];

    const map = readersByEvent(items);

    // $e4 and $e5 have no readers -> share one frozen empty array.
    expect(map.get('$e4')).toEqual([]);
    expect(map.get('$e5')).toBe(map.get('$e4'));

    // $e1, $e2, and $e3 all have ['@alice:x'] -> share one frozen snapshot reference.
    expect(map.get('$e3')).toEqual(['@alice:x']);
    expect(map.get('$e2')).toBe(map.get('$e3'));
    expect(map.get('$e1')).toBe(map.get('$e3'));
    expect(map.get('$e1')).not.toBe(map.get('$e4'));
  });

  it('preserves per-event array reference stability across diffs in timelineStore.readers', async () => {
    await timelineStore.close();

    const e1 = msg('$e1', { own: true, readBy: [] });
    const e2 = msg('$e2', { own: true, readBy: ['@alice:x'] });
    const e3 = msg('$e3', { own: true, readBy: [] });
    timelineStore.items = [e1, e2, e3];

    const r1Before = timelineStore.readers.get('$e1');
    const r2Before = timelineStore.readers.get('$e2');
    const r3Before = timelineStore.readers.get('$e3');
    expect(r1Before).toBe(r2Before);
    expect(r1Before).toEqual(['@alice:x']);
    expect(r3Before).toEqual([]);

    // Appending a new non-own message with no new readers must preserve every existing row's array ref.
    timelineStore.items.push(msg('$e4', { own: false, readBy: [] }));
    expect(timelineStore.readers.get('$e1')).toBe(r1Before);
    expect(timelineStore.readers.get('$e2')).toBe(r2Before);
    expect(timelineStore.readers.get('$e3')).toBe(r3Before);

    // Appending a new own message that happens to have the same reader set still preserves older rows' refs.
    timelineStore.items = [e1, e2, msg('$e5', { own: true, readBy: ['@alice:x'] })];
    expect(timelineStore.readers.get('$e1')).toBe(r1Before);
    expect(timelineStore.readers.get('$e2')).toBe(r2Before);

    // When a new reader reads a later message, affected rows get the updated array.
    timelineStore.items.push(msg('$e6', { own: false, readBy: ['@bob:x'] }));
    expect(timelineStore.readers.get('$e1')).toEqual(['@bob:x', '@alice:x']);
    expect(timelineStore.readers.get('$e1')).not.toBe(r1Before);
    expect(timelineStore.readers.get('$e2')).toBe(timelineStore.readers.get('$e1'));

    await timelineStore.close();
  });
});

describe('timelineStore.hasEvent and eventIds', () => {
  const row = (eventId: string | null) =>
    ({ internal_id: eventId ?? 'echo', event_id: eventId }) as unknown as TimelineItemDto;

  it('tracks loaded events, ignores local echoes, and updates on pagination and close', async () => {
    await timelineStore.close();

    timelineStore.items = [row('$e1'), row(null), row(''), row('$e2')];
    expect(timelineStore.hasEvent('$e1')).toBe(true);
    expect(timelineStore.hasEvent('$e2')).toBe(true);
    expect(timelineStore.hasEvent('$unloaded')).toBe(false);
    expect(timelineStore.hasEvent(null)).toBe(false);
    expect(timelineStore.hasEvent(undefined)).toBe(false);
    expect(timelineStore.hasEvent('')).toBe(false);
    expect(timelineStore.eventIds.size).toBe(2);

    // Backward pagination prepends older events.
    timelineStore.items.unshift(row('$older'));
    expect(timelineStore.hasEvent('$older')).toBe(true);
    expect(timelineStore.eventIds.size).toBe(3);

    // Room switch / reset replaces loaded items.
    timelineStore.items = [row('$room2')];
    expect(timelineStore.hasEvent('$e1')).toBe(false);
    expect(timelineStore.hasEvent('$room2')).toBe(true);

    // Closing the room clears eventIds.
    await timelineStore.close();
    expect(timelineStore.hasEvent('$room2')).toBe(false);
    expect(timelineStore.eventIds.size).toBe(0);
  });

  it('answers repeated hasEvent checks in O(1) without re-scanning items', async () => {
    await timelineStore.close();

    const backing = Array.from({ length: 50 }, (_, i) => row(`$e${i}`));
    const reads = { entries: 0 };
    const proxy = new Proxy(backing, {
      get(target, key, receiver) {
        if (typeof key === 'string' && /^\d+$/.test(key)) reads.entries += 1;
        return Reflect.get(target, key, receiver);
      },
    });
    timelineStore.items = proxy;

    // First check materializes the derived eventIds Set once.
    expect(timelineStore.hasEvent('$e49')).toBe(true);
    const afterBuild = reads.entries;
    expect(afterBuild).toBe(50);

    // Subsequent checks (both hits and misses) must not touch the items array again.
    for (let i = 0; i < 25; i++) {
      expect(timelineStore.hasEvent(`$e${i}`)).toBe(true);
      expect(timelineStore.hasEvent(`$missing-${i}`)).toBe(false);
    }
    expect(reads.entries).toBe(afterBuild);

    await timelineStore.close();
  });
});
