import type { AnimationConfigWithData } from 'lottie-web';
import type { StickerDto } from '$lib/generated';

export type ConvertPlatform = 'macos' | 'android' | 'windows' | 'linux';

/**
 * Platform verdict from `docs/spikes/2026-12-16-stickers.md` (Spike 2):
 * WebKit on macOS flattens VP9 video-sticker alpha to opaque black on a 2D canvas;
 * Linux's WebKitGTK is unmeasured and takes the safe still-frame fallback.
 */
export const VIDEO_ALPHA_OK: Record<ConvertPlatform, boolean> = {
  macos: false,
  android: true,
  windows: true,
  linux: false,
};

const MAX_EDGE = 512;
const MAX_FPS = 30;
const MAX_DURATION_SECS = 3;
const DEFAULT_LOAD_TIMEOUT_MS = 10_000;
const DEFAULT_SEEK_TIMEOUT_MS = 5_000;

export interface RenderFramesOptions {
  platform?: ConvertPlatform;
  signal?: AbortSignal;
  loadTimeoutMs?: number;
  seekTimeoutMs?: number;
}

export interface RenderedFrames {
  frames: Blob[];
  frameMs: number;
}

/** Identifies the host platform for video-alpha capability checks. */
export function detectPlatform(
  userAgent: string = typeof navigator !== 'undefined' ? navigator.userAgent : '',
  platform: string = typeof navigator !== 'undefined'
    ? ((navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData?.platform ||
        navigator.platform ||
        '')
    : '',
): ConvertPlatform {
  if (/android/i.test(platform) || /android/i.test(userAgent)) return 'android';
  if (/mac/i.test(platform) || /macintosh|mac os x/i.test(userAgent)) return 'macos';
  if (/win/i.test(platform) || /windows/i.test(userAgent)) return 'windows';
  return 'linux';
}

function fitDimensions(rawW: number, rawH: number): { width: number; height: number } {
  const w = Number.isFinite(rawW) && rawW > 0 ? rawW : MAX_EDGE;
  const h = Number.isFinite(rawH) && rawH > 0 ? rawH : MAX_EDGE;
  const scale = Math.min(1, MAX_EDGE / Math.max(w, h));
  return {
    width: Math.max(1, Math.round(w * scale)),
    height: Math.max(1, Math.round(h * scale)),
  };
}

function createCanvas(width: number, height: number): {
  canvas: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
} {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d', { alpha: true });
  if (!ctx) throw new Error('Canvas 2D context is unavailable');
  return { canvas, ctx };
}

function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) resolve(blob);
      else reject(new Error('Failed to encode canvas frame as PNG'));
    }, 'image/png');
  });
}

function throwIfAborted(signal?: AbortSignal): void {
  if (signal?.aborted) {
    throw new Error('Sticker conversion was cancelled');
  }
}

