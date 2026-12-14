import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import TooltipLayer from './TooltipLayer.svelte';

function pointerEvent(
  type: string,
  init: MouseEventInit & { pointerType?: string } = {},
): Event {
  const { pointerType = 'mouse', ...rest } = init;
  const Ctor = typeof PointerEvent === 'function' ? PointerEvent : MouseEvent;
  const ev = new Ctor(type, rest);
  if (!('pointerType' in ev) || (ev as PointerEvent).pointerType !== pointerType) {
    Object.defineProperty(ev, 'pointerType', { value: pointerType, configurable: true });
  }
  return ev;
}

function getTooltip(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[role="tooltip"]');
}

function makeButton(label: string, shortcut?: string): HTMLButtonElement {
  const btn = document.createElement('button');
  btn.setAttribute('data-tooltip', label);
  if (shortcut) btn.setAttribute('data-shortcut', shortcut);
  btn.textContent = 'x';
  document.body.appendChild(btn);
  return btn;
}

describe('TooltipLayer hoverability', () => {
  let component: ReturnType<typeof mount> | undefined;

  beforeEach(() => {
    vi.useFakeTimers();
    document.body.innerHTML = '';
    const target = document.createElement('div');
    document.body.appendChild(target);
    component = mount(TooltipLayer, { target });
    flushSync();
  });

  afterEach(() => {
    if (component) {
      unmount(component);
      component = undefined;
    }
    vi.useRealTimers();
    document.body.innerHTML = '';
  });

  function showByHover(btn: HTMLElement): HTMLElement {
    btn.dispatchEvent(pointerEvent('pointerover', { bubbles: true }));
    vi.advanceTimersByTime(450);
    flushSync();
    const tooltip = getTooltip();
    expect(tooltip).not.toBeNull();
    return tooltip!;
  }

  it('keeps the tooltip visible when crossing the gap onto the tooltip and hovering it', () => {
    const btn = makeButton('Search messages', 'Ctrl+K');
    const tooltip = showByHover(btn);

    // Leave trigger into the 6px gap (relatedTarget is document.body, neither trigger nor tooltip).
    btn.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: document.body }));
    vi.advanceTimersByTime(100);
    flushSync();
    expect(getTooltip()).not.toBeNull();

    // Enter the tooltip before HIDE_DELAY_MS expires.
    tooltip.dispatchEvent(pointerEvent('pointerenter', { bubbles: false, relatedTarget: document.body }));
    vi.advanceTimersByTime(500);
    flushSync();
    expect(getTooltip()).not.toBeNull();
    expect(getTooltip()?.textContent).toContain('Search messages');
  });

  it('does not dismiss when moving directly from trigger onto a child inside the tooltip', () => {
    const btn = makeButton('Search messages', 'Ctrl+K');
    const tooltip = showByHover(btn);
    const textSpan = tooltip.querySelector('.text')!;
    expect(textSpan).not.toBeNull();

    btn.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: textSpan }));
    vi.advanceTimersByTime(500);
    flushSync();
    expect(getTooltip()).not.toBeNull();
  });

  it('dismisses the tooltip after the grace delay when leaving the tooltip', () => {
    const btn = makeButton('Search messages');
    const tooltip = showByHover(btn);

    btn.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: tooltip }));
    tooltip.dispatchEvent(pointerEvent('pointerenter', { bubbles: false, relatedTarget: btn }));

    // Leave tooltip into empty space.
    tooltip.dispatchEvent(pointerEvent('pointerleave', { bubbles: false, relatedTarget: document.body }));
    vi.advanceTimersByTime(100);
    flushSync();
    expect(getTooltip()).not.toBeNull();

    vi.advanceTimersByTime(50);
    flushSync();
    expect(getTooltip()).toBeNull();
  });

  it('keeps the tooltip open when moving from the tooltip back onto the trigger', () => {
    const btn = makeButton('Search messages');
    const tooltip = showByHover(btn);

    // Direct move from tooltip back to trigger.
    tooltip.dispatchEvent(pointerEvent('pointerleave', { bubbles: false, relatedTarget: btn }));
    vi.advanceTimersByTime(300);
    flushSync();
    expect(getTooltip()).not.toBeNull();

    // Move across the gap from tooltip back to trigger within the grace window.
    tooltip.dispatchEvent(pointerEvent('pointerleave', { bubbles: false, relatedTarget: document.body }));
    vi.advanceTimersByTime(80);
    btn.dispatchEvent(pointerEvent('pointerover', { bubbles: true, relatedTarget: document.body }));
    vi.advanceTimersByTime(300);
    flushSync();
    expect(getTooltip()).not.toBeNull();
  });

  it('swaps immediately when moving from one trigger to an adjacent trigger', () => {
    const first = makeButton('First action');
    const second = makeButton('Second action');
    showByHover(first);

    first.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: second }));
    second.dispatchEvent(pointerEvent('pointerover', { bubbles: true, relatedTarget: first }));
    vi.advanceTimersByTime(0);
    flushSync();

    expect(getTooltip()?.textContent).toContain('Second action');
  });

  it('cancels a pending show timer when leaving the trigger before the tooltip appears', () => {
    const btn = makeButton('Search messages');
    btn.dispatchEvent(pointerEvent('pointerover', { bubbles: true }));
    vi.advanceTimersByTime(200);
    btn.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: document.body }));
    vi.advanceTimersByTime(400);
    flushSync();

    expect(getTooltip()).toBeNull();
  });

  it('dismisses immediately on Escape even while hovering the tooltip', async () => {
    const btn = makeButton('Search messages');
    const tooltip = showByHover(btn);

    btn.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: tooltip }));
    tooltip.dispatchEvent(pointerEvent('pointerenter', { bubbles: false, relatedTarget: btn }));

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await Promise.resolve();
    flushSync();

    expect(getTooltip()).toBeNull();
  });

  it('cleans up pending hide timer on unmount without throwing', () => {
    const btn = makeButton('Search messages');
    showByHover(btn);

    // Start the grace hide timer, then unmount before it fires.
    btn.dispatchEvent(pointerEvent('pointerout', { bubbles: true, relatedTarget: document.body }));
    expect(() => {
      unmount(component!);
      component = undefined;
      vi.advanceTimersByTime(300);
      flushSync();
    }).not.toThrow();

    expect(btn.hasAttribute('aria-describedby')).toBe(false);
  });
});
