import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ProgressBar from './ProgressBar.svelte';

const teardown: Array<() => void> = [];

function render(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(ProgressBar, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
});

describe('ProgressBar', () => {
  it('renders determinate progress with ARIA attributes via Bits UI', () => {
    const root = render({ value: 42, 'aria-label': 'Downloading update' });
    const wrapper = root.querySelector('.alloy-progress');
    const bar = root.querySelector('[role="progressbar"]');

    expect(wrapper?.classList.contains('indeterminate')).toBe(false);
    expect(wrapper?.classList.contains('size-sm')).toBe(true);
    expect(bar?.getAttribute('aria-label')).toBe('Downloading update');
    expect(bar?.getAttribute('aria-valuemin')).toBe('0');
    expect(bar?.getAttribute('aria-valuemax')).toBe('100');
    expect(bar?.getAttribute('aria-valuenow')).toBe('42');
  });

  it('renders indeterminate progress when value is null and omits aria-valuenow', () => {
    const root = render({ value: null, size: 'md', 'aria-label': 'Uploading file' });
    const wrapper = root.querySelector('.alloy-progress');
    const bar = root.querySelector('[role="progressbar"]');

    expect(wrapper?.classList.contains('indeterminate')).toBe(true);
    expect(wrapper?.classList.contains('size-md')).toBe(true);
    expect(bar?.getAttribute('aria-valuenow')).toBeNull();
    expect(bar?.getAttribute('data-state')).toBe('indeterminate');
  });

  it('treats value 0 as determinate rather than indeterminate', () => {
    const root = render({ value: 0, flush: true, size: 'xs', 'aria-label': 'Starting' });
    const wrapper = root.querySelector('.alloy-progress');
    const bar = root.querySelector('[role="progressbar"]');

    expect(wrapper?.classList.contains('indeterminate')).toBe(false);
    expect(wrapper?.classList.contains('flush')).toBe(true);
    expect(wrapper?.classList.contains('size-xs')).toBe(true);
    expect(bar?.getAttribute('aria-valuenow')).toBe('0');
  });
});
