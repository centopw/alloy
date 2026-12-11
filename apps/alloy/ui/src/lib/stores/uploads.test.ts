import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EngineEvent, TimelineItemDto, VectorDiffDto } from '$lib/generated';
import {
  UPLOAD_LINGER_MS,
  UPLOAD_STALL_MS,
  hasKnownSize,
  isUploadComplete,
  reduceUploadClear,
  reduceUploadProgress,
  uploadFraction,
  uploadPercent,
  uploadsStore,
  type UploadProgressMap,
} from './uploads.svelte';

const ipc = vi.hoisted(() => ({ handlers: [] as ((e: EngineEvent) => void)[] }));
vi.mock('../ipc/index.js', () => ({
  client: {
    subscribe: (fn: (e: EngineEvent) => void) => {
      ipc.handlers.push(fn);
      return () => {
        ipc.handlers = ipc.handlers.filter((h) => h !== fn);
      };
    },
  },
}));

/** Deliver an event the way the engine transport would. */
function emit(event: EngineEvent) {
  for (const handler of [...ipc.handlers]) handler(event);
}

function row(txnId: string, status: 'Queued' | 'Sending' | 'Sent' | 'Failed'): TimelineItemDto {
  const send_state =
    status === 'Sent'
      ? { status, data: { event_id: null } }
      : status === 'Failed'
        ? { status, data: { error: 'nope', can_retry: true } }
        : { status, data: { transaction_id: txnId } };
  return {
    internal_id: `local_${txnId}`,
    event_id: null,
    sender: '@me:x',
    sender_display_name: null,
    sender_avatar: null,
    timestamp_millis: 1,
    content: { kind: 'Media', data: {} },
    send_state,
    is_own: true,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    transaction_id: txnId,
    pinned: false,
  } as unknown as TimelineItemDto;
}

const diff = (d: VectorDiffDto<TimelineItemDto>): EngineEvent => ({
  type: 'TimelineDiff',
  payload: { subscription_id: 's', room_id: '!room:x', diff: d },
});
const appended = (...values: TimelineItemDto[]): EngineEvent =>
  diff({ type: 'Append', content: { values } });
const reset = (...values: TimelineItemDto[]): EngineEvent =>
  diff({ type: 'Reset', content: { values } });


const payload = (txn_id: string, sent_bytes: number, total_bytes: number) => ({
  room_id: '!room:example.org',
  txn_id,
  sent_bytes,
  total_bytes,
});

describe('uploadFraction', () => {
  it('computes the ratio of sent to total', () => {
    expect(uploadFraction(50, 200)).toBe(0.25);
  });

  it('is 0 while the total is unknown or zero', () => {
    expect(uploadFraction(10, 0)).toBe(0);
    expect(uploadFraction(0, 0)).toBe(0);
  });

  it('clamps to the 0..1 range', () => {
    expect(uploadFraction(300, 200)).toBe(1);
    expect(uploadFraction(-5, 200)).toBe(0);
  });
});

describe('isUploadComplete', () => {
  it('is true once sent reaches a known total', () => {
    expect(isUploadComplete({ sent: 100, total: 100, fraction: 1 })).toBe(true);
    expect(isUploadComplete({ sent: 120, total: 100, fraction: 1 })).toBe(true);
  });

  it('is false while bytes remain or the total is unknown', () => {
    expect(isUploadComplete({ sent: 99, total: 100, fraction: 0.99 })).toBe(false);
    expect(isUploadComplete({ sent: 0, total: 0, fraction: 0 })).toBe(false);
  });
});

describe('hasKnownSize', () => {
  it('is false with no progress record yet', () => {
    expect(hasKnownSize(null)).toBe(false);
  });

  it('is false for the 0-of-0 event the engine emits when an upload starts', () => {
    expect(hasKnownSize({ sent: 0, total: 0, fraction: 0 })).toBe(false);
  });

  it('is true once a non-zero total arrives', () => {
    expect(hasKnownSize({ sent: 0, total: 2048, fraction: 0 })).toBe(true);
    expect(hasKnownSize({ sent: 1024, total: 2048, fraction: 0.5 })).toBe(true);
  });
});

