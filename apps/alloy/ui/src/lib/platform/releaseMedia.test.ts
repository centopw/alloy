import { gzipSync } from 'node:zlib';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { releaseMedia } from './releaseMedia';
import MediaView from '$lib/components/timeline/MediaView.svelte';
import { themeStore } from '$lib/theme/theme.svelte';

const { invoke, loadAnimation } = vi.hoisted(() => ({ invoke: vi.fn(), loadAnimation: vi.fn() }));
vi.mock('$lib/ipc', () => ({ client: { invoke } }));
vi.mock('lottie-web/build/player/lottie_light', () => ({ default: { loadAnimation } }));

const player = { addEventListener: vi.fn(), play: vi.fn(), pause: vi.fn(), destroy: vi.fn() };
const data = { v: '5.5.2', layers: [], w: 512, h: 512, fr: 30, ip: 0, op: 30 };
let component: Record<string, any> | undefined;

function media(path: string) {
  return { type: 'Media', payload: { path } };
}

function spyMediaElement(el: HTMLMediaElement) {
  return {
    pause: vi.spyOn(el, 'pause').mockImplementation(() => {}),
    load: vi.spyOn(el, 'load').mockImplementation(() => {}),
  };
}

function renderSticker() {
  component = mount(MediaView, {
    target: document.body,
    props: {
      source: { media_id: '1' },
      mediaKind: 'sticker',
      mimeType: 'video/webm',
      body: 'wave',
      sizeBytes: 100,
    },
  });
  flushSync();
}

async function currentVideo(): Promise<HTMLVideoElement> {
  return vi.waitFor(() => {
    const video = document.querySelector('video');
    expect(video).toBeTruthy();
    return video!;
  });
}

beforeEach(() => {
  invoke.mockImplementation(({ params }) =>
    media(params.kind === 'thumbnail' ? 'preview.webp' : 'sticker.webm'),
  );
  vi.stubGlobal('fetch', vi.fn(async () => new Response(new Uint8Array(gzipSync(JSON.stringify(data))))));
  vi.stubGlobal(
    'IntersectionObserver',
    class {
      observe() {}
      disconnect() {}
    },
  );
  loadAnimation.mockReturnValue(player);
});

afterEach(async () => {
  if (component) await unmount(component);
  component = undefined;
  themeStore.preferences.prefersReducedMotion = false;
  document.body.innerHTML = '';
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

describe('releaseMedia', () => {
  it('pauses, removes src and reloads the element on destroy', () => {
    const video = document.createElement('video');
    video.setAttribute('src', 'blob:sticker');
    const pause = vi.spyOn(video, 'pause').mockImplementation(() => {});
    const load = vi.spyOn(video, 'load').mockImplementation(() => {});

    const action = releaseMedia(video);
    action.destroy();

    expect(pause).toHaveBeenCalledOnce();
    expect(video.hasAttribute('src')).toBe(false);
    expect(load).toHaveBeenCalledOnce();
    expect(pause.mock.invocationCallOrder[0]).toBeLessThan(load.mock.invocationCallOrder[0]);
  });

  it('releases an audio element too', () => {
    const audio = document.createElement('audio');
    audio.setAttribute('src', 'blob:voice');
    const pause = vi.spyOn(audio, 'pause').mockImplementation(() => {});
    const load = vi.spyOn(audio, 'load').mockImplementation(() => {});

    releaseMedia(audio).destroy();

    expect(pause).toHaveBeenCalledOnce();
    expect(audio.hasAttribute('src')).toBe(false);
    expect(load).toHaveBeenCalledOnce();
  });
});

describe('MediaView media release (real component)', () => {
  it('releases a player destroyed before its media finished loading', async () => {
    renderSticker();
    const video = await currentVideo();
    expect(video.readyState).toBe(0);
    expect(video.hasAttribute('src')).toBe(true);
    const { pause, load } = spyMediaElement(video);

    await unmount(component!);
    component = undefined;

    expect(pause).toHaveBeenCalledOnce();
    expect(video.hasAttribute('src')).toBe(false);
    expect(load).toHaveBeenCalledOnce();
  });

  it('releases a player destroyed after an error event', async () => {
    renderSticker();
    const video = await currentVideo();
    const { pause, load } = spyMediaElement(video);

    video.dispatchEvent(new Event('error'));
    flushSync();

    expect(document.querySelector('video')).toBeNull();
    expect(pause).toHaveBeenCalledOnce();
    expect(video.hasAttribute('src')).toBe(false);
    expect(load).toHaveBeenCalledOnce();
  });

  it('releases every old player across 100 {#key} toggles of reduced motion', async () => {
    renderSticker();
    await currentVideo();

    for (let i = 0; i < 100; i++) {
      const video = document.querySelector('video') as HTMLVideoElement;
      expect(video).toBeTruthy();
      const { pause, load } = spyMediaElement(video);

      themeStore.preferences.prefersReducedMotion = i % 2 === 0;
      flushSync();

      expect(pause, `toggle ${i} destroyed player must pause`).toHaveBeenCalledOnce();
      expect(video.hasAttribute('src'), `toggle ${i} destroyed player must clear src`).toBe(false);
      expect(load, `toggle ${i} destroyed player must load`).toHaveBeenCalledOnce();
      expect(document.querySelector('video')).not.toBe(video);
    }

    const finalVideo = document.querySelector('video') as HTMLVideoElement;
    expect(finalVideo).toBeTruthy();
    const { pause, load } = spyMediaElement(finalVideo);
    await unmount(component!);
    component = undefined;
    expect(pause).toHaveBeenCalledOnce();
    expect(finalVideo.hasAttribute('src')).toBe(false);
    expect(load).toHaveBeenCalledOnce();
  });
});
