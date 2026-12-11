import type { RoomMemberDto } from '$lib/generated';

/**
 * The display names of one room's members, by user id. Members the network gave no name are left
 * out: a row's fallback then shows the id, exactly as the member list itself does.
 */
export function memberNameIndex(members: readonly RoomMemberDto[]): Map<string, string> {
  const index = new Map<string, string>();
  for (const member of members) {
    if (member.display_name) index.set(member.user_id, member.display_name);
  }
  return index;
}

/**
 * Name lookup shared by every row of the open room. A row resolves a name once per reader and once
 * per reaction, so scanning the member list there costs O(rows × members) on every render; the index
 * is built once per member list and reused until that list is replaced.
 */
export class MemberNames {
  private source: readonly RoomMemberDto[] | null = null;
  private index = new Map<string, string>();

  /** The display name of `userId`, or null when the list has none for them. */
  lookup(members: readonly RoomMemberDto[], userId: string): string | null {
    if (members !== this.source) {
      this.source = members;
      this.index = memberNameIndex(members);
    }
    return this.index.get(userId) ?? null;
  }
}

/**
 * The open conversation's name index. Every row reads it, and one room is on screen at a time, so a
 * module-level instance is one index per member list instead of one per row.
 */
export const roomMemberNames = new MemberNames();
