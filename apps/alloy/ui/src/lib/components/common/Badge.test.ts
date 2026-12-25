import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import Badge from './Badge.svelte';

const teardown: Array<() => void> = [];

function render(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(Badge, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
});

describe('Badge', () => {
  it('renders formatted count without inline style attributes', () => {
    const root = render({ count: 5 });
    const badge = root.querySelector('.alloy-badge');

    expect(badge?.textContent?.trim()).toBe('5');
    expect(badge?.getAttribute('data-variant')).toBe('default');
    expect(badge?.getAttribute('style')).toBeNull();
  });

  it('caps counts above max and forwards aria-hidden', () => {
    const root = render({ count: 142, max: 99, variant: 'muted', 'aria-hidden': 'true' });
    const badge = root.querySelector('.alloy-badge');

    expect(badge?.textContent?.trim()).toBe('99+');
    expect(badge?.getAttribute('data-variant')).toBe('muted');
    expect(badge?.getAttribute('aria-hidden')).toBe('true');
  });

  it('supports the solid copper rail variant', () => {
    const root = render({ count: 12, variant: 'solid' });
    const badge = root.querySelector('.alloy-badge');

    expect(badge?.textContent?.trim()).toBe('12');
    expect(badge?.getAttribute('data-variant')).toBe('solid');
  });

  it('does not render when count is zero or undefined', () => {
    expect(render({ count: 0 }).querySelector('.alloy-badge')).toBeNull();
    expect(render({ count: undefined }).querySelector('.alloy-badge')).toBeNull();
  });
});
