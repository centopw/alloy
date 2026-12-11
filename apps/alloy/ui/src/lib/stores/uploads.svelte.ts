import { client } from '../ipc/index.js';
import type { EngineEvent, TimelineItemDto, VectorDiffDto } from '../generated/index.js';

export type UploadProgressPayload = Extract<EngineEvent, { type: 'UploadProgress' }>['payload'];

/** Progress of one attachment upload, keyed by its txn_id. */
export interface UploadProgress {
  sent: number;
  total: number;
  /** 0..1. Stays 0 while the total is unknown. */
  fraction: number;
}

/** Progress records keyed by txn_id. Treated as immutable: reducers return new objects. */
export type UploadProgressMap = Readonly<Record<string, UploadProgress>>;

/** How long a finished upload stays visible before it is removed. */
export const UPLOAD_LINGER_MS = 600;

/**
 * How long an upload may go without progress or a timeline state before the strip gives up on it.
 * The strip must never hang: a queued message that never reaches the timeline (a dropped diff, a
 * dead account) still ends, because no other signal can arrive for it.
 */
export const UPLOAD_STALL_MS = 5 * 60_000;

/** Transaction id of a timeline row, wherever the protocol put it. */
function rowTransactionId(item: TimelineItemDto): string | null {
  if (item.transaction_id) return item.transaction_id;
  const state = item.send_state;
  if (state.status === 'Queued' || state.status === 'Sending') return state.data.transaction_id;
  return null;
}

export function uploadFraction(sent: number, total: number): number {
  if (!(total > 0)) return 0;
  return Math.min(1, Math.max(0, sent / total));
}

/** An upload is complete once sent reaches a known, non-zero total. */
export function isUploadComplete(progress: UploadProgress): boolean {
  return progress.total > 0 && progress.sent >= progress.total;
}

/*
 * The engine emits a `0 of 0` event the moment an upload starts. A progress bar that treats that as
 * real progress freezes at 0% with no sweep — the "looks stuck" report. Until a total arrives the
 * bar must stay indeterminate, so the strip asks these two questions rather than reading the
 * fraction directly.
 */

/**
 * Whether the engine has reported a size yet. Drives indeterminate vs determinate.
 *
 * A type guard so the template's `hasSize ?` branch narrows `progress` to non-null and can read
 * `sent`/`total` without a redundant null check.
 */
export function hasKnownSize(progress: UploadProgress | null): progress is UploadProgress {
  return progress !== null && progress.total > 0;
}

/** Percent 0..100, rounded. Only meaningful when `hasKnownSize` is true. */
export function uploadPercent(progress: UploadProgress | null): number {
  return progress === null ? 0 : Math.round(progress.fraction * 100);
}

/** Pure: returns a new map with the event's progress recorded under its txn_id. */
export function reduceUploadProgress(
  state: UploadProgressMap,
  payload: UploadProgressPayload,
): UploadProgressMap {
  return {
    ...state,
    [payload.txn_id]: {
      sent: payload.sent_bytes,
      total: payload.total_bytes,
      fraction: uploadFraction(payload.sent_bytes, payload.total_bytes),
    },
  };
}

/** Pure: returns a map without txn_id. Returns the same object when txn_id is absent. */
export function reduceUploadClear(state: UploadProgressMap, txnId: string): UploadProgressMap {
  if (!Object.hasOwn(state, txnId)) return state;
  const next: Record<string, UploadProgress> = { ...state };
  delete next[txnId];
  return next;
}

/** An attachment the user started uploading from this client. */
export interface PendingUpload {
  txnId: string;
  roomId: string;
  name: string;
}

/** Rows a diff carries, or null for the index-only diffs. */
function diffRows(diff: VectorDiffDto<TimelineItemDto>): readonly TimelineItemDto[] | null {
  switch (diff.type) {
    case 'Append':
    case 'Reset':
      return diff.content.values;
    case 'PushFront':
    case 'PushBack':
    case 'Insert':
    case 'Set':
      return [diff.content.value];
    default:
      return null;
  }
}

class UploadsStore {
  /** Live progress by txn_id. */
  entries = $state<UploadProgressMap>({});
  /**
   * Uploads shown in the strip, oldest first. An entry lives from the queue call until the timeline
   * reports its message Sent or Failed (or the user cancels, or the stall timer fires) — the
   * `SendAttachment`/`SendVoice` IPC only queues the message and returns long before bytes move.
   */
  pending = $state<PendingUpload[]>([]);

