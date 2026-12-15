import { gzipSync } from 'node:zlib';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { themeStore } from '$lib/theme/theme.svelte';
import { t } from '$lib/i18n';
import MediaView from './MediaView.svelte';

const { invoke, loadAnimation } = vi.hoisted(() => ({ invoke: vi.fn(), loadAnimation: vi.fn() }));
vi.mock('$lib/ipc', () => ({ client: { invoke } }));
vi.mock('lottie-web/build/player/lottie_light', () => ({ default: { loadAnimation } }));

const player = { addEventListener: vi.fn(), play: vi.fn(), pause: vi.fn(), destroy: vi.fn() };
const data = { v: '5.5.2', layers: [], w: 512, h: 512, fr: 30, ip: 0, op: 30 };
const tgs = 'application/x-tgsticker';
let intersect: (entries: { isIntersecting: boolean }[]) => void;
let component: ReturnType<typeof mount> | undefined;

function render(mimeType: string, body = 'wave') {
  component = mount(MediaView, {
    target: document.body,
    props: { source: { media_id: '1' }, mediaKind: 'sticker', mimeType, body, sizeBytes: 100 },
  });
  flushSync();
}

function media(path: string) {
  return { type: 'Media', payload: { path } };
}

beforeEach(() => {
  invoke.mockImplementation(({ params }) => media(params.kind === 'thumbnail' ? 'preview.webp' : 'full.bin'));
  vi.stubGlobal('fetch', vi.fn(async () => new Response(new Uint8Array(gzipSync(JSON.stringify(data))))));
  vi.stubGlobal('IntersectionObserver', class {
    constructor(callback: typeof intersect) { intersect = callback; }
    observe() {}
    disconnect() {}
  });
  loadAnimation.mockReturnValue(player);
});

afterEach(async () => {
  if (component) await unmount(component);
  themeStore.preferences.prefersReducedMotion = false;
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

it('loops a muted inline WebM file and falls back to the preview on decode error', async () => {
  render('video/webm');
  const video = await vi.waitFor(() => {
    expect(document.querySelector('video')).toMatchObject({
      autoplay: true, muted: true, loop: true, playsInline: true, controls: false,
    });
    return document.querySelector('video')!;
  });
  expect(video.getAttribute('src')).toBe('full.bin');
  video.dispatchEvent(new Event('loadeddata'));
  flushSync();
  expect(document.querySelector('img')).toBeNull();
  video.dispatchEvent(new Event('error'));
  flushSync();
  expect(document.querySelector('img')?.getAttribute('src')).toBe('preview.webp');
  expect(document.querySelector('.retry')).toBeNull();
});

it('keeps WebM paused under reduced motion', async () => {
  themeStore.preferences.prefersReducedMotion = true;
  render('video/webm');
  await vi.waitFor(() => expect(document.querySelector('video')?.autoplay).toBe(false));
});

it('gunzips TGS, keeps the preview until SVG is ready and plays only in view', async () => {
  render(tgs);
  await vi.waitFor(() => expect(loadAnimation).toHaveBeenCalledWith(expect.objectContaining({
    animationData: data, renderer: 'svg', loop: true, autoplay: true,
  })));
  expect(fetch).toHaveBeenCalledWith('full.bin', expect.anything());
  expect(document.querySelector('img')?.getAttribute('src')).toBe('preview.webp');
  player.addEventListener.mock.calls.find(([event]) => event === 'DOMLoaded')![1]();
  flushSync();
  expect(document.querySelector('img')).toBeNull();
  expect(player.pause).toHaveBeenCalled();
  intersect([{ isIntersecting: true }]);
  flushSync();
  expect(player.play).toHaveBeenCalled();
  themeStore.preferences.prefersReducedMotion = true;
  flushSync();
  expect(player.pause).toHaveBeenCalledTimes(2);
  await unmount(component!);
  component = undefined;
  expect(player.destroy).toHaveBeenCalledOnce();
});

it('keeps the thumbnail when the TGS player fails', async () => {
  loadAnimation.mockImplementation(() => { throw new Error('invalid data'); });
  render(tgs);
  await vi.waitFor(() => expect(loadAnimation).toHaveBeenCalled());
  expect(document.querySelector('img')?.getAttribute('src')).toBe('preview.webp');
  expect(document.querySelector('.retry')).toBeNull();
});

it.each(['full.tgs', 'full.bin'])('never uses a thumbnail fallback to %s as an image', async (path) => {
  invoke.mockReturnValue(media(path));
  vi.stubGlobal('fetch', vi.fn(async () => new Response('bad gzip')));
  render(tgs, '');
  await vi.waitFor(() => expect(fetch).toHaveBeenCalled());
  expect(document.querySelector('img, .retry')).toBeNull();
  expect(document.body.textContent).toContain(t('timeline-preview-sticker'));
});

it('uses alt text without Retry on image decode failure', async () => {
  render('image/webp');
  await vi.waitFor(() => expect(document.querySelector('img')).toBeTruthy());
  document.querySelector('img')!.dispatchEvent(new Event('error'));
  flushSync();
  expect(document.body.textContent).toContain('wave');
  expect(document.querySelector('img, .retry')).toBeNull();
});

it('retries a rejected GetMedia request', async () => {
  invoke.mockRejectedValueOnce(new Error('offline'));
  render('image/webp');
  await vi.waitFor(() => expect(document.body.textContent).toContain(t('media-view-sticker-error')));
  document.querySelector<HTMLButtonElement>('.retry')!.click();
  await vi.waitFor(() => expect(document.querySelector('img')).toBeTruthy());
  expect(invoke).toHaveBeenCalledTimes(2);
});
