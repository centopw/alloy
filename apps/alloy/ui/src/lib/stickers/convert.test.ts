import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { StickerDto } from '$lib/generated';

const lottieMock = vi.hoisted(() => ({
  loadAnimation: vi.fn(),
}));

vi.mock('lottie-web/build/player/lottie_light_canvas', () => ({
  default: lottieMock,
}));

import {
  VIDEO_ALPHA_OK,
  detectPlatform,
  renderFrames,
} from './convert';

function makeSticker(overrides: Partial<StickerDto> = {}): StickerDto {
  return {
    id: 'st-conv',
    pack_id: 'pack-1',
    emoji: '🦊',
    format: 'lottie',
    width: 512,
    height: 512,
    media_id: 'm-1',
    file_path: null,
    converted: false,
    ...overrides,
  };
}

describe('stickers/convert', () => {
  const originalCreateElement = document.createElement.bind(document);
  let createdVideos: HTMLVideoElement[] = [];

  beforeEach(() => {
    vi.clearAllMocks();
    createdVideos = [];
    // Provide canvas 2D context & toBlob stubs in jsdom.
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation(() => ({
      clearRect: vi.fn(),
      drawImage: vi.fn(),
    }) as unknown as CanvasRenderingContext2D);
    vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((cb) => {
      cb(new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: 'image/png' }));
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('declares VIDEO_ALPHA_OK matching spike 2 verdicts', () => {
    expect(VIDEO_ALPHA_OK).toEqual({
      macos: false,
      android: true,
      windows: true,
      linux: false,
    });
  });

  it('detects macos, android, windows and linux platforms', () => {
    expect(detectPlatform('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', 'MacIntel')).toBe('macos');
    expect(detectPlatform('Mozilla/5.0 (Linux; Android 14; Pixel 8)', 'Linux armv81')).toBe('android');
    expect(detectPlatform('Mozilla/5.0 (Windows NT 10.0; Win64; x64)', 'Win32')).toBe('windows');
    expect(detectPlatform('Mozilla/5.0 (X11; Linux x86_64)', 'Linux x86_64')).toBe('linux');
  });

  it('renders Lottie frames capped at 512px, 30fps and 3s without relying on rAF even when document is hidden', async () => {
    const goToAndStop = vi.fn();
    const destroy = vi.fn();
    lottieMock.loadAnimation.mockReturnValue({ goToAndStop, destroy });

    // 60fps × 5s = 300 source frames -> must be capped to 30fps × 3s = 90 frames.
    const animationJson = JSON.stringify({
      v: '5.5.2',
      fr: 60,
      ip: 0,
      op: 300,
      w: 1024,
      h: 512,
      layers: [],
    });
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(animationJson, { status: 200 })),
    );
    // Simulate a hidden window where requestAnimationFrame never fires.
    vi.stubGlobal(
      'requestAnimationFrame',
      vi.fn(() => {
        throw new Error('conversion must not depend on requestAnimationFrame');
      }),
    );
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' });

    const result = await renderFrames(
      makeSticker({ format: 'lottie', width: 1024, height: 512 }),
      'asset://fox.tgs',
    );

    expect(result.frames.length).toBeLessThanOrEqual(90);
    expect(result.frames.length).toBeGreaterThan(0);
    expect(result.frameMs).toBeGreaterThanOrEqual(33);
    expect(goToAndStop).toHaveBeenCalledTimes(result.frames.length);
    expect(destroy).toHaveBeenCalledTimes(1);
  });

  it('destroys Lottie player if frame rendering fails mid-way', async () => {
    const destroy = vi.fn();
    lottieMock.loadAnimation.mockReturnValue({
      goToAndStop: vi.fn(() => {
        throw new Error('bad lottie layer');
      }),
      destroy,
    });
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response(JSON.stringify({ fr: 30, ip: 0, op: 30, layers: [] }), { status: 200 })),
    );

    await expect(renderFrames(makeSticker({ format: 'lottie' }), 'asset://bad.tgs')).rejects.toThrow(
      'bad lottie layer',
    );
    expect(destroy).toHaveBeenCalledTimes(1);
  });

  function stubVideoElement(behavior: (video: HTMLVideoElement) => void) {
    vi.spyOn(document, 'createElement').mockImplementation(((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === 'video') {
        const video = el as HTMLVideoElement;
        createdVideos.push(video);
        video.pause = vi.fn();
        video.load = vi.fn();
        Object.defineProperty(video, 'src', {
          configurable: true,
          get() {
            return video.getAttribute('src') ?? '';
          },
          set(val: string) {
            video.setAttribute('src', val);
            queueMicrotask(() => behavior(video));
          },
        });
      }
      return el;
    }) as typeof document.createElement);
  }

  it('renders only 1 frame for video stickers on macOS and Linux (VIDEO_ALPHA_OK is false)', async () => {
    stubVideoElement((video) => {
      Object.defineProperty(video, 'readyState', { configurable: true, value: 2 });
      Object.defineProperty(video, 'videoWidth', { configurable: true, value: 512 });
      Object.defineProperty(video, 'videoHeight', { configurable: true, value: 512 });
      Object.defineProperty(video, 'duration', { configurable: true, value: 2.0 });
      video.dispatchEvent(new Event('loadeddata'));
    });

    const macResult = await renderFrames(makeSticker({ format: 'video' }), 'asset://v.webm', {
      platform: 'macos',
    });
    expect(macResult.frames).toHaveLength(1);
    expect(createdVideos[0].pause).toHaveBeenCalled();
    expect(createdVideos[0].load).toHaveBeenCalled();
    expect(createdVideos[0].hasAttribute('src')).toBe(false);

    const linuxResult = await renderFrames(makeSticker({ format: 'video' }), 'asset://v.webm', {
      platform: 'linux',
    });
    expect(linuxResult.frames).toHaveLength(1);
  });

  it('renders multiple frames for video stickers on Android and Windows (VIDEO_ALPHA_OK is true)', async () => {
    stubVideoElement((video) => {
      Object.defineProperty(video, 'readyState', { configurable: true, value: 2 });
      Object.defineProperty(video, 'videoWidth', { configurable: true, value: 512 });
      Object.defineProperty(video, 'videoHeight', { configurable: true, value: 512 });
      Object.defineProperty(video, 'duration', { configurable: true, value: 0.5 });
      let time = 0;
      Object.defineProperty(video, 'currentTime', {
        configurable: true,
        get: () => time,
        set: (v: number) => {
          time = v;
          queueMicrotask(() => video.dispatchEvent(new Event('seeked')));
        },
      });
      video.dispatchEvent(new Event('loadeddata'));
    });

    const androidResult = await renderFrames(makeSticker({ format: 'video' }), 'asset://v.webm', {
      platform: 'android',
    });
    expect(androidResult.frames.length).toBeGreaterThan(1);
    expect(androidResult.frames.length).toBeLessThanOrEqual(90);
    expect(androidResult.frameMs).toBeGreaterThanOrEqual(33);
  });

  it('fails cleanly on corrupt video (MediaError with empty message) and releases the video element', async () => {
    stubVideoElement((video) => {
      Object.defineProperty(video, 'error', {
        configurable: true,
        value: { code: 4, message: '' },
      });
      video.dispatchEvent(new Event('error'));
    });

    await expect(
      renderFrames(makeSticker({ format: 'video' }), 'asset://corrupt.webm', { platform: 'android' }),
    ).rejects.toThrow(/4|decode|video/i);
    expect(createdVideos[0].pause).toHaveBeenCalled();
    expect(createdVideos[0].hasAttribute('src')).toBe(false);
  });

  it('rejects if video reports 0x0 dimensions instead of exporting transparent blank frames', async () => {
    stubVideoElement((video) => {
      Object.defineProperty(video, 'readyState', { configurable: true, value: 2 });
      Object.defineProperty(video, 'videoWidth', { configurable: true, value: 0 });
      Object.defineProperty(video, 'videoHeight', { configurable: true, value: 0 });
      Object.defineProperty(video, 'duration', { configurable: true, value: 1 });
      video.dispatchEvent(new Event('loadeddata'));
    });

    await expect(
      renderFrames(makeSticker({ format: 'video' }), 'asset://empty.webm', { platform: 'macos' }),
    ).rejects.toThrow(/dimension|decode|frame/i);
  });

  it('times out cleanly if video never fires loadeddata or error', async () => {
    stubVideoElement(() => {
      // Stalled: never fires loadeddata or error.
    });

    await expect(
      renderFrames(makeSticker({ format: 'video' }), 'asset://stalled.webm', {
        platform: 'macos',
        loadTimeoutMs: 25,
      }),
    ).rejects.toThrow(/timed out/i);
    expect(createdVideos[0].pause).toHaveBeenCalled();
  });
});
