import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { timelineStore } from './timeline.svelte';
import { roomsStore } from './rooms.svelte';
import type { RoomSummary, TimelineItemDto } from '../generated/index.js';

/**
 * The read position must be published, retryable and honest.
 *
 * A receipt that has not reached the engine must not clear the unread badge and must stay
 * retryable; these tests drive `markRead()` directly, which is what the timeline triggers on room
 * open, arrival-at-bottom, foreground and own send.
 */

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock('../ipc/index.js', () => ({
  client: { invoke: ipc.invoke, subscribe: () => () => {}, unsubscribe: vi.fn() },
  applyDiff: vi.fn(),
}));

/** Delivery status of one row, narrowed from the protocol union. */
type SendStatus = TimelineItemDto['send_state']['status'];

/** The engine projects every stored row with its local message id, whatever its delivery state. */
const sendState = (status: SendStatus, eventId: string | null): TimelineItemDto['send_state'] => {
  switch (status) {
    case 'Queued':
    case 'Sending':
      return { status, data: { transaction_id: 'txn-1' } };
    case 'Sent':
      return { status, data: { event_id: eventId } };
    case 'Failed':
      return { status, data: { error: 'network unreachable', can_retry: true } };
  }
};

const row = (eventId: string | null, own = false, status: SendStatus = 'Sent') =>
  ({ event_id: eventId, is_own: own, send_state: sendState(status, eventId) }) as unknown as TimelineItemDto;

function visible(state: 'visible' | 'hidden') {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state });
}

async function openRoom(rows: TimelineItemDto[]) {
  await timelineStore.close();
  timelineStore.roomId = 'r-room';
  timelineStore.items = rows;
}

const marked = { type: 'ReadMarked' as const };

let roomsMarkRead: ReturnType<typeof vi.spyOn>;

describe('markRead', () => {
  beforeEach(async () => {
    ipc.invoke.mockReset();
    roomsMarkRead = vi.spyOn(roomsStore, 'markRead').mockImplementation(() => {});
    visible('visible');
    await timelineStore.close();
  });

  afterEach(() => {
    roomsMarkRead.mockRestore();
  });

  it('publishes the newest confirmed event and does not repeat it', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a'), row('$b')]);

    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledWith({
      action: 'MarkRead',
      params: { room_id: 'r-room', event_id: '$b' },
    });
    expect(timelineStore.lastReceiptEvent).toBe('$b');
    expect(roomsMarkRead).toHaveBeenCalledWith('r-room');

    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(roomsMarkRead).toHaveBeenCalledTimes(1);
  });

  it('skips an own echo that is still sending, though it already carries the message id', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a'), row('$b', true, 'Sending')]);

    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledWith({
      action: 'MarkRead',
      params: { room_id: 'r-room', event_id: '$a' },
    });
    expect(timelineStore.receiptError).toBeNull();

    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
  });

  it('skips an own echo still sitting in the outbox', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a'), row('$b', true, 'Queued')]);

    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledWith({
      action: 'MarkRead',
      params: { room_id: 'r-room', event_id: '$a' },
    });
    expect(timelineStore.receiptError).toBeNull();
  });

  it('publishes the own echo once the network confirms it', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a'), row('$b', true, 'Sending')]);
    await timelineStore.markRead();
    expect(timelineStore.lastReceiptEvent).toBe('$a');

    timelineStore.items = [row('$a'), row('$b', true, 'Sent')];
    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenLastCalledWith({
      action: 'MarkRead',
      params: { room_id: 'r-room', event_id: '$b' },
    });
    expect(timelineStore.lastReceiptEvent).toBe('$b');
    expect(timelineStore.receiptError).toBeNull();
  });

  it('uses the newest sent row when the newest own message failed', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a'), row('$b', true, 'Failed')]);

    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledWith({
      action: 'MarkRead',
      params: { room_id: 'r-room', event_id: '$a' },
    });
    expect(timelineStore.receiptError).toBeNull();
  });

  it('reports a failed receipt and leaves the event retryable', async () => {
    ipc.invoke.mockRejectedValueOnce(new Error('sync offline'));
    await openRoom([row('$a'), row('$b')]);

    await timelineStore.markRead();
    expect(timelineStore.lastReceiptEvent).toBeNull();
    expect(timelineStore.receiptError).toBe('sync offline');
    // A receipt that never left the device must not clear the unread badge.
    expect(roomsMarkRead).not.toHaveBeenCalled();

    ipc.invoke.mockResolvedValueOnce(marked);
    await timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledTimes(2);
    expect(timelineStore.lastReceiptEvent).toBe('$b');
    expect(timelineStore.receiptError).toBeNull();
  });

  it('never publishes while the document is hidden', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a')]);
    visible('hidden');

    await timelineStore.markRead();
    expect(ipc.invoke).not.toHaveBeenCalled();
    expect(timelineStore.lastReceiptEvent).toBeNull();
  });

  it('shares one request between overlapping triggers', async () => {
    const pending = Promise.withResolvers<{ type: 'ReadMarked' }>();
    ipc.invoke.mockReturnValueOnce(pending.promise);
    await openRoom([row('$a')]);

    const first = timelineStore.markRead();
    const second = timelineStore.markRead();
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(roomsMarkRead).not.toHaveBeenCalled();
    pending.resolve(marked);
    await Promise.all([first, second]);
    expect(timelineStore.lastReceiptEvent).toBe('$a');
    expect(roomsMarkRead).toHaveBeenCalledTimes(1);
  });

  it('forgets the receipt when the room closes', async () => {
    ipc.invoke.mockResolvedValue(marked);
    await openRoom([row('$a')]);
    await timelineStore.markRead();
    expect(timelineStore.lastReceiptEvent).toBe('$a');

    await timelineStore.close();
    expect(timelineStore.lastReceiptEvent).toBeNull();
    expect(timelineStore.receiptError).toBeNull();
  });

  it('does nothing without an open room', async () => {
    await timelineStore.markRead();
    expect(ipc.invoke).not.toHaveBeenCalled();
  });
});

