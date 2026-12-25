<script lang="ts">
  import { tick, untrack } from 'svelte';
  import Avatar from '../common/Avatar.svelte';
  import Badge from '../common/Badge.svelte';
  import Button from '../common/Button.svelte';
  import TagChip from '../tags/TagChip.svelte';
  import TagDialogs from '../tags/TagDialogs.svelte';
  import Icon from '$lib/icons/Icon.svelte';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import { Archive, ArchiveRestore, ArrowUpDown, Bell, BellOff, CheckCheck, Copy, Ellipsis, Info, Mail, PanelLeft, Pin, PinOff, Plus, RefreshCw, Search, Settings, SlidersHorizontal, StickyNote, Tag, X } from '$lib/icons';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { pullToRefresh } from '$lib/platform/pullToRefresh';
  import { shortcutLabel } from '$lib/platform/shortcuts';
  import type { MenuItem } from '$lib/stores/contextmenu.svelte';
  import { isRoomMuted, MUTE_FOREVER, networkName, ROOM_FILTERS, roomsStore, roomTitle, type RoomFilter } from '$lib/stores/rooms.svelte';
  import { session } from '$lib/stores/session.svelte';
  import { prefs } from '$lib/stores/prefs.svelte';
  import { displayTags, TAG_COLOUR_VARS } from '$lib/stores/tags';
  import { tags } from '$lib/stores/tags.svelte';
  import { connectivity } from '$lib/stores/connectivity.svelte';
  import { refreshStore } from '$lib/stores/refresh.svelte';
  import UpdateNotice from '../updates/UpdateNotice.svelte';
  import { activityOf, groupRoomsByTag, ROOM_SORTS, sortForGroupToggle, type RoomSort } from '$lib/stores/roomSort';
  import { rovingTabStop, rovingTargetIndex } from '$lib/platform/rovingFocus';
  import { roomRowSelector } from '$lib/platform/shellFocus';
  import type { Network, TagColour } from '$lib/generated';
  import { ui } from '$lib/stores/ui.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { themeStore } from '$lib/theme/theme.svelte';
  import type { Density } from '$lib/theme/theme.svelte';
  import { formatListTime } from '$lib/content/format';
  import { highlightRuns } from '$lib/content/searchHighlight';
  import { backgroundItems, copyItems, notifyItems, openMenuFrom } from './roomMenus';
  import { movePinned, orderChanged } from './pinOrder';
  import { VList, type VListHandle } from 'virtua/svelte';
  import RoomAvatar from './RoomAvatar.svelte';
  import RoomSwipe from './RoomSwipe.svelte';
  import { draftsStore } from '$lib/stores/drafts.svelte';
  import { muteRoom, unmuteRoom } from '$lib/stores/muteTimer.svelte';
  import { globalSearch, isSearchable } from '$lib/stores/globalSearch.svelte';
  import { forumTotals, indexForumTopics } from './forumTopics';
  import { tagCounts as countRoomsPerTag, tagMenuItems } from './tagMenu';
  import { muteEndLabel } from '$lib/content/mute';

  import { t } from '$lib/i18n';
  interface Props {
    compact?: boolean;
    resizing?: boolean;
    onselect?: (roomId: string) => void;
    onsettings?: (section?: 'tags' | 'account') => void;
    onexpand?: () => void;
    onsearch?: () => void;
  }
  let { compact = false, resizing = false, onselect, onsettings, onexpand, onsearch }: Props = $props();
  const uid = $props.id();

  let sidebarEl: HTMLElement | undefined = $state();
  // Compact and expanded modes render different markup (rail avatars vs rows + search/tags).
  // Fade the old content out over duration-fast, swap at opacity 0, then fade the new content in.
  let renderedCompact = $state(untrack(() => compact));
  let transitionPhase = $state<'idle' | 'out' | 'swap' | 'in'>('idle');
  let swapTimer: ReturnType<typeof setTimeout> | null = null;
  let settleTimer: ReturnType<typeof setTimeout> | null = null;
  let transitionSeq = 0;

  function clearTransitionTimers() {
    transitionSeq += 1;
    if (swapTimer !== null) {
      clearTimeout(swapTimer);
      swapTimer = null;
    }
    if (settleTimer !== null) {
      clearTimeout(settleTimer);
      settleTimer = null;
    }
  }

  /** Reads `--alloy-motion-duration-fast` in ms; returns 0 under reduced motion or without tokens. */
  function fastMotionMs(el: HTMLElement | undefined): number {
    if (typeof window === 'undefined' || !el) return 0;
    if (document.documentElement.dataset.reducedMotion === 'true') return 0;
    if (typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      return 0;
    }
    const raw = getComputedStyle(el).getPropertyValue('--alloy-motion-duration-fast').trim();
    if (!raw) return 0;
    const value = Number.parseFloat(raw);
    if (!Number.isFinite(value) || value <= 0) return 0;
    return raw.endsWith('ms') ? value : raw.endsWith('s') ? value * 1000 : value;
  }

  $effect(() => {
    const target = compact;
    const draggingSplit = resizing;
    untrack(() => {
      if (draggingSplit) {
        clearTransitionTimers();
        renderedCompact = target;
        transitionPhase = 'idle';
        return;
      }
      if (target === renderedCompact) {
        if (transitionPhase === 'out' || transitionPhase === 'swap') {
          clearTransitionTimers();
          transitionPhase = 'idle';
        }
        return;
      }
      clearTransitionTimers();
      const duration = fastMotionMs(sidebarEl);
      if (duration <= 0) {
        renderedCompact = target;
        transitionPhase = 'idle';
        return;
      }
      const seq = transitionSeq;
      transitionPhase = 'out';
      swapTimer = setTimeout(() => {
        swapTimer = null;
        if (seq !== transitionSeq) return;
        renderedCompact = target;
        // Commit the swapped markup at opacity 0, flush layout, then transition cleanly to opacity 1.
        transitionPhase = 'swap';
        void tick().then(() => {
          if (seq !== transitionSeq) return;
          void sidebarEl?.offsetWidth;
          transitionPhase = 'in';
          settleTimer = setTimeout(() => {
            settleTimer = null;
            if (seq !== transitionSeq) return;
            transitionPhase = 'idle';
          }, duration);
        });
      }, duration);
    });
  });

  $effect(() => () => clearTransitionTimers());

  type RoomItem = (typeof roomsStore.rooms)[number];

  /** What a forum row overrides on the shared chat row: its counted unread, preview and target. */
  interface RoomRowOptions {
    /** Unread count to show; a forum shows the sum for itself and its topics. */
    unread?: number;
    /** Whether the row reads as the open chat; a forum counts as open while a topic of it is. */
    active?: boolean;
    /** Preview line to show instead of the room's own last activity. */
    preview?: string | null;
    /** Room the row opens; a forum opens its most recently active topic. */
    openId?: string;
  }

  type SidebarListItem =
    | { kind: 'tag-header'; key: string; name: string; count: number }
    | { kind: 'pin-divider'; key: 'pin-divider' }
    | { kind: 'room'; key: string; room: RoomItem };

  let vlist: VListHandle | undefined = $state();
  let groupsEl: HTMLDivElement | undefined = $state();
  let tagDialogs = $state<ReturnType<typeof TagDialogs>>();
  // Derived, not a plain const: `t` reads the locale state, so a live locale switch relabels the
  // switcher and the sort menu instead of leaving them in the language they were built in.
  const SORT_LABELS = $derived<Record<RoomSort, string>>({
    activity: t('sidebar-sort-activity'),
    name: t('sidebar-sort-name'),
    unread: t('sidebar-sort-unread-first'),
    tag: t('sidebar-sort-by-tag'),
  });
  const NETWORK_SCOPES = $derived<readonly { value: Network | null; label: string }[]>([
    { value: null, label: t('sidebar-all-networks') },
    { value: 'telegram', label: networkName('telegram') },
    { value: 'messenger', label: networkName('messenger') },
  ]);

  function openRoom(roomId: string) {
    roomsStore.select(roomId);
    onselect?.(roomId);
  }

  function showRoomInfo(roomId: string) {
    openRoom(roomId);
    ui.openRoomInfo('info');
  }

  /** Tag ids of a room as they are now, so the Tags submenu reflects each toggle. */
  function liveTags(roomId: string): readonly string[] {
    return roomsStore.rooms.find((x) => x.id === roomId)?.tags ?? [];
  }

  async function createTagFor(roomId: string, name: string) {
    const created = await tags.create(name, 'blue');
    if (created) await roomsStore.setRoomTag(roomId, created.id, true);
  }

  function roomItems(r: RoomItem): MenuItem[] {
    const unread = roomsStore.unreadOf(r);
    const muted = isRoomMuted(r);
    // Pinning needs the network's support (`pin_chats`); an already pinned chat can always be unpinned.
    const canPin = r.pinned || roomsStore.capabilitiesFor(r.account_id)?.pin_chats !== false;
    return [
      { id: 'mark-unread', label: unread > 0 || r.marked_unread ? t('common-mark-as-read') : t('sidebar-mark-as-unread'), icon: unread > 0 || r.marked_unread ? CheckCheck : Mail, onselect: () => (unread > 0 ? roomsStore.markRead(r.id) : void roomsStore.setMarkedUnread(r.id, !r.marked_unread)) },
      ...(canPin
        ? [{ id: 'pin', label: r.pinned ? t('sidebar-unpin-from-top') : t('sidebar-pin-to-top'), icon: r.pinned ? PinOff : Pin, onselect: () => void roomsStore.setPinned(r.id, !r.pinned) }]
        : []),
      { id: 'archive', label: r.archived ? t('room-swipe-unarchive') : t('room-swipe-archive'), icon: r.archived ? ArchiveRestore : Archive, onselect: () => void roomsStore.setArchived(r.id, !r.archived) },
      { id: 'mute', label: muted ? t('room-swipe-unmute') : t('room-swipe-mute'), icon: BellOff, onselect: () => void (muted ? unmuteRoom(r.id) : muteRoom(r.id, null)) },
      { separator: true },
      {
        id: 'notifications',
        label: t('sidebar-notifications'),
        icon: Bell,
        submenu: {
          items: () => notifyItems(r.id),
        },
      },
      {
        id: 'tags',
        label: t('sidebar-tags'),
        icon: Tag,
        submenu: {
          items: () =>
            tags.defs.map((def): MenuItem => {
              const on = liveTags(r.id).includes(def.id);
              return {
                id: `tag-${def.id}`,
                label: def.name,
                selected: on,
                keepOpen: true,
                onselect: () => void roomsStore.setRoomTag(r.id, def.id, !on),
              };
            }),
          search: {
            placeholder: t('sidebar-search-or-create-a-tag'),
            create: { label: (q) => t('sidebar-create-tag', { name: q }), onCreate: (q) => void createTagFor(r.id, q) },
          },
          maxHeight: 320,
        },
      },
      { separator: true },
      {
        id: 'room-settings',
        label: t('sidebar-room-settings'),
        icon: Settings,
        submenu: {
          items: [
            { id: 'details', label: t('common-room-details'), icon: Info, onselect: () => showRoomInfo(r.id) },
            { id: 'note', label: t('sidebar-edit-note'), icon: StickyNote, onselect: () => showRoomInfo(r.id) },
            ...backgroundItems(r.id),
          ],
        },
      },
      {
        id: 'copy',
        label: t('common-copy'),
        icon: Copy,
        submenu: {
          items: copyItems(r),
        },
      },
    ];
  }

  /** The sort to return to when grouping is turned off; `null` until grouping is first entered. */
  let sortBeforeGroup = $state<RoomSort | null>(null);

  /** Grouping is a view, not an ordering: remember the sort it covers so turning it off restores it. */
  function setSort(value: RoomSort) {
    if (value === 'tag') {
      if (prefs.roomSort !== 'tag') sortBeforeGroup = prefs.roomSort;
    } else {
      sortBeforeGroup = value;
    }
    prefs.set('roomSort', value);
  }

  function sortItems(): MenuItem[] {
    return ROOM_SORTS.map((value): MenuItem => ({
      id: `sort-${value}`,
      label: SORT_LABELS[value],
      selected: prefs.roomSort === value,
      onselect: () => setSort(value),
    }));
  }

  /** Marks every room in `list` with unread messages as read, through the same path as the room menu. */
  function markAllRead(list: readonly RoomItem[]) {
    for (const r of list) if (roomsStore.unreadOf(r) > 0) roomsStore.markRead(r.id);
  }

  function hasUnread(list: readonly RoomItem[]): boolean {
    return list.some((r) => roomsStore.unreadOf(r) > 0);
  }

  /** Pane header and blank list area: read state of everything the pane shows. */
  function paneItems(): MenuItem[] {
    return [
      {
        id: 'mark-all',
        label: t('common-mark-all-as-read'),
        icon: CheckCheck,
        disabled: !hasUnread(roomsStore.visible),
        onselect: () => markAllRead(roomsStore.visible),
      },
    ];
  }

  /**
   * Pane actions that used to occupy the header: refresh, another account, settings. Refresh carries
   * its shortcut and is disabled while a refresh runs, because a second press would queue one.
   */
  function moreItems(): MenuItem[] {
    return [
      {
        id: 'refresh',
        label: t('sidebar-refresh-with-shortcut', { shortcut: shortcutLabel('R') }),
        icon: RefreshCw,
        disabled: refreshStore.busy,
        onselect: () => void refreshStore.run(),
      },
      {
        id: 'options',
        label: t('sidebar-filter-and-sort'),
        icon: SlidersHorizontal,
        submenu: {
          items: () => filterMenuItems(),
        },
      },
      { separator: true },
      { id: 'add-account', label: t('account-add'), icon: Plus, onselect: () => session.openAddAccount() },
      { id: 'settings', label: t('common-settings'), icon: Settings, onselect: () => onsettings?.() },
    ];
  }

  function networkSelected(net: Network | null): boolean {
    return net === null
      ? roomsStore.networkFilter === null && roomsStore.accountFilter === null
      : roomsStore.networkFilter === net;
  }

  /**
   * List controls: filter, network scope, sort, and the read state of what is in view. The unread
   * filter carries the count the header used to show, so the number lives where the filter that
   * needs it does.
   */
  function filterMenuItems(): MenuItem[] {
    return [
      ...ROOM_FILTERS.map(
        (f): MenuItem => ({
          id: `filter-${f.value}`,
          label: f.value === 'unread' && unreadRoomsCount > 0 ? `${f.label} (${unreadRoomsCount})` : f.label,
          selected: roomsStore.filter === f.value,
          onselect: () => (roomsStore.filter = f.value),
        }),
      ),
      { separator: true },
      ...NETWORK_SCOPES.map(
        (scope): MenuItem => ({
          id: `network-${scope.value ?? 'all'}`,
          label: scope.label,
          selected: networkSelected(scope.value),
          onselect: () => {
            roomsStore.networkFilter = scope.value;
            roomsStore.accountFilter = null;
          },
        }),
      ),
      ...(roomsStore.accounts.length > 1
        ? [
            { separator: true } as MenuItem,
            ...roomsStore.accounts.map(
              (account): MenuItem => ({
                id: `account-${account.id}`,
                label: account.display_name ?? t('chat-network-account'),
                selected: roomsStore.accountFilter === account.id,
                onselect: () => {
                  roomsStore.networkFilter = null;
                  roomsStore.accountFilter = account.id;
                },
              }),
            ),
          ]
        : []),
      { separator: true },
      {
        id: 'sort',
        label: t('sidebar-sort-rooms'),
        icon: ArrowUpDown,
        submenu: {
          items: () => sortItems(),
        },
      },
      {
        id: 'group-tags',
        label: t('sidebar-group'),
        icon: Tag,
        selected: prefs.roomSort === 'tag',
        onselect: () => setSort(sortForGroupToggle(prefs.roomSort, sortBeforeGroup)),
      },
      { separator: true },
      {
        id: 'mark-view',
        label: t('sidebar-mark-all-in-view-as-read'),
        icon: CheckCheck,
        disabled: !hasUnread(roomsStore.visible),
        onselect: () => markAllRead(roomsStore.visible),
      },
    ];
  }

  /** The shared tag menu, with the shared dialogs and this list's Settings navigation. */
  function tagItems(id: string): MenuItem[] {
    return tagMenuItems(id, tagCounts, {
      onrename: (tagId) => tagDialogs?.rename(tagId),
      onmanage: () => onsettings?.('tags'),
      ondelete: (target) => tagDialogs?.remove(target),
    });
  }

  const filterLabel = $derived(ROOM_FILTERS.find((f) => f.value === roomsStore.filter)?.label ?? t('room-filter-all'));
  /** The room filter in force when it is not `all`. */
  const activeFilter = $derived(roomsStore.filter === 'all' ? null : roomsStore.filter);
  /** The network or account scope in force when narrower than all networks. */
  const activeNetworkLabel = $derived.by(() => {
    if (roomsStore.networkFilter !== null) return networkName(roomsStore.networkFilter);
    if (roomsStore.accountFilter !== null) {
      const account = roomsStore.accounts.find((a) => a.id === roomsStore.accountFilter);
      return account?.display_name ?? t('chat-network-account');
    }
    return null;
  });
  /** True whenever any non-default room or network filter is active. */
  const hasActiveFilter = $derived(activeFilter !== null || activeNetworkLabel !== null);
  function resetFilters() {
    roomsStore.filter = 'all';
    roomsStore.networkFilter = null;
    roomsStore.accountFilter = null;
  }

  /** Name of the view the list shows: the rail's view, or Chats for All. */
  const viewTitle = $derived(roomsStore.filter === 'all' ? t('sidebar-chats') : filterLabel);
  /** What the heading counts: the chats the view, the filters and the search leave on screen. */
  const visibleChatCount = $derived(roomsStore.visible.length);

  interface ActiveChip {
    key: string;
    label: string;
    colour: TagColour | null;
    clear: () => void;
  }

  /** Removable chips for the network/account and tag filter in force; the view lives in the rail. */
  const activeChips = $derived.by((): ActiveChip[] => {
    const chips: ActiveChip[] = [];
    if (roomsStore.networkFilter !== null) {
      const net = roomsStore.networkFilter;
      chips.push({
        key: `network:${net}`,
        label: networkName(net),
        colour: null,
        clear: () => (roomsStore.networkFilter = null),
      });
    } else if (roomsStore.accountFilter !== null) {
      const id = roomsStore.accountFilter;
      chips.push({
        key: `account:${id}`,
        label: roomsStore.accounts.find((a) => a.id === id)?.display_name ?? t('chat-network-account'),
        colour: null,
        clear: () => (roomsStore.accountFilter = null),
      });
    }
    if (roomsStore.tagFilter !== null) {
      const id = roomsStore.tagFilter;
      const def = tagById.get(id);
      chips.push({
        key: `tag:${id}`,
        label: def?.name ?? id,
        colour: def?.colour ?? 'grey',
        clear: () => (roomsStore.tagFilter = null),
      });
    }
    return chips;
  });

  /**
   * The phone's merged chip strip already shows and toggles the network and tag filter, so that row
   * only carries what the strip has no chip for: an account filter picked from the desktop menu.
   */
  const removableChips = $derived(
    viewport.isPhone ? activeChips.filter((chip) => chip.key.startsWith('account:')) : activeChips
  );

  /** A view, network, account or tag narrows the list: the empty state then offers Clear filters. */
  const narrowed = $derived(hasActiveFilter || roomsStore.tagFilter !== null);

  /** Clears every list narrowing, including the tag filter the old reset strip never owned. */
  function clearFilters() {
    resetFilters();
    roomsStore.tagFilter = null;
  }

  /** Networks the user actually has an account on: the phone chip row only names real ones. */
  const phoneNetworks = $derived.by((): Network[] => {
    const present = new Set(roomsStore.accounts.map((a) => a.network));
    return (['telegram', 'messenger'] as const).filter((net) => present.has(net));
  });
  const showPhoneNetworks = $derived(phoneNetworks.length > 1);

  /** Row height must equal the virtual list's itemSize, so both follow the density setting. */
  const ROW_HEIGHTS: Record<Density, number> = { compact: 56, normal: 64, cozy: 72 };
  const rowHeight = $derived(ROW_HEIGHTS[themeStore.density] ?? 64);
  // The same count the shell badge shows: a forum counts once for its topics (`unreadChatCount`).
  const unreadRoomsCount = $derived(roomsStore.unreadChatCount);
  const multipleAccounts = $derived(roomsStore.accounts.length > 1);

  const joined = $derived(roomsStore.visible);
  // One row per forum: topics live beside the open conversation, not inline in the list. A topic
  // whose forum the filter dropped (search, chip) keeps its own row so it never disappears.
  const topLevel = $derived.by(() => {
    const listed = new Set(joined.map((r) => r.id));
    return joined.filter((r) => !r.parent_id || !listed.has(r.parent_id));
  });
  // The forum row stays highlighted while one of its topics is open.
  const activeForumId = $derived(roomsStore.active?.parent_id ?? null);
  // Pinned chats sit above everything else; the Archive view lists them in place.
  const pinned = $derived(roomsStore.filter === 'archive' ? [] : topLevel.filter((r) => r.pinned));
  const unpinned = $derived(roomsStore.filter === 'archive' ? topLevel : topLevel.filter((r) => !r.pinned));
  // One list for people and groups alike: pinned chats first, then every other chat in the store's order.
  const flat = $derived([...pinned, ...unpinned]);
  const searching = $derived(isSearchable(roomsStore.query));
  const nothing = $derived(roomsStore.visible.length === 0 && !searching);

  // Typing in the search box also searches message text across chats.
  $effect(() => globalSearch.schedule(roomsStore.query));
  // One linear pass over all rooms for forum topics and tag counts instead of scanning per forum or per tag.
  const forumTopicsByParent = $derived(indexForumTopics(roomsStore.rooms, { excludeArchived: true }));
  const tagCounts = $derived(countRoomsPerTag(roomsStore.rooms));
  const tagDefs = $derived(displayTags(tags.defs, roomsStore.rooms));
  const tagById = $derived(new Map(tagDefs.map((d) => [d.id, d] as const)));
  const tagChips = $derived(tagDefs.map((def) => ({ def, count: tagCounts.get(def.id) ?? 0 })));

  // Flattened virtual list entries: tag-grouped mode puts section headings ahead of each group,
  // while flat mode separates pinned chats from unpinned chats with a single hairline divider.
  const virtualItems = $derived.by((): SidebarListItem[] => {
    const list = flat;
    if (prefs.roomSort === 'tag') {
      const items: SidebarListItem[] = [];
      for (const group of groupRoomsByTag(list, tagDefs)) {
        const name = group.tag?.name ?? t('sidebar-untagged');
        items.push({
          kind: 'tag-header',
          key: `tag:${group.tag?.id ?? ''}`,
          name,
          count: group.rooms.length,
        });
        for (const room of group.rooms) {
          items.push({ kind: 'room', key: `room:${room.id}`, room });
        }
      }
      return items;
    }
    const items: SidebarListItem[] = pinned.map((room) => ({
      kind: 'room',
      key: `room:${room.id}`,
      room,
    }));
    if (pinned.length > 0 && unpinned.length > 0) {
      items.push({ kind: 'pin-divider', key: 'pin-divider' });
    }
    for (const room of unpinned) {
      items.push({ kind: 'room', key: `room:${room.id}`, room });
    }
    return items;
  });

  // Roving tabindex: the desktop room list is a single Tab stop and arrows move between rows. The
  // ids are the `button.row` ids in visual order, so the model matches the markup in every grouping
  // mode (flat, tags). Phones keep every row a normal button (touch-first UI).
  let rovingId = $state<string | null>(null);
  const rovingData = $derived.by(() => {
    const ids: string[] = [];
    const indexById = new Map<string, number>();
    for (let i = 0; i < virtualItems.length; i++) {
      const item = virtualItems[i];
      if (item.kind === 'room') {
        ids.push(item.room.id);
        indexById.set(item.room.id, i);
      }
    }
    return { ids, indexById };
  });
  const rovingIds = $derived(rovingData.ids);
  // The row that owns the Tab stop when nothing was focused yet: the open chat's own row, or the
  // forum row when the open chat is one of its topics.
  const rovingActiveId = $derived(
    roomsStore.activeRoomId !== null && rovingData.indexById.has(roomsStore.activeRoomId)
      ? roomsStore.activeRoomId
      : activeForumId,
  );
  const rovingStopId = $derived(rovingTabStop(rovingIds, rovingId, rovingActiveId));
  // Keep the single roving Tab-stop row mounted so Tabbing into the scrolled list always lands on it.
  const rovingStopIndex = $derived.by(() => {
    if (viewport.isPhone || rovingStopId === null) return undefined;
    const idx = rovingData.indexById.get(rovingStopId);
    return idx !== undefined ? [idx] : undefined;
  });

  /** Remembers the row the user last focused, so Tab returns there instead of the top of the list. */
  function onRoomFocus(roomId: string) {
    rovingId = roomId;
  }

  /**
   * Arrow-key movement for the roving list. Enter/Space still activate the focused row natively;
   * Shift+F10 is left to the row's `use:contextmenu` action, which opens the same menu as the
   * per-row "more" button (one Tab stop per list instead of two per room).
   */
  function onRoomKeydown(e: KeyboardEvent, roomId: string) {
    if (viewport.isPhone || e.defaultPrevented || e.ctrlKey || e.metaKey) return;
    if (e.altKey) {
      // Alt+Arrow rearranges a pinned chat inside its account's pinned block.
      if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
      const room = roomsStore.rooms.find((r) => r.id === roomId);
      if (!room?.pinned) return;
      e.preventDefault();
      const block = pinnedBlockOf(room.account_id);
      const index = block.indexOf(roomId);
      if (index === -1) return;
      const target = e.currentTarget instanceof HTMLElement ? e.currentTarget : null;
      void reorderPinnedTo(room.account_id, roomId, index + (e.key === 'ArrowUp' ? -1 : 1));
      // The keyed row moves in the DOM; keep the keyboard on it.
      void tick().then(() => {
        const moved = groupsEl?.querySelector<HTMLElement>(roomRowSelector(roomId));
        (moved ?? target)?.focus();
      });
      return;
    }
    const next = rovingTargetIndex(rovingIds.length, rovingIds.indexOf(roomId), e.key);
    if (next === null) return;
    const targetId = rovingIds[next];
    const list = e.currentTarget instanceof Element ? e.currentTarget.closest('.groups') : groupsEl;
    if (!list) return;
    e.preventDefault();
    rovingId = targetId;
    const row = list.querySelector<HTMLElement>(roomRowSelector(targetId));
    if (row) {
      row.focus();
      return;
    }
    const virtualIndex = rovingData.indexById.get(targetId);
    if (virtualIndex !== undefined) {
      vlist?.scrollToIndex(virtualIndex, { align: 'nearest' });
      let attempts = 3;
      const focusWhenMounted = () => {
        const mounted = list.querySelector<HTMLElement>(roomRowSelector(targetId));
        if (mounted) {
          mounted.focus();
          return;
        }
        if (--attempts > 0) requestAnimationFrame(focusWhenMounted);
      };
      void tick().then(focusWhenMounted);
    }
  }

  // Pinned chats can be rearranged by hand, but only inside the pinned block of their own account:
  // each network keeps its own pin order, so a Telegram chat has no place among Messenger pins.
  // The pinned block is the ordered pinned rows of one account as the list shows them now.
  function pinnedBlockOf(accountId: string): string[] {
    return pinned.filter((r) => r.account_id === accountId).map((r) => r.id);
  }

  /** Moves `roomId` to `toIndex` within its account's pinned block and tells the store. */
  function reorderPinnedTo(accountId: string, roomId: string, toIndex: number): Promise<void> {
    const before = pinnedBlockOf(accountId);
    const after = movePinned(before, roomId, toIndex);
    if (!orderChanged(before, after)) return Promise.resolve();
    return roomsStore.reorderPinned(accountId, after);
  }

  /** The pinned row being dragged, and where it would land: the row under the pointer plus the half it is over. */
  let dragging = $state<{ roomId: string; accountId: string } | null>(null);
  let dropTarget = $state<{ roomId: string; after: boolean } | null>(null);

  /** Whether `r` can accept the current drag: a pinned chat of the same account that is not the dragged one. */
  function acceptsDrop(r: RoomItem): boolean {
    return dragging !== null && r.pinned && r.account_id === dragging.accountId && r.id !== dragging.roomId;
  }

  function onRowDragStart(e: DragEvent, r: RoomItem) {
    if (viewport.isPhone || !r.pinned || prefs.roomSort === 'tag') {
      e.preventDefault();
      return;
    }
    dragging = { roomId: r.id, accountId: r.account_id };
    dropTarget = null;
    if (e.dataTransfer) {
      e.dataTransfer.effectAllowed = 'move';
      // Some webviews drop the drag without a payload; the id is also what the drop handler reads.
      e.dataTransfer.setData('text/plain', r.id);
    }
  }

  function onRowDragOver(e: DragEvent, r: RoomItem) {
    if (!acceptsDrop(r)) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const after = e.clientY >= rect.top + rect.height / 2;
    if (dropTarget?.roomId !== r.id || dropTarget.after !== after) dropTarget = { roomId: r.id, after };
  }

  function onRowDragLeave(e: DragEvent, r: RoomItem) {
    // Leaving for a child element is not leaving the row.
    const next = e.relatedTarget;
    if (next instanceof Node && (e.currentTarget as HTMLElement).contains(next)) return;
    if (dropTarget?.roomId === r.id) dropTarget = null;
  }

  function onRowDrop(e: DragEvent, r: RoomItem) {
    if (!dragging || !acceptsDrop(r)) return;
    e.preventDefault();
    const { roomId, accountId } = dragging;
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const after = e.clientY >= rect.top + rect.height / 2;
    const block = pinnedBlockOf(accountId);
    const from = block.indexOf(roomId);
    let to = block.indexOf(r.id) + (after ? 1 : 0);
    // Removing the dragged row first shifts every index behind it by one.
    if (from !== -1 && from < to) to -= 1;
    endDrag();
    void reorderPinnedTo(accountId, roomId, to);
  }

  function endDrag() {
    dragging = null;
    dropTarget = null;
  }

  // A filter on a tag that no longer exists (deleted here or elsewhere) would hide every room.
  $effect(() => {
    const filter = roomsStore.tagFilter;
    if (filter !== null && !tagById.has(filter)) roomsStore.tagFilter = null;
  });

  // The compact rail hides the search field, so entering compact mode clears the query rather than
  // leaving a silently narrowed list. Filters stay: the navigation rail shows and clears them even
  // while the room list is collapsed (BUILD.md, Copper Fluent).
  $effect(() => {
    if (!compact) return;
    untrack(() => {
      if (roomsStore.query !== '') roomsStore.query = '';
    });
  });

  // Drafts survive a restart: the list shows them once the rooms are known.
  $effect(() => {
    if (roomsStore.loaded) untrack(() => void draftsStore.loadAll());
  });

  /** Accessible name for a compact rail avatar button: chat name, unread state, mute and pin state. */
  function compactRoomLabel(
    r: RoomItem,
    unread: number,
    muted: boolean,
    markedUnread: boolean,
    showPinned: boolean,
    until: string | null,
  ): string {
    const parts = [roomTitle(r)];
    if (unread > 0) parts.push(`${unread} ${t('sidebar-unread')}`);
    else if (markedUnread) parts.push(t('sidebar-marked-as-unread'));
    if (muted) parts.push(until ?? t('sidebar-notifications-muted'));
    if (showPinned) parts.push(t('sidebar-pinned'));
    return parts.join(', ');
  }
