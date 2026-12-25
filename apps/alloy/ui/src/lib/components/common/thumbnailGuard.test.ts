import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import {
  checkThumbnailBounds,
  clearAvatarMediaIds,
  resetThumbnailGuardForTests,
  THUMBNAIL_MAX_EDGE,
} from './thumbnailGuard.js';
import Avatar from './Avatar.svelte';
import RoomAvatar from '../shell/RoomAvatar.svelte';
import MediaView from '../timeline/MediaView.svelte';
import {
  resetAvatarCache,
  setAvatarFetcher,
} from '../../stores/avatars.svelte.js';

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('$lib/ipc', () => ({ client: { invoke } }));
vi.mock('$lib/ipc/index.js', () => ({ client: { invoke } }));

const teardown: Array<() => void> = [];

function stubNaturalSize(img: HTMLImageElement, width: number, height: number): void {
  Object.defineProperty(img, 'naturalWidth', { configurable: true, value: width });
  Object.defineProperty(img, 'naturalHeight', { configurable: true, value: height });
}

beforeEach(() => {
  resetThumbnailGuardForTests();
  clearAvatarMediaIds();
  resetAvatarCache();
  document.head.querySelector('style[data-alloy-dev-thumb-guard]')?.remove();
});

afterEach(async () => {
  for (const destroy of teardown.splice(0)) await destroy();
  document.body.replaceChildren();
  setAvatarFetcher(null);
  resetAvatarCache();
  resetThumbnailGuardForTests();
  clearAvatarMediaIds();
  vi.restoreAllMocks();
  invoke.mockReset();
});

describe('dev-only oversized thumbnail guard', () => {
  it('warns once per media id, sets data-oversized and injects the dev outline when above the bound', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const img1 = document.createElement('img');
    stubNaturalSize(img1, 3_024, 4_032);

    expect(checkThumbnailBounds(img1, 'media-big')).toBe(true);
    expect(img1.getAttribute('data-oversized')).toBe('3024x4032');
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0]).toContain('media-big');
    expect(warn.mock.calls[0][0]).toContain('3024x4032');
    expect(warn.mock.calls[0][0]).toContain(String(THUMBNAIL_MAX_EDGE));

    const style = document.head.querySelector('style[data-alloy-dev-thumb-guard]');
    expect(style?.textContent).toContain('img[data-oversized]');
    expect(style?.textContent).toContain('--alloy-color-status-error');

    // A second oversized element for the same media id gets the outline without repeating the warning.
    const img2 = document.createElement('img');
    stubNaturalSize(img2, 3_024, 4_032);
    expect(checkThumbnailBounds(img2, 'media-big')).toBe(true);
    expect(img2.hasAttribute('data-oversized')).toBe(true);
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it('neither warns nor marks images within the bound, and clears data-oversized on reuse', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const img = document.createElement('img');

    stubNaturalSize(img, THUMBNAIL_MAX_EDGE, 600);
    expect(checkThumbnailBounds(img, 'media-ok')).toBe(false);
    expect(img.hasAttribute('data-oversized')).toBe(false);
    expect(warn).not.toHaveBeenCalled();

    stubNaturalSize(img, THUMBNAIL_MAX_EDGE + 1, 600);
    expect(checkThumbnailBounds(img, 'media-over')).toBe(true);
    expect(img.hasAttribute('data-oversized')).toBe(true);
    expect(warn).toHaveBeenCalledTimes(1);

    stubNaturalSize(img, 640, 480);
    expect(checkThumbnailBounds(img, 'media-over')).toBe(false);
    expect(img.hasAttribute('data-oversized')).toBe(false);
  });

  it('guards MediaView image thumbnails on load', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    invoke.mockResolvedValue({ type: 'Media', payload: { path: 'data:image/svg+xml;charset=utf-8,%3Csvg/%3E' } });

    const target = document.createElement('div');
    document.body.appendChild(target);
    const instance = mount(MediaView, {
      target,
      props: {
        source: { media_id: 'tile-oversized' },
        mimeType: 'image/svg+xml',
        body: 'Large photo',
        mediaKind: 'image',
        sizeBytes: 1_024,
        width: 3_024,
        height: 4_032,
      },
    });
    teardown.push(() => unmount(instance));
    flushSync();

    const img = await vi.waitFor(() => {
      const el = target.querySelector('img');
      expect(el).not.toBeNull();
      return el!;
    });

    stubNaturalSize(img, 3_024, 4_032);
    img.dispatchEvent(new Event('load'));
    expect(img.hasAttribute('data-oversized')).toBe(true);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0]).toContain('tile-oversized');

    // Bounded tile does not warn or set data-oversized.
    warn.mockClear();
    const okTarget = document.createElement('div');
    document.body.appendChild(okTarget);
    const okInstance = mount(MediaView, {
      target: okTarget,
      props: {
        source: { media_id: 'tile-bounded' },
        mimeType: 'image/svg+xml',
        body: 'Bounded photo',
        mediaKind: 'image',
        sizeBytes: 512,
        width: 640,
        height: 480,
      },
    });
    teardown.push(() => unmount(okInstance));
    flushSync();

    const okImg = await vi.waitFor(() => {
      const el = okTarget.querySelector('img');
      expect(el).not.toBeNull();
      return el!;
    });
    stubNaturalSize(okImg, 640, 480);
    okImg.dispatchEvent(new Event('load'));
    expect(okImg.hasAttribute('data-oversized')).toBe(false);
    expect(warn).not.toHaveBeenCalled();
  });

  it('guards Avatar and RoomAvatar thumbnails on load', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    setAvatarFetcher(async (source) => `asset://${source.media_id}`);

    const roomTarget = document.createElement('div');
    document.body.appendChild(roomTarget);
    const roomAvatar = mount(RoomAvatar, {
      target: roomTarget,
      props: {
        roomId: 'room-1',
        displayName: 'Minh Tran',
        source: { media_id: 'avatar-oversized' },
        size: 36,
      },
    });
    teardown.push(() => unmount(roomAvatar));
    flushSync();

    const img = await vi.waitFor(() => {
      const el = roomTarget.querySelector<HTMLImageElement>('img.alloy-avatar-image');
      expect(el).not.toBeNull();
      return el!;
    });
    stubNaturalSize(img, 1_024, 1_024);
    img.dispatchEvent(new Event('load'));
    expect(img.hasAttribute('data-oversized')).toBe(true);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0]).toContain('avatar-oversized');
    expect(warn.mock.calls[0][0]).toContain('1024x1024');

    // Bounded avatar triggers neither warning nor attribute.
    warn.mockClear();
    const okTarget = document.createElement('div');
    document.body.appendChild(okTarget);
    const okAvatar = mount(Avatar, {
      target: okTarget,
      props: {
        userId: 'u-ok',
        displayName: 'Ok User',
        src: 'asset://avatar-ok',
        mediaId: 'avatar-ok',
      },
    });
    teardown.push(() => unmount(okAvatar));
    flushSync();

    const okImg = okTarget.querySelector<HTMLImageElement>('img.alloy-avatar-image')!;
    stubNaturalSize(okImg, 128, 128);
    okImg.dispatchEvent(new Event('load'));
    expect(okImg.hasAttribute('data-oversized')).toBe(false);
    expect(warn).not.toHaveBeenCalled();
  });
});
