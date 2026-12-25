import { client, applyDiff } from '../ipc/index.js';
import type { Account, CapabilitiesDto, EngineEvent, Network, RoomSummary } from '../generated/index.js';
import { FrameBatcher, Subscription } from './subscription.js';
import { expect } from './errors.js';
import { prefs } from './prefs.svelte.js';
import { loadReadMarks, markFor, saveReadMarks, unreadCount, type ReadMark } from './unread.js';
import { sortRooms } from './roomSort.js';
import { displayTags } from './tags.js';
import { tags } from './tags.svelte.js';
import { draftsStore } from './drafts.svelte.js';

import { t } from '$lib/i18n';

export type RoomFilter = 'all' | 'unread' | 'direct' | 'rooms' | 'archive';

/**
 * Filter views in display order. `label` is the view text; `rooms` holds groups and channels,
 * so it is labelled Groups.
 *
 * `label` is a getter, not a string captured here: `t()` reads the reactive locale, so a view read
 * inside a template or `$derived` follows a live language switch. Evaluating it at module load
 * froze every view in the language the app started in.
 */
export const ROOM_FILTERS: readonly { value: RoomFilter; label: string }[] = [
  {
    value: 'all',
    get label() {
      return t('room-filter-all');
    },
  },
  {
    value: 'unread',
    get label() {
      return t('room-filter-unread');
    },
  },
  {
    value: 'direct',
    get label() {
      return t('room-filter-direct');
    },
  },
  {
    value: 'rooms',
    get label() {
      return t('room-filter-groups');
    },
  },
  {
    value: 'archive',
    get label() {
      return t('room-filter-archive');
    },
  },
];

/**
 * `muted_until` value the engine uses for "muted forever" (`u64::MAX` in the protocol). It is far
 * beyond any real timestamp, so no date comparison can un-mute the chat by accident.
 */
export const MUTE_FOREVER = 18_446_744_073_709_551_615;

/** True while the network's `muted_until` is in the future (or forever). */
export function isRoomMuted(room: Pick<RoomSummary, 'muted_until'>, now = Date.now()): boolean {
  const until = room.muted_until;
  return until !== null && (until >= MUTE_FOREVER || until > now);
}

/** Two-letter network badge shown before a chat name (text label, never an icon — ADR 0001). */
export function networkBadge(network: Network): string {
  switch (network) {
    case 'telegram':
      return 'TG';
    case 'messenger':
      return 'FB';
    case 'fake':
      return 'FX';
    default:
      return network;
  }
}

/** Full network name for labels and tooltips. */
export function networkName(network: Network): string {
  switch (network) {
    case 'telegram':
      return t('chat-network-telegram');
    case 'messenger':
      return t('chat-network-messenger');
    case 'fake':
      return t('chat-network-fake');
    default:
      return network;
  }
}

type RoomDiffEvent = Extract<EngineEvent, { type: 'RoomListDiff' }>;

/**
 * Pinned chats in the order the user arranged them: `pin_order` ascending, chats without an
 * order (pinned before the network reported one) after them in the list's own sort. Stable, so
 * two chats with the same order keep their relative position.
 */
export function orderPinned<T extends Pick<RoomSummary, 'pin_order'>>(pinned: readonly T[]): T[] {
  return pinned
    .map((room, index) => ({ room, index }))
    .sort((a, b) => {
      const ao = a.room.pin_order ?? null;
      const bo = b.room.pin_order ?? null;
      if (ao === null && bo === null) return a.index - b.index;
      if (ao === null) return 1;
      if (bo === null) return -1;
      return ao - bo || a.index - b.index;
    })
    .map((entry) => entry.room);
}

/**
 * Chats that read as unread in `rooms`: archived chats are left out, and a room whose `parent_id`
 * names a forum in `rooms` is not counted on its own — the forum row already carries its topics
 * (`forumTotals`), so a forum with three unread topics is one unread chat, not four. A topic whose
 * forum is not listed (archived, filtered out, not yet synced) counts on its own, so it never
 * vanishes from the total.
 */
export function unreadChats(
  rooms: readonly RoomSummary[],
  isUnread: (room: RoomSummary) => boolean,
): number {
  const listed = new Set(rooms.filter((r) => !r.archived).map((r) => r.id));
  const owned = new Set<string>();
  const unread = new Set<string>();
  for (const r of rooms) {
    if (r.archived) continue;
    const parent = r.parent_id ?? null;
    if (parent !== null && parent !== r.id && listed.has(parent)) {
      // The forum row already carries this topic: it counts through the forum, once.
      owned.add(r.id);
      if (isUnread(r)) unread.add(parent);
    } else if (isUnread(r)) {
      unread.add(r.id);
    }
  }
  let chats = 0;
  for (const id of unread) if (!owned.has(id)) chats += 1;
  return chats;
}