  private unlisten: (() => void) | null = null;
  /** Linger timers that remove a completed progress record. */
  private timers = new Map<string, ReturnType<typeof setTimeout>>();
  /** Stall timers that end an upload nothing has reported on. */
  private stalls = new Map<string, ReturnType<typeof setTimeout>>();
  /** Uploads whose timeline row has been observed, so a later Reset can tell it is gone. */
  private seen = new Set<string>();

  /** Subscribe to engine UploadProgress and TimelineDiff events. Idempotent. */
  start() {
    if (this.unlisten) return;
    this.unlisten = client.subscribe((event) => this.handle(event));
  }

  /** Stop listening and drop all progress. */
  stop() {
    this.unlisten?.();
    this.unlisten = null;
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    for (const timer of this.stalls.values()) clearTimeout(timer);
    this.stalls.clear();
    this.seen.clear();
    this.entries = {};
    this.pending = [];
  }

  begin(upload: PendingUpload) {
    this.start();
    this.pending = [...this.pending, upload];
    this.armStall(upload.txnId);
  }

  /** The upload finished, failed, or was cancelled: drop it and its progress. */
  end(txnId: string) {
    this.pending = this.pending.filter((u) => u.txnId !== txnId);
    this.dropStall(txnId);
    this.seen.delete(txnId);
    this.clear(txnId);
  }

  inRoom(roomId: string | null): PendingUpload[] {
    return roomId ? this.pending.filter((u) => u.roomId === roomId) : [];
  }

  progressFor(txnId: string): UploadProgress | null {
    return Object.hasOwn(this.entries, txnId) ? this.entries[txnId] : null;
  }

  /** Forget an upload's progress and cancel any pending removal. */
  clear(txnId: string) {
    const timer = this.timers.get(txnId);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.timers.delete(txnId);
    }
    this.entries = reduceUploadClear(this.entries, txnId);
  }

  /** Route one engine event: byte progress for the bar, row state for the strip's lifetime. */
  handle(event: EngineEvent) {
    if (event.type === 'UploadProgress') {
      this.apply(event.payload);
      return;
    }
    if (event.type === 'TimelineDiff') {
      this.observeRows(event.payload.room_id, event.payload.diff);
    }
  }

  apply(payload: UploadProgressPayload) {
    this.entries = reduceUploadProgress(this.entries, payload);
    const txnId = payload.txn_id;
    // A queued send keeps its 100% record until the strip ends: clearing it at completion would
    // drop the bar back to indeterminate while the message is still waiting for the network.
    const pending = this.pending.some((u) => u.txnId === txnId);
    if (!pending && isUploadComplete(this.entries[txnId]) && !this.timers.has(txnId)) {
      this.timers.set(
        txnId,
        setTimeout(() => this.clear(txnId), UPLOAD_LINGER_MS),
      );
    }
    if (pending) this.armStall(txnId);
  }

  /**
   * The room's rows carry the send state the strip needs. A row that reaches Sent or Failed ends
   * the upload; a Reset that no longer carries a previously seen row means the engine dropped it
   * (cancel, disconnect purge), so that ends too. A row merely absent from other diffs is not a
   * verdict — the local echo may not have been pushed yet.
   */
  private observeRows(roomId: string, diff: VectorDiffDto<TimelineItemDto>) {
    const rows = diffRows(diff);
    const pending = this.pending.filter((u) => u.roomId === roomId);
    if (!pending.length) return;
    const byTxn = new Map<string, TimelineItemDto>();
    for (const row of rows ?? []) {
      const txnId = rowTransactionId(row);
      if (txnId) byTxn.set(txnId, row);
    }
    for (const upload of pending) {
      const row = byTxn.get(upload.txnId);
      if (!row) {
        if (diff.type === 'Reset' && this.seen.has(upload.txnId)) this.end(upload.txnId);
        continue;
      }
      this.seen.add(upload.txnId);
      const status = row.send_state.status;
      if (status === 'Sent' || status === 'Failed') this.end(upload.txnId);
      else this.armStall(upload.txnId);
    }
  }

  /** Restart the give-up timer: the strip must never hang on a row that stopped reporting. */
  private armStall(txnId: string) {
    this.dropStall(txnId);
    this.stalls.set(
      txnId,
      setTimeout(() => this.end(txnId), UPLOAD_STALL_MS),
    );
  }

  private dropStall(txnId: string) {
    const timer = this.stalls.get(txnId);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.stalls.delete(txnId);
    }
  }
}

export const uploadsStore = new UploadsStore();