async function decodeLottieJson(src: string, signal?: AbortSignal): Promise<Record<string, unknown>> {
  const response = await fetch(src, { signal });
  if (!response.ok) throw new Error(`Missing sticker data (${response.status})`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  let text: string;
  const isGzip = bytes.length >= 2 && bytes[0] === 0x1f && bytes[1] === 0x8b;
  if (isGzip) {
    const stream = new Response(bytes).body!.pipeThrough(new DecompressionStream('gzip'));
    text = await new Response(stream).text();
  } else {
    text = new TextDecoder().decode(bytes);
  }
  const data = JSON.parse(text) as Record<string, unknown>;
  const assets = data.assets as Array<{ p?: string }> | undefined;
  if (!Array.isArray(data.layers) || assets?.some((a) => a.p) || data.fonts || data.segments) {
    throw new Error('Invalid Lottie sticker payload');
  }
  return data;
}

/**
 * Renders Lottie frames onto a 2D canvas without depending on `requestAnimationFrame`,
 * so conversion still finishes cleanly if the window is hidden mid-run.
 */
async function renderLottieFrames(
  sticker: StickerDto,
  src: string,
  options?: RenderFramesOptions,
): Promise<RenderedFrames> {
  const signal = options?.signal;
  throwIfAborted(signal);
  const animationData = await decodeLottieJson(src, signal);
  throwIfAborted(signal);

  const { width, height } = fitDimensions(
    sticker.width ?? Number(animationData.w ?? MAX_EDGE),
    sticker.height ?? Number(animationData.h ?? MAX_EDGE),
  );

  const rawFps = Number(animationData.fr);
  const sourceFps = Number.isFinite(rawFps) && rawFps > 0 ? rawFps : MAX_FPS;
  const ip = Number.isFinite(Number(animationData.ip)) ? Number(animationData.ip) : 0;
  const op = Number.isFinite(Number(animationData.op)) ? Number(animationData.op) : ip + sourceFps;
  const rawFrameSpan = Math.max(1, op - ip);
  const duration = Math.min(rawFrameSpan / sourceFps, MAX_DURATION_SECS);
  const fps = Math.min(sourceFps, MAX_FPS);
  const frameCount = Math.max(1, Math.min(Math.round(duration * fps), MAX_FPS * MAX_DURATION_SECS));
  const frameMs = Math.max(1, Math.round(1000 / fps));

  // Lazy import keeps the canvas Lottie build out of the initial bundle.
  const { default: lottie } = await import('lottie-web/build/player/lottie_light_canvas');
  throwIfAborted(signal);

  const { canvas, ctx } = createCanvas(width, height);
  // No `container`: a wrapper makes lottie create and own a canvas sized from layout;
  // drawing straight into `context` keeps our offscreen 512px-bounded canvas.
  const anim = lottie.loadAnimation<'canvas'>({
    renderer: 'canvas',
    animationData,
    loop: false,
    autoplay: false,
    rendererSettings: {
      context: ctx,
      clearCanvas: true,
    },
  } as unknown as AnimationConfigWithData<'canvas'>);

  try {
    const frames: Blob[] = [];
    const maxSourceFrame = Math.max(ip, op - 1);
    const totalSourceFrames = Math.max(0, duration * sourceFps - 1);
    for (let i = 0; i < frameCount; i++) {
      throwIfAborted(signal);
      const sourceFrame =
        frameCount === 1
          ? ip
          : Math.min(maxSourceFrame, ip + (i / (frameCount - 1)) * totalSourceFrames);
      ctx.clearRect(0, 0, width, height);
      anim.goToAndStop(sourceFrame, true);
      frames.push(await canvasToPngBlob(canvas));
    }
    return { frames, frameMs };
  } finally {
    anim.destroy();
  }
}

function formatMediaError(video: HTMLVideoElement, fallback: string): Error {
  const err = video.error;
  if (!err) return new Error(fallback);
  const msg = err.message?.trim();
  return new Error(msg ? `${fallback}: ${msg}` : `${fallback} (MediaError code ${err.code})`);
}

function waitForVideoEvent(
  video: HTMLVideoElement,
  eventName: 'loadeddata' | 'seeked',
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (signal?.aborted) {
      reject(new Error('Sticker conversion was cancelled'));
      return;
    }
    const timer = setTimeout(() => {
      cleanup();
      reject(new Error(`Video sticker ${eventName} timed out`));
    }, timeoutMs);

    const onSuccess = () => {
      cleanup();
      resolve();
    };
    const onError = () => {
      cleanup();
      reject(formatMediaError(video, 'Video sticker decode failed'));
    };
    const onAbort = () => {
      cleanup();
      reject(new Error('Sticker conversion was cancelled'));
    };
    const cleanup = () => {
      clearTimeout(timer);
      video.removeEventListener(eventName, onSuccess);
      video.removeEventListener('error', onError);
      signal?.removeEventListener('abort', onAbort);
    };

    video.addEventListener(eventName, onSuccess, { once: true });
    video.addEventListener('error', onError, { once: true });
    signal?.addEventListener('abort', onAbort, { once: true });
  });
}

