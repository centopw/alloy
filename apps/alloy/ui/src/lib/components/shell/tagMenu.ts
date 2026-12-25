/**
 * The tag context menu shared by the rail and the list card, plus the count, colour name and delete
 * confirmation it needs. Both components used to carry a copy of this, and the confirmation was an
 * untranslated English sentence in each.
 */
import type { RoomSummary, RoomTagDef, TagColour } from '$lib/generated';
import { ChevronDown, ChevronUp, Palette, Pencil, Pin, Settings, Tag, Trash2 } from '$lib/icons';
import type { MenuItem } from '$lib/stores/contextmenu.svelte';
import { TAG_COLOURS } from '$lib/stores/tags';
import { tags } from '$lib/stores/tags.svelte';
import { roomsStore } from '$lib/stores/rooms.svelte';
import { t } from '$lib/i18n';

export interface TagDeleteTarget {
  id: string;
  name: string;
  count: number;
}

export interface TagMenuActions {
  /** Starts renaming the tag (each owner keeps its own dialog state). */
  onrename: (id: string) => void;
  /** Opens Settings on the tags section. */
  onmanage: () => void;
  /** Asks for confirmation; the owner shows the dialog and calls `deleteTag`. */
  ondelete: (target: TagDeleteTarget) => void;
}

/** Room count per tag: a chat carrying the same tag twice counts once. */
export function tagCounts(rooms: readonly RoomSummary[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const room of rooms) {
    for (const id of new Set(room.tags)) {
      counts.set(id, (counts.get(id) ?? 0) + 1);
    }
  }
  return counts;
}

/** A tag colour's display name, localized. */
export function tagColourLabel(colour: TagColour): string {
  return t(`tag-colour-${colour}`);
}

/**
 * Menu for one tag. A tag that only rooms carry (not in the catalogue) can just be added first.
 * `counts` comes from `tagCounts` so the delete confirmation says how many chats lose the tag.
 */
export function tagMenuItems(id: string, counts: ReadonlyMap<string, number>, actions: TagMenuActions): MenuItem[] {
  const defs: readonly RoomTagDef[] = tags.defs;
  const def = defs.find((d) => d.id === id);
  if (!def) {
    return [
      {
        id: 'add-tag',
        label: t('sidebar-add-to-my-tags'),
        icon: Pin,
        onselect: () => void tags.create(id, 'grey'),
      },
    ];
  }
  const index = defs.indexOf(def);
  const name = def.name;
  const count = counts.get(id) ?? 0;
  const colour = (): TagColour | undefined => tags.defs.find((d) => d.id === id)?.colour;
  return [
    {
      id: 'only',
      label: t('sidebar-show-only-this-tag'),
      icon: Tag,
      selected: roomsStore.tagFilter === id,
      onselect: () => {
        roomsStore.tagFilter = roomsStore.tagFilter === id ? null : id;
      },
    },
    { id: 'rename', label: t('sidebar-rename-tag'), icon: Pencil, onselect: () => actions.onrename(id) },
    {
      id: 'colour',
      label: t('tag-edit-dialog-colour'),
      icon: Palette,
      submenu: {
        items: () =>
          TAG_COLOURS.map(
            (c): MenuItem => ({
              id: `colour-${c}`,
              label: tagColourLabel(c),
              selected: colour() === c,
              onselect: () => void tags.update(id, { colour: c }),
            }),
          ),
      },
    },
    {
      id: 'up',
      label: t('sidebar-move-up'),
      icon: ChevronUp,
      disabled: index === 0,
      onselect: () => void tags.move(id, -1),
    },
    {
      id: 'down',
      label: t('sidebar-move-down'),
      icon: ChevronDown,
      disabled: index === defs.length - 1,
      onselect: () => void tags.move(id, 1),
    },
    { separator: true },
    { id: 'manage', label: t('sidebar-manage-tags'), icon: Settings, onselect: () => actions.onmanage() },
    {
      id: 'delete',
      label: t('sidebar-delete-tag'),
      icon: Trash2,
      danger: true,
      onselect: () => actions.ondelete({ id, name, count }),
    },
  ];
}

/** Confirmation copy for removing a tag from the chats that carry it. */
export function tagDeleteMessage(target: TagDeleteTarget | null): string {
  return target ? t('sidebar-tag-delete-message', { name: target.name, count: target.count }) : '';
}

/**
 * Deletes the tag. The filter is cleared first: the list must stop showing a restricted view the
 * moment the user confirms, and the removal request can still be in flight or fail.
 */
export async function deleteTag(id: string): Promise<void> {
  if (roomsStore.tagFilter === id) roomsStore.tagFilter = null;
  await tags.remove(id);
}