describe('uploadPercent', () => {
  it('is 0 with no progress record yet', () => {
    expect(uploadPercent(null)).toBe(0);
  });

  it('rounds the fraction to whole percent', () => {
    expect(uploadPercent({ sent: 1, total: 3, fraction: 1 / 3 })).toBe(33);
    expect(uploadPercent({ sent: 2, total: 3, fraction: 2 / 3 })).toBe(67);
  });

  it('reads 100 for a finished upload', () => {
    expect(uploadPercent({ sent: 2048, total: 2048, fraction: 1 })).toBe(100);
  });
});

describe('reduceUploadProgress', () => {
  it('records sent, total and fraction under the txn_id', () => {
    const next = reduceUploadProgress({}, payload('txn_a', 25, 100));
    expect(next).toEqual({ txn_a: { sent: 25, total: 100, fraction: 0.25 } });
  });

  it('replaces the previous record for the same txn_id', () => {
    const first = reduceUploadProgress({}, payload('txn_a', 25, 100));
    const second = reduceUploadProgress(first, payload('txn_a', 80, 100));
    expect(second.txn_a).toEqual({ sent: 80, total: 100, fraction: 0.8 });
  });

  it('keeps other uploads untouched', () => {
    const first = reduceUploadProgress({}, payload('txn_a', 10, 100));
    const second = reduceUploadProgress(first, payload('txn_b', 50, 100));
    expect(second.txn_a).toEqual(first.txn_a);
    expect(second.txn_b.fraction).toBe(0.5);
  });

  it('does not mutate its input', () => {
    const state: UploadProgressMap = {};
    reduceUploadProgress(state, payload('txn_a', 1, 2));
    expect(state).toEqual({});
  });

  it('reports fraction 0 for an unknown total', () => {
    const next = reduceUploadProgress({}, payload('txn_a', 10, 0));
    expect(next.txn_a.fraction).toBe(0);
  });
});

describe('reduceUploadClear', () => {
  it('removes only the given txn_id', () => {
    const state = reduceUploadProgress(
      reduceUploadProgress({}, payload('txn_a', 1, 2)),
      payload('txn_b', 1, 2),
    );
    const next = reduceUploadClear(state, 'txn_a');
    expect(Object.keys(next)).toEqual(['txn_b']);
    expect(Object.keys(state)).toEqual(['txn_a', 'txn_b']);
  });

  it('returns the same object when the txn_id is absent', () => {
    const state = reduceUploadProgress({}, payload('txn_a', 1, 2));
    expect(reduceUploadClear(state, 'missing')).toBe(state);
  });

  it('ignores inherited property names', () => {
    expect(reduceUploadClear({}, 'constructor')).toEqual({});
  });
});

