import { SvelteSet } from 'svelte/reactivity';
import { client } from '$lib/ipc';
import type { EventId, RoomId, StickerDto, StickerFormatDto, StickerPackDto } from '$lib/generated';
import { errorMessage, errorReason, expect } from './errors.js';
import { isTauriRuntime, localFileUrl, pickFile, writeTempFile } from '$lib/platform/files';
import { renderFrames } from '$lib/stickers/convert';
import { t } from '$lib/i18n';

export function stickerMimeForFormat(format: StickerFormatDto): string {
  switch (format) {
    case 'lottie':
      return 'application/x-tgsticker';
    case 'video':
      return 'video/webm';
    default:
      return 'image/webp';
  }
}

export function isStaticImageUrl(url: string): boolean {
  return /\.(?:webp|png|jpe?g|gif|avif)(?:[?#]|$)/i.test(url) || /^data:image\//i.test(url);
}

class StickersStore {
  packs = $state<StickerPackDto[]>([]);
  recent = $state<StickerDto[]>([]);
  loading = $state(false);
  converting = new SvelteSet<string>();
  error = $state<string | null>(null);
  statusNotice = $state<string | null>(null);

  #unsubscribe: (() => void) | null = null;
  #loadSeq = 0;
  #conversions = new Map<string, Promise<void>>();
  #sendQueues = new Map<string, Promise<void>>();
  #stillAnnounced = new Set<string>();

  #ensureSubscribed(): void {
    if (this.#unsubscribe) return;
    this.#unsubscribe = client.subscribe((ev) => {
      if (ev.type === 'StickersChanged') {
        void this.load();
      }
    });
  }

  /** Fetches the sticker library and recent list, and subscribes to live `StickersChanged` updates. */
  async load(): Promise<void> {
    this.#ensureSubscribed();
    const seq = ++this.#loadSeq;
    this.loading = true;
    try {
      const res = expect(await client.invoke({ action: 'ListStickers' }), 'StickersListed');
      if (seq !== this.#loadSeq) return;
      this.packs = res.payload.packs;
      this.recent = res.payload.recent;
    } catch (err) {
      if (seq === this.#loadSeq) {
        this.error = errorMessage(err);
      }
    } finally {
      if (seq === this.#loadSeq) {
        this.loading = false;
      }
    }
  }

  /**
   * Sends a sticker to `roomId`. The engine decides whether conversion is needed by rejecting
   * `SendSticker` with `reason === 'sticker_needs_conversion'`. Rapid taps in the same room run
   * in order, and concurrent taps on the same animated sticker share one in-flight conversion.
   */
  send(roomId: RoomId, sticker: StickerDto, replyTo: EventId | null = null): Promise<void> {
    const prev = this.#sendQueues.get(roomId) ?? Promise.resolve();
    const run = prev
      .catch(() => {})
      .then(() => this.#sendOne(roomId, sticker, replyTo));
    const tail = run.finally(() => {
      if (this.#sendQueues.get(roomId) === tail) {
        this.#sendQueues.delete(roomId);
      }
    });
    this.#sendQueues.set(roomId, tail);
    return run;
  }

  async #sendOne(roomId: RoomId, sticker: StickerDto, replyTo: EventId | null): Promise<void> {
    this.error = null;
    // If another chat is already converting this sticker, wait for it before probing SendSticker.
    const inFlight = this.#conversions.get(sticker.id);
    if (inFlight) {
      try {
        await inFlight;
      } catch (err) {
        this.error = errorMessage(err);
        return;
      }
    }

    try {
      await client.invoke({
        action: 'SendSticker',
        params: { room_id: roomId, sticker_id: sticker.id, reply_to: replyTo, txn_id: null },
      });
      return;
    } catch (err) {
      if (errorReason(err) !== 'sticker_needs_conversion') {
        this.error = errorMessage(err);
        return;
      }
    }

    try {
      await this.#convertOnce(sticker);
    } catch (err) {
      this.error = errorMessage(err);
      return;
    }

    try {
      await client.invoke({
        action: 'SendSticker',
        params: { room_id: roomId, sticker_id: sticker.id, reply_to: replyTo, txn_id: null },
      });
    } catch (err) {
      this.error = errorMessage(err);
    }
  }

  async #resolveAnimatedSource(sticker: StickerDto): Promise<string> {
    if (sticker.media_id) {
      const res = expect(
        await client.invoke({
          action: 'GetMedia',
          params: {
            source: { media_id: sticker.media_id },
            kind: 'file',
            mime_type: stickerMimeForFormat(sticker.format),
          },
        }),
        'Media',
      );
      return await localFileUrl(res.payload.path);
    }
    if (sticker.file_path) {
      return await localFileUrl(sticker.file_path);
    }
    throw new Error('Sticker source file is unavailable');
  }

  #markConverted(stickerId: string): void {
    for (const pack of this.packs) {
      for (const s of pack.stickers) {
        if (s.id === stickerId) s.converted = true;
      }
    }
    for (const s of this.recent) {
      if (s.id === stickerId) s.converted = true;
    }
  }

  #convertOnce(sticker: StickerDto): Promise<void> {
    const existing = this.#conversions.get(sticker.id);
    if (existing) return existing;

    const job = (async () => {
      this.converting.add(sticker.id);
      try {
        const src = await this.#resolveAnimatedSource(sticker);
        const { frames, frameMs } = await renderFrames(sticker, src);
        if (frames.length === 0) {
          throw new Error('No sticker frames were rendered');
        }
        const framePaths: string[] = [];
        for (let i = 0; i < frames.length; i++) {
          if (isTauriRuntime()) {
            framePaths.push(await writeTempFile(frames[i], 'png'));
          } else {
            // Browser dev preview uses the mock transport, which accepts synthetic frame paths.
            framePaths.push(`mock-frame-${i}.png`);
          }
        }
        const res = expect(
          await client.invoke({
            action: 'ConvertSticker',
            params: {
              sticker_id: sticker.id,
              frame_paths: framePaths,
              frame_ms: frameMs,
            },
          }),
          'StickerConverted',
        );
        this.#markConverted(sticker.id);
        if (!res.payload.animated && !this.#stillAnnounced.has(sticker.id)) {
          this.#stillAnnounced.add(sticker.id);
          this.statusNotice = t('sticker-panel-sent-as-still');
        }
      } finally {
        this.converting.delete(sticker.id);
        this.#conversions.delete(sticker.id);
      }
    })();

    this.#conversions.set(sticker.id, job);
    return job;
  }

  async save(roomId: RoomId, eventId: EventId): Promise<void> {
    this.error = null;
    try {
      await client.invoke({
        action: 'SaveSticker',
        params: { room_id: roomId, event_id: eventId },
      });
    } catch (err) {
      this.error = errorMessage(err);
    }
  }

  async importFile(): Promise<void> {
    this.error = null;
    try {
      const path = await pickFile();
      if (!path) return;
      await client.invoke({
        action: 'ImportSticker',
        params: { file_path: path },
      });
    } catch (err) {
      this.error = errorMessage(err);
    }
  }

  async remove(stickerId: string): Promise<void> {
    this.error = null;
    try {
      await client.invoke({
        action: 'RemoveSticker',
        params: { sticker_id: stickerId },
      });
    } catch (err) {
      this.error = errorMessage(err);
    }
  }

  clearError(): void {
    this.error = null;
  }

  clearStatusNotice(): void {
    this.statusNotice = null;
  }

  /** Stops the subscription and clears all state (for logout/tests). */
  reset(): void {
    this.#unsubscribe?.();
    this.#unsubscribe = null;
    this.#loadSeq += 1;
    this.packs = [];
    this.recent = [];
    this.loading = false;
    this.converting.clear();
    this.error = null;
    this.statusNotice = null;
    this.#conversions.clear();
    this.#sendQueues.clear();
    this.#stillAnnounced.clear();
  }
}

export const stickers = new StickersStore();
