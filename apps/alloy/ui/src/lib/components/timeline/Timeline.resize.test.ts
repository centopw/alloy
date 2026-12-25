import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { TimelineItemDto } from '$lib/generated';

/**
 * Verifies that a width change under the conversation (room details opening or closing, the sidebar
 * collapsing, a window resize) keeps the reader where they were: pinned to the newest message when at
 * the bottom, and on the same row when scrolled up. Narrowing the column rewraps every bubble, so the
 * content height changes with no scroll and no viewport height change to react to.
 *
 * What jsdom cannot prove: jsdom has no layout engine, so the stub list below reports the content and
 * row offsets a real rewrap would produce; that the browser then paints the newest bubble flush with
 * the bottom edge is verified in a real browser at 1440x900.
 */

const mocks = vi.hoisted(() => ({
  scrollTo: vi.fn(),
  scrollToIndex: vi.fn(),
  scrollBy: vi.fn(),
  scrollSize: 1553,
  viewportSize: 675,
  viewportWidth: 956,
  itemIndex: 0,
  itemOffset: 0,
  scrollOffset: 0,
  onscroll: null as ((offset: number) => void) | null,
}));

/** `bind:clientHeight` and the resize observer under test both go through this stub. */
class FakeResizeObserver {
  static instances: FakeResizeObserver[] = [];
  readonly observed = new Set<Element>();
  constructor(readonly callback: ResizeObserverCallback) {
    FakeResizeObserver.instances.push(this);
  }
  observe(el: Element): void {
    this.observed.add(el);
  }
  unobserve(el: Element): void {
    this.observed.delete(el);
  }
  disconnect(): void {
    this.observed.clear();
  }
}
globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver;

/** Delivers one resize notification for every observed element, like the browser after layout. */
function layoutChanged(): void {
  for (const observer of FakeResizeObserver.instances) {
    if (observer.observed.size === 0) continue;
    const entries = [...observer.observed].map(
      (target) => ({ target, contentRect: { width: mocks.viewportWidth } }) as unknown as ResizeObserverEntry
    );
    observer.callback(entries, observer as unknown as ResizeObserver);
  }
}

const nextFrame = (): Promise<void> => new Promise((r) => requestAnimationFrame(() => r()));
async function settle(frames = 6): Promise<void> {
  for (let i = 0; i < frames; i += 1) await nextFrame();
}

vi.mock('virtua/svelte', () => {
  const VList = (_anchor: unknown, props: Record<string, unknown>) => {
    mocks.onscroll = (props.onscroll as ((offset: number) => void) | undefined) ?? null;
    return {
      getCache: () => null,
      getScrollOffset: () => mocks.scrollOffset,
      getScrollSize: () => mocks.scrollSize,
      getViewportSize: () => mocks.viewportSize,
      findItemIndex: () => mocks.itemIndex,
      getItemOffset: () => mocks.itemOffset,
      getItemSize: () => 40,
      scrollToIndex: mocks.scrollToIndex,
      scrollTo: (offset: number) => {
        mocks.scrollOffset = offset;
        mocks.scrollTo(offset);
      },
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

describe('Timeline reading position across a width change', () => {
  let target: HTMLElement;

  beforeEach(() => {
    FakeResizeObserver.instances = [];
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
    mocks.scrollSize = 1553;
    mocks.viewportSize = 675;
    mocks.viewportWidth = 956;
    mocks.itemIndex = 0;
    mocks.itemOffset = 0;
    mocks.scrollOffset = 0;
    mocks.onscroll = null;
    target = document.createElement('div');
    document.body.appendChild(target);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.replaceChildren();
  });

  /** Mounts the conversation and pins its viewport size so the stubbed list can report a rewrap. */
  async function mountAt(width: number, rows: TimelineItemDto[]): Promise<ReturnType<typeof mount>> {
    const component = mount(Timeline, {
      target,
      props: { roomId: 'room-1', title: 'General', isDirect: false },
    });
    flushSync();
    const viewport = target.querySelector<HTMLElement>('.viewport')!;
    Object.defineProperty(viewport, 'clientWidth', {
      configurable: true,
      get: () => mocks.viewportWidth,
    });
    Object.defineProperty(viewport, 'clientHeight', {
      configurable: true,
      get: () => mocks.viewportSize,
    });
    mocks.viewportWidth = width;
    timelineStore.items = rows;
    flushSync();
    await settle(2);
    return component;
  }

  it('stays on the newest message when the column narrows at the bottom', async () => {
    const component = await mountAt(956, [msg(1), msg(2), msg(3)]);
    // The reader is at the bottom: no gap between the last row and the viewport edge.
    mocks.onscroll?.(mocks.scrollSize - mocks.viewportSize);
    flushSync();
    mocks.scrollTo.mockClear();

    // Room details open: the column narrows and every bubble rewraps taller.
    mocks.viewportWidth = 564;
    mocks.scrollSize = 1637;
    layoutChanged();
    await settle();

    expect(mocks.scrollTo).toHaveBeenLastCalledWith(1637 - 675);
    unmount(component);
  });

  it('keeps the row being read in place when the column narrows while scrolled up', async () => {
    const component = await mountAt(956, Array.from({ length: 10 }, (_, i) => msg(i + 1)));
    // Scrolled up: the row the reader is looking at has its top 30px above the viewport edge
    // (its offset is 470, the scroll offset 500, so it reads `itemOffset - scrollOffset` = -30).
    mocks.itemIndex = 4;
    mocks.itemOffset = 470;
    mocks.onscroll?.(500);
    flushSync();
    mocks.scrollTo.mockClear();

    // Narrowing pushes that row down by 50px; the reader must follow it by exactly that, so where
    // the row sits against the top edge must read the same -30 afterwards. A fix that mirrored the
    // gap instead (`itemOffset - delta`) lands the row 30px below the edge: a visible jump.
    mocks.viewportWidth = 564;
    mocks.scrollSize = 2200;
    mocks.itemOffset = 520;
    layoutChanged();
    await settle();

    expect(mocks.itemOffset - mocks.scrollOffset).toBe(-30);
    expect(mocks.scrollTo).toHaveBeenLastCalledWith(550);
    unmount(component);
  });

  it('still lands on a message that arrives during the rewrap', async () => {
    const initial = [msg(1), msg(2), msg(3)];
    const component = await mountAt(956, initial);
    mocks.onscroll?.(mocks.scrollSize - mocks.viewportSize);
    flushSync();
    mocks.scrollTo.mockClear();

    mocks.viewportWidth = 564;
    mocks.scrollSize = 1637;
    layoutChanged();
    await nextFrame();

    // An incoming message raises the content while the rows are still settling.
    timelineStore.items = [...initial, msg(4)];
    mocks.scrollSize = 1700;
    flushSync();
    await settle();

    expect(mocks.scrollTo).toHaveBeenLastCalledWith(1700 - 675);
    unmount(component);
  });
});
