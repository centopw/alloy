import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import BottomSheet from './BottomSheet.svelte';
import ConfirmDialog from './ConfirmDialog.svelte';
import ProfileCardHost from '../shell/ProfileCardHost.svelte';
import EmojiPickerHost from './EmojiPickerHost.svelte';
import { profileCard } from '$lib/stores/profileCard.svelte';
import { emojiPicker } from '$lib/stores/emojiPicker.svelte';

const originalWidth = window.innerWidth;

function setViewportWidth(width: number) {
  Object.defineProperty(window, 'innerWidth', { configurable: true, value: width });
  window.dispatchEvent(new Event('resize'));
  flushSync();
}

function makePointerEvent(
  type: string,
  clientY: number,
  timeStamp: number
): PointerEvent {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientY }) as PointerEvent;
  Object.defineProperty(event, 'pointerId', { value: 1 });
  Object.defineProperty(event, 'timeStamp', { value: timeStamp });
  return event;
}

const bodySnippet = createRawSnippet(() => ({
  render: () => '<div class="test-sheet-content"><button type="button">Action</button></div>',
}));

function mountSheet(props: Partial<Parameters<typeof BottomSheet>[1]> = {}) {
  const pane = document.createElement('div');
  pane.style.overflow = 'hidden';
  document.body.appendChild(pane);
  const onclose = vi.fn();
  const onexpandchange = vi.fn();
  const component = mount(BottomSheet, {
    target: pane,
    props: {
      open: true,
      onclose,
      onexpandchange,
      ariaLabel: 'Test sheet',
      children: bodySnippet,
      ...props,
    },
  });
  flushSync();
  return { pane, component, onclose, onexpandchange };
}

afterEach(() => {
  profileCard.close();
  emojiPicker.close();
  setViewportWidth(originalWidth);
  document.body.replaceChildren();
});

describe('BottomSheet', () => {
  it('portals to document.body out of an overflow:hidden container', () => {
    const { pane, component } = mountSheet();

    const dialog = document.querySelector('[role="dialog"]');
    expect(dialog).toBeTruthy();
    expect(pane.querySelector('[role="dialog"]')).toBeNull();
    expect(dialog!.closest('.backdrop')?.parentElement).toBe(document.body);

    unmount(component);
  });

  it('dismisses when dragged down past the 80px threshold and snaps back below it', () => {
    const { component, onclose } = mountSheet();
    const grab = document.querySelector<HTMLElement>('[data-sheet-grab]')!;
    const sheet = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(grab).toBeTruthy();

    // Drag 40px slowly -> should snap back without closing.
    grab.dispatchEvent(makePointerEvent('pointerdown', 100, 100));
    grab.dispatchEvent(makePointerEvent('pointermove', 140, 300));
    flushSync();
    expect(sheet.style.transform).toBe('translateY(40px)');

    grab.dispatchEvent(makePointerEvent('pointerup', 140, 320));
    flushSync();
    expect(onclose).not.toHaveBeenCalled();
    expect(sheet.style.transform).toBe('');

    // Drag 85px -> should dismiss.
    grab.dispatchEvent(makePointerEvent('pointerdown', 100, 400));
    grab.dispatchEvent(makePointerEvent('pointermove', 185, 500));
    grab.dispatchEvent(makePointerEvent('pointerup', 185, 520));
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(1);

    unmount(component);
  });

  it('dismisses on a fast downward flick even below 80px', () => {
    const { component, onclose } = mountSheet();
    const grab = document.querySelector<HTMLElement>('[data-sheet-grab]')!;

    // 30px over 20ms => 1.5 px/ms >= 0.5 px/ms velocity threshold.
    grab.dispatchEvent(makePointerEvent('pointerdown', 100, 100));
    grab.dispatchEvent(makePointerEvent('pointermove', 130, 120));
    grab.dispatchEvent(makePointerEvent('pointerup', 130, 125));
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(1);

    unmount(component);
  });

  it('expands to full height when dragged upward in expandable mode', () => {
    const { component, onexpandchange } = mountSheet({
      expandable: true,
      expanded: false,
      height: '65dvh',
    });
    const grab = document.querySelector<HTMLElement>('[data-sheet-grab]')!;
    const sheet = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(sheet.classList.contains('expanded')).toBe(false);

    grab.dispatchEvent(makePointerEvent('pointerdown', 200, 100));
    grab.dispatchEvent(makePointerEvent('pointermove', 140, 180));
    grab.dispatchEvent(makePointerEvent('pointerup', 140, 200));
    flushSync();

    expect(onexpandchange).toHaveBeenCalledWith(true);
    expect(sheet.classList.contains('expanded')).toBe(true);

    unmount(component);
  });

  it('dismisses on Escape, backdrop click, and Android backstack popstate', () => {
    setViewportWidth(390);
    const { component, onclose } = mountSheet();

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(1);

    const backdrop = document.querySelector<HTMLElement>('.backdrop')!;
    backdrop.click();
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(2);

    window.dispatchEvent(new PopStateEvent('popstate'));
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(3);

    unmount(component);
  });
});