const roomSummary = (
  id: string,
  count: number,
  { markedUnread = false, ts = 100 }: { markedUnread?: boolean; ts?: number } = {},
): RoomSummary =>
  ({
    id,
    unread_notifications: { notification_count: count, highlight_count: 0 },
    marked_unread: markedUnread,
    stickers_as_photos: false,
    latest_event: { sender: '@bob:x', timestamp_millis: ts, body: 'hi' },
  }) as unknown as RoomSummary;

describe('roomsStore.markRead', () => {
  beforeEach(() => {
    ipc.invoke.mockReset().mockResolvedValue(marked);
    roomsStore.rooms = [];
    roomsStore.clearReadMarks();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('skips MarkRoomRead IPC and storage writes when a room is already read', () => {
    const setItem = vi.spyOn(Storage.prototype, 'setItem');
    roomsStore.rooms = [roomSummary('r-read', 0)];

    roomsStore.markRead('r-read');

    expect(ipc.invoke).not.toHaveBeenCalled();
    expect(setItem).not.toHaveBeenCalled();
  });

  it('persists once and skips repeat MarkRoomRead IPC and storage writes for the same unread state', () => {
    const setItem = vi.spyOn(Storage.prototype, 'setItem');
    roomsStore.rooms = [roomSummary('r-unread', 4, { ts: 200 })];

    roomsStore.markRead('r-unread');
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(ipc.invoke).toHaveBeenCalledWith({ action: 'MarkRoomRead', params: { room_id: 'r-unread' } });
    expect(setItem).toHaveBeenCalledTimes(1);

    roomsStore.markRead('r-unread');
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(setItem).toHaveBeenCalledTimes(1);
  });

  it('still sends MarkRoomRead IPC when a room is manually marked unread without redundant storage writes', () => {
    const setItem = vi.spyOn(Storage.prototype, 'setItem');
    roomsStore.rooms = [roomSummary('r-manual', 0, { markedUnread: true })];

    roomsStore.markRead('r-manual');
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(ipc.invoke).toHaveBeenCalledWith({ action: 'MarkRoomRead', params: { room_id: 'r-manual' } });
    expect(setItem).not.toHaveBeenCalled();

    // Even when a room already has an identical read mark, marked_unread still sends IPC without re-writing storage.
    roomsStore.rooms = [roomSummary('r-stale', 3, { ts: 300 })];
    roomsStore.markRead('r-stale');
    expect(setItem).toHaveBeenCalledTimes(1);
    expect(ipc.invoke).toHaveBeenCalledTimes(2);

    roomsStore.rooms = [roomSummary('r-stale', 3, { markedUnread: true, ts: 300 })];
    roomsStore.markRead('r-stale');
    expect(ipc.invoke).toHaveBeenCalledTimes(3);
    expect(ipc.invoke).toHaveBeenLastCalledWith({ action: 'MarkRoomRead', params: { room_id: 'r-stale' } });
    expect(setItem).toHaveBeenCalledTimes(1);
  });
});
