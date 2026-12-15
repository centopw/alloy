import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { TimelineItemDto } from '$lib/generated';

// `bind:clientHeight` in Timeline.svelte uses ResizeObserver; jsdom does not provide it.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

/**
 * Verifies the jump-to-latest button's click behaviour in `Timeline.svelte`:
 * scrolling up and receiving new messages shows the button with the unseen count,
 * and clicking it scrolls to the last row and clears the count.
 *
 * What jsdom cannot prove: jsdom has no layout, paint, or stacking-context hit-testing engine,
 * so it cannot verify `contain: strict` / `z-index` layering against `VList`, `elementFromPoint`,
 * or rendered contrast in dark/light themes. Those are verified in a real browser.
 */

const mocks = vi.hoisted(() => ({
  scrollToIndex: vi.fn(),
  scrollTo: vi.fn(),
  scrollBy: vi.fn(),
  scrollSize: 1200,
  viewportSize: 500,
  scrollOffset: 0,
  onscroll: null as ((offset: number) => void) | null,
}));

// Lightweight Svelte 5 component stub for `VList`: exposes the imperative VListHandle methods
// and captures `onscroll` so jsdom can drive scroll position and observe `scrollToIndex`.
vi.mock('virtua/svelte', () => {
  const VList = (_anchor: unknown, props: Record<string, unknown>) => {
    mocks.onscroll = (props.onscroll as ((offset: number) => void) | undefined) ?? null;
    return {
      getCache: () => null,
      getScrollOffset: () => mocks.scrollOffset,
      getScrollSize: () => mocks.scrollSize,
      getViewportSize: () => mocks.viewportSize,
      findItemIndex: () => 0,
      getItemOffset: () => 0,
      getItemSize: () => 40,
      scrollToIndex: mocks.scrollToIndex,
      scrollTo: mocks.scrollTo,
      scrollBy: mocks.scrollBy,
    };
  };
  return { VList };
});

vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { loadMembers: vi.fn(async () => {}) },
}));
vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: { activeAccount: { display_name: 'Mara' } },
}));
vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: {
    backgroundFor: () => null,
    timeFormat: '24h',
    announceMessages: false,
    jumpToBottomOnSend: true,
    reducedMotion: true,
  },
  backgroundUrl: vi.fn(async () => null),
}));
vi.mock('$lib/stores/refresh.svelte', () => ({
  refreshStore: { run: vi.fn(async () => {}) },
}));
vi.mock('$lib/platform/contextmenu', () => ({
  contextmenu: () => ({ destroy() {} }),
}));
vi.mock('./PinnedBar.svelte', () => ({ default: () => ({}) }));
vi.mock('./TypingIndicator.svelte', () => ({ default: () => ({}) }));
vi.mock('./MessageRow.svelte', () => ({ default: () => ({}) }));

import { timelineStore } from '$lib/stores/timeline.svelte';
import Timeline from './Timeline.svelte';

function msg(id: number, body = `Message ${id}`): TimelineItemDto {
  return {
    internal_id: `item-${id}`,
    event_id: `$ev-${id}`,
    sender: 'user-alice',
    sender_display_name: 'Alice',
    is_own: false,
    timestamp_millis: 1_700_000_000_000 + id * 1000,
    content: { kind: 'TextMessage', data: { body, formatted_body: null, edited: false } },
    reactions: [],
    read_by: [],
    reply_to: null,
    send_state: { status: 'Sent', data: { event_id: `$ev-${id}` } },
    forwarded_from: null,
  } as unknown as TimelineItemDto;
}

describe('Timeline jump-to-latest button', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(timelineStore, 'open').mockResolvedValue();
    vi.spyOn(timelineStore, 'close').mockResolvedValue();
    vi.spyOn(timelineStore, 'loadPinned').mockResolvedValue();
    vi.spyOn(timelineStore, 'loadOlder').mockResolvedValue();
    vi.spyOn(timelineStore, 'markRead').mockResolvedValue();
    vi.spyOn(timelineStore, 'rememberScroll').mockImplementation(() => {});
    timelineStore.items = [];
    timelineStore.loading = false;
    timelineStore.paginating = false;
    timelineStore.reachedStart = true;
    timelineStore.error = null;
    timelineStore.receiptError = null;
    timelineStore.pendingScroll = null;
    mocks.scrollSize = 1200;
    mocks.viewportSize = 500;
    mocks.scrollOffset = 0;
    mocks.onscroll = null;
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.replaceChildren();
  });

  it('shows the unseen count when scrolled up and scrolls to the last row and clears the count on click', () => {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(Timeline, {
      target,
      props: { roomId: 'room-1', title: 'General', isDirect: false },
    });
    flushSync();

    // Initial rows arrive once the room opens.
    const initial = [msg(1), msg(2), msg(3)];
    timelineStore.items = initial;
    flushSync();

    // User scrolls up away from the bottom (distance = 1200 - (100 + 500) = 600 >= 80).
    const viewport = target.querySelector<HTMLElement>('.viewport')!;
    viewport.dispatchEvent(new WheelEvent('wheel', { deltaY: -200, bubbles: true }));
    mocks.scrollOffset = 100;
    mocks.onscroll?.(100);
    flushSync();

    // Three incoming messages arrive while scrolled up.
    timelineStore.items = [...initial, msg(4), msg(5), msg(6)];
    flushSync();

    const fab = target.querySelector<HTMLButtonElement>('.fab');
    expect(fab).not.toBeNull();
    expect(target.querySelector('.fab-badge')?.textContent?.trim()).toBe('3');
    expect(fab?.getAttribute('aria-label')).toContain('3');

    // Clicking the button scrolls to the newest row (index 5) and clears the unseen count.
    mocks.scrollToIndex.mockClear();
    fab!.click();
    flushSync();

    expect(mocks.scrollToIndex).toHaveBeenCalledTimes(1);
    expect(mocks.scrollToIndex).toHaveBeenCalledWith(5, expect.objectContaining({ align: 'end' }));
    expect(target.querySelector('.fab-badge')).toBeNull();

    // Once the virtual list reports reaching the bottom, the button hides and marks read.
    mocks.scrollOffset = 700;
    mocks.onscroll?.(700);
    flushSync();

    expect(target.querySelector('.fab')).toBeNull();
    expect(timelineStore.markRead).toHaveBeenCalled();

    unmount(component);
  });
});
