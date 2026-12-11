import { describe, expect, it } from 'vitest';
import type { RoomMemberDto } from '$lib/generated';
import { MemberNames, memberNameIndex } from './memberNames';

const member = (userId: string, displayName: string | null): RoomMemberDto =>
  ({ user_id: userId, display_name: displayName }) as RoomMemberDto;

/** Counts reads of the array's members, so "built once" is counted, never timed. */
function counted(members: RoomMemberDto[]) {
  const reads = { entries: 0 };
  const proxy = new Proxy(members, {
    get(target, key, receiver) {
      if (typeof key === 'string' && /^\d+$/.test(key)) reads.entries += 1;
      return Reflect.get(target, key, receiver);
    },
  });
  return { proxy: proxy as readonly RoomMemberDto[], reads };
}

describe('memberNameIndex', () => {
  it('maps named members to their display name and leaves the rest out', () => {
    const index = memberNameIndex([member('u1', 'An'), member('u2', null)]);
    expect(index.get('u1')).toBe('An');
    expect(index.has('u2')).toBe(false);
  });
});

describe('MemberNames', () => {
  it('builds the index once for a member list, then answers each lookup in constant time', () => {
    const { proxy, reads } = counted([member('u1', 'An'), member('u2', 'Bình'), member('u3', 'Chi')]);
    const names = new MemberNames();

    expect(names.lookup(proxy, 'u2')).toBe('Bình');
    const afterFirst = reads.entries;
    expect(afterFirst).toBe(3);

    // Every later row reads its name from the index: the member list is not walked again.
    expect(names.lookup(proxy, 'u3')).toBe('Chi');
    expect(names.lookup(proxy, 'u1')).toBe('An');
    expect(reads.entries).toBe(afterFirst);
  });

  it('rebuilds when the room hands over a new member list', () => {
    const names = new MemberNames();
    const first = [member('u1', 'An')];
    expect(names.lookup(first, 'u1')).toBe('An');
    expect(names.lookup([member('u1', 'An (renamed)')], 'u1')).toBe('An (renamed)');
  });

  it('answers null for a user the list does not name', () => {
    const names = new MemberNames();
    const list = [member('u1', 'An')];
    expect(names.lookup(list, 'u9')).toBeNull();
    // A member without a display name is the same answer as an unknown one.
    expect(names.lookup(list, 'u2')).toBeNull();
  });
});