function assertDrawableVideoFrame(video: HTMLVideoElement): void {
  const haveCurrentData = typeof HTMLMediaElement !== 'undefined' && typeof HTMLMediaElement.HAVE_CURRENT_DATA === 'number'
    ? HTMLMediaElement.HAVE_CURRENT_DATA
    : 2;
  if (
    video.error != null ||
    video.readyState < haveCurrentData ||
    video.videoWidth <= 0 ||
    video.videoHeight <= 0
  ) {
    throw formatMediaError(video, 'Video sticker produced no drawable frame dimensions');
  }
}

function releaseVideoElement(video: HTMLVideoElement): void {
  try {
    video.pause();
    video.removeAttribute('src');
    video.load();
  } catch {
    // Ignore teardown errors on partially initialized elements.
  }
}

async function renderVideoFrames(
  sticker: StickerDto,
  src: string,
  options?: RenderFramesOptions,
): Promise<RenderedFrames> {
  const signal = options?.signal;
  const platform = options?.platform ?? detectPlatform();
  const loadTimeoutMs = options?.loadTimeoutMs ?? DEFAULT_LOAD_TIMEOUT_MS;
  const seekTimeoutMs = options?.seekTimeoutMs ?? DEFAULT_SEEK_TIMEOUT_MS;
  throwIfAborted(signal);

  const video = document.createElement('video');
  video.muted = true;
  video.playsInline = true;
  video.preload = 'auto';
  video.crossOrigin = 'anonymous';

  try {
    // Attach listeners BEFORE assigning `src` so fast local/cached errors are never missed.
    const loaded = waitForVideoEvent(video, 'loadeddata', loadTimeoutMs, signal);
    video.src = src;
    await loaded;

    assertDrawableVideoFrame(video);

    const { width, height } = fitDimensions(
      video.videoWidth || sticker.width || MAX_EDGE,
      video.videoHeight || sticker.height || MAX_EDGE,
    );
    const { canvas, ctx } = createCanvas(width, height);

    if (!VIDEO_ALPHA_OK[platform]) {
      ctx.clearRect(0, 0, width, height);
      ctx.drawImage(video, 0, 0, width, height);
      return {
        frames: [await canvasToPngBlob(canvas)],
        frameMs: Math.round(1000 / MAX_FPS),
      };
    }

    const rawDuration = video.duration;
    const duration =
      Number.isFinite(rawDuration) && rawDuration > 0
        ? Math.min(rawDuration, MAX_DURATION_SECS)
        : 1;
    const frameMs = Math.round(1000 / MAX_FPS);
    const frameCount = Math.max(1, Math.min(Math.round(duration * MAX_FPS), MAX_FPS * MAX_DURATION_SECS));
    const frames: Blob[] = [];

    for (let i = 0; i < frameCount; i++) {
      throwIfAborted(signal);
      const targetTime = i === 0 ? 0 : Math.min((i * frameMs) / 1000, Math.max(0, duration - 0.001));
      if (i > 0 && Math.abs(video.currentTime - targetTime) > 0.001) {
        const seeked = waitForVideoEvent(video, 'seeked', seekTimeoutMs, signal);
        video.currentTime = targetTime;
        await seeked;
      }
      assertDrawableVideoFrame(video);
      ctx.clearRect(0, 0, width, height);
      ctx.drawImage(video, 0, 0, width, height);
      frames.push(await canvasToPngBlob(canvas));
    }

    return { frames, frameMs };
  } finally {
    releaseVideoElement(video);
  }
}

/**
 * Draws an animated sticker (`lottie` or `video`) into bounded PNG frames
 * (at most 512×512, 30 fps, 3 s) for the engine's `ConvertSticker` command.
 */
export async function renderFrames(
  sticker: StickerDto,
  src: string,
  options?: RenderFramesOptions,
): Promise<RenderedFrames> {
  if (sticker.format === 'lottie') {
    return renderLottieFrames(sticker, src, options);
  }
  if (sticker.format === 'video') {
    return renderVideoFrames(sticker, src, options);
  }
  throw new Error('Static stickers do not need frame conversion');
}