/** Live room list plus selection, search and filter chips. */
class RoomsStore {
  rooms = $state<RoomSummary[]>([]);
  /** Every locally stored account, refreshed from `ListAccounts`/`AccountsChanged`. */
  accounts = $state<Account[]>([]);
  activeRoomId = $state<string | null>(null);
  filter = $state<RoomFilter>('all');
  /** Network the list is restricted to; null shows every network. */
  networkFilter = $state<Network | null>(null);
  /** Account id the list is restricted to; null shows every account. */
  accountFilter = $state<string | null>(null);
  /** Tag id the list is restricted to; null shows every room. */
  tagFilter = $state<string | null>(null);
  query = $state('');
  loaded = $state(false);
  /** Per room: the counter and newest message when the user last read it (see `unreadCount`). */
  private readMarks = $state<Record<string, ReadMark>>(loadReadMarks(typeof localStorage === 'undefined' ? null : localStorage));

  private sub: Subscription<RoomDiffEvent> | null = null;
  private batcher: FrameBatcher<RoomDiffEvent> | null = null;
  /** Last known summary of the open room; survives transient list resets. */
  private lastActive = $state<RoomSummary | null>(null);
  private unlisten: (() => void) | null = null;

  visible = $derived.by(() => {
    const q = this.query.trim().toLowerCase();
    const listed = this.rooms.filter((r) => {
      // Archived chats live under their own chip and stay out of every other list.
      if (this.filter === 'archive' ? !r.archived : r.archived) return false;
      if (this.filter === 'unread' && !this.isUnread(r)) return false;
      if (this.filter === 'direct' && !r.is_direct) return false;
      if (this.filter === 'rooms' && r.is_direct) return false;
      if (this.networkFilter !== null && r.network !== this.networkFilter) return false;
      if (this.accountFilter !== null && r.account_id !== this.accountFilter) return false;
      return !q || roomTitle(r).toLowerCase().includes(q);
    });
    const tagId = this.tagFilter;
    const tagged = tagId === null ? listed : listed.filter((r) => r.tags.includes(tagId));
    // Pinned chats sit above everything else inside the active view.
    const sorted = sortRooms(tagged, prefs.roomSort, {
      unreadOf: (r) => this.unreadOf(r),
      titleOf: roomTitle,
      tagOrder: displayTags(tags.defs, this.rooms).map((d) => d.id),
    });
    return [...orderPinned(sorted.filter((r) => r.pinned)), ...sorted.filter((r) => !r.pinned)];
  });

  /**
   * Chats that read as unread, the one number the sidebar header and the shell badge show: a
   * forum counts once for all of its topics, and archived chats stay out.
   */
  unreadChatCount = $derived(unreadChats(this.rooms, (r) => this.isUnread(r)));

  /** Whether the room shows as unread: new messages, or marked unread by hand. */
  isUnread(r: RoomSummary): boolean {
    return this.unreadOf(r) > 0 || !!r.marked_unread;
  }

  /** Unread count to show for a room: the engine's, minus what the user has already read here. */
  unreadOf(r: RoomSummary): number {
    return unreadCount(r, this.readMarks[r.id]);
  }

  active = $derived(
    this.activeRoomId
      ? (this.rooms.find((r) => r.id === this.activeRoomId) ??
          (this.lastActive?.id === this.activeRoomId ? this.lastActive : null))
      : null
  );

  /** What the account behind a chat lets the UI do. */
  capabilitiesFor(accountId: string): CapabilitiesDto | null {
    return this.accounts.find((a) => a.id === accountId)?.capabilities ?? null;
  }

  /** Capabilities of the open chat's account. */
  activeCapabilities = $derived(
    this.active ? (this.capabilitiesFor(this.active.account_id) ?? null) : null
  );

  /** The account that owns the open chat. */
  activeAccount = $derived(
    this.active ? (this.accounts.find((a) => a.id === this.active?.account_id) ?? null) : null
  );

  private persistReadMarks() {
    saveReadMarks(typeof localStorage === 'undefined' ? null : localStorage, this.readMarks);
  }

  /** Forget every read mark (sign-out), so the next account starts clean. */
  clearReadMarks() {
    this.readMarks = {};
    this.persistReadMarks();
  }

