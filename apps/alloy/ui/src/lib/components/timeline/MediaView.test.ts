import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import MediaView from './MediaView.svelte';
import { t } from '$lib/i18n';

/**
 * The document row is the message surface and its only control is the leading save circle, so the
 * contract that matters is what a reader and a saved file actually get: the whole name (extension
 * included), the size and type, a button named after the file, and exactly one save per click.
 * Layout rules are left to the render, not asserted here.
 */

const LONG_NAME = 'quarterly-store-schema-migration-notes-for-customers-2026-12.pdf';
const SIZE = 2_517_000; // 2.4 MB

afterEach(() => {
  document.body.replaceChildren();
});

function render(props: { body?: string; ondownload?: (() => void) | null } = {}) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const ondownload = vi.fn();
  const component = mount(MediaView, {
    target,
    props: {
      source: { media_id: 'media-1' },
      mimeType: 'application/pdf',
      body: LONG_NAME,
      mediaKind: 'file',
      sizeBytes: SIZE,
      ondownload,
      ...props,
    },
  });
  flushSync();
  return { target, component, ondownload };
}

describe('MediaView document row', () => {
  it('keeps the extension of a long name and shows its type and size', () => {
    const { target, component } = render();

    expect(target.querySelector('.file-base')?.textContent).toBe(LONG_NAME.slice(0, -'.pdf'.length));
    expect(target.querySelector('.file-ext')?.textContent).toBe('.pdf');
    expect(target.querySelector('.file-kind')?.textContent).toBe('PDF');
    expect(target.querySelector('.file-meta')?.textContent).toContain('2.4 MB');

    unmount(component);
  });

  it('offers one save button named after the whole file', () => {
    const { target, component } = render();

    const buttons = target.querySelectorAll('button');
    expect(buttons).toHaveLength(1);
    expect(buttons[0].getAttribute('aria-label')).toBe(t('media-download', { name: LONG_NAME }));
    expect(buttons[0].getAttribute('title')).toBe(t('media-view-download'));

    unmount(component);
  });

  it('saves once per click and never from the row itself', () => {
    // One click, one save: no row-wide handler, so selecting the name cannot download the file.
    const { target, component, ondownload } = render();

    target.querySelector<HTMLElement>('.file')?.click();
    expect(ondownload).not.toHaveBeenCalled();

    target.querySelector<HTMLElement>('.file-download')?.click();
    expect(ondownload).toHaveBeenCalledTimes(1);

    unmount(component);
  });

  it('falls back to the localized Attachment name and drops the control when the row cannot save', () => {
    const { target, component } = render({ body: '', ondownload: null });

    expect(target.querySelector('.file-name')?.textContent?.trim()).toBe(t('media-view-attachment'));
    expect(target.querySelector('.file-kind')).toBeNull();
    expect(target.querySelector('.file-meta')?.textContent).toContain('2.4 MB');
    expect(target.querySelector('button')).toBeNull();

    unmount(component);
  });
});
