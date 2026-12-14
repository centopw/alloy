import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import Banner from './Banner.svelte';

const teardown: Array<() => void> = [];

function render(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(Banner, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

function textSnippet(text: string) {
  return createRawSnippet(() => ({
    render: () => `<span>${text}</span>`,
  }));
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
});

describe('Banner', () => {
  it('uses role="alert" for error tone and role="status" for non-error tones by default', () => {
    const errRoot = render({ tone: 'error', children: textSnippet('Connection failed') });
    const errBanner = errRoot.querySelector('.alloy-banner');
    expect(errBanner?.getAttribute('role')).toBe('alert');
    expect(errBanner?.getAttribute('data-tone')).toBe('error');
    expect(errBanner?.textContent).toContain('Connection failed');

    const infoRoot = render({ tone: 'info', title: 'Heads up', children: textSnippet('Sync paused') });
    const infoBanner = infoRoot.querySelector('.alloy-banner');
    expect(infoBanner?.getAttribute('role')).toBe('status');
    expect(infoBanner?.getAttribute('data-tone')).toBe('info');
    expect(infoBanner?.querySelector('.alloy-banner-title')?.textContent).toBe('Heads up');
  });

  it('invokes ondismiss when dismissible button is clicked', () => {
    const ondismiss = vi.fn();
    const root = render({
      tone: 'warning',
      dismissible: true,
      dismissLabel: 'Dismiss notice',
      ondismiss,
      children: textSnippet('Backup recommended'),
    });
    const button = root.querySelector<HTMLButtonElement>('.alloy-banner-dismiss');
    expect(button?.getAttribute('aria-label')).toBe('Dismiss notice');
    button?.click();
    expect(ondismiss).toHaveBeenCalledTimes(1);
  });
});