  /** Record that the user has read a room and tell the engine its read position moved. */
  markRead(roomId: string, partial = false) {
    const r = this.rooms.find((x) => x.id === roomId);
    if (!r) return;
    const currentMark = this.readMarks[roomId];
    if (unreadCount(r, currentMark) === 0 && !r.marked_unread) return;
    if (r.unread_notifications.notification_count > 0) {
      const nextMark = markFor(r);
      if (!currentMark || currentMark.count !== nextMark.count || currentMark.latest !== nextMark.latest) {
        this.readMarks[roomId] = nextMark;
        this.persistReadMarks();
      }
    }
    if (partial) return;
    void client.invoke({ action: 'MarkRoomRead', params: { room_id: roomId } }).catch(() => {
      /* the room list stream carries the real counters; nothing to roll back */
    });
  }

  /** Start streaming the room list (call after login/restore). */
  async start() {
    void this.stop();
    this.loaded = false;
    const batcher = new FrameBatcher<RoomDiffEvent>((events) => {
      for (const e of events) applyDiff(this.rooms, e.payload.diff);
      const current = this.rooms.find((r) => r.id === this.activeRoomId);
      if (current) this.lastActive = current;
      this.loaded = true;
    });
    this.batcher = batcher;
    const sub = new Subscription<RoomDiffEvent>((e) => e.payload.subscription_id, (e) => batcher.push(e));
    this.sub = sub;
    this.unlisten = client.subscribe((e) => {
      if (e.type === 'RoomListDiff') sub.push(e);
      else if (e.type === 'AccountsChanged') {
        this.setAccounts(e.payload.accounts);
      }
    });
    const [res] = await Promise.all([client.invoke({ action: 'SubscribeRoomList', params: { filter: null } }), this.loadAccounts()]);
    sub.attach(expect(res, 'RoomListSubscribed').payload.subscription_id);
  }

  /** Replaces the account list and clears network/account filters whose backing account was removed. */
  setAccounts(next: Account[]): void {
    const hadAccounts = this.accounts.length > 0;
    this.accounts = next;
    this.reconcileAccountFilters(hadAccounts);
  }

  /**
   * Drops a network or account filter when the user no longer has an account backing it.
   * When accounts have never loaded yet (`accounts` empty and `hadAccounts` false), leaves filters
   * intact so startup/offline states do not silently wipe a filter before the list arrives.
   */
  reconcileAccountFilters(hadAccounts = false): void {
    if (this.accounts.length === 0) {
      if (hadAccounts) {
        this.networkFilter = null;
        this.accountFilter = null;
      }
      return;
    }
    if (
      this.networkFilter !== null &&
      !this.accounts.some((a) => a.network === this.networkFilter)
    ) {
      this.networkFilter = null;
    }
    if (
      this.accountFilter !== null &&
      !this.accounts.some((a) => a.id === this.accountFilter)
    ) {
      this.accountFilter = null;
    }
  }

  /** Reads the account list; failures leave the previous list alone (the stream resends it). */
  async loadAccounts(): Promise<void> {
    try {
      const res = await client.invoke({ action: 'ListAccounts' });
      this.setAccounts(expect(res, 'AccountsList').payload.accounts);
    } catch {
      /* the account list is decoration for the room list; a failed read is retried on the next event */
    }
  }

  async stop() {
    this.unlisten?.();
    const id = this.sub?.subscriptionId;
    this.sub?.close();
    this.sub = null;
    this.batcher?.clear();
    this.batcher = null;
    this.rooms.length = 0;
    this.activeRoomId = null;
    this.lastActive = null;
    this.networkFilter = null;
    this.accountFilter = null;
    if (id) await client.unsubscribe(id).catch(() => {});
  }

  /**
   * Rebuilds the room list subscription (the manual Refresh) and keeps the room that is open selected.
   * `stop()` clears the selection and the list, so it is put back as soon as the restart has begun.
   */
  async restart() {
    const activeId = this.activeRoomId;
    const last = this.lastActive;
    const started = this.start();
    this.activeRoomId = activeId;
    this.lastActive = last;
    await started;
  }

  select(roomId: string | null) {
    this.activeRoomId = roomId;
    this.lastActive = this.rooms.find((r) => r.id === roomId) ?? null;
    // Opening a chat that was marked unread by hand reads it.
    if (roomId && this.lastActive?.marked_unread) void this.setMarkedUnread(roomId, false);
  }

  /** The draft text a row shows: the unsaved editor state wins over the stored preview. */
  draftOf(room: RoomSummary): string | null {
    return draftsStore.previewOf(room.id) ?? room.draft ?? null;
  }

