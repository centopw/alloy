import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EngineCommand, EngineEvent, EngineResponse, StickerDto, StickerPackDto } from '$lib/generated';

type EventHandler = (ev: EngineEvent) => void;

const mocks = vi.hoisted(() => {
  const listeners = new Set<EventHandler>();
  const invoke = vi.fn<(cmd: EngineCommand) => Promise<EngineResponse>>();
  const subscribe = vi.fn((handler: EventHandler) => {
    listeners.add(handler);
    return () => {
      listeners.delete(handler);
    };
  });
  const emit = (ev: EngineEvent) => {
    for (const h of [...listeners]) h(ev);
  };
  const renderFrames = vi.fn<
    (sticker: StickerDto, src: string) => Promise<{ frames: Blob[]; frameMs: number }>
  >();
  const writeTempFile = vi.fn<(blob: Blob, ext: string) => Promise<string>>();
  const pickFile = vi.fn<() => Promise<string | null>>();
  const localFileUrl = vi.fn(async (p: string) => `asset://${p}`);
  const isTauriRuntime = vi.fn(() => true);
  return {
    listeners,
    invoke,
    subscribe,
    emit,
    renderFrames,
    writeTempFile,
    pickFile,
    localFileUrl,
    isTauriRuntime,
  };
});

vi.mock('$lib/ipc', () => ({
  client: {
    invoke: mocks.invoke,
    subscribe: mocks.subscribe,
  },
}));

vi.mock('$lib/stickers/convert', () => ({
  renderFrames: mocks.renderFrames,
}));

vi.mock('$lib/platform/files', () => ({
  writeTempFile: mocks.writeTempFile,
  pickFile: mocks.pickFile,
  localFileUrl: mocks.localFileUrl,
  isTauriRuntime: mocks.isTauriRuntime,
}));

import { stickers } from './stickers.svelte';

function makeSticker(overrides: Partial<StickerDto> = {}): StickerDto {
  return {
    id: 'st-1',
    pack_id: 'pack-1',
    emoji: '🦊',
    format: 'lottie',
    width: 512,
    height: 512,
    media_id: 'media-1',
    file_path: null,
    converted: false,
    ...overrides,
  };
}

function makePack(overrides: Partial<StickerPackDto> = {}): StickerPackDto {
  return {
    id: 'pack-1',
    kind: 'telegram_set',
    title: 'Cute Fox',
    stickers: [makeSticker()],
    ...overrides,
  };
}

function needsConversionError() {
  return {
    code: 'invalid_input',
    message: 'convert the sticker first',
    reason: 'sticker_needs_conversion',
  };
}

