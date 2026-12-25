import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import Button from './Button.svelte';

const teardown: Array<() => void> = [];

function textSnippet(text: string) {
  return createRawSnippet(() => ({
    render: () => `<span>${text}</span>`,
  }));
}

function render(props: Record<string, unknown>): HTMLButtonElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(Button, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  const btn = target.querySelector('button');
  if (!btn) throw new Error('Button did not render a <button> element');
  return btn;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
});

describe('Button native attribute forwarding', () => {
  it('forwards aria-current, aria-pressed, tabindex, data-*, onkeydown and oncontextmenu', () => {
    const onkeydown = vi.fn();
    const oncontextmenu = vi.fn();
    const btn = render({
      variant: 'ghost',
      'aria-current': 'page',
      'aria-pressed': true,
      tabindex: -1,
      'data-nav-id': 'all-chats',
      onkeydown,
      oncontextmenu,
      children: textSnippet('All chats'),
    });

    expect(btn.getAttribute('aria-current')).toBe('page');
    expect(btn.getAttribute('aria-pressed')).toBe('true');
    expect(btn.getAttribute('tabindex')).toBe('-1');
    expect(btn.getAttribute('data-nav-id')).toBe('all-chats');

    btn.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
    expect(onkeydown).toHaveBeenCalledTimes(1);

    btn.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    expect(oncontextmenu).toHaveBeenCalledTimes(1);
  });

  it('keeps a loading button disabled and aria-busy, and preserves type and class list', () => {
    const onclick = vi.fn();
    const btn = render({
      variant: 'primary',
      size: 'sm',
      loading: true,
      disabled: false,
      'aria-busy': false,
      class: 'custom-hook',
      onclick,
      children: textSnippet('Saving'),
    });

    expect(btn.disabled).toBe(true);
    expect(btn.getAttribute('aria-busy')).toBe('true');
    expect(btn.getAttribute('type')).toBe('button');
    expect(btn.classList.contains('alloy-button')).toBe(true);
    expect(btn.classList.contains('variant-primary')).toBe(true);
    expect(btn.classList.contains('size-sm')).toBe(true);
    expect(btn.classList.contains('custom-hook')).toBe(true);

    btn.click();
    expect(onclick).not.toHaveBeenCalled();
  });

  it('keeps existing ariaLabel, tooltip, shortcut and onclick props working', () => {
    const onclick = vi.fn();
    const btn = render({
      ariaLabel: 'Open search',
      tooltip: 'Search messages',
      shortcut: '⌘K',
      onclick,
      children: textSnippet('Search'),
    });

    expect(btn.getAttribute('aria-label')).toBe('Open search');
    expect(btn.getAttribute('data-tooltip')).toBe('Search messages');
    expect(btn.getAttribute('data-shortcut')).toBe('⌘K');

    btn.click();
    expect(onclick).toHaveBeenCalledTimes(1);
  });
});