  /** Pins or unpins a chat in the list. */
  setPinned(roomId: string, pinned: boolean): Promise<void> {
    return this.#flag(roomId, { pinned }, () =>
      client.invoke({ action: 'SetRoomPinned', params: { room_id: roomId, pinned } })
    );
  }

  /**
   * Rearranges one account's pinned chats: `roomIds` is the complete pinned block of `accountId` in
   * its new order. Shown at once (`pin_order` rewritten by position) and put back if the engine
   * refuses; the room diff stays authoritative either way.
   */
  async reorderPinned(accountId: string, roomIds: readonly string[]): Promise<void> {
    const previous = new Map<string, number | null>();
    for (const r of this.rooms) {
      if (r.account_id === accountId && roomIds.includes(r.id)) previous.set(r.id, r.pin_order ?? null);
    }
    if (previous.size === 0) return;
    this.#setPinOrders(new Map(roomIds.map((id, index) => [id, index])));
    try {
      await client.invoke({ action: 'ReorderPinnedRooms', params: { account_id: accountId, room_ids: [...roomIds] } });
    } catch {
      this.#setPinOrders(previous);
    }
  }

  /** Replaces the `pin_order` of each listed room. Looked up by id each time because diffs replace entries by index. */
  #setPinOrders(orders: ReadonlyMap<string, number | null>) {
    for (const [roomId, pin_order] of orders) {
      const index = this.rooms.findIndex((r) => r.id === roomId);
      if (index !== -1) this.rooms[index] = { ...this.rooms[index], pin_order };
    }
  }

  /** Moves a chat to or from the Archive. */
  setArchived(roomId: string, archived: boolean): Promise<void> {
    return this.#flag(roomId, { archived }, () =>
      client.invoke({ action: 'SetRoomArchived', params: { room_id: roomId, archived } })
    );
  }

  setMarkedUnread(roomId: string, unread: boolean): Promise<void> {
    return this.#flag(roomId, { marked_unread: unread }, () =>
      client.invoke({ action: 'SetRoomMarkedUnread', params: { room_id: roomId, unread } })
    );
  }

  /** Mutes until `mutedUntil` (epoch ms, or `null` to unmute). */
  setMuted(roomId: string, mutedUntil: number | null): Promise<void> {
    return this.#flag(roomId, { muted_until: mutedUntil }, () =>
      client.invoke({ action: 'SetRoomMuted', params: { room_id: roomId, muted_until: mutedUntil } })
    );
  }

  /** Applies a flag at once and undoes it if the engine refuses; the room diff stays authoritative. */
  async #flag(
    roomId: string,
    patch: Partial<Pick<RoomSummary, 'pinned' | 'archived' | 'marked_unread' | 'muted_until'>>,
    send: () => Promise<unknown>
  ): Promise<void> {
    const index = this.rooms.findIndex((r) => r.id === roomId);
    if (index === -1) return;
    const previous = this.rooms[index];
    this.rooms[index] = { ...previous, ...patch };
    try {
      await send();
    } catch {
      const now = this.rooms.findIndex((r) => r.id === roomId);
      if (now !== -1) {
        this.rooms[now] = {
          ...this.rooms[now],
          ...Object.fromEntries(Object.keys(patch).map((k) => [k, previous[k as keyof RoomSummary]])),
        };
      }
    }
  }

  /**
   * Assigns or removes a tag on a room at once, so the list, tag chips and tag menu agree before the
   * engine answers. A refused write restores the previous tags; the engine's room diff stays authoritative.
   */
  async setRoomTag(roomId: string, tagId: string, enabled: boolean): Promise<boolean> {
    const room = this.rooms.find((r) => r.id === roomId);
    if (!room) return tags.setForRoom(roomId, tagId, enabled);
    const previous = [...room.tags];
    const next = enabled ? [...new Set([...previous, tagId])] : previous.filter((id) => id !== tagId);
    this.#setTags(roomId, next);
    const ok = await tags.setForRoom(roomId, tagId, enabled);
    if (!ok) this.#setTags(roomId, previous);
    return ok;
  }

  /** Replaces one room's tag list. Looked up by id each time because diffs replace entries by index. */
  #setTags(roomId: string, next: string[]) {
    const index = this.rooms.findIndex((r) => r.id === roomId);
    if (index !== -1) this.rooms[index] = { ...this.rooms[index], tags: next };
  }
}

/** Display title of a chat: its name, or a neutral placeholder for an unnamed chat. */
export function roomTitle(r: RoomSummary): string {
  return r.name?.trim() || t('chat-untitled-room');
}

export const roomsStore = new RoomsStore();
