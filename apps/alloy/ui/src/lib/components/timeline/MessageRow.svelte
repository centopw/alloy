<script lang="ts">
  import { tick as flush } from 'svelte';
  import type { MediaSource, TimelineItemDto } from '$lib/generated';
  import { Avatar, QuickReactions, UserName } from '../common';
  import Icon from '$lib/icons/Icon.svelte';
  import { Reply, Pencil, Trash2, Copy, Download, Check, CheckCheck, Users, Forward, Ellipsis, Pin, PinOff } from '$lib/icons';
  import {
    canDeleteForEveryone,
    canEditItem,
    isPending,
    timelineStore,
    transactionIdOf,
  } from '$lib/stores/timeline.svelte';
  import { revealSpoiler, sanitizeHtml, SPOILER_SELECTOR } from '$lib/content/html';
  import { formatDay, formatTime, isEmojiOnly, isFileName } from '$lib/content/format';
  import { prefs } from '$lib/stores/prefs.svelte';
  import { themeStore } from '$lib/theme/theme.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { emojiPicker } from '$lib/stores/emojiPicker.svelte';
  import { interceptLinks } from '$lib/platform/links';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { doubleTap } from '$lib/platform/doubleTap';
  import { swipe } from '$lib/platform/swipe';
  import { focusComposer } from '$lib/platform/typeToFocus';
  import { portal } from '$lib/platform/portal';
  import { displayNameFor } from '$lib/platform/names';
  import { joinNames } from '$lib/content/reactors';
  import { membersStore } from '$lib/stores/members.svelte';
  import { forwardStore } from '$lib/stores/forward.svelte';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';
  import { profileCard } from '$lib/stores/profileCard.svelte';
  import { contextMenu, type MenuItem, type MenuOptions } from '$lib/stores/contextmenu.svelte';
  import { client } from '$lib/ipc';
  import { localFileUrl } from '$lib/platform/files';
  import { canCopyImage, copyImageFromUrl } from '$lib/platform/clipboard';
  import { canDownloadMedia, fetchMediaPath, saveMediaFile } from '$lib/platform/saveFile';
  import MediaView from './MediaView.svelte';
  import AudioPlayer from './AudioPlayer.svelte';
  import ReplyQuote, { quote } from './ReplyQuote.svelte';
  import ReactionsSheet from './ReactionsSheet.svelte';
  import { roomMemberNames } from './memberNames';
  import { timelineActionForKey, type CursorMove } from './a11y';

  import { t } from '$lib/i18n';
  interface Props {
    item: TimelineItemDto;
    prev: TimelineItemDto | null;
    /** Every picture of the album this row leads; the row then renders them as one grid. */
    album?: readonly TimelineItemDto[] | null;
    /** The row is folded into the album of an earlier row and renders nothing. */
    albumHidden?: boolean;
    /** Newly arrived message at the bottom of the feed; plays a brief entrance animation. */
    arrived?: boolean;
    /**
     * A11Y-04 message cursor: the row becomes a focusable `article` inside the conversation feed.
     * The timeline keeps it out of the tab order (`tabindex="-1"`) and moves focus between rows.
     */
    cursorable?: boolean;
    /** This row's index in the timeline data, so the timeline can focus it after scrolling to it. */
    cursorIndex?: number | null;
    /** 1-based position among the cursor rows, for aria-posinset. */
    cursorPosition?: number | null;
    /** Total cursor rows, for aria-setsize. */
    cursorCount?: number | null;
    /** Accessible name of the row: sender, time and a short preview. */
    cursorLabel?: string | null;
    /** Asks the timeline to move the cursor; the timeline owns scrolling and focus. */
    oncursormove?: (action: CursorMove, index: number) => void;
  }
  let {
    item,
    prev,
    album = null,
    albumHidden = false,
    arrived = false,
    cursorable = false,
    cursorIndex = null,
    cursorPosition = null,
    cursorCount = null,
    cursorLabel = null,
    oncursormove = undefined,
  }: Props = $props();

  // Same sender within this window continues the previous message as a compact row.
  const GROUP_MS = 7 * 60_000;
  /** Space between the body's last line and an inline time: --alloy-spacing-scale-1. */
  const TIME_GAP = 4;
  const isMessage = (i: TimelineItemDto | null) =>
    !!i && ['TextMessage', 'Media', 'Location', 'Deleted'].includes(i.content.kind);

  const kind = $derived(item.content.kind);
  const capabilities = $derived(timelineStore.capabilities);
  const hidden = $derived(albumHidden);
  const grouped = $derived(
    isMessage(item) &&
      isMessage(prev) &&
      prev!.sender === item.sender &&
      item.timestamp_millis - prev!.timestamp_millis < GROUP_MS
  );
  const layout = $derived(prefs.messageLayout);
  /** Bubbles layout: the quote is a bubble stacked above the reply, not a panel inside it. */
  const stackedReply = $derived(layout === 'bubbles' && Boolean(item.reply_to));
  const time = $derived(formatTime(item.timestamp_millis, prefs.timeFormat));
  /** Gutter avatar diameter by density. Mirrors `--alloy-spacing-avatar-size` in tokens.css. */
  const DENSITY_AVATAR_PX = { compact: 28, normal: 36, cozy: 40 } as const;
  /** Bubbles keep their own 32px metric at Normal (ADR 0013) and still tighten and loosen with density. */
  const BUBBLE_AVATAR_PX = { compact: 28, normal: 32, cozy: 36 } as const;
  const avatarSize = $derived(
    layout === 'bubbles'
      ? BUBBLE_AVATAR_PX[themeStore.density]
      : DENSITY_AVATAR_PX[themeStore.density]
  );
  /** IRC always shows the name column; bubbles omit the head on your own messages. */
  const showHead = $derived(layout === 'irc' || (!grouped && !(layout === 'bubbles' && item.is_own)));
  /** A short run of emoji renders large when the pref is on. */
  const jumbo = $derived(
    item.content.kind === 'TextMessage' && prefs.bigEmoji && isEmojiOnly(item.content.data.body)
  );
  /**
   * An attachment that is its own message draws no bubble. Every document qualifies: MediaView shows
   * the title, so the body is never a caption and the name's shape does not matter. Pictures, video
   * and stickers qualify only when they have no caption and no reply above them.
   */
  const bareMedia = $derived(
    item.content.kind === 'Media' &&
      (item.content.data.media_kind === 'file' ||
        (['image', 'video', 'sticker'].includes(item.content.data.media_kind) &&
          !item.reply_to &&
          !(item.content.data.body && !isFileName(item.content.data.body))))
  );
  const senderName = $derived(item.sender_display_name ?? item.sender);
  const failed = $derived(item.send_state.status === 'Failed');
  const sending = $derived(isPending(item));
  const canReply = $derived(capabilities?.replies === true);
  const canReact = $derived(capabilities?.reactions === true);
  const canEdit = $derived(canEditItem(item, capabilities));
  const canDelete = $derived(canDeleteForEveryone(item, capabilities));
  const canAct = $derived(!!item.event_id && (kind === 'TextMessage' || kind === 'Media' || kind === 'Location'));
  /** Pinning needs the network's support; unpinning a message that is pinned is always offered. */
  const canPin = $derived(canAct && item.send_state.status === 'Sent' && (item.pinned || capabilities?.pin_messages === true));
  const canCopy = $derived(kind === 'TextMessage');
  /** A failed send can be retried when the engine says so; queued or sending rows can be cancelled. */
  const canRetry = $derived(item.send_state.status === 'Failed' && item.send_state.data.can_retry);
  const canCancel = $derived(isPending(item) && transactionIdOf(item) !== null);
  const isImageMedia = $derived(
    item.content.kind === 'Media' &&
      ['image', 'sticker'].includes(item.content.data.media_kind)
  );
  /** Audio and voice notes render the waveform player instead of a generic file tile. */
  const audioMedia = $derived(
    item.content.kind === 'Media' &&
      (item.content.data.voice ||
        item.content.data.media_kind === 'audio' ||
        item.content.data.media_kind === 'voice')
  );
  const canCopyPicture = $derived(isImageMedia && canCopyImage());
  const highlighted = $derived(!!item.event_id && timelineStore.highlightedEventId === item.event_id);
  const selected = $derived(!!item.event_id && timelineStore.selectedIdSet.has(item.event_id));

  let rowEl = $state<HTMLElement | undefined>();
  let senderAvatarSrc = $state<string | null>(null);

  // Sender avatars are stored media: resolve them to a local file URL at the rendered size.
  $effect(() => {
    const source = item.sender_avatar;
    const px = avatarSize;
    let cancelled = false;
    senderAvatarSrc = null;
    void resolveAvatar(source, px).then((url) => {
      if (!cancelled) senderAvatarSrc = url;
    });
    return () => {
      cancelled = true;
    };
  });

  /**
   * Places the action bar against the message itself, not against its containing box: a wrapped
   * bubble makes the anchor wider than the bubble, and a row-filling flat message leaves no room
   * outside the content. Measured once when the bar is shown, never per pointer move.
   */
  let toolbarLeft = $state<number | null>(null);
  let toolbarTop = $state<number | null>(null);
  /** Compact = reply and an overflow menu only; derived on every show, never remembered. */
  let compact = $state(false);
  /** The quick reactions hang above the message unless the pane's top edge would clip them. */
  let quickBelow = $state(false);
  /**
   * Telegram's timestamp shares the body's last line when that line still has room for it and takes
   * a line of its own when it does not, or when a reaction strip owns the row under the text. The
   * measurement only sets this flag; the stylesheet owns the look.
   */
  let timeInline = $state(false);
  /** Room the inline time keeps on that last line: its measured width plus the gap before it. */
  let timeSpace = $state(0);
  /** Pending animation frame of the timestamp measurement, 0 when none is queued. */
  let measureFrame = 0;
  /** Extra passes allowed after a flip: the bubble's width changes with it, so the wrap moves. */
  let settlePasses = 0;

  $effect(() => {
    // A layout switch invalidates a measured position; the CSS fallback takes over again.
    void layout;
    toolbarLeft = null;
    toolbarTop = null;
    compact = false;
    quickBelow = false;
  });

  $effect(() => {
    // Registered here rather than in markup: the row is a container, not a widget, and the handlers
    // only exist to time the one measurement each bar needs.
    const row = rowEl;
    if (!row) return;
    const show = () => {
      placeQuickBar();
      void placeToolbar();
    };
    row.addEventListener('mouseenter', show);
    row.addEventListener('focusin', show);
    return () => {
      row.removeEventListener('mouseenter', show);
      row.removeEventListener('focusin', show);
    };
  });

  /**
   * The quick reactions hang above the message, where the conversation's top edge clips them: on a
   * message at the top of the pane the bar slid behind the header. The bar is laid out while it is
   * hidden, so its height is readable before it paints; when the space above the message cannot
   * hold it, it drops under the message instead. Measured once when the bar is shown.
   */
  function placeQuickBar() {
    const row = rowEl;
    const bar = row?.querySelector<HTMLElement>('.quick-float');
    const anchor = row?.querySelector<HTMLElement>('.message-anchor');
    if (!row || !bar || !anchor || bar.offsetHeight === 0) return;
    const gap = 4; // --alloy-spacing-scale-1, the gap the CSS keeps between the bar and the message
    // The scrollport the conversation clips against; on a viewport without one the window top is it.
    const clipTop =
      row.closest<HTMLElement>('[data-conversation-feed]')?.getBoundingClientRect().top ?? 0;
    const anchorTop = anchor.getBoundingClientRect().top;
    quickBelow = anchorTop - gap - bar.offsetHeight < clipTop + gap;
  }

  /**
   * Places the action bar against the message itself, not against its containing box: a wrapped
   * bubble makes the anchor wider than the bubble, and a row-filling message leaves no room outside
   * the content. The full bar collapses to its icon actions when the sender side has no room for it;
   * the quick reactions stay one click away in the context menu. Measured once when the bar is
   * shown, never per pointer move.
   */
  async function placeToolbar() {
    const row = rowEl;
    if (!row) return;
    const anchor = row.querySelector<HTMLElement>('.message-anchor');
    const bar = row.querySelector<HTMLElement>('.toolbar');
    const bubble = row.querySelector<HTMLElement>('.bubble');
    if (!anchor || !bar) return;
    // The CSS keeps the bar laid out while it is hidden, so its width is readable before hover paints it.
    await new Promise<void>((done) => requestAnimationFrame(() => done()));
    if (bar.offsetWidth === 0) return;

    // Which bar fits follows the current pane and is never remembered: a row first measured while
    // the pane was narrow used to stay compact after the pane grew back.
    compact = false;
    await flush();
    await new Promise<void>((done) => requestAnimationFrame(() => done()));

    const boxed = (value: string) => Number.parseFloat(value) || 0;
    const anchorRect = anchor.getBoundingClientRect();
    const rowRect = row.getBoundingClientRect();
    const rowStyle = getComputedStyle(row);
    const rowContentLeft = rowRect.left + boxed(rowStyle.paddingLeft) + boxed(rowStyle.borderLeftWidth);
    const rowContentRight = rowRect.right - boxed(rowStyle.paddingRight) - boxed(rowStyle.borderRightWidth);
    const gap = 8; // --alloy-spacing-scale-2, the same gap the CSS fallback uses
    const pinnedGap = 4; // tier C: pinned just inside the row's content edge
    const targetRect =
      layout === 'bubbles' ? (bubble?.getBoundingClientRect() ?? anchorRect) : anchorRect;
    // Own bubbles hang their actions on the left of the message; every other case puts them right.
    const mirrored = layout === 'bubbles' && item.is_own;
    const available = mirrored
      ? anchorRect.left - gap - (rowContentLeft + gap)
      : rowContentRight - gap - (anchorRect.right + gap);

    if (bar.offsetWidth > available) {
      compact = true;
      // Flush the DOM so the next measurement sees the narrow bar, not the one being replaced.
      await flush();
      await new Promise<void>((done) => requestAnimationFrame(() => done()));
    }

    const width = bar.offsetWidth;
    // Tier C: not even the compact bar fits beside the message, so it is pinned inside the row.
    const pinned = compact && width > available;
    const origin = anchorRect.left + boxed(getComputedStyle(anchor).borderLeftWidth);
    const left = pinned
      ? mirrored
        ? rowContentLeft + pinnedGap - origin
        : rowContentRight - pinnedGap - width - origin
      : mirrored
        ? Math.max(targetRect.left - origin - gap - width, rowContentLeft + gap - origin)
        : Math.min(targetRect.right - origin + gap, rowContentRight - gap - width - origin);
    toolbarLeft = Math.round(left);

    // Vertical: the bar's centre follows the message's first line, not the bubble's centre — on a
    // five-line message the centre would sit in the middle of the text. The pinned bar is the one
    // case that overlaps the message, so it hangs on the top edge and covers the corner, never the
    // first characters.
    if (layout === 'bubbles') {
      const target = bubble ?? anchor;
      const targetRect2 = target.getBoundingClientRect();
      if (pinned) {
        toolbarTop = Math.round(targetRect2.top - bar.offsetHeight + 8 - anchorRect.top);
      } else {
        const style = getComputedStyle(target);
        const line = Number.parseFloat(style.lineHeight) || Number.parseFloat(style.fontSize) * 1.4;
        const paddingTop = Number.parseFloat(style.paddingTop) || 0;
        const centre = targetRect2.top + paddingTop + line / 2;
        toolbarTop = Math.round(centre - bar.offsetHeight / 2 - anchorRect.top);
      }
    } else {
      toolbarTop = null;
    }
  }

  /**
   * Queues one timestamp measurement on the next painted frame. Repeated calls (a resize storm, a
   * content change while an observer fires) collapse into one; a flip schedules a single settle
   * pass, because the inline time also changes the bubble's own width.
   */
  function scheduleTimeMeasure(settle = false) {
    if (!settle) settlePasses = 0;
    if (measureFrame !== 0) return;
    measureFrame = requestAnimationFrame(() => {
      measureFrame = 0;
      const changed = measureTimePlacement();
      if (changed && settlePasses < 2) {
        settlePasses += 1;
        scheduleTimeMeasure(true);
        return;
      }
      settlePasses = 0;
    });
  }

  /**
   * Decides where the timestamp goes and returns whether the flag changed.
   *
   * It is measured, never guessed: the body's last rendered line comes from a Range over its last
   * text run, the time's own width from a Range over the timestamp itself (a block's rect would
   * report the whole bubble), and the room it may use from the bubble's cap. That cap lives on the
   * anchor, so a computed percentage there is already resolved against the row — which lets a
   * short message grow by the time's width instead of being forced to wrap, the way Telegram does.
   */
  function measureTimePlacement(): boolean {
    const row = rowEl;
    if (!row || layout !== 'bubbles') return setTimeInline(false);
    const bubble = row.querySelector<HTMLElement>('.bubble');
    const timeEl = row.querySelector<HTMLElement>('.bubble-time');
    const body = bubble?.querySelector<HTMLElement>('.body') ?? null;
    if (!bubble || !timeEl || !body) return setTimeInline(false);

    // A reaction strip, a pending label or a failed-retry line owns the row under the text, so the
    // time stays on its own line there (under the chips, as Telegram draws it).
    const lastFlow = Array.from(bubble.children).filter((el) => el !== timeEl).pop();
    if (
      item.content.kind !== 'TextMessage' ||
      lastFlow !== body ||
      (canReact && item.reactions.length > 0) ||
      sending ||
      failed
    ) {
      return setTimeInline(false);
    }

    const style = getComputedStyle(bubble);
    const bubbleRect = bubble.getBoundingClientRect();
    const borderLeft = Number.parseFloat(style.borderLeftWidth) || 0;
    const paddingLeft = Number.parseFloat(style.paddingLeft) || 0;
    const innerLeft = bubbleRect.left + borderLeft + paddingLeft;
    const insets =
      borderLeft + paddingLeft + (Number.parseFloat(style.borderRightWidth) || 0) + (Number.parseFloat(style.paddingRight) || 0);
    const innerWidth = bubbleRect.width - insets;
    // The cap lives on the anchor as a token percentage (`72%`, `85%` on phones). Browsers keep a
    // computed `max-width: 72%` as a percentage, so it has to be resolved here against the anchor's
    // containing block — the stack it sits in, which is the width the percentage is measured from.
    // Reading it as px (or giving up and using the hugging width) left every message on its own line.
    const anchor = bubble.closest<HTMLElement>('.message-anchor');
    const rawCap = anchor ? getComputedStyle(anchor).maxWidth.trim() : '';
    const capBox = anchor?.parentElement?.getBoundingClientRect().width ?? 0;
    let cap = Number.NaN;
    if (rawCap.endsWith('%') && capBox > 0) {
      cap = (capBox * Number.parseFloat(rawCap)) / 100 - insets;
    } else if (rawCap.endsWith('px')) {
      cap = Number.parseFloat(rawCap) - insets;
    }
    const timeWidth = timeTextWidth(timeEl);
    const ink = lastLineInk(body);
    if (!(timeWidth > 0) || !ink) return setTimeInline(false);
    // The time can only share the very last line: when the body ends in a block (a quote, a code
    // block, a trailing newline) the ink sits more than half a line above the body's bottom edge.
    const bodyStyle = getComputedStyle(body);
    const lineHeight = Number.parseFloat(bodyStyle.lineHeight) || 0;
    const bodyBottom =
      body.getBoundingClientRect().bottom - (Number.parseFloat(bodyStyle.paddingBottom) || 0);
    if (bodyBottom - ink.bottom > Math.max(4, lineHeight / 2)) return setTimeInline(false);

    const available = cap > 0 ? Math.max(cap, innerWidth) : innerWidth;
    const space = Math.ceil(timeWidth) + TIME_GAP;
    return setTimeInline(ink.right - innerLeft + space <= available + 0.5, space);
  }

  /** Sets the inline flag and the room it keeps; true when either changed. */
  function setTimeInline(next: boolean, space = timeSpace): boolean {
    if (next === timeInline && (!next || space === timeSpace)) return false;
    timeInline = next;
    if (next) timeSpace = space;
    return true;
  }

  /**
   * The last rendered line of a body: its right ink edge and its bottom. Only text runs count, because
   * the body's own box always ends at the bubble's content edge and would report a full line.
   */
  function lastLineInk(body: HTMLElement): { right: number; bottom: number } | null {
    const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let last: Text | null = null;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if ((node.textContent ?? '').trim() !== '') last = node as Text;
    }
    if (!last) return null;
    const range = document.createRange();
    range.selectNodeContents(last);
    const rects = Array.from(range.getClientRects()).filter((r) => r.width > 0 && r.height > 0);
    // The last line is the lowest rect; a trailing inline span shares its bottom and reaches further.
    let line: DOMRect | null = null;
    for (const rect of rects) {
      if (
        !line ||
        rect.bottom > line.bottom + 1 ||
        (Math.abs(rect.bottom - line.bottom) <= 1 && rect.right > line.right)
      ) {
        line = rect;
      }
    }
    return line ? { right: line.right, bottom: line.bottom } : null;
  }

  /** The timestamp's own width, delivery ticks included. */
  function timeTextWidth(timeEl: HTMLElement): number {
    const range = document.createRange();
    range.selectNodeContents(timeEl);
    return range.getBoundingClientRect().width;
  }

  /** The compact bar's overflow: the same menu right-click offers, so no action is ever unreachable. */
  function openMoreActions(button: HTMLElement) {
    const rect = button.getBoundingClientRect();
    contextMenu.open(menuItems(), { x: rect.left, y: rect.bottom }, menuOptions());
  }

  /** Opens this message's action menu anchored to the row (keyboard cursor: Enter/Space/Shift+F10). */
  function openRowMenu() {
    const items = menuItems();
    const rect = rowEl?.getBoundingClientRect();
    if (items.length === 0 || !rect) return;
    const inset = 12;
    contextMenu.open(items, { x: rect.left + inset, y: rect.bottom }, menuOptions());
  }

  /**
   * A11Y-04: while the message cursor focuses the row itself, arrows/PageUp/PageDown request a
   * cursor move from the timeline, and Enter/Space/Shift+F10 open the action menu. Escape is
   * already handled by the open menu, which returns focus to this row when it dismisses.
   */
  function onRowKeyDown(event: KeyboardEvent) {
    // Only the row is the cursor: keys pressed inside a chip, link or toolbar keep their meaning.
    if (event.target !== rowEl) return;
    const action = timelineActionForKey(event.key, {
      shift: event.shiftKey,
      alt: event.altKey,
      ctrl: event.ctrlKey,
      meta: event.metaKey,
    });
    if (!action) return;
    event.preventDefault();
    if (action === 'open-actions') {
      if (timelineStore.selecting && (event.key === 'Enter' || event.key === ' ')) {
        if (canAct && item.event_id) timelineStore.toggleSelect(item.event_id);
        return;
      }
      // Shift+F10 reaches the context-menu action; open here so Enter and Space behave the same.
      if (event.key !== 'F10') openRowMenu();
      return;
    }
    if (action === 'dismiss-actions') {
      if (contextMenu.isOpen) contextMenu.dismiss();
      return;
    }
    if (cursorIndex === null) return;
    oncursormove?.(action, cursorIndex);
  }

  /** Opens the shared emoji picker beside `anchor`; choosing an emoji toggles that reaction. */
  function openReactions(anchor: DOMRect) {
    emojiPicker.open({ anchor, onpick: (emoji) => void timelineStore.toggleReaction(item, emoji) });
  }

  /** Emoji this user already reacted with on the message; shown pressed in the quick bar. */
  const myReactions = $derived(item.reactions.filter((r) => r.by_me).map((r) => r.key));

  function reactWith(emoji: string) {
    if (!canReact) return;
    void timelineStore.toggleReaction(item, emoji);
  }

  /** Display name of a room member: one index per member list, shared by every row. */
  function memberDisplayName(userId: string): string | null {
    return roomMemberNames.lookup(membersStore.membersOf(timelineStore.roomId), userId);
  }
  /** Display name of a room member for tooltips and the who-reacted list. */
  function nameOf(userId: string): string {
    return displayNameFor(userId, null, memberDisplayName(userId));
  }

  /** Other people who have read this message of yours (the engine reports per-message readers). */
  const readers = $derived(item.is_own && item.event_id ? (timelineStore.readers.get(item.event_id) ?? []) : []);
  const showTick = $derived(
    !!capabilities?.read_receipts && prefs.showReadReceipts && item.is_own && !!item.event_id && !sending && !failed
  );
  const readByOthers = $derived(readers.length > 0);
  const readerNames = $derived(readers.map(nameOf));
  /** Stacked avatars of readers, only under your newest message and only in small rooms. */
  const seenAvatars = $derived(
    showTick &&
      readByOthers &&
      item.event_id === timelineStore.lastOwnEventId &&
      membersStore.membersOf(timelineStore.roomId).length <= 20
  );

  /**
   * Timestamp measurement. The inline/block decision follows the row's width, the layout and density
   * tokens, the body's text (its edited marker included), the reaction strip and the tick, so it is
   * re-measured when any of them changes and whenever the row is resized. Fonts and pictures settle
   * after the first paint and resize the row, which the observer catches; the fonts promise covers
   * the first settle of a row whose width does not change at all.
   */
  $effect(() => {
    const row = rowEl;
    void layout;
    void themeStore.density;
    void time;
    void showTick;
    void readByOthers;
    void item.content;
    void (canReact && item.reactions.length);
    if (!row) return;
    scheduleTimeMeasure();
    let live = true;
    void document.fonts?.ready.then(() => {
      if (live) scheduleTimeMeasure();
    });
    if (typeof ResizeObserver === 'undefined') {
      return () => {
        live = false;
      };
    }
    const observer = new ResizeObserver(() => scheduleTimeMeasure());
    observer.observe(row);
    return () => {
      live = false;
      observer.disconnect();
      if (measureFrame !== 0) cancelAnimationFrame(measureFrame);
      measureFrame = 0;
    };
  });

  // Who reacted: the sheet lists every reactor per emoji.
  let whoOpen = $state(false);
  let whoKey = $state<string | null>(null);
  function openWho(key: string | null) {
    whoKey = key;
    whoOpen = true;
  }

  // Phones: swipe right on a message to reply to it; double-tap to react with the first quick reaction.
  let swipeX = $state(0);
  let swiping = $state(false);
  const swipeOptions = $derived({
    direction: 'right' as const,
    threshold: 64,
    enabled: viewport.isPhone && canReply && canAct && !timelineStore.selecting,
    edgeGuard: 24,
    onmove: (offset: number) => {
      swiping = true;
      swipeX = offset;
    },
    onend: () => {
      swiping = false;
      swipeX = 0;
    },
    oncommit: () => {
      timelineStore.startReply(item);
      focusComposer();
    },
  });

  let burst = $state<{ x: number; y: number; emoji: string; id: number } | null>(null);
  let burstSeq = 0;
  function onDoubleTap(point: { x: number; y: number }) {
    const emoji = prefs.quickReactions[0];
    if (!viewport.isPhone || !canReact || !canAct || !emoji) return;
    const removing = myReactions.includes(emoji);
    reactWith(emoji);
    if (
      removing ||
      window.matchMedia('(prefers-reduced-motion: reduce)').matches ||
      document.documentElement.getAttribute('data-reduced-motion') === 'true'
    ) return;
    const id = ++burstSeq;
    burst = { ...point, emoji, id };
    window.setTimeout(() => {
      if (burst?.id === id) burst = null;
    }, 650);
  }

  /** A click on a hidden spoiler reveals it; every other click follows the link rules. */
  function onBodyClick(e: MouseEvent) {
    const spoiler = e.target instanceof Element ? e.target.closest<HTMLElement>(SPOILER_SELECTOR) : null;
    if (spoiler && revealSpoiler(spoiler)) {
      e.preventDefault();
      return;
    }
    interceptLinks(e);
  }

  /** Enter or Space on a focused hidden spoiler reveals it without scrolling the timeline. */
  function onBodyKeyDown(e: KeyboardEvent) {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const spoiler = e.target instanceof Element ? e.target.closest<HTMLElement>(SPOILER_SELECTOR) : null;
    if (!spoiler || spoiler.hasAttribute('data-revealed')) return;
    e.preventDefault();
    revealSpoiler(spoiler);
  }

  /** Reaction bar and mobile quick actions of the message menu. */
  function menuOptions(): MenuOptions | undefined {
    if (!canAct) return undefined;
    const bubble = rowEl?.querySelector<HTMLElement>('.bubble, .media, .body') ?? rowEl;
    const bubbleRect = bubble?.getBoundingClientRect();
    const rowRect = rowEl?.getBoundingClientRect();
    const anchor = bubbleRect
      ? {
          x: bubbleRect.left,
          y: bubbleRect.top,
          width: bubbleRect.width,
          height: bubbleRect.height,
          align: item.is_own ? ('right' as const) : ('left' as const),
        }
      : undefined;
    const spotlight = rowRect
      ? {
          x: rowRect.left,
          y: rowRect.top,
          width: rowRect.width,
          height: rowRect.height,
        }
      : undefined;

    const phoneBar: MenuItem[] = [];
    if (canReply) {
      phoneBar.push({
        id: 'reply',
        label: t('message-row-reply'),
        icon: Reply,
        onselect: () => {
          timelineStore.startReply(item);
          focusComposer();
        },
      });
    }
    if (canCopy) {
      phoneBar.push({ id: 'copy', label: t('common-copy'), icon: Copy, onselect: () => void navigator.clipboard.writeText(quote(item)) });
    } else if (canCopyPicture) {
      phoneBar.push({ id: 'copy-picture', label: t('common-copy'), icon: Copy, onselect: () => void copyPictureItem() });
    } else if (item.content.kind === 'Media' && canDownloadMedia()) {
      phoneBar.push({ id: 'download', label: t('media-view-download'), icon: Download, onselect: downloadMediaItem });
    }
    phoneBar.push({
      id: 'forward',
      label: t('selection-bar-forward'),
      icon: Forward,
      onselect: () => item.event_id && timelineStore.roomId && forwardStore.begin(timelineStore.roomId, [item.event_id]),
    });

    return {
      reactions: canReact
        ? {
            emojis: prefs.quickReactions,
            active: myReactions,
            onpick: reactWith,
            onmore: () => rowEl && openReactions(rowEl.getBoundingClientRect()),
            anchor,
          }
        : undefined,
      anchor,
      spotlight,
      phoneBar,
    };
  }

  /** Opens the sender's profile card at the pointer, or centred on the avatar when activated from the keyboard. */
  function openSenderProfile(e: MouseEvent) {
    let at = { x: e.clientX, y: e.clientY };
    if (e.detail === 0) {
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      at = { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    }
    profileCard.open(item.sender, timelineStore.roomId, at);
  }

  /** In selection mode a click anywhere on the message toggles it instead of acting on what was clicked. */
  function onRowClickCapture(e: MouseEvent) {
    if (!timelineStore.selecting || !canAct || !item.event_id) return;
    e.preventDefault();
    e.stopPropagation();
    timelineStore.toggleSelect(item.event_id);
  }

  const html = $derived(
    item.content.kind === 'TextMessage' && item.content.data.formatted_body
      ? sanitizeHtml(item.content.data.formatted_body)
      : null
  );

  /** Local file URL of a stored media object, fetched through the engine's media cache. */
  async function mediaFileUrl(source: MediaSource, mime: string | null): Promise<string> {
    const res = await client.invoke({
      action: 'GetMedia',
      params: { source, kind: 'file', mime_type: mime },
    });
    if (res.type !== 'Media') throw new Error(`unexpected response: ${res.type}`);
    return await localFileUrl(res.payload.path);
  }

  /** Saves a media message's file: native save dialog on desktop, Downloads on Android, a download in the browser. */
  function downloadMediaItem() {
    if (item.content.kind !== 'Media') return;
    const { source, mime_type, body } = item.content.data;
    void fetchMediaPath(source, mime_type)
      .then((path) => saveMediaFile(path, body || 'media', mime_type))
      .catch((err: unknown) => {
        timelineStore.setError(err);
      });
  }

  async function copyPictureItem() {
    if (item.content.kind !== 'Media') return;
    try {
      const { source, mime_type } = item.content.data;
      await copyImageFromUrl(await mediaFileUrl(source, mime_type));
    } catch (err: unknown) {
      timelineStore.setError(err);
    }
  }

  /** Context-menu entries for this message. Groups that do not apply are omitted, not disabled. */
  function menuItems(): MenuItem[] {
    const actions: MenuItem[] = [];

    if (canAct && canReply) {
      actions.push({
        id: 'reply',
        label: t('message-row-reply'),
        icon: Reply,
        onselect: () => {
          timelineStore.startReply(item);
          focusComposer();
        },
      });
    }

    if (canEdit) {
      actions.push({ id: 'edit', label: t('common-edit'), icon: Pencil, onselect: () => timelineStore.startEdit(item) });
    }

    if (canCopy) {
      actions.push({ id: 'copy-text', label: t('common-copy-text'), icon: Copy, onselect: () => void navigator.clipboard.writeText(quote(item)) });
    }
    if (canCopyPicture) {
      actions.push({ id: 'copy-picture', label: t('message-row-copy-picture'), icon: Copy, onselect: () => void copyPictureItem() });
    }
    actions.push({ id: 'copy-sender', label: t('message-row-copy-sender-id'), icon: Copy, onselect: () => void navigator.clipboard.writeText(item.sender) });

    if (item.content.kind === 'Media' && canDownloadMedia()) {
      actions.push({ id: 'download', label: t('media-view-download'), icon: Download, onselect: downloadMediaItem });
    }

    if (canAct) {
      actions.push({
        id: 'forward',
        label: t('selection-bar-forward'),
        icon: Forward,
        onselect: () => item.event_id && timelineStore.roomId && forwardStore.begin(timelineStore.roomId, [item.event_id]),
      });
    }

    if (canPin) {
      actions.push(
        item.pinned
          ? { id: 'unpin', label: t('message-row-unpin'), icon: PinOff, onselect: () => void timelineStore.setPinned(item, false) }
          : { id: 'pin', label: t('message-row-pin'), icon: Pin, onselect: () => void timelineStore.setPinned(item, true) }
      );
    }

    if (canAct && item.event_id) {
      const eventId = item.event_id;
      actions.push({ id: 'select', label: t('message-row-select'), icon: Check, onselect: () => timelineStore.beginSelect(eventId) });
    }

    if (canDelete) {
      actions.push({ separator: true });
      actions.push({ id: 'delete', label: t('common-delete'), icon: Trash2, danger: true, onselect: () => (timelineStore.pendingDelete = [item]) });
    }

    return actions;
  }
</script>

{#snippet readTicks()}
  {#if showTick}
    <span
      class="tick"
      class:read={readByOthers}
      role="img"
      aria-label={readByOthers ? t('message-row-seen-by', { names: joinNames(readerNames) }) : t('message-row-sent')}
      data-tooltip={readByOthers ? t('message-row-seen-by', { names: joinNames(readerNames) }) : t('message-row-sent')}
    >
      <Icon icon={readByOthers ? CheckCheck : Check} size={16} />
    </span>
  {/if}
{/snippet}

{#if !hidden}
  {#if item.content.kind === 'DayDivider'}
  <div class="divider"><span>{formatDay(item.content.data.timestamp_millis)}</span></div>
{:else if item.content.kind === 'System'}
  <div class="system">{item.content.data.text}</div>
{:else}
  <div
    class="row"
    class:arrived={arrived}
    class:grouped
    class:own={item.is_own}
    class:replied={stackedReply}
    class:jumbo
    class:bare={bareMedia}
    class:highlighted
    class:swiping
    class:selecting={timelineStore.selecting && canAct}
    class:selected
    onclickcapture={onRowClickCapture}
    role={cursorable ? 'article' : undefined}
    tabindex="-1"
    aria-label={cursorable ? (cursorLabel ?? undefined) : undefined}
    aria-posinset={cursorable ? (cursorPosition ?? undefined) : undefined}
    aria-setsize={cursorable ? (cursorCount ?? undefined) : undefined}
    data-row-index={cursorable ? cursorIndex : undefined}
    onkeydown={cursorable ? onRowKeyDown : undefined}
    style:--toolbar-left={toolbarLeft === null ? undefined : `${toolbarLeft}px`}
    style:--toolbar-right={toolbarLeft === null ? undefined : 'auto'}
    style:--toolbar-top={toolbarTop === null ? undefined : `${toolbarTop}px`}
    style:--bubble-time-space={timeInline ? `${timeSpace}px` : undefined}
    style:transform={swipeX > 0 ? `translateX(${swipeX}px)` : undefined}
    data-layout={layout}
    data-event-id={item.event_id ?? undefined}
    bind:this={rowEl}
    use:contextmenu={{ items: menuItems, options: menuOptions }}
    use:swipe={swipeOptions}
    use:doubleTap={onDoubleTap}
  >
    {#if swipeX > 0}
      <span class="swipe-hint" class:ready={swipeX >= 64} style:opacity={Math.min(1, swipeX / 64)} aria-hidden="true">
        <Icon icon={Reply} size={24} />
      </span>
    {/if}
    {#if timelineStore.selecting && canAct}
      <button type="button" class="select-mark" aria-label={selected ? t('message-row-deselect-message') : t('message-row-select-message')} aria-pressed={selected}>
        <span class="select-dot"><Icon icon={Check} size={16} /></span>
      </button>
    {/if}
    <div class="gutter">
      {#if layout === 'irc' || (layout === 'modern' && grouped)}
        <span class="gutter-time">{time}{@render readTicks()}</span>
      {:else if layout === 'modern' || (!grouped && !item.is_own)}
        <button type="button" class="avatar-btn" aria-label={t('message-row-show-profile', { name: senderName })} onclick={openSenderProfile}>
          <Avatar
            userId={item.sender}
            displayName={senderName}
            src={senderAvatarSrc}
            size={avatarSize}
          />
        </button>
      {/if}
    </div>

    <div class="stack">
      {#if showHead}
        <div class="head">
          <UserName userId={item.sender} displayName={item.sender_display_name} roomId={timelineStore.roomId} interactive />
          {#if layout !== 'bubbles'}<span class="ts">{time}</span>{@render readTicks()}{/if}
        </div>
      {/if}

      <div class="message-anchor">
        <div class="message-stack">
        {#if stackedReply && item.reply_to}
          <ReplyQuote replyTo={item.reply_to} stacked own={item.is_own} />
        {/if}

        <div class="bubble" class:has-reactions={canReact && item.reactions.length > 0} class:time-inline={timeInline}>
          {#if item.reply_to && !stackedReply}
            <div class="reply-slot">
              <ReplyQuote replyTo={item.reply_to} inOwnBubble={layout === 'bubbles' && item.is_own} />
            </div>
          {/if}

          {#if item.content.kind === 'TextMessage'}
            {#if html}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="body html" onclick={onBodyClick} onkeydown={onBodyKeyDown} onauxclick={interceptLinks}>{@html html}{#if item.edited}<span class="edited">{t('message-row-edited')}</span>{/if}{#if timeInline}<span class="time-space" aria-hidden="true"></span>{/if}</div>
            {:else}
              <div class="body">{item.content.data.body}{#if item.edited}<span class="edited">{t('message-row-edited')}</span>{/if}{#if timeInline}<span class="time-space" aria-hidden="true"></span>{/if}</div>
            {/if}
          {:else if item.content.kind === 'Media'}
            <div class="block">
              {#if !album}
                {#if audioMedia}
                  <AudioPlayer
                    source={item.content.data.source}
                    mimeType={item.content.data.mime_type}
                    body={item.content.data.body}
                    sizeBytes={item.content.data.size_bytes}
                    durationMs={item.content.data.duration_ms}
                    voice={item.content.data.voice}
                    ondownload={downloadMediaItem}
                  />
                {:else}
                  <MediaView
                    eventId={item.event_id}
                    source={item.content.data.source}
                    mimeType={item.content.data.mime_type}
                    body={item.content.data.body}
                    mediaKind={item.content.data.media_kind}
                    sizeBytes={item.content.data.size_bytes}
                    width={item.content.data.width}
                    height={item.content.data.height}
                    ondownload={downloadMediaItem}
                  />
                {/if}
              {/if}
              {#if album}
                <div class="album-grid">
                  {#each album as picture (picture.internal_id)}
                    {@const p = picture.content}
                    {#if p.kind === 'Media'}
                      <MediaView
                        source={p.data.source}
                        mimeType={p.data.mime_type}
                        body={p.data.body}
                        mediaKind={p.data.media_kind}
                        sizeBytes={p.data.size_bytes}
                        width={p.data.width}
                        height={p.data.height}
                      />
                    {/if}
                  {/each}
                </div>
              {/if}
              {#if item.content.data.media_kind === 'image' && item.content.data.body && !isFileName(item.content.data.body)}
                <div class="body caption">{item.content.data.body}{#if item.edited}<span class="edited">{t('message-row-edited')}</span>{/if}</div>
              {/if}
            </div>
          {:else if item.content.kind === 'Deleted'}
            <div class="body muted">{t('message-row-message-deleted')}</div>
          {:else if item.content.kind === 'Location'}
            <div class="body muted">{item.content.data.description || t('chat-location')}</div>
          {:else}
            <div class="body muted">{t('message-row-this-message-type-is-not-supported-yet')}</div>
          {/if}

          {#if item.is_own && sending}
            <div class="state sending" role="status" aria-label={t('message-row-sending')}>
              <span>{t('message-row-sending')}</span>
              {#if canCancel}
                <button type="button" class="state-cancel" onclick={() => timelineStore.cancel(item)}>{t('message-row-discard')}</button>
              {/if}
            </div>
          {:else if failed}
            <div class="failed-actions">
              <span class="err">{t('message-row-failed-to-send')}</span>
              {#if canRetry}<button type="button" onclick={() => timelineStore.retry(item)}>{t('common-retry')}</button>{/if}
              {#if transactionIdOf(item)}<button type="button" onclick={() => timelineStore.cancel(item)}>{t('message-row-discard')}</button>{/if}
            </div>
          {/if}

          {#if canReact && item.reactions.length > 0}
            <div class="reactions">
              {#each item.reactions as r (r.key)}
                <button
                  type="button"
                  class="chip"
                  class:mine={r.by_me}
                  onclick={() => void timelineStore.toggleReaction(item, r.key)}
                  aria-pressed={r.by_me}
                  aria-label={t('message-row-reaction-count', { emoji: r.key, count: r.count })}
                  data-tooltip={joinNames(r.senders.map(nameOf))}
                  use:contextmenu={() => [{ id: 'who', label: t('message-row-see-who-reacted'), icon: Users, onselect: () => openWho(r.key) }]}
                >
                  <span class="pill"><span>{r.key}</span><span class="count">{r.count}</span></span>
                </button>
              {/each}
            </div>
          {/if}

          <span class="bubble-time">{time}{@render readTicks()}</span>
          </div>
        </div>
      {#if canAct && canReact}
        <!-- Desktop: the quick reactions float over the message's top edge on hover or keyboard focus.
             Touch devices get the same bar from the long-press menu (`menuOptions().reactions`). -->
        <div class="quick-float" class:hidden={contextMenu.isOpen} class:below={quickBelow}>
          <QuickReactions
            emojis={prefs.quickReactions}
            active={myReactions}
            onpick={reactWith}
            onmore={() => rowEl && openReactions(rowEl.getBoundingClientRect())}
          />
        </div>
      {/if}
      {#if canAct}
        <div class="toolbar" class:hidden={contextMenu.isOpen} role="toolbar" aria-label={t('message-row-message-actions')}>
          {#if canReply}
            <button
              type="button"
              aria-label={t('message-row-reply')}
              title={t('message-row-reply')}
              onclick={() => {
                timelineStore.startReply(item);
                focusComposer();
              }}
            >
              <Icon icon={Reply} size={16} />
            </button>
          {/if}
          {#if !compact}
            {#if canEdit}
              <button type="button" aria-label={t('common-edit')} title={t('common-edit')} onclick={() => timelineStore.startEdit(item)}>
                <Icon icon={Pencil} size={16} />
              </button>
            {/if}
            {#if canDelete}
              <button type="button" aria-label={t('common-delete')} title={t('common-delete')} onclick={() => (timelineStore.pendingDelete = [item])}>
                <Icon icon={Trash2} size={16} />
              </button>
            {/if}
          {:else}
            <!-- Compact folds edit and delete into the menu right-click already offers. -->
            <button
              type="button"
              aria-label={t('message-row-more-actions')}
              title={t('message-row-more-actions')}
              aria-haspopup="menu"
              onclick={(e) => openMoreActions(e.currentTarget as HTMLElement)}
            >
              <Icon icon={Ellipsis} size={16} />
            </button>
          {/if}
        </div>

      {/if}
      </div>
      {#if seenAvatars}
        <div class="seen" data-tooltip={t('message-row-seen-by', { names: joinNames(readerNames) })}>
          {#each readers.slice(0, 3) as userId (userId)}
            <Avatar {userId} displayName={memberDisplayName(userId)} size={16} />
          {/each}
          {#if readers.length > 3}<span class="seen-more">+{readers.length - 3}</span>{/if}
        </div>
      {/if}
    </div>

  </div>
  {#if whoOpen}
    <ReactionsSheet {item} open={whoOpen} initialKey={whoKey} onclose={() => (whoOpen = false)} />
  {/if}
  {#if burst}
    <span class="burst" style:left="{burst.x}px" style:top="{burst.y}px" aria-hidden="true" use:portal>{burst.emoji}</span>
  {/if}
{/if}
{/if}

<style>
  .row {
    position: relative;
    display: flex;
    align-items: flex-start;
    margin: 0 var(--alloy-layout-row-inset);
    /* Half the token per side keeps Normal at the previous rhythm; Compact and Cozy scale with it. */
    padding: calc(var(--alloy-spacing-message-padding) / 2) var(--alloy-layout-row-pad-x);
    border-radius: var(--alloy-radii-md);
    min-width: 0;
  }
  .row:not(.grouped) {
    padding-top: var(--alloy-spacing-message-padding);
  }
  /* Keyboard focus only: a click that leaves focus on a chip or a link must not keep the row lit
     once the pointer has moved away, so the tint follows `:focus-visible`, not `:focus-within`. */
  .row:is(:focus-visible, :has(:global(:focus-visible))) {
    background: var(--alloy-color-surface-hover);
  }
  @media (hover: hover) {
    .row:hover {
      background: var(--alloy-color-surface-hover);
    }
    /* Bubbles are the surfaces: the row itself stays transparent (the delete/selection tints still show). */
    .row[data-layout='bubbles']:hover:not(.selected):not(.highlighted) {
      background: transparent;
    }
  }
  .row[data-layout='bubbles']:is(:focus-visible, :has(:focus-visible)):not(.selected):not(.highlighted) {
    background: transparent;
  }
  .row.highlighted {
    background: var(--alloy-color-accent-subtle);
    transition:
      background-color var(--alloy-motion-duration-normal) ease-out,
      box-shadow var(--alloy-motion-duration-normal) ease-out;
  }
  /* A message that mentions you carries an accent edge. */
  /* Multi-select: a round check sits at the left edge and a tap anywhere on the message toggles it. */
  .row.selecting {
    cursor: pointer;
    padding-left: calc(var(--alloy-layout-row-pad-x) + 44px);
  }
  .row.selected {
    background: var(--alloy-color-accent-subtle);
  }
  .select-mark {
    position: absolute;
    top: 0;
    left: 0;
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    padding: 0;
    border: 0;
    background: transparent;
    cursor: pointer;
  }
  .select-dot {
    display: grid;
    place-items: center;
    width: 24px;
    height: 24px;
    border: 2px solid var(--alloy-color-border-prominent);
    border-radius: var(--alloy-radii-full);
    color: transparent;
  }
  .row.selected .select-dot {
    border-color: var(--alloy-color-accent-fill);
    background: var(--alloy-color-accent-fill);
    color: var(--alloy-color-text-on-accent);
  }
  /* Phone swipe-to-reply: the row follows the finger and springs back on release. */
  .row {
    transition: transform var(--alloy-motion-duration-normal) ease-out;
  }
  .row.swiping {
    transition: none;
  }
  .swipe-hint {
    position: absolute;
    top: 50%;
    left: calc(-1 * var(--alloy-spacing-scale-8));
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-muted);
    translate: 0 -50%;
    pointer-events: none;
  }
  .swipe-hint.ready {
    background: var(--alloy-color-accent-subtle);
    color: var(--alloy-color-accent-primary);
  }
  .tick {
    display: inline-flex;
    margin-left: var(--alloy-spacing-scale-1);
    vertical-align: middle;
    color: var(--alloy-color-text-muted);
  }
  .tick.read {
    color: var(--alloy-color-accent-primary);
  }
  .seen {
    display: flex;
    align-items: center;
    align-self: flex-end;
    margin-top: 2px;
  }
  .seen > :global(* + *) {
    margin-left: -6px; /* token-audit: overlaps the avatar rings in the read-receipt stack */
  }
  .seen > :global(*) {
    border-radius: var(--alloy-radii-full);
    box-shadow: 0 0 0 2px var(--alloy-color-surface-canvas);
  }
  .seen-more {
    margin-left: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-muted);
  }
  .burst {
    position: fixed;
    z-index: 120;
    font-size: 56px;
    line-height: 1;
    pointer-events: none;
    transform: translate(-50%, -50%);
    animation: alloy-burst 600ms ease-out forwards;
  }
  @keyframes alloy-burst {
    0% {
      opacity: 0;
      scale: 0.3;
    }
    30% {
      opacity: 1;
      scale: 1.25;
    }
    100% {
      opacity: 0;
      scale: 1;
      translate: 0 -28px;
    }
  }
  .gutter {
    flex: none;
    width: 56px;
    display: flex;
    justify-content: center;
  }
  .gutter-time {
    padding-top: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    opacity: 0;
  }
  .row:hover .gutter-time,
  .row:is(:focus-visible, :has(:focus-visible)) .gutter-time {
    opacity: 1;
  }
  .stack {
    position: relative;
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: var(--alloy-spacing-scale-2);
    min-width: 0;
  }
  .ts {
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .body {
    min-width: 0;
    font-size: var(--alloy-typography-size-base);
    color: var(--alloy-color-text-primary);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    line-height: var(--alloy-typography-line-height-normal);
  }
  .body.html {
    white-space: normal;
  }
  .body.html :global(p) {
    margin: 0;
  }
  .body.html :global(p + p) {
    margin-top: 0.5em;
  }
  .body.html :global(pre) {
    margin: var(--alloy-spacing-scale-1) 0;
    padding: var(--alloy-spacing-scale-3);
    background: var(--alloy-color-surface-subtle);
    border-radius: var(--alloy-radii-lg);
    overflow-x: auto;
  }
  .body.html :global(pre) :global(code) {
    padding: 0;
    background: none;
    border-radius: 0;
  }
  .body.html :global(code) {
    font-family: var(--alloy-typography-font-family-mono);
    font-size: 0.92em;
    padding: 0 var(--alloy-spacing-scale-1);
    background: var(--alloy-color-surface-subtle);
    border-radius: var(--alloy-radii-sm);
  }
  .body.html :global(a:not(.alloy-pill)) {
    color: var(--alloy-color-accent-primary);
    text-decoration: underline;
  }
  /* A Matrix mention is a person, not a URL: the sanitizer marks the link and this draws the chip. */
  .body.html :global(a.alloy-pill) {
    color: var(--alloy-color-accent-primary);
    text-decoration: none;
    background: var(--alloy-color-accent-subtle);
    border-radius: var(--alloy-radii-full);
    padding: 0 var(--alloy-spacing-scale-2);
  }
  .body.html :global(span[data-mx-spoiler]:not([data-revealed])) {
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-surface-active);
    color: transparent;
    text-shadow: 0 0 8px var(--alloy-color-text-primary);
    cursor: pointer;
    user-select: none;
  }
  .body.html :global(span[data-mx-spoiler]:not([data-revealed])) :global(*) {
    color: transparent;
    text-decoration-color: transparent;
    text-shadow: 0 0 8px var(--alloy-color-text-primary);
  }
  .body.html :global(span[data-mx-spoiler]:not([data-revealed])) :global(a) {
    pointer-events: none;
  }
  .body.html :global(span[data-mx-spoiler]:focus-visible) {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }
  .body.html :global(blockquote) {
    margin: var(--alloy-spacing-scale-1) 0;
    padding-left: var(--alloy-spacing-scale-3);
    border-left: 3px solid var(--alloy-color-border-prominent);
    color: var(--alloy-color-text-secondary);
  }
  .caption {
    margin-top: var(--alloy-spacing-scale-1);
  }
  .muted {
    font-style: italic;
    color: var(--alloy-color-text-muted);
  }
  .edited {
    margin-left: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-muted);
    white-space: nowrap;
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    width: fit-content;
    margin-top: var(--alloy-spacing-scale-1);
    padding: 2px var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-status-sending-bg);
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-text-primary);
  }
  .state-cancel {
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--alloy-color-text-secondary);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  /* A pending echo has no byte progress to show, so the label breathes to prove the row is alive. */
  .state.sending {
    animation: sending-pulse 1.6s ease-in-out infinite;
  }
  @keyframes sending-pulse {
    0%,
    100% {
      opacity: 0.65;
    }
    50% {
      opacity: 1;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .state.sending {
      animation: none;
      opacity: 0.9;
    }
  }
  .failed-actions {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    width: fit-content;
    margin-top: var(--alloy-spacing-scale-1);
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-status-failed-bg);
    color: var(--alloy-color-text-primary);
    font-size: var(--alloy-typography-size-xs);
  }
  .err {
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-status-error);
  }
  .failed-actions button {
    background: none;
    border: 0;
    color: var(--alloy-color-status-error);
    cursor: pointer;
    padding: 2px 0;
    font: inherit;
    text-decoration: underline;
  }
  .reactions {
    /* Height of one chip's tap area; the pill inside is smaller on phones. */
    --chip-box: 24px;
    display: flex;
    flex-wrap: wrap;
    gap: var(--alloy-spacing-scale-1);
    margin-top: var(--alloy-spacing-scale-1);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    min-height: var(--chip-box);
    padding: 0;
    border: 0;
    background: none;
    color: var(--alloy-color-text-primary);
    font: inherit;
    font-size: var(--alloy-typography-size-sm);
    cursor: pointer;
  }
  .pill {
    display: inline-flex;
    gap: var(--alloy-spacing-scale-1);
    align-items: center;
    padding: 2px var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    border: 1px solid var(--alloy-color-border-subtle);
    /* Opaque: a reaction is read at a glance, and it floats half over the bubble, so it cannot
       borrow the surface behind it. */
    background: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-primary);
    line-height: var(--alloy-typography-line-height-normal);
  }
  @media (hover: hover) {
    .chip:hover .pill {
      background: var(--alloy-color-surface-hover);
    }
  }
  .chip.mine .pill {
    border-color: var(--alloy-color-accent-primary);
    background: var(--alloy-color-accent-subtle);
  }
  /* On the accent bubble the chip keeps its own solid plate; only the edge picks up the accent so
     it still belongs to the message. */
  .row.own[data-layout='bubbles'] .pill {
    border-color: color-mix(
      in srgb,
      var(--alloy-color-accent-primary) 45%,
      var(--alloy-color-border-subtle)
    );
    background: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-primary);
  }
  .count {
    color: var(--alloy-color-text-secondary);
    font-variant-numeric: tabular-nums;
  }
  .toolbar {
    position: absolute;
    top: calc(-1 * var(--alloy-spacing-scale-3));
    right: var(--alloy-spacing-scale-4);
    /* Laid out but invisible: the placement is measured from the full bar's width, and `display`
       cannot transition, so the bar fades and rises instead of popping in. */
    display: flex;
    opacity: 0;
    visibility: hidden;
    translate: 0 4px;
    transition:
      opacity 80ms cubic-bezier(0.4, 0, 1, 1),
      visibility 0s linear 80ms;
    align-items: center;
    gap: 2px;
    padding: 3px;
    background: var(--alloy-glass-fill-strong);
    border: 1px solid var(--alloy-glass-rim);
    border-radius: var(--alloy-radii-full);
    box-shadow: var(--alloy-glass-shadow-soft);
    z-index: 2;
  }

  /* Actions belong to the message, not to the row: the anchor is sized to the content, so the
     toolbar sits just outside the message's top corner instead of at the far right of a wide row.
     Flat layouts draw no bubble, so their content block is the text body or the attachment card. */
  .message-anchor {
    display: contents;
  }
  .row[data-layout='bubbles'] .message-anchor {
    position: relative;
    display: block;
    width: fit-content;
    /* The cap belongs here, not on the bubble: in a shrink-to-fit box a 72% child resolves against
       the anchor's own intrinsic width, so a short message was capped at 72% of its own text and
       wrapped into a narrow column, growing every row and stalling the history backfill. */
    max-width: var(--alloy-bubble-max-width);
  }
  .row[data-layout='bubbles'] .message-anchor .bubble {
    /* The anchor already caps the width. A percentage here would resolve against the anchor's own
       intrinsic width and collapse every short message to its narrowest word. */
    max-width: none;
  }
  .row[data-layout='bubbles'] .toolbar {
    /* The measured first-line centre; the calc is the pre-measurement fallback. */
    top: var(--toolbar-top, calc(-1 * var(--alloy-spacing-scale-3)));
    right: var(--toolbar-right, auto);
    left: var(--toolbar-left, calc(100% + var(--alloy-spacing-scale-2)));
  }
  .row.own[data-layout='bubbles'] .toolbar {
    left: var(--toolbar-left, auto);
    right: var(--toolbar-right, calc(100% + var(--alloy-spacing-scale-2)));
  }
  /* Flat layouts: the content block hugs its text, so the bar attaches 8px after the content and
     level with its first line. Own messages are left-aligned there too, so the bar stays on the
     right; only the bubbles layout mirrors it. --toolbar-* is the measured position. */
  .row:not([data-layout='bubbles']) .message-anchor {
    position: relative;
    display: block;
    width: fit-content;
    max-width: 100%;
  }
  .row.arrived .message-anchor {
    animation: alloy-msg-arrive var(--alloy-motion-duration-normal) var(--alloy-motion-easing-enter, ease-out) backwards;
  }
  @keyframes alloy-msg-arrive {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .row.arrived .message-anchor {
      animation: none;
    }
  }
  :global(:root[data-reduced-motion='true']) .row.arrived .message-anchor {
    animation: none;
  }
  .row:not([data-layout='bubbles']) .toolbar {
    top: 0;
    right: var(--toolbar-right, auto);
    left: var(--toolbar-left, calc(100% + var(--alloy-spacing-scale-2)));
  }
  @media (min-width: 900px) and (hover: hover) {
    .row:hover .toolbar {
      opacity: 1;
      visibility: visible;
      translate: 0 0;
      /* Enter: decelerate in 120ms, no delay (a delay reads as lag). Exit stays opacity-only so the
         bar does not slide out from under a pointer that is leaving. */
      transition:
        opacity 120ms cubic-bezier(0.2, 0, 0, 1),
        translate 120ms cubic-bezier(0.2, 0, 0, 1),
        visibility 0s;
    }
  }
  /* A11Y-04 message cursor: the focused row is the conversation's keyboard position, so it carries
     a visible ring in every layout, and its action bar is reachable without a pointer even on a
     viewport where the hover reveal does not apply. :focus-visible keeps a pointer click quiet. */
  .row:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
  }
  .row:focus-visible .toolbar,
  .row:has(:global(:focus-visible)) .toolbar {
    opacity: 1;
    visibility: visible;
    translate: 0 0;
    transition:
      opacity 120ms cubic-bezier(0.2, 0, 0, 1),
      translate 120ms cubic-bezier(0.2, 0, 0, 1),
      visibility 0s;
  }
  @media (prefers-reduced-motion: reduce) {
    .toolbar,
    .row:hover .toolbar,
    .row:has(:global(:focus-visible)) .toolbar,
    .row:focus-visible .toolbar {
      translate: none;
      transition:
        opacity 1ms linear,
        visibility 0s;
    }
  }
  /* The open context menu already carries every action, and the bar would sit over its reaction
     strip; an invisible-but-laid-out bar must not cover a menu either. */
  .toolbar.hidden {
    display: none;
  }
  /* The quick reactions hang over the message's top edge, on the inner side of the bubble (the side
     the text starts from), and reveal with the toolbar. Laid out while hidden, like the toolbar. */
  .quick-float {
    position: absolute;
    bottom: calc(100% + var(--alloy-spacing-scale-1));
    left: 0;
    display: flex;
    opacity: 0;
    visibility: hidden;
    translate: 0 4px;
    transition:
      opacity 80ms cubic-bezier(0.4, 0, 1, 1),
      visibility 0s linear 80ms;
    padding: 3px;
    background: var(--alloy-glass-fill-strong);
    border: 1px solid var(--alloy-glass-rim);
    border-radius: var(--alloy-radii-full);
    box-shadow: var(--alloy-glass-shadow-soft);
    z-index: 2;
  }
  .row.own[data-layout='bubbles'] .quick-float {
    left: auto;
    right: 0;
  }
  /* Measured: a message at the top of the pane has no room above it, so the bar opens downwards
     instead of sliding behind the header. */
  .quick-float.below {
    top: calc(100% + var(--alloy-spacing-scale-1));
    bottom: auto;
  }
  .quick-float.hidden {
    display: none;
  }
  @media (min-width: 900px) and (hover: hover) {
    .row:hover .quick-float {
      opacity: 1;
      visibility: visible;
      translate: 0 0;
      transition:
        opacity 120ms cubic-bezier(0.2, 0, 0, 1),
        translate 120ms cubic-bezier(0.2, 0, 0, 1),
        visibility 0s;
    }
  }
  .row:focus-visible .quick-float,
  .row:has(:global(:focus-visible)) .quick-float {
    opacity: 1;
    visibility: visible;
    translate: 0 0;
    transition:
      opacity 120ms cubic-bezier(0.2, 0, 0, 1),
      translate 120ms cubic-bezier(0.2, 0, 0, 1),
      visibility 0s;
  }
  /* Touch: no hover to reveal it, and the long-press menu already offers the same bar. */
  @media (pointer: coarse) {
    .quick-float {
      display: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .quick-float,
    .row:hover .quick-float,
    .row:has(:global(:focus-visible)) .quick-float,
    .row:focus-visible .quick-float {
      translate: none;
      transition:
        opacity 1ms linear,
        visibility 0s;
    }
  }
  .toolbar > button {
    display: inline-grid;
    place-items: center;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    transition:
      background-color var(--alloy-motion-duration-fast) ease,
      color var(--alloy-motion-duration-fast) ease,
      transform var(--alloy-motion-duration-instant, 75ms) ease;
  }
  @media (hover: hover) {
    .toolbar > button:hover {
      background: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }
  .toolbar > button:active:not(:disabled) {
    transform: scale(0.95);
  }
  .toolbar button:focus-visible,
  .failed-actions button:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }
  .chip:focus-visible {
    outline: none;
  }
  .chip:focus-visible .pill {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }
  .avatar-btn {
    display: inline-grid;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-full);
    background: none;
    cursor: pointer;
  }
  .avatar-btn:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  .divider {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    /* 16px above the date, 8px below: the same 8pt rhythm as the rows around it. */
    padding: var(--alloy-spacing-scale-4) var(--alloy-spacing-scale-4) var(--alloy-spacing-scale-2);
  }
  /* A date is a rule across the conversation, not another floating chip. */
  .divider::before,
  .divider::after {
    content: '';
    flex: 1;
    height: 1px;
    background: linear-gradient(90deg, transparent, var(--alloy-chat-rim));
  }
  .divider::after {
    background: linear-gradient(90deg, var(--alloy-chat-rim), transparent);
  }
  .divider span {
    padding: 0;
    border: 0;
    background: none;
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-semibold);
    letter-spacing: 0.16em;
    text-transform: uppercase;
    color: var(--alloy-color-text-muted);
    white-space: nowrap;
  }
  .system {
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-4);
    text-align: center;
    font-size: var(--alloy-typography-size-sm);
    color: var(--alloy-color-text-muted);
  }

  /* Message layouts. Bubbles is the default (ADR 0013); modern and IRC stay available in prefs. */
  .bubble {
    display: contents;
  }
  .bubble-time {
    display: none;
  }
  .block {
    min-width: 0;
  }
  .row.jumbo .body {
    font-size: 2.5em;
    line-height: 1.2;
  }

  .row[data-layout='irc'] {
    --irc-name-width: 9rem;
  }
  .row[data-layout='irc'] .gutter {
    width: 4.5rem;
  }
  .row[data-layout='irc'] .gutter-time {
    padding-top: 0;
    opacity: 1;
  }
  .row[data-layout='irc'] .stack {
    flex-direction: row;
    flex-wrap: wrap;
    align-items: baseline;
  }
  .row[data-layout='irc'] .head {
    flex: 0 0 var(--irc-name-width);
    min-width: 0;
    overflow: hidden;
    padding-right: var(--alloy-spacing-scale-2);
  }
  .row[data-layout='irc'] .ts {
    display: none;
  }
  .row[data-layout='irc'] .body {
    flex: 1 1 0;
    min-width: 0;
  }
  .row[data-layout='irc'] .reply-slot,
  .row[data-layout='irc'] .block,
  .row[data-layout='irc'] .state,
  .row[data-layout='irc'] .failed-actions,
  .row[data-layout='irc'] .reactions {
    flex: 0 0 calc(100% - var(--irc-name-width));
    margin-left: var(--irc-name-width);
    min-width: 0;
  }

  /* A quote rendered inside the message is a flat card, never a second surface: the quoted sender's
     colour is a 2px start border, the fill is at most the subtle surface, and the excerpt stays on
     two lines. The stacked reply variant keeps its own anatomy above the bubble. */
  .row .reply-slot :global(.reply-quote) {
    gap: 2px;
    margin: 0 0 var(--alloy-spacing-scale-1) 0;
    padding: var(--alloy-spacing-scale-2);
    border-left: 2px solid var(--quote-border-color, var(--alloy-color-border-prominent));
    border-radius: var(--alloy-bubble-radius-nested);
    background: var(--alloy-color-surface-subtle);
  }
  .row .reply-slot :global(.reply-quote .sender),
  .row .reply-slot :global(.reply-quote .excerpt) {
    font-size: var(--alloy-typography-size-xs);
  }

  .row[data-layout='bubbles'] {
    /* Normal reproduces ADR 0013's 2px rhythm; Compact and Cozy scale it with the density token. */
    padding-top: calc(var(--alloy-spacing-message-padding) / 4);
    padding-bottom: calc(var(--alloy-spacing-message-padding) / 4);
  }
  /* A new sender group starts a new breath; messages inside one group stay tight (ADR 0013). */
  .row[data-layout='bubbles']:not(.grouped) {
    padding-top: calc(var(--alloy-spacing-message-padding) * 1.5);
  }
  .row[data-layout='bubbles'] .gutter {
    width: 40px;
  }
  .row.own[data-layout='bubbles'] .gutter {
    display: none;
  }
  .row[data-layout='bubbles'] .stack {
    align-items: flex-start;
  }
  .row.own[data-layout='bubbles'] .stack {
    align-items: flex-end;
  }
  /* A replied message stacks header, quote card and reply bubble as three separately rounded
     surfaces. Nothing is glued and no width is shared: each hugs its content and the sender edge
     aligns, so a short reply beside a long quote does not open a notch. */
  .row[data-layout='bubbles'] .message-stack {
    display: contents;
  }
  .row.replied[data-layout='bubbles'] .message-stack {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--alloy-spacing-scale-1);
    width: fit-content;
    /* The anchor holds the 72% cap, and the stack must take it: with `none`, an unbreakable name
       (a long file title) sized the stack to its own content past the anchor, over the pane. */
    max-width: 100%;
    min-width: 0;
  }
  .row.own.replied[data-layout='bubbles'] .message-stack {
    align-items: flex-end;
  }
  .row.replied[data-layout='bubbles'] .message-stack .bubble {
    width: fit-content;
    max-width: 100%;
  }
  .row[data-layout='bubbles'] .head {
    margin-bottom: 2px;
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-tight);
  }
  /* A definite width, like a single picture's frame. It must not contain a percentage: `min(400px,
     100%)` is resolved from the content when the message box is sized, and the pictures' natural
     widths then make the bubble as wide as its cap with the grid sitting at one side of it. The
     percentage lives in max-width, which only shrinks the grid on a narrow screen. */
  .album-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 2px;
    width: 400px;
    max-width: 100%;
  }
  .row[data-layout='bubbles'] .bubble {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-width: var(--alloy-bubble-max-width);
    padding: var(--alloy-spacing-bubble-y) var(--alloy-spacing-bubble-x);
    border: 1px solid transparent;
    border-radius: var(--alloy-bubble-radius);
    background: var(--alloy-bubble-other-surface);
    color: var(--alloy-color-bubble-other-text);
  }
  /* Own bubble (ADR 0023): flat light Copper tint with Ink text (warm Copper with Paper text in
     dark), never a gradient or glass bead. A document takes MediaView's own raised surface, the
     same on both sides. */
  .row.own[data-layout='bubbles'] .bubble {
    border-color: transparent;
    background: var(--alloy-color-bubble-own-background);
    color: var(--alloy-color-bubble-own-text);
    box-shadow: none;
    --audio-play-bg: var(--alloy-color-bubble-own-text);
    --audio-play-fg: var(--alloy-color-bubble-own-background);
    --audio-wave-played: var(--alloy-color-bubble-own-text);
  }
  /* Own bubbles end where the composer ends: the stack aligns the anchor to its right edge, and the
     auto margins keep the replied column on that edge when the quote and bubble share one column. */
  .row.own[data-layout='bubbles'] .bubble,
  .row.own.replied[data-layout='bubbles'] .message-stack {
    margin-left: auto;
  }
  .row[data-layout='bubbles'] .bubble .edited,
  .row[data-layout='bubbles'] .bubble .muted,
  .row[data-layout='bubbles'] .bubble .state {
    opacity: 0.82;
  }
  .row.own[data-layout='bubbles'] .body.html :global(a:not(.alloy-pill)) {
    color: inherit;
  }
  /* On the sender's own blue bubble a chip cut from the canvas reads as a mistake, so the plate is
     made from the bubble's own text colour instead. */
  .row.own[data-layout='bubbles'] .body.html :global(a.alloy-pill) {
    color: var(--alloy-color-bubble-own-text);
    background: color-mix(in srgb, var(--alloy-color-bubble-own-text) 18%, transparent);
  }
  /* Reactions sit on the bottom edge of the bubble, half over it, as in Messenger. Their inner half
     is the message's last band, so the time's own line starts under the chips instead of on top of
     them: the bubble keeps half a chip box more padding at the bottom. */
  .row[data-layout='bubbles'] .bubble.has-reactions {
    margin-bottom: var(--alloy-spacing-scale-3);
    padding-bottom: calc(var(--alloy-spacing-bubble-y) + var(--alloy-spacing-scale-3));
  }
  .row[data-layout='bubbles'] .reactions {
    position: absolute;
    left: var(--alloy-spacing-scale-2);
    bottom: calc(var(--chip-box) / -2);
    flex-wrap: nowrap;
    margin: 0;
    z-index: 1;
  }
  .row.own[data-layout='bubbles'] .reactions {
    left: auto;
    right: var(--alloy-spacing-scale-2);
  }
  /* The sender side is the side of the avatar: left for received messages, right for own ones. Its
     corners tighten to the tail radius, so the small corner marks who sent the message even on a
     single message, and a run from one person merges into one column (the joined spine) rather than
     a stack of separately rounded cards. */
  .row[data-layout='bubbles']:not(.own) .bubble {
    border-bottom-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.own[data-layout='bubbles'] .bubble {
    border-bottom-right-radius: var(--alloy-bubble-radius-tail);
  }
  .row.grouped[data-layout='bubbles']:not(.own) .bubble {
    border-top-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.grouped.own[data-layout='bubbles'] .bubble {
    border-top-right-radius: var(--alloy-bubble-radius-tail);
  }
  /* In a group the first card of the stack carries the tight outer corner, not the bubble: the
     quote card is what sits at the top, and the bubble keeps its own full radius below it. */
  .row.replied.grouped[data-layout='bubbles'] .bubble {
    border-top-left-radius: var(--alloy-bubble-radius);
    border-top-right-radius: var(--alloy-bubble-radius);
  }
  .row.grouped[data-layout='bubbles']:not(.own) :global(.reply-quote.stacked) {
    border-top-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.grouped.own[data-layout='bubbles'] :global(.reply-quote.stacked) {
    border-top-right-radius: var(--alloy-bubble-radius-tail);
  }
  /* Two replied messages in a group need air between the stacks; plain bubbles may sit closer. */
  .row.replied.grouped[data-layout='bubbles'] {
    padding-top: max(calc(var(--alloy-spacing-message-padding) / 2), var(--alloy-spacing-scale-2));
  }
  /* The time is always present: showing it only on hover grew the bubble and shifted every message below. */
  .row[data-layout='bubbles'] .bubble-time {
    display: block;
    /* A line of its own under the body, so it never sits over the last line of text. */
    margin-top: var(--alloy-spacing-scale-1);
    text-align: right;
    font-size: var(--alloy-typography-size-xs);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    color: var(--alloy-color-text-muted);
  }
  /* Telegram's inline time: the measured class lifts it out of the flow to the bubble's bottom-right
     corner, where the spacer inside the body has already kept the last line clear of it. */
  .row[data-layout='bubbles'] .bubble.time-inline .bubble-time {
    position: absolute;
    right: var(--alloy-spacing-bubble-x);
    bottom: var(--alloy-spacing-bubble-y);
    margin-top: 0;
    line-height: var(--alloy-typography-line-height-normal);
  }
  /* The room the inline time keeps on that line, set from the measurement. An inline-block rather
     than a float: it joins the line the measurement cleared without re-wrapping the text above it,
     and it makes a bubble that hugs one short line grow by the time's width, as Telegram's does. */
  .time-space {
    display: inline-block;
    width: var(--bubble-time-space, 0);
    height: 0;
    vertical-align: baseline;
  }
  /* Ticks follow the timestamp's muted token; on the own bubble they take the bubble's own text. */
  .row[data-layout='bubbles'] .bubble-time .tick {
    color: var(--alloy-color-text-muted);
  }
  .row[data-layout='bubbles'] .bubble-time .tick.read {
    color: var(--alloy-color-accent-primary);
  }
  .row.own[data-layout='bubbles'] .bubble-time {
    color: var(--alloy-bubble-own-meta);
  }
  /* Ticks carry their own colour, so they would otherwise stay muted (or accent) on the own blue.
     The icon already distinguishes sent from read; the colour only has to be legible. */
  .row.own[data-layout='bubbles'] .bubble-time .tick,
  .row.own[data-layout='bubbles'] .bubble-time .tick.read {
    color: var(--alloy-color-bubble-own-text);
  }
  /* A bare attachment draws no bubble, so its time sits on the wallpaper: the own bubble's derived
     82% tint was mixed against a fill that is not there, and a read tick must not become Copper
     text on Paper (1.90:1). Both sides use the canvas meta token. */
  .row.bare[data-layout='bubbles'] .bubble-time,
  .row.bare[data-layout='bubbles'] .bubble-time .tick,
  .row.bare[data-layout='bubbles'] .bubble-time .tick.read {
    color: var(--alloy-color-text-muted);
  }
  .row.jumbo[data-layout='bubbles'] .bubble,
  .row.bare[data-layout='bubbles'] .bubble {
    padding: 0;
    border: 0;
    background: none;
  }
  /* A picture-only message draws no bubble, so its attachment card becomes the message surface: it
     takes the bubble radius and the same sender-side tail, or a photo would not identify its sender
     the way a text bubble does. A card nested inside a bubble keeps the smaller nested radius. */
  .row.bare[data-layout='bubbles'] .message-anchor :global(.frame),
  .row.bare[data-layout='bubbles'] .message-anchor :global(.file),
  .row.bare[data-layout='bubbles'] .message-anchor :global(.album) {
    border-radius: var(--alloy-bubble-radius);
  }
  .row.bare[data-layout='bubbles']:not(.own) .message-anchor :global(.frame),
  .row.bare[data-layout='bubbles']:not(.own) .message-anchor :global(.file),
  .row.bare[data-layout='bubbles']:not(.own) .message-anchor :global(.album) {
    border-bottom-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.bare.own[data-layout='bubbles'] .message-anchor :global(.frame),
  .row.bare.own[data-layout='bubbles'] .message-anchor :global(.file),
  .row.bare.own[data-layout='bubbles'] .message-anchor :global(.album) {
    border-bottom-right-radius: var(--alloy-bubble-radius-tail);
  }
  .row.bare.grouped[data-layout='bubbles']:not(.own) .message-anchor :global(.frame),
  .row.bare.grouped[data-layout='bubbles']:not(.own) .message-anchor :global(.file),
  .row.bare.grouped[data-layout='bubbles']:not(.own) .message-anchor :global(.album) {
    border-top-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.bare.grouped.own[data-layout='bubbles'] .message-anchor :global(.frame),
  .row.bare.grouped.own[data-layout='bubbles'] .message-anchor :global(.file),
  .row.bare.grouped.own[data-layout='bubbles'] .message-anchor :global(.album) {
    border-top-right-radius: var(--alloy-bubble-radius-tail);
  }
  /* Modern and IRC draw no bubble, so a bare picture is the message surface itself and takes the
     bubble radius there too. No tail: those rows have no bubble corner to shape, and the sender is
     already read from the avatar gutter. */
  .row.bare:not([data-layout='bubbles']) .message-anchor :global(.frame),
  .row.bare:not([data-layout='bubbles']) .message-anchor :global(.file),
  .row.bare:not([data-layout='bubbles']) .message-anchor :global(.album) {
    border-radius: var(--alloy-bubble-radius);
  }
  .row.highlighted[data-layout='bubbles'] .bubble {
    box-shadow: 0 0 0 2px var(--alloy-color-accent-primary);
    transition: box-shadow var(--alloy-motion-duration-normal) ease-out;
  }
  /* Phone: full-width rows and 44px touch targets. */
  @media (max-width: 899px) {
    .row {
      margin: 0;
      /* Phones drop the highlight inset, so the row pads to the conversation rail itself: bubbles,
         the header and the composer share one left edge. */
      padding-left: var(--conversation-rail, var(--alloy-layout-gutter));
      padding-right: var(--conversation-rail, var(--alloy-layout-gutter));
      border-radius: 0;
    }
    .gutter {
      width: 48px;
    }
    .avatar-btn {
      position: relative;
    }
    .avatar-btn::after {
      content: '';
      position: absolute;
      inset: -8px;
    }
    .reactions {
      --chip-box: 44px;
    }
    .chip {
      min-height: 44px;
      padding: 0 var(--alloy-spacing-scale-1);
    }
    .row[data-layout='bubbles'] .bubble.has-reactions {
      /* A 44px chip box reaches 22px into the bubble: the time's line clears it (scale-6 = 24px). */
      margin-bottom: var(--alloy-spacing-scale-6);
      padding-bottom: calc(var(--alloy-spacing-bubble-y) + var(--alloy-spacing-scale-6));
    }
    .failed-actions button {
      display: inline-flex;
      align-items: center;
      min-height: 44px;
      padding: 0 var(--alloy-spacing-scale-2);
    }
    .block {
      max-width: 100%;
    }
    .row[data-layout='irc'] {
      --irc-name-width: 6.5rem;
    }
    .row[data-layout='irc'] .gutter {
      width: 3.5rem;
    }
  }

  /* Touch devices have no hover: gutter times stay visible. */
  @media (hover: none) {
    /* A long press opens the message menu (which has Copy text), not the system selection handles. */
    .row {
      -webkit-user-select: none;
      user-select: none;
      -webkit-touch-callout: none;
    }
    .row .gutter-time {
      opacity: 1;
    }
  }
</style>