</script>

<!-- The pane's quiet overflow control beside the traffic lights. -->
{#snippet paneMore()}
  <button
    type="button"
    class="icon pane-more"
    aria-label={t('common-more')}
    data-tooltip={t('common-more')}
    aria-haspopup="menu"
    use:contextmenu={moreItems}
    onclick={(e) => openMenuFrom(e.currentTarget as HTMLElement, moreItems(), t('common-more'))}
  >
    <Icon icon={Ellipsis} size={16} />
  </button>
{/snippet}

{#snippet roomRow(r: RoomItem, opts: RoomRowOptions)}
  {@const unread = opts.unread ?? roomsStore.unreadOf(r)}
  {@const active = opts.active ?? r.id === roomsStore.activeRoomId}
  {@const muted = isRoomMuted(r)}
  {@const markedUnread = !!r.marked_unread && unread === 0}
  {@const draft = active ? null : roomsStore.draftOf(r)}
  {@const until =
    r.muted_until !== null && r.muted_until < MUTE_FOREVER
      ? muteEndLabel(r.muted_until, Date.now(), (ms) => formatListTime(ms))
      : null}
  {@const showPinned = r.pinned && roomsStore.filter !== 'archive'}
  {@const reorderable = showPinned && !viewport.isPhone && prefs.roomSort !== 'tag'}
  {@const firstTag = r.tags.length > 0 ? tagById.get(r.tags[0]) : undefined}
  {@const tagLabel = firstTag
    ? t('sidebar-tags-label', { tags: r.tags.map((id) => tagById.get(id)?.name ?? id).join(', ') })
    : ''}
  {@const dropBefore = dropTarget?.roomId === r.id && !dropTarget.after}
  {@const dropAfter = dropTarget?.roomId === r.id && dropTarget.after}
  <!-- Same clock the list sorts by: the network's activity time stands in for a chat this device
       has no history for, so its row is dated instead of blank. 0 means no known time. -->
  {@const at = activityOf(r)}
  {@const compactLabelId = `${uid}-rail-${r.id}`}
  <div
    class="row-wrap"
    class:dragging={dragging?.roomId === r.id}
    class:drop-before={dropBefore}
    class:drop-after={dropAfter}
  >
    {#if renderedCompact}
      <!-- Kept outside the button and wired with aria-labelledby so TooltipLayer still shows the
           chat name tooltip even for read, unpinned chats (where textContent would otherwise match
           data-tooltip) while keeping a single shared button element without label-in-name drift. -->
      <span id={compactLabelId} class="visually-hidden">
        {compactRoomLabel(r, unread, muted, markedUnread, showPinned, until)}
      </span>
    {/if}
    <button
      type="button"
      class="row"
      class:compact-row={renderedCompact}
      class:active
      class:unread={(unread > 0 || markedUnread) && !muted}
      class:muted
      data-room-id={r.id}
      aria-current={active ? 'true' : undefined}
      aria-labelledby={renderedCompact ? compactLabelId : undefined}
      data-tooltip={renderedCompact ? roomTitle(r) : undefined}
      aria-keyshortcuts={reorderable ? 'Shift+F10 Alt+ArrowUp Alt+ArrowDown' : 'Shift+F10'}
      tabindex={viewport.isPhone ? undefined : r.id === rovingStopId ? 0 : -1}
      draggable={reorderable ? 'true' : undefined}
      use:contextmenu={() => roomItems(r)}
      onclick={() => openRoom(opts.openId ?? r.id)}
      onfocus={() => onRoomFocus(r.id)}
      onkeydown={(e) => onRoomKeydown(e, r.id)}
      ondragstart={reorderable ? (e) => onRowDragStart(e, r) : undefined}
      ondragend={reorderable ? endDrag : undefined}
      ondragover={(e) => onRowDragOver(e, r)}
      ondragleave={(e) => onRowDragLeave(e, r)}
      ondrop={(e) => onRowDrop(e, r)}
    >
      {#if renderedCompact}
        <span class="pinned avatar" aria-hidden="true">
          <RoomAvatar
            roomId={r.id}
            displayName={roomTitle(r)}
            source={r.avatar}
            size={40}
            shape="circle"
          />
          {#if multipleAccounts}
            <span class="net" data-network={r.network}><NetworkIcon network={r.network} label={networkName(r.network)} /></span>
          {/if}
          {#if unread > 0}
            <span class="rail-badge">
              <Badge count={unread} variant={muted ? 'muted' : 'default'} />
            </span>
          {:else if markedUnread}
            <span class="rail-badge">
              <span class="dot accent"></span>
            </span>
          {/if}
        </span>
      {:else}
        <span class="pinned avatar">
          <RoomAvatar roomId={r.id} displayName={roomTitle(r)} source={r.avatar} size={40} shape="circle" />
        </span>
        <span class="text">
          <span class="title">{roomTitle(r)}</span>
          {#if draft}
            <span class="preview">
              {#if multipleAccounts}<span class="line-net"><NetworkIcon network={r.network} label={networkName(r.network)} size={14} /></span>{/if}
              <span class="preview-text"><span class="draft">{t('sidebar-draft')}</span> {draft}</span>
            </span>
          {:else if opts.preview !== undefined}
            {#if opts.preview}
              <span class="preview">
                {#if multipleAccounts}<span class="line-net"><NetworkIcon network={r.network} label={networkName(r.network)} size={14} /></span>{/if}
                <span class="preview-text">{opts.preview}</span>
              </span>
            {/if}
          {:else if prefs.roomListPreviews && r.latest_event}
            <span class="preview">
              {#if multipleAccounts}<span class="line-net"><NetworkIcon network={r.network} label={networkName(r.network)} size={14} /></span>{/if}
              <span class="preview-text">{r.latest_event.body}</span>
            </span>
          {/if}
        </span>
        {#if showPinned}
          <span class="visually-hidden">{t('sidebar-pinned')}</span>
        {/if}
        {#if muted && showPinned && unread === 0}
          <span class="visually-hidden">{until ?? t('sidebar-notifications-muted')}</span>
        {/if}
        <!-- Time over at most one mark: unread badge, else marked-unread dot, else pin glyph, else
             mute, else the first tag's colour. Two marks never share the column. -->
        <span class="meta">
          {#if at > 0}
            <time class="time" datetime={new Date(at).toISOString()}>{formatListTime(at)}</time>
          {/if}
          {#if unread > 0 || markedUnread || showPinned || muted || firstTag}
            <span class="mark">
              {#if unread > 0}
                <Badge count={unread} variant={muted ? 'muted' : 'default'} />
              {:else if markedUnread}
                <span class="dot accent" role="img" aria-label={t('sidebar-marked-as-unread')}></span>
              {:else if showPinned}
                <span class="pin-mark">
                  <Icon icon={Pin} size={16} />
                </span>
              {:else if muted}
                <Icon icon={BellOff} size={16} label={until ?? t('sidebar-notifications-muted')} />
              {:else if firstTag}
                <span class="tag-dot" role="img" aria-label={tagLabel} style:background={TAG_COLOUR_VARS[firstTag.colour ?? 'grey']}></span>
              {/if}
            </span>
          {/if}
        </span>
      {/if}
    </button>
    {#if !renderedCompact && !viewport.isPhone}
      <button
        type="button"
        class="more"
        tabindex="-1"
        aria-label={t('sidebar-room-actions', { room: roomTitle(r) })}
        data-tooltip={t('common-more')}
        onclick={(e) => openMenuFrom(e.currentTarget, roomItems(r), t('common-more'))}
      >
        <Icon icon={Ellipsis} size={16} />
      </button>
    {/if}
  </div>
{/snippet}

<!-- A forum is a container of conversations. Like Telegram, opening it lands in its most recently
     active topic and the rail beside the messages switches from there; a forum with no topics
     opens itself. Archived topics are chats of their own, so they stay out of the badge and the
     click. -->
{#snippet forumRow(r: RoomItem)}
  {@const topics = forumTopicsByParent.get(r.id) ?? []}
  {@const totals = forumTotals(r, topics, (x) => roomsStore.unreadOf(x))}
  <!-- The forum row previews the conversation that moved last, the way Telegram's chat list does.
       A forum has no messages of its own, so its own preview is always empty; the newest topic's
       message is what a user is looking for, and the topic count only stands in when no topic has
       history on this device yet. -->
  {@const newest = topics[0] ?? null}
  {@const lastMessage = prefs.roomListPreviews ? newest?.latest_event?.body ?? null : null}
  {@const count = topics.length > 0 ? t('forum-topic-count', { count: topics.length }) : null}
  {@render roomRow(r, {
    unread: totals.notifications,
    active: r.id === roomsStore.activeRoomId || r.id === activeForumId,
    preview: lastMessage ?? count,
    openId: newest?.id ?? r.id,
  })}
{/snippet}

{#snippet listRow(r: RoomItem)}
  <RoomSwipe
    id={r.id}
    enabled={viewport.isPhone}
    archived={r.archived}
    muted={isRoomMuted(r)}
    onarchive={() => void roomsStore.setArchived(r.id, !r.archived)}
    onmute={() => void (isRoomMuted(r) ? unmuteRoom(r.id) : muteRoom(r.id, null))}
  >
    {#if r.is_forum}
      {@render forumRow(r)}
    {:else}
      {@render roomRow(r, {})}
    {/if}
  </RoomSwipe>
{/snippet}

{#snippet roomList(_list: RoomItem[])}
  <VList
    bind:this={vlist}
    data={virtualItems}
    getKey={(item: SidebarListItem) => item.key}
    itemSize={renderedCompact ? 54 : rowHeight}
    bufferSize={250}
    ssrCount={15}
    keepMounted={rovingStopIndex}
    role="list"
    style="height: 100%; width: 100%; overflow-x: hidden; overscroll-behavior: contain; -webkit-overflow-scrolling: touch; touch-action: pan-y;"
  >
    {#snippet children(item: SidebarListItem)}
      {#if item.kind === 'tag-header'}
        {#if !renderedCompact}
          <div class="vlist-header" role="presentation">
            <h4>
              <span>{item.name}</span>
              <span class="section-count">{item.count}</span>
            </h4>
          </div>
        {:else if virtualItems[0]?.key !== item.key}
          <div class="pin-divider" role="presentation"><span aria-hidden="true"></span></div>
        {/if}
      {:else if item.kind === 'pin-divider'}
        <div class="pin-divider" role="presentation"><span aria-hidden="true"></span></div>
      {:else}
        <div class="vlist-row" role="listitem">
          {@render listRow(item.room)}
        </div>
      {/if}
    {/snippet}
  </VList>
{/snippet}

<section
  bind:this={sidebarEl}
  class="sidebar"
  class:compact={renderedCompact}
  data-transition={transitionPhase === 'idle' ? undefined : transitionPhase}
  aria-label={t('sidebar-rooms')}
>
  <!-- Top bar beside (or below, in the compact rail) the traffic lights. -->
  <header class="head" data-tauri-drag-region use:contextmenu={paneItems}>
    {#if renderedCompact}
      <button
        type="button"
        class="icon rail-expand"
        aria-label={t('sidebar-expand')}
        data-tooltip={t('sidebar-expand')}
        onclick={() => onexpand?.()}
      >
        <Icon icon={PanelLeft} size={16} />
      </button>
      <button
        type="button"
        class="icon rail-search"
        aria-label={t('sidebar-search-rooms-and-messages')}
        data-tooltip={t('common-search')}
        data-shortcut={shortcutLabel('K')}
        onclick={() => onsearch?.()}
      >
        <Icon icon={Search} size={16} />
      </button>
    {:else}
      <!-- The view names the list and counts what it holds; sort sits beside the count and the
           pane's overflow menu keeps every other control (filters, accounts, grouping) reachable. -->
      <div class="title-row">
        <h1 class="view-title">{viewTitle}</h1>
        <span class="chat-count">{t('sidebar-chat-count', { count: visibleChatCount })}</span>
        <button
          type="button"
          class="icon sort-open"
          aria-label={t('sidebar-sort')}
          data-tooltip={t('sidebar-sort')}
          aria-haspopup="menu"
          use:contextmenu={sortItems}
          onclick={(e) => openMenuFrom(e.currentTarget as HTMLElement, sortItems(), t('sidebar-sort'))}
        >
          <Icon icon={ArrowUpDown} size={16} />
        </button>
        {@render paneMore()}
      </div>
    {/if}
  </header>

  {#if !renderedCompact}
    {#if refreshStore.busy}
      <p class="refreshing" role="status">{t('sidebar-refreshing-hellip')}</p>
    {:else if refreshStore.error && !connectivity.offline}
      <p class="error" role="alert">{refreshStore.error}</p>
    {/if}

    <!-- The rail carries the Alloy mark; the list card only needs the one search field. -->
    <div class="search-row">
      <div class="search">
        <Icon icon={Search} size={16} />
        <!-- Short placeholder: at 200px the long one clipped to "Search e". Full name stays on the input. -->
        <input
          type="search"
          placeholder={t('common-search')}
          aria-label={t('sidebar-search-rooms-and-messages')}
          bind:value={roomsStore.query}
        />
        {#if !viewport.isPhone}<kbd>{shortcutLabel('K')}</kbd>{/if}
      </div>
    </div>

    {#if viewport.isPhone}
      <!-- Phones have no rail: the views are one sideways-scrolling segmented row, and the
           networks and tags follow as chips. -->
      <div class="view-segments" role="toolbar" aria-label={t('rail-views')}>
        {#each ROOM_FILTERS as view (view.value)}
          <button
            type="button"
            class="segment"
            aria-current={roomsStore.filter === view.value ? 'page' : undefined}
            onclick={() => (roomsStore.filter = view.value)}
          >
            {view.label}
          </button>
        {/each}
      </div>
      {#if showPhoneNetworks || tagChips.length > 0}
        <!-- One sideways-scrolling strip: the networks the user has, the tags, and Group. The set
             of chips the phone offers, in one row under the view segments. -->
        <div class="tag-filter" role="toolbar" aria-label={t('sidebar-phone-filters')}>
          {#if showPhoneNetworks}
            {#each phoneNetworks as net (net)}
              <button
                type="button"
                class="filter-chip"
                aria-pressed={roomsStore.networkFilter === net}
                onclick={() => {
                  roomsStore.networkFilter = roomsStore.networkFilter === net ? null : net;
                  roomsStore.accountFilter = null;
                }}
              >
                <!-- The chip's own label names the network; the glyph is decoration beside it. -->
                <span aria-hidden="true"><NetworkIcon network={net} label={networkName(net)} size={14} /></span>
                <span class="chip-label">{networkName(net)}</span>
              </button>
            {/each}
          {/if}
          {#each tagChips as chip (chip.def.id)}
            <div class="tag-chip" use:contextmenu={() => tagItems(chip.def.id)}>
              <TagChip
                label={chip.def.name}
                colour={chip.def.colour}
                count={chip.count}
                pressed={roomsStore.tagFilter === chip.def.id}
                onclick={() => (roomsStore.tagFilter = roomsStore.tagFilter === chip.def.id ? null : chip.def.id)}
              />
            </div>
          {/each}
          {#if tagChips.length > 0}
            <!-- Beside the chips, not only in the sort submenu: a menu toggle also loses the sort it
                 covered (#116). -->
            <TagChip
              label={t('sidebar-group')}
              title={prefs.roomSort === 'tag' ? t('sidebar-show-one-list') : t('sidebar-group-rooms-by-tag')}
              pressed={prefs.roomSort === 'tag'}
              onclick={() => setSort(sortForGroupToggle(prefs.roomSort, sortBeforeGroup))}
            />
          {/if}
        </div>
      {/if}
    {/if}

    {#if removableChips.length > 0}
      <!-- Removable chips for the filter in force: one press clears it, and the label names it. On a
           phone the merged chip strip above shows and clears networks and tags itself, so only the
           account filter, which has no chip there, still needs this row. -->
      <div class="filter-chips" role="toolbar" aria-label={t('sidebar-active-filters')}>
        {#each removableChips as chip (chip.key)}
          <button
            type="button"
            class="filter-chip"
            data-tooltip={t('sidebar-remove-filter', { filter: chip.label })}
            onclick={chip.clear}
          >
            {#if chip.colour}
              <span
                class="tag-dot"
                aria-hidden="true"
                style:background={TAG_COLOUR_VARS[chip.colour]}
              ></span>
            {/if}
            <span class="chip-label">{chip.label}</span>
            <!-- The X is the action: it removes this one filter, so the name says that rather than
                 "clear filters", which would imply every filter at once. -->
            <span class="chip-remove" aria-hidden="true"><Icon icon={X} size={16} /></span>
            <span class="visually-hidden">{t('common-remove')}</span>
          </button>
        {/each}
      </div>
    {/if}

    {#if tags.error && !connectivity.offline}
      <p class="error" role="alert">{tags.error}</p>
    {/if}
  {/if}

  <div
    class="groups"
    bind:this={groupsEl}
    use:contextmenu={paneItems}
    use:pullToRefresh={{
      onrefresh: () => void refreshStore.run(),
      enabled: viewport.isPhone,
      isAtTop: () => (vlist ? vlist.getScrollOffset() <= 0 : true),
    }}
  >
    {#if prefs.roomSort === 'tag'}
      {#if flat.length > 0}
        <section class="group rooms-group" aria-label={t('sidebar-rooms-by-tag')}>
          {@render roomList([...pinned, ...unpinned])}
        </section>
      {/if}
    {:else if flat.length > 0}
      <section class="group rooms-group" aria-label={t('sidebar-room-list')}>
        {@render roomList([...pinned, ...unpinned])}
      </section>
    {/if}

    {#if searching && !renderedCompact}
      <section class="group search-results" aria-label={t('sidebar-messages')}>
        <h3><span>{t('sidebar-messages')}</span><span class="section-count">{globalSearch.hits.length}</span></h3>
        {#if globalSearch.error}
          <p class="error" role="alert">{globalSearch.error}</p>
        {:else if globalSearch.loading && globalSearch.hits.length === 0}
          <p class="note" role="status">{t('sidebar-searching')}</p>
        {:else if globalSearch.hits.length === 0}
          <p class="note">{t('sidebar-no-messages-found')}</p>
        {:else}
          <ul>
            {#each globalSearch.hits as hit (hit.room_id + hit.event_id)}
              <li>
                <button type="button" class="hit" onclick={() => void globalSearch.open(hit, openRoom)}>
                  <span class="hit-meta">
                    <Avatar userId={hit.sender} displayName={hit.sender_display_name} size="sm" />
                    <span class="hit-room">{hit.room_name ?? t('sidebar-room')}<time datetime={new Date(hit.timestamp_millis).toISOString()}>{formatListTime(hit.timestamp_millis)}</time></span>
                  </span>
                  <span class="hit-body">
                    <span class="hit-sender">{hit.sender_display_name ?? hit.sender}:</span>
                    {#each highlightRuns(hit.body, globalSearch.query) as run, i (i)}{#if run.match}<mark>{run.text}</mark>{:else}{run.text}{/if}{/each}
                  </span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/if}

    {#if nothing && !renderedCompact}
      {#if narrowed}
        <div class="filter-empty" role="status">
          <p class="empty">{t('sidebar-filter-empty')}</p>
          <Button variant="secondary" size="sm" onclick={clearFilters}>
            {t('sidebar-clear-filters')}
          </Button>
        </div>
      {:else}
        <p class="empty">
          {#if !roomsStore.loaded}{t('sidebar-loading-conversations')}{:else if roomsStore.query}{t('sidebar-no-matches')}{:else}{t('sidebar-nothing-here-yet')}{/if}
        </p>
      {/if}
    {/if}
  </div>

  {#if !renderedCompact}
    <UpdateNotice />
  {/if}
</section>

<TagDialogs bind:this={tagDialogs} />

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    container-type: inline-size;
    height: 100%;
    background: transparent;
    color: var(--alloy-color-text-secondary);
    /* The virtual list measures rows with the same value, so both follow the density setting. */
    --sidebar-row-height: 64px;
    /* One content rail for the list card: the heading, the search field, the phone's filter rows
       and the row content all start and end here. */
    --sidebar-inset: calc(var(--alloy-layout-row-inset) + var(--alloy-layout-row-pad-x));
  }
  :global(:root[data-density='compact']) .sidebar {
    --sidebar-row-height: 56px;
  }
  :global(:root[data-density='cozy']) .sidebar {
    --sidebar-row-height: 72px;
  }
  /* Hold rendered width during the expand/collapse swap so text never squashes or wraps and
     avatars stay anchored while the column clips overflow. */
  .sidebar:not(.compact)[data-transition] {
    min-width: var(--sidebar-width, 0);
  }
  .sidebar.compact[data-transition] {
    width: var(--sidebar-rail-width, 72px);
  }
  .sidebar > :global(*) {
    transition: opacity var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease-in-out);
  }
  .sidebar[data-transition='out'] > :global(*) {
    opacity: 0;
  }
  .sidebar[data-transition='swap'] > :global(*) {
    opacity: 0;
    transition: none;
  }
  .sidebar[data-transition='in'] > :global(*) {
    opacity: 1;
    transition: opacity var(--alloy-motion-duration-fast) var(--alloy-motion-easing-enter);
  }
  @media (prefers-reduced-motion: reduce) {
    .sidebar > :global(*) {
      transition: none;
    }
  }
  :global(:root[data-reduced-motion='true']) .sidebar > :global(*) {
    transition: none;
  }
  /* The list card's title row: the view's name, what it holds, and the sort control. With the
     navigation rail on screen the list card sits in the window, not under the traffic lights. */
  .head {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex-shrink: 0;
    min-height: var(--alloy-layout-header-height);
    padding: var(--alloy-spacing-scale-3) var(--sidebar-inset) 0;
  }
  /* Compact rail: the 72px column sits under the macOS traffic lights, so its two controls clear
     them vertically instead of sitting beside them. */
  .sidebar.compact .head {
    justify-content: center;
    min-height: 0;
    height: auto;
    padding: calc(var(--alloy-spacing-scale-2) + var(--alloy-titlebar-lights-inset) / 2)
      var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
  }
  .title-row {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    width: 100%;
    min-width: 0;
  }
  .view-title {
    margin: 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--alloy-typography-size-xxl);
    font-weight: var(--alloy-typography-weight-bold);
    line-height: var(--alloy-typography-line-height-tight);
    letter-spacing: -0.02em;
    color: var(--alloy-color-text-primary);
  }
  .chat-count {
    margin-left: auto;
    flex: none;
    white-space: nowrap;
    font-size: var(--alloy-font-size-meta);
    color: var(--alloy-color-text-muted);
  }
  .pane-more,
  .sort-open {
    flex: none;
  }
  /* Narrow: the shortcut chip and then the leading glyph go, and the right padding tightens, so a
     longer locale still fits beside the native search cancel slot instead of clipping mid-word. */
  @container (max-width: 260px) {
    .search kbd {
      display: none;
    }
  }
  @container (max-width: 220px) {
    .search {
      gap: 0;
      padding-right: var(--alloy-spacing-scale-1);
    }
    /* The wrapper carries an inline `display`, so hiding it needs the override. */
    .search > :global(.alloy-icon-wrapper) {
      display: none !important;
    }
  }
  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  .search-row {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    flex-shrink: 0;
    min-width: 0;
    margin: 0 var(--sidebar-inset) var(--alloy-spacing-scale-2);
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    /* Zero basis with `min-width: 0` up the chain: the field shrinks instead of overflowing. */
    flex: 1 1 0;
    min-width: 0;
    height: var(--alloy-layout-control-height);
    margin: 0;
    padding: 0 var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-muted);
    transition: background var(--alloy-motion-duration-fast) ease;
  }
  @media (hover: hover) {
    .search:hover {
      background: var(--alloy-color-surface-hover);
    }
  }
  .search:focus-within {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 0;
  }
  .search input {
    flex: 1;
    min-width: 0;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--alloy-color-text-primary);
    font: inherit;
    font-size: var(--alloy-font-size-preview);
  }
  .search input::placeholder {
    color: var(--alloy-color-text-muted);
  }
  .search input:focus {
    outline: none;
  }
  .search kbd {
    flex: none;
    padding: 2px 5px; /* token-audit: kbd chip inset, set by the 10px meta text */
    border: 1px solid var(--alloy-color-border-hairline);
    border-radius: var(--alloy-radii-sm);
    background: color-mix(in srgb, var(--alloy-color-text-primary) 4%, transparent);
    font-family: inherit;
    font-size: 10px;
    line-height: 1;
    color: var(--alloy-color-text-muted);
  }
  /* Phones have no rail: one sideways-scrolling segmented row switches the view. */
  .view-segments {
    display: flex;
    gap: 2px;
    flex-shrink: 0;
    min-width: 0;
    margin: 0 var(--sidebar-inset) var(--alloy-spacing-scale-2);
    padding: 3px;
    border-radius: var(--alloy-radii-lg);
    background: var(--alloy-segment-track);
    overflow-x: auto;
    scrollbar-width: none;
    overscroll-behavior-x: contain;
    touch-action: pan-x;
  }
  .view-segments::-webkit-scrollbar {
    display: none;
  }
  .segment {
    flex: none;
    height: 34px;
    padding: 0 var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    font: inherit;
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-text-secondary);
    white-space: nowrap;
    cursor: pointer;
  }
  .segment[aria-current='page'] {
    background: var(--alloy-segment-thumb);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-text-primary);
  }
  .segment:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
  }

  /* Removable filter chips and the phone's network toggles share one quiet pill. */
  .filter-chips {
    display: flex;
    gap: var(--alloy-spacing-scale-2);
    flex-shrink: 0;
    min-width: 0;
    margin: 0 var(--sidebar-inset) var(--alloy-spacing-scale-2);
    overflow-x: auto;
    scrollbar-width: none;
    overscroll-behavior-x: contain;
    touch-action: pan-x;
  }
  .filter-chips::-webkit-scrollbar {
    display: none;
  }
  .filter-chip {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex: none;
    height: 32px;
    padding: 0 var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-primary);
    font: inherit;
    font-size: var(--alloy-font-size-meta);
    white-space: nowrap;
    cursor: pointer;
  }
  .filter-chip[aria-pressed='true'] {
    background: var(--alloy-badge-soft);
  }
  /* Phones: the merged network-and-tag strip keeps 44px touch targets. */
  .tag-filter .filter-chip {
    height: 44px;
  }
  .filter-chip:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }
  .chip-label {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .line-net {
    display: inline-flex;
    flex: none;
    margin-right: 3px;
    vertical-align: -2px;
    color: var(--alloy-color-text-muted);
  }
  .filter-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    padding: var(--alloy-spacing-scale-6) var(--alloy-spacing-scale-4);
    text-align: center;
  }
  .tag-chip {
    display: contents;
  }
  /* One compact strip that scrolls sideways: the phone's networks, tags and Group in the same
     row, so the list keeps one filter row under the view segments instead of three. */
  .tag-filter {
    display: flex;
    flex-wrap: nowrap;
    align-items: center;
    flex-shrink: 0;
    gap: var(--alloy-spacing-scale-2);
    margin: 0 var(--sidebar-inset) var(--alloy-spacing-scale-2);
    padding: 2px 0;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
    -webkit-overflow-scrolling: touch;
    overscroll-behavior-x: contain;
    touch-action: pan-x;
  }
  .tag-filter::-webkit-scrollbar {
    display: none;
  }
  .error {
    margin: 0 var(--alloy-layout-row-inset) var(--alloy-spacing-scale-2);
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-status-error);
  }
  .groups {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    /* Rows carry the inset on both sides; together they put the row content on --sidebar-inset. */
    padding: 0 var(--alloy-layout-row-inset) var(--alloy-spacing-scale-2);
  }
  .rooms-group {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
  }
  .search-results {
    flex: 0 1 50%;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    overscroll-behavior: contain;
    -webkit-overflow-scrolling: touch;
    touch-action: pan-y;
  }
  .search-results:first-child {
    flex: 1;
  }
  .vlist-row {
    padding-bottom: 2px;
  }
  /* Hairline between pinned chats and regular chats (uses padding, not margin, so VList measures it). */
  .pin-divider {
    display: flex;
    align-items: center;
    padding: var(--alloy-spacing-scale-1) var(--alloy-layout-row-inset);
  }
  .pin-divider > span {
    display: block;
    width: 100%;
    height: 1px;
    background: var(--alloy-color-border-hairline);
  }
  .sidebar.compact .pin-divider {
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
  }
  /* Small muted section label: quiet, aligned to the row content rail. */
  .group h3,
  .group h4 {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
    margin: 0;
    padding: var(--alloy-spacing-scale-2) calc(var(--alloy-layout-row-inset) + 1px) var(--alloy-spacing-scale-1);
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-text-muted);
  }
  .group > h3:first-child {
    padding-top: var(--alloy-spacing-scale-1);
  }
  .group h3 > span:first-child {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .section-count {
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-regular);
    font-variant-numeric: tabular-nums;
    color: var(--alloy-color-text-muted);
  }
  .group ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  /* Named `.pinned`, not `.fixed`: Tailwind's utilities layer emits a global `.fixed{position:fixed}`
     and a bare `.fixed` class would turn the avatar container into a viewport-fixed box. */
  .pinned {
    flex: none;
    display: inline-flex;
  }
  .tag-dot {
    width: var(--alloy-spacing-scale-2);
    height: var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
  }
  /* Flat, quiet, compact row: avatar · text · meta. Selected row is a rounded pill with a subtle
     lighter fill (Rex style), keeping hierarchy in tone and weight rather than heavy colour. */
  .row {
    position: relative;
    display: grid;
    grid-template-columns: 40px minmax(0, 1fr) auto;
    align-items: center;
    column-gap: var(--alloy-spacing-scale-3);
    width: 100%;
    min-width: 0;
    height: var(--sidebar-row-height);
    box-sizing: border-box;
    padding: 0 var(--alloy-layout-row-pad-x);
    border: 0;
    border-radius: var(--alloy-radii-lg);
    background: transparent;
    color: var(--alloy-color-text-secondary);
    font: inherit;
    text-align: left;
    transition: background var(--alloy-motion-duration-fast) ease;
  }
  button.row {
    cursor: pointer;
  }
  @media (hover: hover) {
    button.row:not(.active):hover {
      background: color-mix(in srgb, var(--alloy-color-text-primary) 5%, transparent);
    }
  }
  /* The selected chat is a solid copper pill with ink on it; nothing else in an unselected row
     turns copper (only its unread badge and draft marker do). */
  button.row.active {
    background: var(--alloy-selected-surface);
    color: var(--alloy-selected-text);
  }
  /* Compact avatar rail item: centred avatar with corner unread badge and clear active highlight. */
  button.row.compact-row {
    --rail-item-surface: var(--alloy-color-surface-subtle);
    display: flex;
    align-items: center;
    justify-content: center;
    min-height: 52px;
    padding: var(--alloy-spacing-scale-1) 0;
    border-radius: var(--alloy-radii-lg);
    text-align: center;
  }
  button.row.compact-row.active {
    --rail-item-surface: var(--alloy-color-accent-subtle);
    background: var(--alloy-color-accent-subtle);
    border-color: color-mix(in srgb, var(--alloy-color-accent-primary) 28%, transparent);
  }
  button.row.compact-row.active::before {
    content: '';
    position: absolute;
    inset-block: var(--alloy-spacing-scale-3);
    inset-inline-start: 0;
    width: 3px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-accent-primary);
  }
  button.row.compact-row .net {
    background: var(--rail-item-surface);
    box-shadow: 0 0 0 2px var(--rail-item-surface);
  }
  .rail-badge {
    position: absolute;
    top: -4px;
    right: -6px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--alloy-radii-full);
    box-shadow: 0 0 0 2px var(--rail-item-surface);
  }
  .rail-badge .dot {
    width: 10px;
    height: 10px;
  }
  .row.unread {
    color: var(--alloy-color-text-primary);
  }
  /* Compact two-line rhythm: an 18px title over a 16px preview, mirrored by the meta column. */
  .text {
    display: grid;
    grid-template-rows: 18px 16px;
    align-content: center;
    gap: 2px;
    min-width: 0;
  }
  /* Title at full contrast, preview one step back; hierarchy is weight and tone. */
  .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--alloy-font-size-title);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: 18px;
    letter-spacing: -0.01em;
    color: var(--alloy-color-text-primary);
  }
  /* Unread is hierarchy rather than a colour flip: a heavier title in full-contrast text and the
     accent timestamp, while a read row stays one step back on the same two lines. */
  .row.unread .title {
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-text-primary);
  }
  /* Every mark and label in a selected row reads on the copper fill, never on the card behind it:
     the pin, the mute bell, the network glyph and the marked-unread dot take the row's own ink. */
  button.row.active .title,
  button.row.active .pin-mark,
  button.row.active .mark,
  button.row.active .dot,
  button.row.active .net {
    color: var(--alloy-selected-text);
  }
  button.row.active .preview,
  button.row.active .time,
  button.row.active .line-net {
    color: var(--alloy-selected-text-secondary);
  }
  /* The marked-unread dot is a fill, not a glyph: the shared `color` rule above cannot reach it,
     so it kept the raw accent and sat accent on accent in the selected row. The compact rail keeps
     its own dot on the accent-subtle item fill. */
  button.row.active:not(.compact-row) .dot {
    background: var(--alloy-selected-text);
  }
  /* The count and the Draft flag keep a filled pill, flipped to ink on the row's own fill so the
     numeral stays legible instead of leaning on the card's soft badge colours. */
  button.row.active .draft,
  button.row.active :global(.alloy-badge) {
    background: var(--alloy-selected-text);
    color: var(--alloy-selected-surface);
  }
  /* The network a chat belongs to: a glyph on the avatar's corner, ringed in the list surface. */
  .avatar {
    position: relative;
  }
  /* Ringed in the list surface so the glyph never blends into a colourful avatar. */
  .net {
    position: absolute;
    right: -3px;
    bottom: -3px;
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-surface-subtle);
    box-shadow: 0 0 0 2px var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
  }
  /* No card-coloured disc in a selected row: the glyph sits on the row fill inside a ring of it. */
  button.row.active .net {
    background: var(--alloy-selected-surface);
    box-shadow: 0 0 0 2px var(--alloy-selected-surface);
  }
  .net[data-network='telegram'] {
    color: var(--alloy-color-source-telegram);
  }
  .net[data-network='messenger'] {
    color: var(--alloy-color-source-messenger);
  }
  .net:empty {
    display: none;
  }
  .preview {
    display: flex;
    align-items: center;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    font-size: var(--alloy-font-size-preview);
    line-height: 16px;
    color: var(--alloy-color-text-muted);
  }
  .preview-text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row.muted .preview,
  .row.muted .title {
    color: var(--alloy-color-text-muted);
  }
  .row.muted {
    color: var(--alloy-color-text-muted);
  }
  /* Time over one status mark, on the same two rows as the title and the preview, so the stamp
     sits on the title's baseline whether or not the row has a mark. The column is sized by its
     widest line, so a badge appearing under an existing timestamp does not move the preview. */
  .meta {
    display: grid;
    grid-template-rows: 18px 16px;
    align-content: center;
    justify-items: end;
    gap: 2px;
  }
  .time {
    font-size: var(--alloy-font-size-meta);
    line-height: 18px;
    font-variant-numeric: tabular-nums;
    color: var(--alloy-color-text-muted);
    white-space: nowrap;
  }
  /* Unread rows tint the stamp, but at the link token: the raw accent drops under 4.5:1 on the card
     and on row hover in eight of the twelve themes. */
  .row.unread .time {
    color: var(--alloy-color-text-link);
  }
  .mark {
    display: grid;
    place-items: center;
  }
  .pin-mark {
    display: inline-flex;
    color: var(--alloy-color-text-muted);
  }
  .note {
    margin: 0;
    padding: var(--alloy-spacing-scale-2) var(--alloy-layout-row-pad-x);
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-muted);
  }
  .hit {
    display: flex;
    flex-direction: column;
    gap: 2px;
    width: 100%;
    min-height: 44px;
    padding: var(--alloy-spacing-scale-2) var(--alloy-layout-row-pad-x);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  @media (hover: hover) {
    .hit:hover {
      background: var(--alloy-color-surface-subtle);
    }
  }
  .hit:active {
    background: var(--alloy-color-surface-hover);
  }
  .hit-meta {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    min-width: 0;
  }
  .hit-meta .hit-room {
    flex: 1;
    min-width: 0;
  }
  .hit mark {
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-accent-subtle);
    color: var(--alloy-color-accent-primary);
  }
  .hit-room {
    display: flex;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
    font-weight: var(--alloy-typography-weight-semibold);
    font-size: var(--alloy-font-size-row);
  }
  .hit-room time {
    flex: none;
    font-weight: var(--alloy-typography-weight-regular);
    font-size: var(--alloy-font-size-meta);
    font-variant-numeric: tabular-nums;
    color: var(--alloy-color-text-muted);
  }
  .hit-body {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    font-size: var(--alloy-font-size-preview);
    line-height: 1.4;
    color: var(--alloy-color-text-secondary);
  }
  .hit-sender {
    color: var(--alloy-color-text-primary);
  }
  .row-wrap {
    position: relative;
  }
  /* Rearranging pinned chats: the dragged row fades, and an accent rule marks the slot the drop would take. */
  .row-wrap.dragging {
    opacity: 0.45;
  }
  .row-wrap.drop-before::before,
  .row-wrap.drop-after::after {
    content: '';
    position: absolute;
    left: var(--alloy-spacing-scale-2);
    right: var(--alloy-spacing-scale-2);
    height: 2px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-accent-primary);
    pointer-events: none;
    z-index: 1;
  }
  .row-wrap.drop-before::before {
    top: -2px;
  }
  .row-wrap.drop-after::after {
    bottom: -2px;
  }
  .more {
    position: absolute;
    top: 50%;
    right: var(--alloy-spacing-scale-2);
    display: none;
    place-items: center;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 1px solid var(--alloy-color-border-hairline);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-secondary);
    translate: 0 -50%;
    cursor: pointer;
  }
  @media (hover: hover) {
    .row-wrap:hover .more,
    .more:focus-visible {
      display: grid;
    }
    /* The hovered row hands its trailing column over to the more button. */
    .row-wrap:hover:has(> .more) .meta {
      visibility: hidden;
    }
  }
  .draft {
    display: inline-block;
    padding: 0 var(--alloy-spacing-scale-1);
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-status-draft-bg);
    color: var(--alloy-color-text-primary);
    font-weight: var(--alloy-typography-weight-medium);
  }
  .dot.accent {
    background: var(--alloy-color-accent-primary);
  }
  .dot {
    width: var(--alloy-spacing-scale-2);
    height: var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-text-muted);
  }
  .refreshing {
    margin: 0;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-sm);
  }
  .icon {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-sm);
    background: transparent;
    color: var(--alloy-color-text-muted);
    cursor: pointer;
    transition:
      background var(--alloy-motion-duration-fast) ease,
      color var(--alloy-motion-duration-fast) ease;
  }
  @media (hover: hover) {
    .icon:hover:not(:disabled) {
      background: color-mix(in srgb, var(--alloy-color-text-primary) 7%, transparent);
      color: var(--alloy-color-text-primary);
    }
  }
  .icon:active:not(:disabled) {
    background: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-primary);
  }
  .icon:disabled {
    cursor: default;
    opacity: 0.55;
  }
  .empty {
    margin: var(--alloy-layout-section-gap) var(--alloy-layout-row-pad-x);
    font-size: var(--alloy-typography-size-sm);
    color: var(--alloy-color-text-muted);
    text-align: center;
  }
  button:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  @media (max-width: 899px), (pointer: coarse) {
    .icon {
      width: var(--alloy-touch-target, 44px);
      height: var(--alloy-touch-target, 44px);
    }
    .search {
      min-height: var(--alloy-touch-target, 44px);
      box-sizing: border-box;
    }
    .search input {
      min-height: var(--alloy-touch-target, 44px);
    }
    .hit {
      min-height: var(--alloy-touch-target, 44px);
    }
    button.row {
      min-height: 56px;
      box-sizing: border-box;
    }
    button.row:active {
      background: var(--alloy-color-surface-hover);
    }
  }
  @media (max-width: 899px) {
    .head {
      min-height: 56px;
      padding: var(--alloy-spacing-scale-2) var(--sidebar-inset) 0;
    }
    .search-row {
      margin: 0 var(--sidebar-inset) var(--alloy-spacing-scale-2);
    }
    .search {
      padding: 0 var(--alloy-layout-row-pad-x);
    }
    .search input {
      font-size: var(--alloy-typography-size-lg);
    }
    .tag-filter,
    .error {
      margin-left: var(--sidebar-inset);
      margin-right: var(--sidebar-inset);
    }
    .group h3,
    .group h4 {
      display: flex;
      align-items: center;
      box-sizing: border-box;
      height: 40px;
      padding: 0 calc(var(--alloy-layout-row-inset) + 1px);
    }
    .group > h3:first-child {
      padding-top: 0;
    }
    .mark :global(.alloy-badge) {
      min-width: 20px !important;
      height: 20px !important;
    }
  }
</style>
