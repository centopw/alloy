<script lang="ts">
  import { tick as flush } from 'svelte';
  import type { MediaSource, TimelineItemDto } from '$lib/generated';
  import { Avatar, QuickReactions, UserName } from '../common';
  import Icon from '$lib/icons/Icon.svelte';
  import { Reply, Pencil, Trash2, Copy, Download, Check, CheckCheck, Users, Forward, Ellipsis, Pin, PinOff, CircleAlert, StickyNote } from '$lib/icons';
  import {
    canDeleteForEveryone,
    canEditItem,
    isPending,
    timelineStore,
    transactionIdOf,
  } from '$lib/stores/timeline.svelte';
  import {
    MENTION_SELECTOR,
    MENTION_USER_ATTR,
    revealSpoiler,
    sanitizeHtml,
    SPOILER_SELECTOR,
  } from '$lib/content/html';
  import { formatDay, formatTime, isEmojiOnly, isFileName } from '$lib/content/format';
  import { prefs } from '$lib/stores/prefs.svelte';
  import { themeStore } from '$lib/theme/theme.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { emojiPicker } from '$lib/stores/emojiPicker.svelte';
  import { stickers } from '$lib/stores/stickers.svelte';
  import { interceptLinks } from '$lib/platform/links';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { doubleTap } from '$lib/platform/doubleTap';
  import { swipe } from '$lib/platform/swipe';
  import { focusComposer } from '$lib/platform/typeToFocus';
  import { portal } from '$lib/platform/portal';
  import { displayNameFor } from '$lib/platform/names';
  import { joinNames } from '$lib/content/reactors';
  import { membersStore } from '$lib/stores/members.svelte';
  import { roomsStore } from '$lib/stores/rooms.svelte';
  import { mentionSegments } from '$lib/stores/mentions';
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
  const isStickerMedia = $derived(
    item.content.kind === 'Media' && item.content.data.media_kind === 'sticker'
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

  /** A click on a hidden spoiler reveals it; a clickable mention opens its profile card; other clicks follow link rules. */
  function onBodyClick(e: MouseEvent) {
    const target = e.target instanceof Element ? e.target : null;
    const spoiler = target?.closest<HTMLElement>(SPOILER_SELECTOR) ?? null;
    if (spoiler && revealSpoiler(spoiler)) {
      e.preventDefault();
      return;
    }
    const mention = target?.closest<HTMLElement>(MENTION_SELECTOR) ?? null;
    const userId = mention?.getAttribute(MENTION_USER_ATTR);
    if (mention && userId) {
      e.preventDefault();
      openProfileAt(userId, e, mention);
      return;
    }
    interceptLinks(e);
  }

  /** Enter or Space reveals a focused hidden spoiler or opens a focused mention's profile card. */
  function onBodyKeyDown(e: KeyboardEvent) {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const target = e.target instanceof Element ? e.target : null;
    const spoiler = target?.closest<HTMLElement>(SPOILER_SELECTOR) ?? null;
    if (spoiler && !spoiler.hasAttribute('data-revealed')) {
      e.preventDefault();
      revealSpoiler(spoiler);
      return;
    }
    const mention = target?.closest<HTMLElement>(MENTION_SELECTOR) ?? null;
    const userId = mention?.getAttribute(MENTION_USER_ATTR);
    if (mention && userId) {
      e.preventDefault();
      profileCard.open(userId, timelineStore.roomId, centreOf(mention));
    }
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

  function centreOf(el: HTMLElement): { x: number; y: number } {
    const r = el.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  }

  /** Opens a profile card at the pointer, or centred on the control when activated from the keyboard. */
  function openProfileAt(userId: string, e: MouseEvent, anchor?: HTMLElement) {
    const at =
      e.detail === 0
        ? centreOf(anchor ?? (e.currentTarget as HTMLElement))
        : { x: e.clientX, y: e.clientY };
    profileCard.open(userId, timelineStore.roomId, at);
  }

  /** The sender's profile card, from the avatar. */
  function openSenderProfile(e: MouseEvent) {
    openProfileAt(item.sender, e);
  }

  /** In selection mode a click anywhere on the message toggles it instead of acting on what was clicked. */
  function onRowClickCapture(e: MouseEvent) {
    if (!timelineStore.selecting || !canAct || !item.event_id) return;
    e.preventDefault();
    e.stopPropagation();
    timelineStore.toggleSelect(item.event_id);
  }

  /** Whether this row renders text containing an `@`, warranting a one-time group roster load. */
  const hasMentionToken = $derived.by(() => {
    const c = item.content;
    if (c.kind === 'TextMessage') {
      if (c.data.body.includes('@') || c.data.formatted_body?.includes('@')) return true;
    } else if (
      c.kind === 'Media' &&
      c.data.media_kind === 'image' &&
      c.data.body &&
      !isFileName(c.data.body) &&
      c.data.body.includes('@')
    ) {
      return true;
    }
    const reply = item.reply_to?.content;
    if (reply?.kind === 'TextMessage') {
      return reply.data.body.includes('@') || Boolean(reply.data.formatted_body?.includes('@'));
    }
    return false;
  });

  const isGroupChat = $derived.by(() => {
    const roomId = timelineStore.roomId;
    if (!roomId) return false;
    const room =
      roomsStore.active?.id === roomId
        ? roomsStore.active
        : roomsStore.rooms.find((r) => r.id === roomId);
    return Boolean(room && !room.is_direct && (room.kind === undefined || room.kind === 'group'));
  });

  $effect(() => {
    const roomId = timelineStore.roomId;
    if (!roomId || !hasMentionToken || !isGroupChat) return;
    void membersStore.loadForMentions?.(roomId, true);
  });

  const html = $derived.by(() => {
    if (item.content.kind !== 'TextMessage') return null;
    const formatted = item.content.data.formatted_body;
    const body = formatted || item.content.data.body;
    if (!formatted && !/https?:\/\//i.test(body)) return null;
    const members = body.includes('@') ? membersStore.membersOf(timelineStore.roomId) : [];
    return sanitizeHtml(formatted || body.replaceAll('&', '&amp;').replaceAll('<', '&lt;'), members);
  });

  /**
   * Block-level HTML endings (quotes, code blocks, paragraphs, lists, tables, rules) keep the
   * timestamp on its own row below the content instead of floating over the block's bottom corner.
   */
  const HTML_BLOCK_END =
    /<\/(?:pre|blockquote|p|ul|ol|li|h[1-6]|table|thead|tbody|tr|th|td|details|summary)>\s*$|<hr\s*\/?>\s*$/i;

  /**
   * Telegram-style inline timestamp flow for eligible text bubbles: an invisible trailing inline
   * spacer inside `.body` reserves the timestamp's exact width, growing short bubbles horizontally
   * and wrapping onto a new line automatically when the last line is full.
   */
  const inlineTime = $derived(
    layout === 'bubbles' &&
      item.content.kind === 'TextMessage' &&
      !jumbo &&
      !(canReact && item.reactions.length > 0) &&
      !sending &&
      !failed &&
      !(html && HTML_BLOCK_END.test(html))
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

    if (item.event_id && canAct) {
      actions.push({ id: 'mark-read', label: t('common-mark-as-read'), icon: CheckCheck, onselect: () => void timelineStore.markRead(item.event_id!) });
    }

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

    if (isStickerMedia && canAct && item.event_id) {
      const eventId = item.event_id;
      actions.push({
        id: 'save-sticker',
        label: t('message-row-save-sticker'),
        icon: StickyNote,
        onselect: () => {
          const roomId = timelineStore.roomId;
          if (roomId) void stickers.save(roomId, eventId);
        },
      });
    }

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

{#snippet mentionText(body: string)}
  <!-- Every v2 network sends mentions as plain text, so the body is split into runs: ordinary text,
       and `@token`s. A token that names a member of this room opens their profile card, exactly as
       their avatar does; a token that names nobody is still a mention, just not a control. Rendered
       as nodes, never as HTML: nothing in a body can become markup. -->
  {#each mentionSegments(body, body.includes('@') ? membersStore.membersOf(timelineStore.roomId) : []) as segment}
    {#if segment.kind === 'text'}
      {segment.text}
    {:else if segment.userId}
      <button type="button" class="alloy-pill" onclick={(e) => openProfileAt(segment.userId!, e)}>{segment.text}</button>
    {:else}
      <span class="alloy-pill">{segment.text}</span>
    {/if}
  {/each}
{/snippet}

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
    class:failed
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
            decorative
          />
        </button>
      {/if}
    </div>

    <div class="stack">
      {#if showHead && (layout !== 'bubbles' || bareMedia)}
        <div class="head">
          <UserName userId={item.sender} displayName={item.sender_display_name} roomId={timelineStore.roomId} interactive />
          {#if layout !== 'bubbles'}<span class="ts">{time}</span>{@render readTicks()}{/if}
        </div>
      {/if}

      <div class="message-anchor">
        <div class="message-stack">
        <div class="bubble" class:failed class:has-reactions={canReact && item.reactions.length > 0} class:time-inline={inlineTime}>
          {#if showHead && layout === 'bubbles' && !bareMedia}
            <div class="head bubble-head">
              <UserName userId={item.sender} displayName={item.sender_display_name} roomId={timelineStore.roomId} interactive />
            </div>
          {/if}
          {#if item.reply_to}
            <!-- The quoted message is the bubble's first band, as Telegram draws it, never a second
                 surface above it: one message reads as one bubble. -->
            <div class="reply-slot">
              <ReplyQuote replyTo={item.reply_to} inOwnBubble={layout === 'bubbles' && item.is_own && !failed} />
            </div>
          {/if}

          {#if item.content.kind === 'TextMessage'}
            {#if html}
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="body html" onclick={onBodyClick} onkeydown={onBodyKeyDown} onauxclick={interceptLinks}>{@html html}{#if item.edited}<span class="edited">{t('message-row-edited')}</span>{/if}{#if inlineTime}<span class="time-space" aria-hidden="true">{time}{#if showTick}<span class="time-space-tick"></span>{/if}</span>{/if}</div>
            {:else}
              <div class="body">{@render mentionText(item.content.data.body)}{#if item.edited}<span class="edited">{t('message-row-edited')}</span>{/if}{#if inlineTime}<span class="time-space" aria-hidden="true">{time}{#if showTick}<span class="time-space-tick"></span>{/if}</span>{/if}</div>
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
                <div class="body caption">{@render mentionText(item.content.data.body)}{#if item.edited}<span class="edited">{t('message-row-edited')}</span>{/if}</div>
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
          {/if}

          {#if failed}
            <!-- The failure belongs to the message, so it sits in the message's own pale-red bubble
                 (ADR 0025 §3): the state and its ways out read on the surface that carries the
                 failure, never as a red strip beside it. Retry exists only when the engine says the
                 send is retryable; Discard only when there is a transaction to drop. -->
            <div class="send-failed">
              <span class="send-failed-label" role="status">
                <Icon icon={CircleAlert} size={16} />
                <span>{t('message-row-failed-to-send')}</span>
              </span>
              {#if canRetry}
                <span class="send-failed-sep" aria-hidden="true">·</span>
                <button type="button" class="send-failed-retry" onclick={() => timelineStore.retry(item)}>{t('common-retry')}</button>
              {/if}
              {#if transactionIdOf(item)}
                <span class="send-failed-sep" aria-hidden="true">·</span>
                <button type="button" class="send-failed-discard" onclick={() => timelineStore.cancel(item)}>{t('message-row-discard')}</button>
              {/if}
            </div>
          {/if}
          <span class="bubble-time">{time}{@render readTicks()}</span>
          </div>

          {#if canReact && item.reactions.length > 0}
            <div class="reactions">
              {#each item.reactions as r (r.key)}
                <button
                  type="button"
                  class="chip"
                  class:mine={r.by_me}
                  onclick={() => void timelineStore.toggleReaction(item, r.key)}
                  aria-pressed={r.by_me}
                  data-tooltip={joinNames(r.senders.map(nameOf))}
                  use:contextmenu={() => [{ id: 'who', label: t('message-row-see-who-reacted'), icon: Users, onselect: () => openWho(r.key) }]}
                >
                  <span class="pill"><span>{r.key}</span><span class="count">{r.count}</span></span>
                </button>
              {/each}
            </div>
          {/if}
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
    color: var(--alloy-color-text-primary);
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
    z-index: var(--alloy-z-sticky);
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
  /* Inherit foreground from `.row` (flat layouts) or `.bubble` (received/own/failed bubbles), so
     own bubbles always draw `--alloy-color-bubble-own-text` over `--alloy-color-bubble-own-background`. */
  .body {
    min-width: 0;
    font-size: var(--alloy-typography-size-base);
    color: inherit;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    line-height: var(--alloy-typography-line-height-normal);
  }
  /* Telegram's formatted HTML keeps line breaks as literal `\n`, so `.body.html` inherits
     `.body`'s `white-space: pre-wrap` instead of collapsing them with `normal`. */
  .body.html :global(p) {
    margin: 0;
  }
  .body.html :global(p + p) {
    margin-top: 0.5em;
  }
  /* Code plates keep an explicit foreground on surface-subtle so inheriting ink inside a dark-theme
     copper own bubble can never paint dark ink onto a dark code block. */
  .body.html :global(pre) {
    margin: var(--alloy-spacing-scale-2) 0 var(--alloy-spacing-scale-1);
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    border-left: 2px solid var(--alloy-color-border-prominent);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-primary);
    border-radius: var(--alloy-bubble-radius-nested);
    overflow-x: auto;
  }
  .body.html :global(pre) :global(code) {
    padding: 0;
    background: none;
    color: inherit;
    border-radius: 0;
  }
  .body.html :global(code) {
    font-family: var(--alloy-typography-font-family-mono);
    font-size: 0.92em;
    padding: 0 var(--alloy-spacing-scale-1);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-primary);
    border-radius: var(--alloy-radii-sm);
  }
  .body.html :global(a:not(.alloy-pill)) {
    color: var(--alloy-color-text-link);
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  /* A mention is a person, not a URL: soft copper pill on received/flat rows (guaranteed >= 4.5:1
     via --alloy-badge-soft / --alloy-badge-soft-text), and card-tinted pill on own bubbles. */
  .body :global(.alloy-pill) {
    display: inline;
    padding: 1px 6px; /* token-audit: compact inline pill inset inside running message text */
    border: 0;
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-badge-soft);
    color: var(--alloy-badge-soft-text);
    font: inherit;
    font-weight: var(--alloy-typography-weight-semibold);
    text-decoration: none;
  }
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .body :global(.alloy-pill) {
    background: var(--alloy-color-surface-panel);
    color: var(--alloy-color-text-primary);
  }
  .body :global(button.alloy-pill) {
    cursor: pointer;
  }
  @media (hover: hover) {
    .body :global(button.alloy-pill:hover) {
      filter: brightness(1.06);
    }
  }
  .body :global(button.alloy-pill:focus-visible) {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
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
  .body.html :global(span[data-mx-spoiler]:not([data-revealed])) :global(a),
  .body.html :global(span[data-mx-spoiler]:not([data-revealed])) :global(button) {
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
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .body.html :global(blockquote) {
    border-left-color: color-mix(
      in srgb,
      var(--alloy-color-bubble-own-text) 55%,
      var(--alloy-color-bubble-own-background)
    );
    color: var(--alloy-bubble-own-meta);
  }
  .caption {
    margin-top: var(--alloy-spacing-scale-1);
  }
  .muted {
    font-style: italic;
    color: var(--alloy-color-text-secondary);
  }
  .edited {
    margin-left: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-secondary);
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
  /* A message that did not leave the device keeps its one quiet status line and its ways out, and
     they live in the message's own pale-red bubble. Every colour here clears 4.5:1 on
     `--alloy-color-status-failed-bg` in all twelve themes (MessageRow.failed.test.ts). */
  .send-failed {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--alloy-spacing-scale-1);
    width: fit-content;
    max-width: 100%;
    margin-top: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-typography-size-xs);
    line-height: var(--alloy-typography-line-height-normal);
    color: var(--alloy-color-text-muted);
  }
  /* The bubble is a flex column with its own 2px gap, so the line needs no second margin there. */
  .row[data-layout='bubbles'] .bubble .send-failed {
    margin-top: 0;
  }
  .send-failed-sep {
    user-select: none;
  }
  .send-failed-label {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-status-error);
  }
  .send-failed button {
    display: inline-flex;
    align-items: center;
    min-height: 24px;
    padding: 0 var(--alloy-spacing-scale-1);
    border: 0;
    border-radius: var(--alloy-radii-sm);
    background: none;
    color: var(--alloy-color-text-secondary);
    font: inherit;
    font-weight: var(--alloy-typography-weight-semibold);
    cursor: pointer;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }
  .send-failed .send-failed-retry {
    color: var(--alloy-color-status-error);
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  @media (hover: hover) {
    .send-failed button:hover {
      background: color-mix(in srgb, currentColor 10%, transparent);
      color: var(--alloy-color-text-primary);
    }
    .send-failed .send-failed-retry:hover {
      color: var(--alloy-color-status-error);
    }
  }
  .send-failed button:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }
  .reactions {
    /* Height of one chip's tap area; soft pills sit below the bubble. */
    --chip-box: 26px;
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
    color: var(--alloy-color-text-secondary);
    font: inherit;
    font-size: var(--alloy-typography-size-xs);
    cursor: pointer;
  }
  .pill {
    display: inline-flex;
    gap: var(--alloy-spacing-scale-1);
    align-items: center;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    border: 0;
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-secondary);
    font-weight: var(--alloy-typography-weight-medium);
    line-height: var(--alloy-typography-line-height-tight);
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }
  @media (hover: hover) {
    .chip:hover .pill {
      background: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }
  .chip.mine .pill {
    background: var(--alloy-badge-soft);
    color: var(--alloy-badge-soft-text);
    font-weight: var(--alloy-typography-weight-semibold);
  }
  .count {
    color: inherit;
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
    z-index: calc(var(--alloy-z-base) + 1);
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
    z-index: calc(var(--alloy-z-base) + 1);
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
  .toolbar button:focus-visible {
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
  /* Quiet centred pill date separator, sentence case, no hairlines. */
  .divider {
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-4) var(--alloy-spacing-scale-2);
  }
  .divider span {
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-field-surface);
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-text-secondary);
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
  .reply-slot {
    min-width: 0;
    max-width: 100%;
  }
  .row[data-layout='modern'] .reply-slot {
    margin-bottom: var(--alloy-spacing-scale-1);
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
  .row[data-layout='irc'] .send-failed,
  .row[data-layout='irc'] .reactions {
    flex: 0 0 calc(100% - var(--irc-name-width));
    margin-left: var(--irc-name-width);
    min-width: 0;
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
  /* The bubble is the only surface a message has: a quote is its first band, never a card stacked
     above it. The stack wrapper stays transparent for the anchor's sizing. */
  .row[data-layout='bubbles'] .message-stack {
    display: contents;
  }
  .row[data-layout='bubbles'] .head {
    margin-bottom: 2px;
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-tight);
  }
  /* The sender name draws its own ellipsis (`overflow: hidden`), which clips at the line box, and
     the head's tight 1.15 leading is shorter than the ink of a descender, let alone a Vietnamese
     stacked mark. The name gets the normal line box; the difference is taken back out of the head
     with negative margins, so the bubble keeps exactly the height of one tight line.
     (13px × 1.5 = 19.5px against 13px × 1.15 = 14.95px: 2.275px each side.) */
  .row[data-layout='bubbles'] .head :global(.alloy-user-name) {
    line-height: var(--alloy-typography-line-height-normal);
    margin-block: -2.275px; /* token-audit: (19.5px normal line − 14.95px tight line) / 2 */
  }
  .row[data-layout='bubbles'] .bubble-head {
    margin-bottom: 3px;
  }
  /* A definite width, like a single picture's frame. It must not contain a percentage: `min(400px,
     100%)` is resolved from the content when the message box is sized, and the pictures' natural
     widths then make the bubble as wide as its cap with the grid sitting at one side of it. The
     percentage lives in max-width, which only shrinks the grid on a narrow screen. */
  .album-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--alloy-spacing-scale-1);
    width: 400px;
    max-width: 100%;
    border-radius: var(--alloy-bubble-radius-nested);
    overflow: hidden;
  }
  .row[data-layout='bubbles'] .reply-slot {
    margin-bottom: var(--alloy-spacing-scale-1);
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
  /* Own bubble (ADR 0025): solid copper with ink text in Alloy Light and Alloy Dark, and the
     theme's own bubble colour pair everywhere else. */
  .row.own[data-layout='bubbles'] .bubble {
    border-color: transparent;
    background: var(--alloy-color-bubble-own-background);
    color: var(--alloy-color-bubble-own-text);
    box-shadow: none;
    --audio-play-bg: var(--alloy-color-bubble-own-text);
    --audio-play-fg: var(--alloy-color-bubble-own-background);
    --audio-wave-played: var(--alloy-color-bubble-own-text);
    --audio-meta: var(--alloy-bubble-own-meta);
  }
  /* Failed own message: pale red bubble with status failed_bg, soft error rim, and readable text. */
  .row[data-layout='bubbles'] .bubble.failed {
    border-color: color-mix(
      in srgb,
      var(--alloy-color-status-error) 35%,
      var(--alloy-color-status-failed-bg)
    );
    background: var(--alloy-color-status-failed-bg);
    color: var(--alloy-color-text-primary);
    --audio-play-bg: var(--alloy-color-accent-fill);
    --audio-play-fg: var(--alloy-color-text-on-accent);
    --audio-wave-played: var(--alloy-color-accent-primary);
    --audio-meta: var(--alloy-color-text-secondary);
  }
  /* Own bubbles end where the composer ends, on the same edge as the composer. */
  .row.own[data-layout='bubbles'] .bubble {
    margin-left: auto;
  }
  /* Secondary labels inside own bubbles use the contrast-checked own-meta pair (no stacked opacity). */
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .edited,
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .muted {
    color: var(--alloy-bubble-own-meta);
  }
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .body.html :global(a:not(.alloy-pill)) {
    color: inherit;
  }
  .row.own[data-layout='bubbles'] .reactions {
    justify-content: flex-end;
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
  /* Telegram's inline time: pure CSS flow lifts `.bubble-time` to the bubble's bottom-right corner,
     while the invisible `.time-space` inline-block inside `.body` reserves the exact width on the
     last line (growing short bubbles horizontally and wrapping onto a new line when the last line
     is full). */
  .row[data-layout='bubbles'] .bubble.time-inline .bubble-time {
    position: absolute;
    right: var(--alloy-spacing-bubble-x);
    bottom: var(--alloy-spacing-bubble-y);
    margin-top: 0;
    line-height: var(--alloy-typography-line-height-normal);
  }
  .time-space {
    display: inline-block;
    padding-left: var(--alloy-spacing-scale-2);
    font-size: var(--alloy-typography-size-xs);
    font-variant-numeric: tabular-nums;
    line-height: var(--alloy-typography-line-height-normal);
    white-space: nowrap;
    visibility: hidden;
    -webkit-user-select: none;
    user-select: none;
    pointer-events: none;
    vertical-align: baseline;
  }
  .time-space-tick {
    display: inline-block;
    width: 16px;
    margin-left: var(--alloy-spacing-scale-1);
  }
  /* Ticks follow the timestamp's muted token; on the own bubble they take the bubble's own text. */
  .row[data-layout='bubbles'] .bubble-time .tick {
    color: var(--alloy-color-text-muted);
  }
  .row[data-layout='bubbles'] .bubble-time .tick.read {
    color: var(--alloy-color-accent-primary);
  }
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .bubble-time {
    color: var(--alloy-bubble-own-meta);
  }
  /* Ticks carry their own colour, so they would otherwise stay muted (or accent) on the own fill.
     The icon already distinguishes sent from read; the colour only has to be legible. */
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .bubble-time .tick,
  .row.own[data-layout='bubbles'] .bubble:not(.failed) .bubble-time .tick.read {
    color: var(--alloy-color-bubble-own-text);
  }
  /* A bare attachment draws no bubble, so its time sits on the card surface: both sides use the
     card meta token. Failed attachments keep their pale red failed bubble. */
  .row.bare:not(.failed)[data-layout='bubbles'] .bubble-time,
  .row.bare:not(.failed)[data-layout='bubbles'] .bubble-time .tick,
  .row.bare:not(.failed)[data-layout='bubbles'] .bubble-time .tick.read {
    color: var(--alloy-color-text-muted);
  }
  .row.jumbo[data-layout='bubbles'] .bubble,
  .row.bare:not(.failed)[data-layout='bubbles'] .bubble {
    padding: 0;
    border: 0;
    background: none;
  }
  /* Bare file attachments adopt the bubble surface and foreground so own files match own bubbles
     and received files match received bubbles without a nested box. */
  .row.bare:not(.own):not(.failed)[data-layout='bubbles'] .bubble {
    --file-surface: var(--alloy-bubble-other-surface);
    --file-border: transparent;
    --file-color: var(--alloy-color-bubble-other-text);
    --file-icon-bg: var(--alloy-color-surface-hover);
    --file-icon-fg: var(--alloy-color-text-primary);
  }
  .row.bare.own:not(.failed)[data-layout='bubbles'] .bubble {
    --file-surface: var(--alloy-color-bubble-own-background);
    --file-border: transparent;
    --file-color: var(--alloy-color-bubble-own-text);
    --file-icon-bg: var(--alloy-color-bubble-own-text);
    --file-icon-fg: var(--alloy-color-bubble-own-background);
  }
  /* A picture-only message draws no bubble, so its attachment card becomes the message surface: it
     takes the bubble radius and the same sender-side tail, or a photo would not identify its sender
     the way a text bubble does. A card nested inside a bubble keeps the smaller nested radius. */
  .row.bare:not(.failed)[data-layout='bubbles'] .message-anchor :global(.frame),
  .row.bare:not(.failed)[data-layout='bubbles'] .message-anchor :global(.file),
  .row.bare:not(.failed)[data-layout='bubbles'] .message-anchor :global(.album-grid) {
    border-radius: var(--alloy-bubble-radius);
  }
  .row.bare:not(.failed)[data-layout='bubbles']:not(.own) .message-anchor :global(.frame),
  .row.bare:not(.failed)[data-layout='bubbles']:not(.own) .message-anchor :global(.file),
  .row.bare:not(.failed)[data-layout='bubbles']:not(.own) .message-anchor :global(.album-grid) {
    border-bottom-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.bare.own:not(.failed)[data-layout='bubbles'] .message-anchor :global(.frame),
  .row.bare.own:not(.failed)[data-layout='bubbles'] .message-anchor :global(.file),
  .row.bare.own:not(.failed)[data-layout='bubbles'] .message-anchor :global(.album-grid) {
    border-bottom-right-radius: var(--alloy-bubble-radius-tail);
  }
  .row.bare.grouped:not(.failed)[data-layout='bubbles']:not(.own) .message-anchor :global(.frame),
  .row.bare.grouped:not(.failed)[data-layout='bubbles']:not(.own) .message-anchor :global(.file),
  .row.bare.grouped:not(.failed)[data-layout='bubbles']:not(.own) .message-anchor :global(.album-grid) {
    border-top-left-radius: var(--alloy-bubble-radius-tail);
  }
  .row.bare.grouped.own:not(.failed)[data-layout='bubbles'] .message-anchor :global(.frame),
  .row.bare.grouped.own:not(.failed)[data-layout='bubbles'] .message-anchor :global(.file),
  .row.bare.grouped.own:not(.failed)[data-layout='bubbles'] .message-anchor :global(.album-grid) {
    border-top-right-radius: var(--alloy-bubble-radius-tail);
  }
  /* Modern and IRC draw no bubble, so a bare picture is the message surface itself and takes the
     bubble radius there too. No tail: those rows have no bubble corner to shape, and the sender is
     already read from the avatar gutter. */
  .row.bare:not([data-layout='bubbles']) .message-anchor :global(.frame),
  .row.bare:not([data-layout='bubbles']) .message-anchor :global(.file),
  .row.bare:not([data-layout='bubbles']) .message-anchor :global(.album-grid) {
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
    .send-failed button {
      min-height: 44px;
      min-width: 44px;
      justify-content: center;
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
  /* The sender name keeps its 44px touch target on phones, but not its height: the global
     touch-target rule makes that button 44px tall inside the bubble head, which opens 11px of air
     above the name and pushes the message text away from it. Here the box keeps the 44px target and
     centres its single line, while negative margins give the head back exactly the height of that
     line (44px target − 15px line = 29px, 14.5px each side), so the name sits as tight as on
     desktop and the target grows into the bubble's padding instead of the layout. */
  @media (max-width: 899px), (pointer: coarse) {
    .row[data-layout='bubbles'] .head :global(button.alloy-user-name) {
      min-height: var(--alloy-touch-target);
      line-height: var(--alloy-touch-target);
      margin-block: -14.5px; /* token-audit: (44px touch target − 15px line) / 2, cancels the target's height */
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
