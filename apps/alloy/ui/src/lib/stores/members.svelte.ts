import { untrack } from 'svelte';
import { client } from '../ipc/index.js';
import type { RoomDetails, RoomMemberDto } from '../generated/index.js';
import { expect } from './errors.js';

/** Members and details of the rooms the UI has looked at, cached per room. */
class MembersStore {
  private members = $state<Record<string, RoomMemberDto[]>>({});
  private details = $state<Record<string, RoomDetails>>({});
  private inflight = new Map<string, Promise<void>>();
  /** Rooms whose roster has already been requested lazily for mentions during this session. */
  private mentionAttempted = new Set<string>();
  /** Per-member-list display-name index, keyed by array identity so multiple rooms never thrash. */
  private nameIndexes = new WeakMap<readonly RoomMemberDto[], Map<string, string>>();

  /** Cached members of a room (empty until `loadMembers` resolves). */
  membersOf(roomId: string | null): RoomMemberDto[] {
    return roomId ? (this.members[roomId] ?? []) : [];
  }

  /** Display name of a member in a room, or null when unknown or unnamed. O(1) after first lookup per list. */
  displayNameOf(roomId: string | null | undefined, userId: string | null | undefined): string | null {
    if (!roomId || !userId) return null;
    const list = this.members[roomId];
    if (!list || list.length === 0) return null;
    let index = this.nameIndexes.get(list);
    if (!index) {
      index = new Map<string, string>();
      for (const member of list) {
        if (member.display_name) index.set(member.user_id, member.display_name);
      }
      this.nameIndexes.set(list, index);
    }
    return index.get(userId) ?? null;
  }

  detailsOf(roomId: string | null): RoomDetails | null {
    return roomId ? (this.details[roomId] ?? null) : null;
  }

  /** Fetch members from the engine; concurrent calls for one room share a request. */
  loadMembers(roomId: string, force = false): Promise<void> {
    if (!force && this.members[roomId]) return Promise.resolve();
    const pending = this.inflight.get(roomId);
    if (pending) return pending;
    const p = client
      .invoke({ action: 'GetRoomMembers', params: { room_id: roomId } })
      .then((res) => {
        this.members[roomId] = expect(res, 'RoomMembers').payload.members;
      })
      .finally(() => this.inflight.delete(roomId));
    this.inflight.set(roomId, p);
    return p;
  }

  /**
   * Lazily loads a group chat's roster at most once per app session when a rendered message
   * contains an `@`. Never forces reloads, and skips non-group chats.
   */
  loadForMentions(roomId: string | null | undefined, isGroup: boolean): Promise<void> {
    if (!roomId || !isGroup) return Promise.resolve();
    return untrack(() => {
      if (this.members[roomId] || this.mentionAttempted.has(roomId)) return Promise.resolve();
      this.mentionAttempted.add(roomId);
      return this.loadMembers(roomId, false).catch(() => {
        // Mention chips stay styled without opening a profile when the roster cannot load.
      });
    });
  }

  async loadDetails(roomId: string): Promise<void> {
    const res = await client.invoke({ action: 'GetRoomDetails', params: { room_id: roomId } });
    this.details[roomId] = expect(res, 'RoomDetailsRetrieved').payload.details;
  }

  /** Display name for mentions and lists: display name, else the opaque network user id. */
  static label(m: RoomMemberDto): string {
    return m.display_name?.trim() || m.user_id;
  }

  reset() {
    this.members = {};
    this.details = {};
    this.inflight.clear();
    this.mentionAttempted.clear();
  }
}

export const membersStore = new MembersStore();
export const memberLabel = MembersStore.label;
