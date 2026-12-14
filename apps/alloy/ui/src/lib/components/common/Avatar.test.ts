import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import Avatar from './Avatar.svelte';

const teardown: Array<() => void> = [];

function render(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(Avatar, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
});

describe('Avatar accessibility', () => {
  it('exposes role="img" and aria-label when standalone and hides initials with aria-hidden', () => {
    const root = render({ userId: 'u-mai', displayName: 'Mai Tran' });
    const avatar = root.querySelector('.alloy-avatar');
    const initials = root.querySelector('.alloy-avatar-initials');

    expect(avatar?.getAttribute('role')).toBe('img');
    expect(avatar?.getAttribute('aria-label')).toBe('Mai Tran');
    expect(avatar?.getAttribute('aria-hidden')).toBeNull();
    expect(initials?.getAttribute('aria-hidden')).toBe('true');
    expect(initials?.getAttribute('data-initials')).toBe('MT');
  });

  it('omits role="img" and aria-label and hides the wrapper when decorative is true', () => {
    const root = render({ userId: 'u-mai', displayName: 'Mai Tran', decorative: true });
    const avatar = root.querySelector('.alloy-avatar');
    const initials = root.querySelector('.alloy-avatar-initials');

    expect(avatar?.getAttribute('role')).toBeNull();
    expect(avatar?.getAttribute('aria-label')).toBeNull();
    expect(avatar?.getAttribute('aria-hidden')).toBe('true');
    expect(initials?.getAttribute('aria-hidden')).toBe('true');
    expect(initials?.getAttribute('data-initials')).toBe('MT');
  });
});