describe('stickers store', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    stickers.reset();
    mocks.isTauriRuntime.mockReturnValue(true);
    mocks.localFileUrl.mockImplementation(async (p: string) => `asset://${p}`);
    mocks.renderFrames.mockResolvedValue({
      frames: [new Blob(['frame0'], { type: 'image/png' }), new Blob(['frame1'], { type: 'image/png' })],
      frameMs: 33,
    });
    let frameSeq = 0;
    mocks.writeTempFile.mockImplementation(async () => `/tmp/temp_voice/frame-${++frameSeq}.png`);
  });

  afterEach(() => {
    stickers.reset();
  });

  it('converts before sending an animated sticker to messenger when engine reports sticker_needs_conversion', async () => {
    const sticker = makeSticker({ id: 'anim-1', format: 'lottie', converted: false });
    let converted = false;
    const calls: string[] = [];

    mocks.invoke.mockImplementation(async (cmd) => {
      calls.push(cmd.action);
      if (cmd.action === 'SendSticker') {
        if (!converted) throw needsConversionError();
        return { type: 'MessageQueued', payload: { txn_id: 'txn-1' } };
      }
      if (cmd.action === 'GetMedia') {
        return { type: 'Media', payload: { path: '/cache/anim-1.tgs' } };
      }
      if (cmd.action === 'ConvertSticker') {
        expect(cmd.params.sticker_id).toBe('anim-1');
        expect(cmd.params.frame_paths).toHaveLength(2);
        expect(cmd.params.frame_ms).toBe(33);
        converted = true;
        return { type: 'StickerConverted', payload: { sticker_id: 'anim-1', animated: true } };
      }
      throw new Error(`unexpected ${cmd.action}`);
    });

    await stickers.send('room-messenger', sticker);

    expect(calls).toEqual(['SendSticker', 'GetMedia', 'ConvertSticker', 'SendSticker']);
    expect(mocks.renderFrames).toHaveBeenCalledTimes(1);
    expect(mocks.writeTempFile).toHaveBeenCalledTimes(2);
    expect(stickers.converting.has('anim-1')).toBe(false);
    expect(stickers.error).toBeNull();
    expect(stickers.statusNotice).toBeNull();
  });

  it('does not convert for telegram (when SendSticker succeeds directly)', async () => {
    const sticker = makeSticker({ id: 'anim-tg', format: 'lottie', converted: false });
    mocks.invoke.mockResolvedValueOnce({ type: 'MessageQueued', payload: { txn_id: 'txn-tg' } });

    await stickers.send('room-telegram', sticker);

    expect(mocks.invoke).toHaveBeenCalledTimes(1);
    expect(mocks.invoke).toHaveBeenCalledWith({
      action: 'SendSticker',
      params: { room_id: 'room-telegram', sticker_id: 'anim-tg', reply_to: null, txn_id: null },
    });
    expect(mocks.renderFrames).not.toHaveBeenCalled();
    expect(mocks.writeTempFile).not.toHaveBeenCalled();
  });

  it('second tap waits for the running conversion and 20 rapid taps produce 1 conversion and 20 sends in order (Review Focus 3)', async () => {
    const sticker = makeSticker({ id: 'rapid-1', format: 'lottie', converted: false });
    let converted = false;
    let convertCount = 0;
    const sentOrder: number[] = [];
    let sentSeq = 0;

    let releaseRender!: (v: { frames: Blob[]; frameMs: number }) => void;
    const renderGate = new Promise<{ frames: Blob[]; frameMs: number }>((resolve) => {
      releaseRender = resolve;
    });
    mocks.renderFrames.mockImplementationOnce(() => renderGate);

    mocks.invoke.mockImplementation(async (cmd) => {
      if (cmd.action === 'SendSticker') {
        if (!converted) throw needsConversionError();
        sentOrder.push(++sentSeq);
        return { type: 'MessageQueued', payload: { txn_id: `txn-${sentSeq}` } };
      }
      if (cmd.action === 'GetMedia') {
        return { type: 'Media', payload: { path: '/cache/rapid-1.tgs' } };
      }
      if (cmd.action === 'ConvertSticker') {
        convertCount += 1;
        converted = true;
        return { type: 'StickerConverted', payload: { sticker_id: 'rapid-1', animated: true } };
      }
      throw new Error(`unexpected ${cmd.action}`);
    });

    const taps = Array.from({ length: 20 }, () => stickers.send('room-messenger', sticker));

    // Wait a tick for the first tap to enter conversion.
    await vi.waitFor(() => {
      expect(stickers.converting.has('rapid-1')).toBe(true);
    });

    releaseRender({ frames: [new Blob(['a'], { type: 'image/png' })], frameMs: 33 });
    await Promise.all(taps);

    expect(convertCount).toBe(1);
    expect(mocks.renderFrames).toHaveBeenCalledTimes(1);
    expect(sentOrder).toEqual(Array.from({ length: 20 }, (_, i) => i + 1));
    expect(stickers.converting.has('rapid-1')).toBe(false);
  });

  it('shows one clear error, sends nothing, and allows retry when renderFrames throws or ConvertSticker fails', async () => {
    const sticker = makeSticker({ id: 'fail-1', format: 'video', converted: false });
    let converted = false;
    let sendAttempts = 0;

    // First attempt: renderFrames throws.
    mocks.renderFrames.mockRejectedValueOnce(new Error('decoder error'));
    mocks.invoke.mockImplementation(async (cmd) => {
      if (cmd.action === 'SendSticker') {
        sendAttempts += 1;
        if (!converted) throw needsConversionError();
        return { type: 'MessageQueued', payload: { txn_id: 'txn-ok' } };
      }
      if (cmd.action === 'GetMedia') {
        return { type: 'Media', payload: { path: '/cache/fail-1.webm' } };
      }
      if (cmd.action === 'ConvertSticker') {
        converted = true;
        return { type: 'StickerConverted', payload: { sticker_id: 'fail-1', animated: true } };
      }
      throw new Error(`unexpected ${cmd.action}`);
    });

    await stickers.send('room-messenger', sticker);
    expect(sendAttempts).toBe(1); // Only the initial probe; nothing sent after failure.
    expect(stickers.error).toContain('decoder error');
    expect(stickers.converting.has('fail-1')).toBe(false);

    // Second attempt: ConvertSticker errors.
    mocks.renderFrames.mockResolvedValueOnce({
      frames: [new Blob(['f0'], { type: 'image/png' })],
      frameMs: 33,
    });
    mocks.invoke.mockImplementationOnce(async () => {
      sendAttempts += 1;
      throw needsConversionError();
    });
    mocks.invoke.mockImplementationOnce(async () => ({
      type: 'Media',
      payload: { path: '/cache/fail-1.webm' },
    }));
    mocks.invoke.mockImplementationOnce(async () => {
      throw { code: 'internal_error', message: 'disk full', reason: null };
    });

    await stickers.send('room-messenger', sticker);
    expect(sendAttempts).toBe(2); // Still nothing sent.
    expect(stickers.error).toContain('disk full');
    expect(stickers.converting.has('fail-1')).toBe(false);

    // Third attempt (retry): succeeds cleanly and clears error.
    mocks.renderFrames.mockResolvedValueOnce({
      frames: [new Blob(['f0'], { type: 'image/png' })],
      frameMs: 33,
    });
    await stickers.send('room-messenger', sticker);
    expect(converted).toBe(true);
    expect(stickers.error).toBeNull();
    expect(sendAttempts).toBe(4); // probe + successful retry send
  });

  it('announces a still-image send once per sticker when ConvertSticker returns animated false', async () => {
    const sticker = makeSticker({ id: 'still-1', format: 'video', converted: false });
    let converted = false;

    mocks.invoke.mockImplementation(async (cmd) => {
      if (cmd.action === 'SendSticker') {
        if (!converted) throw needsConversionError();
        return { type: 'MessageQueued', payload: { txn_id: 'txn-still' } };
      }
      if (cmd.action === 'GetMedia') {
        return { type: 'Media', payload: { path: '/cache/still-1.webm' } };
      }
      if (cmd.action === 'ConvertSticker') {
        converted = true;
        return { type: 'StickerConverted', payload: { sticker_id: 'still-1', animated: false } };
      }
      throw new Error(`unexpected ${cmd.action}`);
    });

    await stickers.send('room-messenger', sticker);
    expect(stickers.statusNotice).toBeTruthy();

    // Clear the banner and force another ConvertSticker with animated: false for the same sticker.
    stickers.clearStatusNotice();
    converted = false;
    await stickers.send('room-messenger', sticker);
    expect(stickers.statusNotice).toBeNull();
  });

  it('reloads on StickersChanged and survives a removed recent sticker (Review Focus 4)', async () => {
    const s1 = makeSticker({ id: 's1', emoji: '🦊' });
    const s2 = makeSticker({ id: 's2', emoji: '🐱' });

    mocks.invoke.mockResolvedValueOnce({
      type: 'StickersListed',
      payload: {
        packs: [makePack({ stickers: [s1, s2] })],
        recent: [s2, s1],
      },
    });

    await stickers.load();
    expect(stickers.packs[0].stickers.map((s) => s.id)).toEqual(['s1', 's2']);
    expect(stickers.recent.map((s) => s.id)).toEqual(['s2', 's1']);

    // Simulate Telegram removing s2 -> engine cascades Recent and emits StickersChanged.
    mocks.invoke.mockResolvedValueOnce({
      type: 'StickersListed',
      payload: {
        packs: [makePack({ stickers: [s1] })],
        recent: [s1],
      },
    });

    mocks.emit({ type: 'StickersChanged' });

    await vi.waitFor(() => {
      expect(stickers.recent.map((s) => s.id)).toEqual(['s1']);
    });
    expect(stickers.packs[0].stickers.map((s) => s.id)).toEqual(['s1']);
  });

  it('queues sticker sends while offline without blocking', async () => {
    const sticker = makeSticker({ id: 'offline-1', format: 'static', converted: false });
    mocks.invoke.mockResolvedValueOnce({
      type: 'MessageQueued',
      payload: { txn_id: 'offline-txn-1' },
    });

    await stickers.send('room-offline', sticker);
    expect(stickers.error).toBeNull();
    expect(stickers.converting.size).toBe(0);
  });

  it('saves, imports and removes stickers through the engine commands', async () => {
    const saved = makeSticker({ id: 'saved-1', pack_id: 'saved', format: 'static' });
    mocks.invoke.mockResolvedValueOnce({ type: 'StickerSaved', payload: { sticker: saved } });
    await stickers.save('room-1', 'ev-1');
    expect(mocks.invoke).toHaveBeenCalledWith({
      action: 'SaveSticker',
      params: { room_id: 'room-1', event_id: 'ev-1' },
    });

    // Cancelled import does nothing.
    mocks.pickFile.mockResolvedValueOnce(null);
    await stickers.importFile();
    expect(mocks.invoke).toHaveBeenCalledTimes(1);

    // Real import calls ImportSticker.
    mocks.pickFile.mockResolvedValueOnce('/tmp/picks/fox.png');
    mocks.invoke.mockResolvedValueOnce({ type: 'StickerSaved', payload: { sticker: saved } });
    await stickers.importFile();
    expect(mocks.invoke).toHaveBeenLastCalledWith({
      action: 'ImportSticker',
      params: { file_path: '/tmp/picks/fox.png' },
    });

    // Remove calls RemoveSticker.
    mocks.invoke.mockResolvedValueOnce({ type: 'Done' });
    await stickers.remove('saved-1');
    expect(mocks.invoke).toHaveBeenLastCalledWith({
      action: 'RemoveSticker',
      params: { sticker_id: 'saved-1' },
    });
  });
});
