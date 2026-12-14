import { afterEach, describe, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import EmptyState from './EmptyState.svelte';

const teardown: Array<() => void> = [];

function render(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(EmptyState, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
});

describe('EmptyState', () => {
  it('renders title and description with optional compact mode and role', () => {
    const root = render({
      title: 'No rooms',
      description: 'Start a conversation to see it here.',
      compact: true,
      role: 'status',
    });
    const el = root.querySelector('.alloy-empty-state');
    expect(el?.classList.contains('compact')).toBe(true);
    expect(el?.getAttribute('role')).toBe('status');
    expect(el?.querySelector('.alloy-empty-state-title')?.textContent).toBe('No rooms');
    expect(el?.querySelector('.alloy-empty-state-description')?.textContent).toBe(
      'Start a conversation to see it here.'
    );
  });
});
