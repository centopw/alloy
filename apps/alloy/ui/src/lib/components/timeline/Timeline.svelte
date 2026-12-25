<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { VList } from 'virtua/svelte';
  import { offsetForBottomGap } from './scrollAnchor';
  import type { VListHandle } from 'virtua/svelte';
  import type { TimelineItemDto } from '$lib/generated';
  import { timelineStore, findRowIndexByEventId, isConfirmed } from '$lib/stores/timeline.svelte';
  import { membersStore } from '$lib/stores/members.svelte';
  import { roomsStore } from '$lib/stores/rooms.svelte';
  import { prefs, backgroundUrl } from '$lib/stores/prefs.svelte';
  import TypingIndicator from './TypingIndicator.svelte';
  import HistoryLimitNotice from './HistoryLimitNotice.svelte';
  import PinnedBar from './PinnedBar.svelte';
  import Icon from '$lib/icons/Icon.svelte';
  import { ArrowDown, AtSign } from '$lib/icons';
  import MessageRow from './MessageRow.svelte';
  import { groupAlbums } from '$lib/content/albums';
  import { Badge } from '../common';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { countArrivals } from './arrivals';
  import { anchorsOf, detectRowChange, type RowAnchors } from './rowChange';
  import type { MenuItem } from '$lib/stores/contextmenu.svelte';
  import { refreshStore } from '$lib/stores/refresh.svelte';
  import { formatTime } from '$lib/content/format';
  import {
    AnnouncementBatcher,
    describeRow,
    isAnnounceableArrival,
    isCursorRow,
    messagePreview,
    moveCursorPosition,
    readReducedMotionSources,
    smoothScrollAllowed,
    timelineActionForKey,
    type AnnouncementLabels,
    type CursorMove,
  } from './a11y';

  import { t } from '$lib/i18n';
  interface Props {
    roomId: string;
    title: string;
    isDirect: boolean;
  }
  let { roomId, title, isDirect }: Props = $props();

  let vlist: VListHandle | undefined = $state();
  let viewportEl = $state<HTMLElement | undefined>();
  let atBottom = $state(true);
  /** True at the oldest loaded row, where the reason history stops belongs. */
  let atTop = $state(true);
  let viewportHeight = $state(0);
  let shift = $state(false);
  /** Messages from others that arrived while scrolled up, and which of them mention the user. */
  let unseen = $state(0);
  let mentionIds = $state<string[]>([]);
  /** The signed-in user's display name: a mention is the plain `@Label` token in the message text. */
  const mentionLabels = $derived(
    roomsStore.activeAccount?.display_name ? [roomsStore.activeAccount.display_name] : []
  );
  /** The one polite live region of the conversation; a settled arrival batch writes its text. */
  let announcement = $state('');
  /** Coalesces incoming messages, so a chatty room speaks once per burst instead of once per row. */
  const announcer = new AnnouncementBatcher();
  let announceTimer: ReturnType<typeof setTimeout> | undefined;

  // Every stored item is a row: day dividers separate days and system lines render as neutral text.
  const rows = $derived(timelineStore.items);
  /** Runs of captionless pictures fold into one grid row. */
  const albums = $derived(groupAlbums(rows));

  /** The chat's own background picture, or the default one, as a stored file name. */
  const backgroundFile = $derived(prefs.backgroundFor(roomId));
  /** The asset URL of that picture; null when there is none or this runtime cannot load it. */
  let backgroundSrc = $state<string | null>(null);
  $effect(() => {
    const file = backgroundFile;
    if (!file) {
      backgroundSrc = null;
      return;
    }
    let live = true;
    void backgroundUrl(file)
      .then((url) => {
        if (live) backgroundSrc = url;
      })
      .catch((err) => {
        console.warn('[timeline] could not resolve the chat background', err);
        if (live) backgroundSrc = null;
      });
    return () => {
      live = false;
    };
  });
  /** A picture is only drawn over a conversation that has messages; an empty state stays plain. */
  const showBackground = $derived(backgroundSrc !== null && rows.length > 0);

  /**
   * Rows the message cursor can land on (A11Y-04). These are indices into `rows`, because the
   * cursor is DOM focus: a folded album follower or a day divider has no focusable message.
   */
  const cursorTargets = $derived(
    rows.flatMap((item, index) =>
      isCursorRow(item) && !albums.hidden.has(item.internal_id) ? [index] : [],
    ),
  );
  /** 1-based position of each cursor row among all cursor rows, for aria-posinset. */
  const cursorPositions = $derived(
    new Map(cursorTargets.map((rowIndex, position) => [rowIndex, position + 1])),
  );

  /** Localized short description of a non-text message, used in announcements and row names. */
  function kindLabel(item: TimelineItemDto): string {
    switch (item.content.kind) {
      case 'Media': {
        if (item.content.data.voice) return t('timeline-preview-voice-message');
        switch (item.content.data.media_kind) {
          case 'image':
            return t('timeline-preview-photo');
          case 'video':
            return t('media-view-video');
          case 'audio':
            return t('timeline-preview-audio-message');
          case 'sticker':
            return t('timeline-preview-sticker');
          default:
            return t('timeline-preview-file');
        }
      }
      case 'Location':
        return t('chat-location');
      case 'Deleted':
        return t('message-row-message-deleted');
      case 'System':
        return t('chat-system-message');
      default:
        return t('timeline-preview-message');
    }
  }

  function senderNameOf(item: TimelineItemDto): string {
    return item.sender_display_name ?? item.sender;
  }

  function previewOf(item: TimelineItemDto): string {
    return messagePreview(item, kindLabel);
  }

  /** Accessible name of a cursor row: sender, time and a short preview. */
  function cursorRowLabel(item: TimelineItemDto): string {
    return describeRow(item, {
      senderName: senderNameOf,
      time: (row) => formatTime(row.timestamp_millis, prefs.timeFormat),
      preview: previewOf,
      description: (sender, time, preview) => t('timeline-message-row-description', { sender, time, preview }),
    });
  }

  function announcementLabels(): AnnouncementLabels {
    return {
      senderName: senderNameOf,
      preview: previewOf,
      single: (sender, preview) => t('timeline-announcement-single', { sender, preview }),
      many: (count, sender, preview) => t('timeline-announcement-many', { count, sender, preview }),
    };
  }

  /** Forgets the pending announcement and its coalescing timer (room switch, teardown). */
  function cancelAnnouncements(): void {
    clearTimeout(announceTimer);
    announceTimer = undefined;
    announcer.reset();
    announcement = '';
  }

  /** Feeds arrivals into the coalescing batcher; one flush announces the whole settled burst. */
  function queueAnnouncement(items: readonly TimelineItemDto[]): void {
    const delay = announcer.push(items);
    if (delay === null) return;
    clearTimeout(announceTimer);
    announceTimer = setTimeout(flushAnnouncement, delay);
  }

  function flushAnnouncement(): void {
    announceTimer = undefined;
    // The user can mute between the arrival and the flush; a muted batch is dropped, not spoken.
    const text = announcer.flush({ muted: !prefs.announceMessages, labels: announcementLabels() });
    if (text === null) return;
    // A live region only announces a change: identical text is cleared and re-set on the next tick.
    if (text === announcement) {
      announcement = '';
      void tick().then(() => (announcement = text));
      return;
    }
    announcement = text;
  }

  /** Smooth scrolling is requested only when neither the OS nor the app asks for reduced motion. */
  function allowSmoothScroll(): boolean {
    return smoothScrollAllowed(
      readReducedMotionSources(
        typeof window === 'undefined' ? undefined : window,
        typeof document === 'undefined' ? undefined : document.documentElement,
      ),
    );
  }

  /** Brief opacity-only fade when switching rooms; never touches layout or scroll anchoring. */
  let chatEntering = $state(false);
  let enterTimer: ReturnType<typeof setTimeout> | undefined;
  let enterRaf: number | undefined;

  // Only `roomId` may retrigger this: the store reads/writes its own state while opening.
  $effect(() => {
    const id = roomId;
    untrack(() => {
      unseen = 0;
      mentionIds = [];
      cancelAnnouncements();
      clearArrivals();
      clearTimeout(enterTimer);
      if (enterRaf !== undefined) cancelAnimationFrame(enterRaf);
      chatEntering = false;
      enterRaf = requestAnimationFrame(() => {
        enterRaf = undefined;
        chatEntering = true;
        enterTimer = setTimeout(() => {
          chatEntering = false;
          enterTimer = undefined;
        }, 200);
      });
      // One Timeline serves every room: forget the previous room's rows so the next rows count as an opening.
      anchors = null;
      sticky = false;
      // The pinned bar fetches after the subscription so its rows merge with the loaded timeline.
      void timelineStore.open(id).then(() => timelineStore.loadPinned());
    });
    return () =>
      untrack(() => {
        clearTimeout(enterTimer);
        enterTimer = undefined;
        if (enterRaf !== undefined) {
          cancelAnimationFrame(enterRaf);
          enterRaf = undefined;
        }
        chatEntering = false;
        cancelAnnouncements();
        clearArrivals();
        void timelineStore.close();
      });
  });

  // Sender names come from the member list; load it once per room so rows show names, not IDs.
  $effect(() => {
    const id = roomId;
    untrack(() => {
      void membersStore.loadMembers(id).catch(() => {
        // Rows fall back to the opaque network user id until the list loads.
      });
    });
  });

  // Keep the viewport stable when older history is prepended; stick to bottom for new messages.
  // This runs before the list renders ($effect.pre): VList reads `shift` in the same pass that sees the
  // longer data, so the flag must already be set then. Set after render (a plain $effect) it comes too late
  // and the view jumps by the height of the loaded history wherever the webview has no scroll anchoring.
  let anchors: RowAnchors | null = null;
  // True from opening a room until the user first scrolls it: history that fills the window after the room
  // opened keeps the view on the newest message. A scroll-to-bottom aimed at an index goes stale when rows are
  // inserted above it, so it is re-aimed at the current last row on every change while this is set.
  let sticky = false;
  /** Newly arrived row ids highlighted briefly on entry, cleared after their entrance animation. */
  let arrivedIds = $state<Set<string>>(new Set());
  const arrivedTimers = new Set<ReturnType<typeof setTimeout>>();

  function clearArrivals(): void {
    for (const timer of arrivedTimers) clearTimeout(timer);
    arrivedTimers.clear();
    if (arrivedIds.size > 0) arrivedIds = new Set();
  }

  /** Any wheel, touch or pointer press on the list: the user is in charge of the scroll position from here. */
  let userScrollIntent = false;
  /** When that last happened: a rewrap in flight stands down as soon as the reader takes over. */
  let lastUserInputAt = 0;
  function onUserScroll() {
    userScrollIntent = true;
    lastUserInputAt = performance.now();
    sticky = false;
  }
  $effect.pre(() => {
    const change = detectRowChange(anchors, rows);
    const opening = anchors === null && rows.length > 0;
    anchors = anchorsOf(rows);
    const len = rows.length;
    untrack(() => {
      // A new message from the signed-in user jumps to the bottom when that preference is on, even if the user had scrolled up.
      const appended = change.arrived.length > 0;
      const ownSend = appended && change.arrived[change.arrived.length - 1]?.is_own === true && prefs.jumpToBottomOnSend;
      if (!opening && change.arrived.length > 0 && change.arrived.length <= 5 && (atBottom || ownSend)) {
        const added = change.arrived.map((item) => item.internal_id);
        const next = new Set(arrivedIds);
        for (const id of added) next.add(id);
        arrivedIds = next;
        const timer = setTimeout(() => {
          arrivedTimers.delete(timer);
          const remaining = new Set(arrivedIds);
          let changed = false;
          for (const id of added) {
            if (remaining.delete(id)) changed = true;
          }
          if (changed) arrivedIds = remaining;
        }, 220);
        arrivedTimers.add(timer);
      }
      if (change.prepended) {
        shift = true;
        void tick().then(() => requestAnimationFrame(() => (shift = false)));
      }
      // A reopened room carries a scroll offset to restore; that is where the reader was, so the
      // opening jump to the newest message must not fight it.
      const restoring = opening && timelineStore.pendingScroll !== null;
      if (opening && !restoring) sticky = true;
      if (restoring) {
        // the pending-scroll effect below applies the cached offset once the rows are mounted
      } else if (opening || ownSend || ((appended || change.replaced) && atBottom) || (sticky && (change.prepended || appended))) {
        void tick().then(() => vlist?.scrollToIndex(len - 1, { align: 'end' }));
      }
      // Only rows after the old last row are new messages; history loaded above, or rows inserted in the
      // middle, must not raise the "jump to latest" count.
      if (appended && !ownSend && !atBottom && !sticky) {
        const arrived = countArrivals(change.arrived, mentionLabels);
        unseen += arrived.count;
        mentionIds = [...mentionIds, ...arrived.mentions];
      }
      // A11Y-02: incoming messages are announced once per settled burst through the dedicated live
      // region. They are announced even when the list is scrolled to the newest message, but never
      // when the user's own echo arrives; rows themselves are not live.
      if (appended) {
        const incoming = change.arrived.filter(isAnnounceableArrival);
        if (incoming.length > 0) queueAnnouncement(incoming);
      }
    });
  });

  // Jump to message requested by a reply quote or other caller.
  $effect(() => {
    const target = timelineStore.jumpTarget;
    if (!target) return;
    const index = findRowIndexByEventId(rows, target.eventId);
    if (index >= 0) {
      vlist?.scrollToIndex(index, { align: 'center' });
    }
  });

  // A room opens with only its newest few events. When they do not fill the viewport there is nothing
  // to scroll, so the scroll-driven `loadOlder` never fires: keep paginating until the list fills it
  // (or the start of the room is reached), also when the viewport grows (window resize, keyboard closing).
  // A pagination error stops the loop.
  $effect(() => {
    void rows.length;
    void vlist;
    void viewportHeight;
    if (timelineStore.loading || timelineStore.paginating || timelineStore.reachedStart || timelineStore.error) return;
    let cancelled = false;
    void tick().then(() =>
      requestAnimationFrame(() => {
        if (cancelled) return;
        const fills = vlist ? vlist.getScrollSize() > vlist.getViewportSize() + 200 : false;
        if (!fills) void timelineStore.loadOlder();
      }),
    );
    return () => (cancelled = true);
  });

  // The newest confirmed event counts as read when the room opens, when a message arrives while the
  // user is at the bottom, when the window returns to the foreground, and when the user's own message
  // is confirmed by the network (they have read up to it even if the list is scrolled up). An own
  // echo does not count until it is `Sent`, so a send produces one `MarkRead` and no refused call.
  // "Visible" means the document is not hidden: a merely unfocused window is still showing the
  // conversation, and treating a desktop click elsewhere as "not reading" stopped receipts entirely.
  // (Scrolling alone never fires for a short list, which left the unread dot on.)
  let windowVisible = $state(typeof document === 'undefined' || document.visibilityState === 'visible');
  $effect(() => {
    const update = () => (windowVisible = document.visibilityState === 'visible');
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  });
  /**
   * The newest row the network has confirmed. Memoized here rather than scanned inside the read-receipt
   * effect: the effect also depends on the window visibility, and re-walking the list on a visibility
   * change (or any other dependency) is work every row pays for and none of them changes. Only a
   * confirmed row counts: your own echo carries an event id from the moment it is stored, so relying
   * on the id alone fired a `MarkRead` for the still-Sending row that the engine refuses.
   */
  const newestRow = $derived(rows.findLast(isConfirmed));
  $effect(() => {
    const newest = newestRow;
    void windowVisible;
    if (!newest || timelineStore.loading) return;
    // Your own message is read by definition; anything else needs the viewport at the bottom.
    if (!atBottom && newest.is_own !== true) return;
    untrack(() => void timelineStore.markRead());
  });

  // Distance between the visible bottom edge and the end of the content, kept from the last scroll.
  let bottomGap = 0;
  let lastViewportHeight = 0;
  /**
   * The row under the top edge of the viewport and how far its top sits above or below that edge,
   * kept from the last scroll. A rewrap moves every row, so the offset alone says nothing about
   * what the reader was looking at; the row id and this gap do.
   */
  let readingAnchor: { id: string; delta: number } | null = null;
  /** Frames the reading position keeps following a width change while the list re-measures rows. */
  const REWRAP_SETTLE_FRAMES = 12;
  let rewrapFrame: number | undefined;
  /** Set while the rows are settling after a rewrap, when the height restore must stand back. */
  let rewrapping = false;

  // The on-screen keyboard resizes the viewport from below. Hold the bottom gap so the view the user
  // was in stays put: pinned to the newest message when at the bottom, unchanged when scrolled up.
  $effect(() => {
    const height = viewportHeight;
    const previous = lastViewportHeight;
    lastViewportHeight = height;
    if (!vlist || previous === 0 || height === 0 || height === previous) return;
    // A rewrap changes the content height on its own; the reading-position restore owns the scroll
    // then, because holding the gap to the end would drift the reader off the message they are on.
    if (rewrapping) return;
    const list = vlist;
    void tick().then(() => list.scrollTo(offsetForBottomGap(list.getScrollSize(), height, bottomGap)));
  });

  /**
   * Room details opening or closing, the sidebar collapsing and a window resize all change the width
   * of the list, which rewraps every bubble: the content grows (or shrinks) with no scroll event and
   * no viewport height change to react to. Put the reader back where they were and follow the rows
   * while the virtual list re-measures them.
   */
  function holdReadingPosition(): void {
    const list = vlist;
    if (!list) return;
    const pinned = atBottom;
    const anchor = pinned ? null : readingAnchor;
    const anchorIndex = anchor ? rows.findIndex((row) => row.internal_id === anchor.id) : -1;
    const keep = anchor && anchorIndex >= 0 ? { index: anchorIndex, delta: anchor.delta } : null;
    const startedAt = performance.now();
    let lastTarget = -1;
    let settledFrames = 0;
    let frames = 0;
    const step = () => {
      rewrapFrame = undefined;
      if (!vlist) {
        rewrapping = false;
        return;
      }
      // A press or wheel after the width change hands the scroll back to the reader. Our own scrolls
      // during the settle do not, which is why this tracks input rather than the settled at-bottom.
      if (lastUserInputAt > startedAt) {
        rewrapping = false;
        return;
      }
      // The newest row sits at the end of the list's own layout, which re-measures over the frames
      // that follow the rewrap; a target that no longer matches the scroll offset is re-applied.
      // The row's screen top is `itemOffset - scrollOffset`, and `delta` is exactly that gap from
      // the last scroll, so putting the row back means adding it: subtracting it mirrors the row
      // across the top edge (a row 67px above it lands 67px below).
      const target = pinned
        ? Math.max(0, list.getScrollSize() - list.getViewportSize())
        : keep
          ? Math.max(0, list.getItemOffset(keep.index) + keep.delta)
          : null;
      if (target === null) {
        rewrapping = false;
        return;
      }
      if (target !== lastTarget) {
        lastTarget = target;
        settledFrames = 0;
      }
      if (Math.abs(list.getScrollOffset() - target) > 1) {
        list.scrollTo(target);
      } else {
        settledFrames += 1;
      }
      frames += 1;
      if (settledFrames >= 2 || frames >= REWRAP_SETTLE_FRAMES) {
        rewrapping = false;
        return;
      }
      rewrapFrame = requestAnimationFrame(step);
    };
    if (rewrapFrame !== undefined) cancelAnimationFrame(rewrapFrame);
    rewrapping = true;
    step();
  }

  // Width changes have no event of their own; the list's own box does.
  $effect(() => {
    const element = viewportEl;
    if (!element) return;
    let width = element.clientWidth;
    const observer = new ResizeObserver(() => {
      if (element.clientWidth === width) return;
      width = element.clientWidth;
      holdReadingPosition();
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      if (rewrapFrame !== undefined) cancelAnimationFrame(rewrapFrame);
      rewrapFrame = undefined;
      rewrapping = false;
    };
  });

  // Reopening a cached room puts the reader back where they were; the store holds the offset.
  $effect(() => {
    const target = timelineStore.pendingScroll;
    if (target === null) return;
    untrack(() => {
      void tick().then(() =>
        requestAnimationFrame(() => {
          if (timelineStore.pendingScroll === target && roomId === timelineStore.roomId) vlist?.scrollTo(target);
          if (timelineStore.pendingScroll === target) timelineStore.pendingScroll = null;
        })
      );
    });
  });

  function onScroll(offset: number) {
    if (!vlist) return;
    const distance = vlist.getScrollSize() - (offset + vlist.getViewportSize());
    bottomGap = Math.max(0, distance);
    const wasAtBottom = atBottom;
    atBottom = distance < 80;
    atTop = offset < 8;
    // Remember the row under the top edge, so a width change can put it back where it was.
    const index = vlist.findItemIndex(offset);
    const row = rows[index];
    readingAnchor = row
      ? { id: row.internal_id, delta: offset - vlist.getItemOffset(index) }
      : null;
    if (atBottom) timelineStore.clearScrollIntent();
    if (userScrollIntent && distance >= 80) {
      timelineStore.rememberScroll(offset);
      userScrollIntent = false;
    }
    if (atBottom && (unseen > 0 || mentionIds.length > 0)) {
      unseen = 0;
      mentionIds = [];
    }
    if (!wasAtBottom && atBottom) void timelineStore.markRead();
    if (offset < 200) void timelineStore.loadOlder();
  }

  function toBottom() {
    if (rows.length === 0) return;
    sticky = true;
    timelineStore.clearScrollIntent();
    unseen = 0;
    mentionIds = [];
    // A11Y-22: no animation when the OS or the app asks for reduced motion.
    vlist?.scrollToIndex(rows.length - 1, { align: 'end', smooth: allowSmoothScroll() });
  }

  /** Scroll to the oldest unseen message that mentions the user. */
  function toMention() {
    const [next, ...rest] = mentionIds;
    if (!next) return;
    mentionIds = rest;
    timelineStore.jumpTo(next);
  }

  /** Set on each press so the background menu yields to a message row that owns the press. */
  let pressedOnRow = false;

  function onViewportPointerDown(e: PointerEvent) {
    onUserScroll();
    pressedOnRow = e.target instanceof Element && e.target.closest('.row') !== null;
  }

  /**
   * Keyboard focus entering the conversation starts a fresh interaction: a press recorded before the
   * user tabbed in must not decide which context menu Shift+F10 opens.
   */
  function onViewportFocus() {
    pressedOnRow = false;
  }

  function scrollToTop() {
    vlist?.scrollToIndex(0, { align: 'start', smooth: allowSmoothScroll() });
    void timelineStore.loadOlder();
  }

  /** Runs `run` after the given number of animation frames (virtualized rows mount asynchronously). */
  function afterFrames(frames: number, run: () => void): void {
    if (frames <= 0) {
      run();
      return;
    }
    requestAnimationFrame(() => afterFrames(frames - 1, run));
  }

  /** Focuses the row at `index`; scrolls it into the virtualized window first when it is not mounted. */
  function focusRowIndex(index: number, align: 'start' | 'center' | 'end' | 'nearest' = 'nearest'): void {
    const viewport = viewportEl;
    if (!viewport) return;
    const selector = `.row[data-row-index="${index}"]`;
    const mounted = viewport.querySelector<HTMLElement>(selector);
    if (mounted) {
      mounted.focus();
      return;
    }
    vlist?.scrollToIndex(index, { align });
    let attempts = 3;
    const focusWhenMounted = () => {
      const row = viewport.querySelector<HTMLElement>(selector);
      if (row) {
        row.focus();
        return;
      }
      if (attempts-- <= 0) return;
      requestAnimationFrame(focusWhenMounted);
    };
    void tick().then(() => requestAnimationFrame(focusWhenMounted));
  }

  /** Focuses the cursor row at `position` among `cursorTargets`, clamped to the loaded list. */
  function focusCursorPosition(position: number, align: 'start' | 'center' | 'end' | 'nearest' = 'nearest'): void {
    const targets = cursorTargets;
    if (targets.length === 0) return;
    focusRowIndex(targets[Math.max(0, Math.min(position, targets.length - 1))], align);
  }

  /** A message row has focus: move the cursor one row/page from the row that asked. */
  function onCursorMove(action: CursorMove, rowIndex: number): void {
    const targets = cursorTargets;
    const position = targets.indexOf(rowIndex);
    if (position < 0 || targets.length === 0) return;
    // Home reaches the oldest loaded message and asks the existing load path for history; End lands
    // on the newest message at the bottom, the other moves keep the view where it is.
    if (action === 'first') void timelineStore.loadOlder();
    const align = action === 'first' ? 'start' : action === 'last' ? 'end' : 'nearest';
    focusCursorPosition(moveCursorPosition(position, targets.length, action), align);
  }

  /** Position of the cursor row nearest the visible top or bottom edge, used on entering the feed. */
  function visibleCursorPosition(edge: 'top' | 'bottom'): number | null {
    const targets = cursorTargets;
    if (targets.length === 0) return null;
    if (!vlist) return edge === 'bottom' ? targets.length - 1 : 0;
    const offset = vlist.getScrollOffset();
    const probe = edge === 'top' ? offset + 1 : offset + Math.max(0, vlist.getViewportSize() - 1);
    const rowIndex = vlist.findItemIndex(probe);
    // The probe can land on a day divider or a folded album follower; take the nearest message.
    if (edge === 'top') {
      const nearest = targets.find((target) => target >= rowIndex);
      return targets.indexOf(nearest ?? targets[targets.length - 1]);
    }
    const nearest = targets.findLast((target) => target <= rowIndex);
    return targets.indexOf(nearest ?? targets[0]);
  }

  function focusVisibleCursor(edge: 'top' | 'bottom'): void {
    const position = visibleCursorPosition(edge);
    if (position !== null) focusCursorPosition(position);
  }

  /**
   * A11Y-05: the feed is the conversation's single tab stop. Its arrow/Page/Home/End keys move the
   * virtualized window and hand focus to the nearest message, where the cursor keys take over.
   * A focused row handles its own keys, so this only runs while the feed itself has focus.
   */
  function onFeedKeyDown(event: KeyboardEvent): void {
    if (event.target !== event.currentTarget) return;
    const action = timelineActionForKey(event.key, {
      shift: event.shiftKey,
      alt: event.altKey,
      ctrl: event.ctrlKey,
      meta: event.metaKey,
    });
    // Enter/Space on the region itself have no message to act on; leave them to the browser.
    if (!action || action === 'open-actions' || action === 'dismiss-actions') return;
    event.preventDefault();
    switch (action) {
      case 'previous':
        focusVisibleCursor('top');
        break;
      case 'next':
        focusVisibleCursor('bottom');
        break;
      case 'page-up': {
        const size = vlist?.getViewportSize() ?? 0;
        if (size > 0) vlist?.scrollBy(-size * 0.9);
        afterFrames(2, () => focusVisibleCursor('top'));
        break;
      }
      case 'page-down': {
        const size = vlist?.getViewportSize() ?? 0;
        if (size > 0) vlist?.scrollBy(size * 0.9);
        afterFrames(2, () => focusVisibleCursor('bottom'));
        break;
      }
      case 'first':
        // Home walks to the oldest loaded message and asks the existing load path for history.
        void timelineStore.loadOlder();
        focusCursorPosition(0, 'start');
        break;
      case 'last':
        focusCursorPosition(cursorTargets.length - 1, 'end');
        break;
    }
  }

  /** Background menu items. Empty when a message row owns the press, so the row menu wins. */
  function backgroundItems(): MenuItem[] {
    if (pressedOnRow) return [];
    const empty = rows.length === 0;
    return [
      { id: 'jump-latest', label: t('timeline-jump-to-latest'), disabled: empty, onselect: toBottom },
      { id: 'scroll-top', label: t('timeline-scroll-to-top-load-older'), disabled: empty, onselect: scrollToTop },
      { id: 'mark-read', label: t('common-mark-as-read'), onselect: () => void timelineStore.markRead() },
      {
        id: 'announce-messages',
        label: t('timeline-announce-messages'),
        selected: prefs.announceMessages,
        // Closes on select so the check mark always matches the stored preference on the next open.
        onselect: () => prefs.set('announceMessages', !prefs.announceMessages),
      },
      { separator: true },
      { id: 'refresh', label: t('sidebar-refresh'), onselect: () => void refreshStore.run() },
    ];
  }
</script>

<section class="timeline" aria-label={t('chat-timeline-label', { title, kind: isDirect ? t('chat-kind-direct') : t('chat-kind-group') })}>
  <PinnedBar {roomId} {kindLabel} />
  <!-- A layout and scroll-input wrapper only: the accessible structure lives on the `feed` inside. -->
  <div class="viewport" class:entering={chatEntering} class:with-background={showBackground} role="presentation" bind:this={viewportEl} bind:clientHeight={viewportHeight} onpointerdown={onViewportPointerDown} onwheel={onUserScroll} ontouchstart={onUserScroll} onfocusin={onViewportFocus} use:contextmenu={backgroundItems}>
    {#if showBackground}
      <!-- Only the message area carries the picture: the pinned bar, the typing indicator, the
           composer and the empty state keep the plain pane. The scrim under the rows is what keeps
           every text readable over an arbitrary photograph (see the style block). -->
      <div
        class="chat-background"
        aria-hidden="true"
        style:background-image={backgroundSrc ? `url("${backgroundSrc}")` : null}
      ></div>
    {/if}
    <!-- Only where history runs out: the reason paging stopped, when it stopped short. -->
    <HistoryLimitNotice limit={atTop ? timelineStore.historyLimit : null} />
    {#if timelineStore.loading && rows.length === 0}
      <p class="status" aria-busy="true">{t('timeline-loading-messages')}</p>
    {:else if rows.length === 0}
      <p class="status">{t('timeline-no-messages-yet-say-hello')}</p>
    {:else}
      <!-- A11Y-05: the virtualized scroll container is the conversation's named `feed` and its single
           tab stop; the arrow keys move the message cursor inside it (see `onFeedKeyDown`).
           `overflow-anchor: none`: the app keeps the reading position itself (keyboard resize above,
           rewrap below), so the browser's own anchoring must not move the scroll underneath it. -->
      <VList
        bind:this={vlist}
        data={rows}
        getKey={(i: TimelineItemDto) => i.internal_id}
        {shift}
        bufferSize={400}
        onscroll={onScroll}
        role="feed"
        tabindex={0}
        aria-label={t('timeline-messages-region')}
        aria-busy={timelineStore.loading || timelineStore.paginating}
        onkeydown={onFeedKeyDown}
        data-conversation-feed
        style="position: relative; z-index: 1; height: 100%; width: 100%; overscroll-behavior: contain; overflow-anchor: none;"
      >
        {#snippet children(item: TimelineItemDto, index: number)}
          <div class="cell">
            <MessageRow
              {item}
              prev={index > 0 ? rows[index - 1] : null}
              album={albums.leads.get(item.internal_id) ?? null}
              albumHidden={albums.hidden.has(item.internal_id)}
              arrived={arrivedIds.has(item.internal_id)}
              cursorable
              cursorIndex={index}
              cursorPosition={cursorPositions.get(index) ?? null}
              cursorCount={timelineStore.reachedStart ? cursorTargets.length : -1}
              cursorLabel={cursorRowLabel(item)}
              oncursormove={onCursorMove}
            />
          </div>
        {/snippet}
      </VList>
    {/if}

    {#if !atBottom && rows.length > 0}
      <div class="fabs">
        {#if mentionIds.length > 0}
          <button class="fab" type="button" onclick={toMention} aria-label={t('timeline-jump-to-next-mention', { count: mentionIds.length })} data-tooltip={t('timeline-next-mention')}>
            <Icon icon={AtSign} size={20} />
            <Badge count={mentionIds.length} class="fab-badge" aria-hidden="true" />
          </button>
        {/if}
        <button class="fab" type="button" onclick={toBottom} aria-label={unseen > 0 ? t('timeline-jump-to-latest-message-new', { count: unseen }) : t('timeline-jump-to-latest-message')}>
          <Icon icon={ArrowDown} size={20} />
          {#if unseen > 0}<Badge count={unseen} class="fab-badge" aria-hidden="true" />{/if}
        </button>
      </div>
    {/if}

    {#if timelineStore.error || timelineStore.receiptError}
      <div class="toast" class:warning={timelineStore.errorIsWarning} role="alert">{timelineStore.error ?? timelineStore.receiptError}</div>
    {/if}
  </div>
  <TypingIndicator {roomId} />
  <!-- A11Y-02: the conversation's only live region. A settled burst of incoming messages writes one
       polite announcement; message rows are never live. -->
  <div class="announcer" role="status" aria-live="polite" aria-atomic="true">{announcement}</div>
</section>

<style>
  .timeline {
    position: relative;
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
    /* The chat pane is the glass card; the timeline stays clear so messages sit on it. */
    background: var(--alloy-chat-background, none), transparent;
  }
  /* The conversation's single tab stop: a quiet 1px inset hairline shows keyboard focus without
     framing the whole chat in copper (meets 3:1 against the card background in light and dark). */
  .viewport :global([data-conversation-feed]:focus-visible) {
    outline: 1px solid var(--alloy-focus-ring-quiet);
    outline-offset: -1px;
  }
  /* Announced, never seen: the live region must stay in the DOM but out of the visual flow. */
  .announcer {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    padding: 0;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
    border: 0;
  }
  .viewport {
    position: relative;
    isolation: isolate;
    flex: 1;
    min-height: 0;
  }
  /* Opacity-only room-switch fade (180ms Fluent ease), opt-in under no-preference reduced motion
     so it never alters layout or disturbs VList scroll anchoring. */
  @media (prefers-reduced-motion: no-preference) {
    .viewport.entering {
      animation: alloy-chat-open var(--alloy-motion-duration-normal) var(--alloy-motion-easing-fluent);
    }
  }
  :global(:root[data-reduced-motion='true']) .viewport.entering {
    animation: none;
  }
  @keyframes alloy-chat-open {
    from {
      opacity: 0.72;
    }
    to {
      opacity: 1;
    }
  }
  /* The chat's own picture, drawn with `cover` behind the messages only. It never takes a press:
     the context menu and the row hover belong to the conversation, not the photograph. */
  .chat-background {
    position: absolute;
    inset: 0;
    z-index: 0;
    background-size: cover;
    background-position: center;
    background-repeat: no-repeat;
    pointer-events: none;
  }
  /* The legibility layer. Every picture is scrimmed with the pane's own canvas colour, which is the
     one layer whose contrast pairs ADR 0015 already measures. At 85% the worst case (a photograph
     that is black where the light theme draws muted text, or white in a dark theme) measures 4.25:1
     in light and 3.85:1 in dark, so the two texts that sit straight on the picture — a day divider
     and a system line — take the canvas plate below, and the modern/IRC layouts, which draw every
     word on the pane, raise the scrim to 90%. */
  .chat-background::after {
    content: '';
    position: absolute;
    inset: 0;
    background: color-mix(in srgb, var(--alloy-color-surface-canvas) 85%, transparent);
  }
  /* Modern and IRC put sender names, bodies and times directly on the pane, so the picture is
     scrimmed to the point where muted text clears AA over any photograph: 4.82:1 light, 4.59:1
     dark, 6.02:1 AMOLED, measured against a fully black or fully white picture. */
  :global(:root[data-message-layout='modern']) .chat-background::after,
  :global(:root[data-message-layout='irc']) .chat-background::after {
    background: color-mix(in srgb, var(--alloy-color-surface-canvas) 90%, transparent);
  }
  /* The day divider and a system line keep a solid card plate over a custom wallpaper. */
  .viewport.with-background :global(.divider span) {
    background: var(--alloy-card-surface);
  }
  .viewport.with-background :global(.system) {
    width: fit-content;
    margin-inline: auto;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-card-surface);
  }
  /* Rows sit on the shared gutter: the row highlight is inset, so the cell pads by the difference. */
  .cell {
    padding: 0 calc(var(--alloy-layout-gutter) - var(--alloy-layout-row-inset));
  }
  .cell :global(.divider) {
    margin: 0 calc(var(--alloy-layout-row-inset) * -1);
  }
  /* Phones drop the row inset (the highlight is full-bleed), so the cell adds nothing and the row
     itself pads to the conversation rail. */
  @media (max-width: 899px) {
    .cell {
      padding: 0;
    }
    .cell :global(.divider) {
      margin: 0;
    }
  }
  .status {
    margin: 0;
    padding: var(--alloy-spacing-scale-8) var(--alloy-layout-gutter);
    text-align: center;
    color: var(--alloy-color-text-secondary);
  }
  .fabs {
    position: absolute;
    right: var(--alloy-layout-gutter);
    bottom: var(--alloy-spacing-scale-4);
    z-index: calc(var(--alloy-z-base) + 1);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
  }
  .fab {
    position: relative;
    width: 40px;
    height: 40px;
    border-radius: var(--alloy-radii-full);
    border: 1px solid var(--alloy-color-border-prominent);
    background: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-primary);
    display: grid;
    place-items: center;
    cursor: pointer;
    box-shadow: var(--alloy-elevation-md);
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      border-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
    animation: alloy-fab-in var(--alloy-motion-duration-fast) var(--alloy-motion-easing-spring, ease-out) backwards;
  }
  .fab:hover {
    background: var(--alloy-color-surface-hover);
  }
  .fab:active {
    background: var(--alloy-color-surface-active);
  }
  .fab:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  @keyframes alloy-fab-in {
    from {
      opacity: 0;
      transform: translateY(6px) scale(0.9);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .fab {
      animation: none;
    }
  }
  :global(:root[data-reduced-motion='true']) .fab {
    animation: none;
  }
  .fab :global(.fab-badge) {
    position: absolute;
    top: -6px;
    right: -6px;
  }
  @media (max-width: 899px) {
    .fab {
      width: 44px;
      height: 44px;
    }
  }
  .toast {
    position: absolute;
    left: 50%;
    bottom: var(--alloy-spacing-scale-4);
    z-index: calc(var(--alloy-z-base) + 2);
    transform: translateX(-50%);
    background: var(--alloy-danger-fill, var(--alloy-color-status-error));
    color: var(--alloy-danger-text);
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-4);
    border-radius: var(--alloy-radii-md);
  }
  /* The action is refused for now, not broken: say so without the red of a failure. */
  .toast.warning {
    background: var(--alloy-color-status-sending-bg);
    color: var(--alloy-color-text-primary);
    border: 1px solid var(--alloy-color-border-subtle);
  }
</style>