describe('Mobile BottomSheet consumers', () => {
  it('renders Modal inside BottomSheet on mobile with drag-to-dismiss', () => {
    setViewportWidth(390);
    const pane = document.createElement('div');
    pane.style.overflow = 'hidden';
    document.body.appendChild(pane);
    const onclose = vi.fn();

    const component = mount(ConfirmDialog, {
      target: pane,
      props: {
        open: true,
        title: 'Leave room',
        message: 'Confirm leaving',
        confirmLabel: 'Leave',
        onconfirm: () => {},
        onclose,
      },
    });
    flushSync();

    const grab = document.querySelector<HTMLElement>('[data-sheet-grab]');
    expect(grab, 'Modal uses BottomSheet grab bar on mobile').toBeTruthy();
    expect(pane.querySelector('[role="dialog"]')).toBeNull();

    grab!.dispatchEvent(makePointerEvent('pointerdown', 100, 100));
    grab!.dispatchEvent(makePointerEvent('pointermove', 190, 200));
    grab!.dispatchEvent(makePointerEvent('pointerup', 190, 210));
    flushSync();
    expect(onclose).toHaveBeenCalledTimes(1);

    unmount(component);
  });

  it('portals ProfileCardHost on desktop and makes it draggable via BottomSheet on mobile', () => {
    const pane = document.createElement('div');
    pane.style.overflow = 'hidden';
    document.body.appendChild(pane);

    // Desktop popover portals to body.
    setViewportWidth(1280);
    const component = mount(ProfileCardHost, { target: pane });
    profileCard.open('@alice:example.org', null, { x: 40, y: 40 });
    flushSync();

    const desktopDialog = document.querySelector('[role="dialog"]');
    expect(desktopDialog).toBeTruthy();
    expect(pane.querySelector('[role="dialog"]')).toBeNull();
    expect(desktopDialog!.parentElement).toBe(document.body);

    // Switch to phone -> renders in BottomSheet and dismisses on drag.
    setViewportWidth(390);
    const grab = document.querySelector<HTMLElement>('[data-sheet-grab]');
    expect(grab, 'ProfileCardHost uses BottomSheet grab bar on mobile').toBeTruthy();

    grab!.dispatchEvent(makePointerEvent('pointerdown', 100, 100));
    grab!.dispatchEvent(makePointerEvent('pointermove', 195, 200));
    grab!.dispatchEvent(makePointerEvent('pointerup', 195, 210));
    flushSync();
    expect(profileCard.isOpen).toBe(false);

    unmount(component);
  });

  it('renders EmojiPickerHost in expandable BottomSheet on mobile', () => {
    setViewportWidth(390);
    const pane = document.createElement('div');
    document.body.appendChild(pane);

    const component = mount(EmojiPickerHost, { target: pane });
    emojiPicker.open({
      anchor: { x: 20, y: 20, width: 32, height: 32 },
      onpick: () => {},
    });
    flushSync();

    const grab = document.querySelector<HTMLElement>('[data-sheet-grab]');
    expect(grab, 'EmojiPickerHost uses BottomSheet grab bar on mobile').toBeTruthy();

    // Drag up to expand.
    const sheet = document.querySelector<HTMLElement>('[role="dialog"]')!;
    grab!.dispatchEvent(makePointerEvent('pointerdown', 200, 100));
    grab!.dispatchEvent(makePointerEvent('pointermove', 140, 180));
    grab!.dispatchEvent(makePointerEvent('pointerup', 140, 200));
    flushSync();
    expect(sheet.classList.contains('expanded')).toBe(true);

    // Drag down past 80px to dismiss.
    grab!.dispatchEvent(makePointerEvent('pointerdown', 100, 300));
    grab!.dispatchEvent(makePointerEvent('pointermove', 195, 400));
    grab!.dispatchEvent(makePointerEvent('pointerup', 195, 410));
    flushSync();
    expect(emojiPicker.isOpen).toBe(false);

    unmount(component);
  });
});
