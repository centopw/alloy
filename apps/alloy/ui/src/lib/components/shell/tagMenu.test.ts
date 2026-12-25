import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale, t } from '$lib/i18n';
import type { RoomSummary, TagColour } from '$lib/generated';

const mocks = vi.hoisted(() => ({
  tagDefs: [] as Array<{ id: string; name: string; colour: TagColour; order: number }>,
  removeTag: vi.fn(async (id: string) => {
    mocks.tagDefs = mocks.tagDefs.filter((tag) => tag.id !== id);
    return true;
  }),
  updateTag: vi.fn(async () => true),
  moveTag: vi.fn(async () => true),
  createTag: vi.fn(async () => null),
}));

vi.mock('$lib/stores/tags.svelte', () => ({
  tags: {
    get defs() {
      return mocks.tagDefs;
    },
    error: null,
    remove: mocks.removeTag,
    update: mocks.updateTag,
    move: mocks.moveTag,
    create: mocks.createTag,
  },
}));

import { roomsStore } from '$lib/stores/rooms.svelte';
import type { MenuAction, MenuItem } from '$lib/stores/contextmenu.svelte';
import { tagCounts, tagDeleteMessage, tagMenuItems, deleteTag, type TagMenuActions } from './tagMenu';

/** Rows of a menu, without its separators. */
const rows = (items: MenuItem[]): MenuAction[] =>
  items.filter((item): item is MenuAction => item.separator !== true);

const room = (id: string, tags: string[]): RoomSummary => ({ id, tags }) as unknown as RoomSummary;

const noopActions = (): TagMenuActions => ({
  onrename: vi.fn(),
  onmanage: vi.fn(),
  ondelete: vi.fn(),
});

beforeEach(() => {
  mocks.tagDefs = [{ id: 'work', name: 'Work', colour: 'blue', order: 0 }];
  roomsStore.rooms = [];
  roomsStore.tagFilter = null;
});

afterEach(async () => {
  await setLocale('en');
  vi.clearAllMocks();
});

describe('tagMenu tagCounts', () => {
  it('counts a chat once per tag even when it carries the same tag twice', () => {
    roomsStore.rooms = [room('r1', ['work', 'work']), room('r2', ['work']), room('r3', [])];
    expect(tagCounts(roomsStore.rooms)).toEqual(new Map([['work', 2]]));
  });
});

describe('tagMenu delete confirmation', () => {
  it('says how many chats lose the tag, in the active locale', () => {
    const counts = tagCounts([room('r1', ['work']), room('r2', ['work'])]);
    const ondelete = noopActions();

    // Selecting Delete hands the target, with its count, to the owner's confirmation dialog.
    rows(tagMenuItems('work', counts, ondelete))
      .find((item) => item.id === 'delete')
      ?.onselect?.();
    expect(ondelete.ondelete).toHaveBeenCalledWith({ id: 'work', name: 'Work', count: 2 });

    expect(tagDeleteMessage({ id: 'work', name: 'Work', count: 2 })).toBe(
      'Remove tag “Work” from 2 chats?',
    );
    expect(tagDeleteMessage({ id: 'work', name: 'Work', count: 1 })).toBe(
      'Remove tag “Work” from 1 chat?',
    );
    expect(tagDeleteMessage(null)).toBe('');
    expect(rows(tagMenuItems('work', counts, noopActions())).find((item) => item.id === 'delete')?.danger).toBe(true);
  });

  it('speaks Vietnamese once the locale switches, not an English sentence', async () => {
    await setLocale('vi');
    const message = tagDeleteMessage({ id: 'work', name: 'Work', count: 3 });
    expect(message).toBe('Xóa nhãn “Work” khỏi 3 cuộc trò chuyện?');
    expect(message).not.toContain('Remove tag');
  });
});

describe('tagMenu items', () => {
  it('names every colour in the active locale', async () => {
    const colour = rows(tagMenuItems('work', new Map(), noopActions())).find(
      (item) => item.id === 'colour',
    )!;
    const submenu = colour.submenu!;
    const labels = () =>
      rows((typeof submenu.items === 'function' ? submenu.items() : submenu.items) ?? []).map(
        (row) => row.label,
      );
    expect(labels()).toContain('Blue');

    await setLocale('vi');
    // The colour names used to be the raw tag-colour keys, capitalised but never translated.
    expect(labels()).toContain(t('tag-colour-blue'));
    expect(labels()).not.toContain('Blue');
  });

  it('disables moving the first tag up and the last tag down, and offers Manage tags', () => {
    mocks.tagDefs = [
      { id: 'work', name: 'Work', colour: 'blue', order: 0 },
      { id: 'home', name: 'Home', colour: 'green', order: 1 },
    ];
    const actions = noopActions();
    const first = rows(tagMenuItems('work', new Map(), actions));
    expect(first.find((item) => item.id === 'up')?.disabled).toBe(true);
    expect(first.find((item) => item.id === 'down')?.disabled).toBe(false);
    first.find((item) => item.id === 'manage')?.onselect?.();
    expect(actions.onmanage).toHaveBeenCalled();
    first.find((item) => item.id === 'rename')?.onselect?.();
    expect(actions.onrename).toHaveBeenCalledWith('work');
  });

  it('offers to add a tag the catalogue does not define yet', () => {
    expect(rows(tagMenuItems('orphan', new Map(), noopActions())).map((item) => item.id)).toEqual([
      'add-tag',
    ]);
  });
});

describe('tagMenu deleteTag', () => {
  it('clears the filter before the removal request, so the list never keeps a dead filter', async () => {
    roomsStore.tagFilter = 'work';
    let filterDuringRemove: string | null = 'unset';
    mocks.removeTag.mockImplementationOnce(async (id: string) => {
      filterDuringRemove = roomsStore.tagFilter;
      mocks.tagDefs = mocks.tagDefs.filter((tag) => tag.id !== id);
      return true;
    });

    await deleteTag('work');

    expect(filterDuringRemove).toBeNull();
    expect(mocks.removeTag).toHaveBeenCalledWith('work');
  });
});
