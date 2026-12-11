import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import MediaLightbox from './MediaLightbox.svelte';

afterEach(() => {
  document.body.replaceChildren();
});

describe('MediaLightbox', () => {
  it('renders on <body>, outside the timeline row that opened it', () => {
    // The timeline's virtual list gives every row `contain: layout`, which makes the row the
    // containing block for `position: fixed`. Left inside the row, the viewer took the row's size
    // and cropped the picture instead of covering the window.
    const row = document.createElement('div');
    document.body.appendChild(row);
    const component = mount(MediaLightbox, {
      target: row,
      props: { src: 'data:image/gif;base64,R0lGODlhAQABAAAAACw=', alt: 'Coast at dusk', onclose: vi.fn() },
    });
    flushSync();

    const lightbox = document.querySelector<HTMLElement>('.lightbox');
    expect(lightbox).not.toBeNull();
    expect(lightbox!.parentElement).toBe(document.body);
    expect(row.contains(lightbox)).toBe(false);

    unmount(component);
    expect(document.querySelector('.lightbox')).toBeNull();
  });
});