describe('uploadsStore.apply', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    uploadsStore.stop();
  });

  afterEach(() => {
    uploadsStore.stop();
    vi.useRealTimers();
  });

  it('exposes progress for a txn_id', () => {
    uploadsStore.apply(payload('txn_store_1', 30, 60));
    expect(uploadsStore.progressFor('txn_store_1')).toEqual({
      sent: 30,
      total: 60,
      fraction: 0.5,
    });
    expect(uploadsStore.progressFor('unknown')).toBeNull();
  });

  it('removes a completed upload shortly after sent reaches total', () => {
    uploadsStore.apply(payload('txn_store_2', 100, 100));
    expect(uploadsStore.progressFor('txn_store_2')).not.toBeNull();

    vi.advanceTimersByTime(UPLOAD_LINGER_MS - 1);
    expect(uploadsStore.progressFor('txn_store_2')).not.toBeNull();

    vi.advanceTimersByTime(1);
    expect(uploadsStore.progressFor('txn_store_2')).toBeNull();
  });

  it('keeps an in-flight upload until it completes', () => {
    uploadsStore.apply(payload('txn_store_3', 10, 100));
    vi.advanceTimersByTime(UPLOAD_LINGER_MS * 10);
    expect(uploadsStore.progressFor('txn_store_3')).not.toBeNull();
  });

  it('clear() removes progress and cancels the pending removal', () => {
    uploadsStore.apply(payload('txn_store_4', 5, 5));
    uploadsStore.clear('txn_store_4');
    expect(uploadsStore.progressFor('txn_store_4')).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('uploadsStore strip lifetime', () => {
  const txn = 'txn_1';
  const shown = () => uploadsStore.inRoom('!room:x').map((u) => u.txnId);

  beforeEach(() => {
    vi.useFakeTimers();
    uploadsStore.stop();
    ipc.handlers.length = 0;
    uploadsStore.begin({ txnId: txn, roomId: '!room:x', name: 'plan.pdf' });
  });

  afterEach(() => {
    uploadsStore.stop();
    vi.useRealTimers();
  });

  it('stays up after the queue IPC returns and only progress fills the bar', () => {
    // The IPC call returning is not an event the store sees; nothing but a timeline row or
    // UploadProgress may end the strip.
    expect(shown()).toEqual([txn]);
    expect(hasKnownSize(uploadsStore.progressFor(txn))).toBe(false);

    emit({ type: 'UploadProgress', payload: payload(txn, 40, 100) });
    expect(shown()).toEqual([txn]);
    expect(uploadPercent(uploadsStore.progressFor(txn))).toBe(40);

    vi.advanceTimersByTime(UPLOAD_LINGER_MS * 2);
    expect(shown()).toEqual([txn]);
    expect(uploadsStore.progressFor(txn)?.fraction).toBe(0.4);
  });

  it('keeps a 100% record while the message is still queued', () => {
    emit({ type: 'UploadProgress', payload: payload(txn, 100, 100) });
    vi.advanceTimersByTime(UPLOAD_LINGER_MS);
    expect(shown()).toEqual([txn]);
    expect(uploadPercent(uploadsStore.progressFor(txn))).toBe(100);
  });

  it('ends on a Sent row through any diff that carries it', () => {
    emit(appended(row(txn, 'Queued')));
    expect(shown()).toEqual([txn]);
    emit(appended(row(txn, 'Sent')));
    expect(shown()).toEqual([]);
    expect(uploadsStore.progressFor(txn)).toBeNull();
  });

  it('ends on a Failed row', () => {
    emit(appended(row(txn, 'Queued')));
    emit(appended(row(txn, 'Failed')));
    expect(shown()).toEqual([]);
  });

  it('ignores rows of another room and rows that carry another txn_id', () => {
    emit({
      type: 'TimelineDiff',
      payload: {
        subscription_id: 's',
        room_id: '!other:x',
        diff: { type: 'Append', content: { values: [row(txn, 'Sent')] } },
      },
    });
    emit(appended(row('txn_other', 'Sent')));
    expect(shown()).toEqual([txn]);
  });

  it('ends on a Reset that dropped a row it had seen, but not on one before it appeared', () => {
    emit(reset(row('txn_other', 'Sending')));
    expect(shown()).toEqual([txn]);

    emit(appended(row(txn, 'Sending')));
    emit(reset());
    expect(shown()).toEqual([]);
  });

  it('does not end on an index-only diff that omits the row', () => {
    emit(appended(row(txn, 'Queued')));
    emit(diff({ type: 'PopFront' }));
    expect(shown()).toEqual([txn]);
  });

  it('ends when the timeline gives up, so the strip cannot hang', () => {
    emit(appended(row(txn, 'Sending')));
    vi.advanceTimersByTime(UPLOAD_STALL_MS - 1);
    expect(shown()).toEqual([txn]);
    vi.advanceTimersByTime(1);
    expect(shown()).toEqual([]);
  });

  it('ends on end(), the cancel path', () => {
    uploadsStore.end(txn);
    expect(shown()).toEqual([]);
    emit(appended(row(txn, 'Sent')));
    expect(shown()).toEqual([]);
  });
});
