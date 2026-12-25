import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import { X } from '$lib/icons';
import IconButton from './IconButton.svelte';
import Button from './Button.svelte';

afterEach(() => {
  document.body.replaceChildren();
});

describe('IconButton', () => {
  it('renders defaults (md, rounded, ghost) with accessible name and click handler', () => {
    const onclick = vi.fn();
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(IconButton, {
      target,
      props: { icon: X, ariaLabel: 'Close dialog', tooltip: 'Close', onclick },
    });
    flushSync();

    const btn = target.querySelector('button');
    expect(btn).not.toBeNull();
    expect(btn!.getAttribute('type')).toBe('button');
    expect(btn!.getAttribute('aria-label')).toBe('Close dialog');
    expect(btn!.getAttribute('data-tooltip')).toBe('Close');
    expect(btn!.classList.contains('alloy-icon-button')).toBe(true);
    expect(btn!.classList.contains('size-md')).toBe(true);
    expect(btn!.classList.contains('shape-rounded')).toBe(true);
    expect(btn!.classList.contains('variant-ghost')).toBe(true);

    btn!.click();
    expect(onclick).toHaveBeenCalledTimes(1);

    unmount(component);
  });

  it('applies size, shape, variant, disabled, and custom class props', () => {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(IconButton, {
      target,
      props: {
        icon: X,
        ariaLabel: 'Delete',
        size: 'lg',
        shape: 'circle',
        variant: 'danger',
        disabled: true,
        class: 'extra',
      },
    });
    flushSync();

    const btn = target.querySelector('button');
    expect(btn).not.toBeNull();
    expect(btn!.disabled).toBe(true);
    expect(btn!.classList.contains('size-lg')).toBe(true);
    expect(btn!.classList.contains('shape-circle')).toBe(true);
    expect(btn!.classList.contains('variant-danger')).toBe(true);
    expect(btn!.classList.contains('extra')).toBe(true);

    unmount(component);
  });

  it('exposes aria-pressed when pressed prop is set', () => {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(IconButton, {
      target,
      props: { icon: X, ariaLabel: 'Toggle info', pressed: true },
    });
    flushSync();

    const btn = target.querySelector('button');
    expect(btn?.getAttribute('aria-pressed')).toBe('true');

    unmount(component);
  });
});

describe('Button link variant', () => {
  it('renders variant="link" with alloy-button and variant-link classes', () => {
    const onclick = vi.fn();
    const target = document.createElement('div');
    document.body.appendChild(target);
    const children = createRawSnippet(() => ({
      render: () => '<span>Open settings</span>',
    }));
    const component = mount(Button, {
      target,
      props: { variant: 'link', onclick, children },
    });
    flushSync();

    const btn = target.querySelector('button');
    expect(btn).not.toBeNull();
    expect(btn!.classList.contains('alloy-button')).toBe(true);
    expect(btn!.classList.contains('variant-link')).toBe(true);
    expect(btn!.textContent?.trim()).toBe('Open settings');

    btn!.click();
    expect(onclick).toHaveBeenCalledTimes(1);

    unmount(component);
  });
});
