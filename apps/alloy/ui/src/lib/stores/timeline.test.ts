import { describe, expect, it, vi } from 'vitest';
import type { TimelineItemDto } from '$lib/generated';
import { timelineStore, findRowIndexByEventId, selectedRows } from './timeline.svelte';

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));
const uploads = vi.hoisted(() => ({ begin: vi.fn(), end: vi.fn() }));
vi.mock('../ipc/index.js', () => ({
  client: { invoke: ipc.invoke },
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
