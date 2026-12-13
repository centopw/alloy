import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from '$lib/platform/files';
import { prefs } from '$lib/stores/prefs.svelte';

/**
 * The chat whose background picker is open, or `null`. Shared between the room menu
 * (`shell/roomMenus.ts`) and the shell that lazily mounts the picker dialog so neither pulls the
 * picker UI into the initial entry chunk.
 */
let pickerRoomId = $state<string | null>(null);

/** Opens the per-chat picker for `roomId`; the shell renders it. */
export function openChatBackgroundPicker(roomId: string): void {
  pickerRoomId = roomId;
}

/** The chat whose picker is open, or `null` when it is closed. */
export function chatBackgroundPickerRoom(): string | null {
  return pickerRoomId;
}

export function closeChatBackgroundPicker(): void {
  pickerRoomId = null;
}

/**
 * Drops the chat's own picture so it falls back to the default one, and deletes the file when
 * nothing else points at it. The room menu offers this without opening the picker.
 */
export function removeChatBackground(roomId: string): void {
  const previous = prefs.chatBackgrounds[roomId];
  if (!previous) return;
  prefs.setBackground(roomId, null);
  if (!isTauriRuntime() || prefs.backgroundInUse(previous)) return;
  void invoke('delete_background', { fileName: previous }).catch((err) => {
    console.warn('[backgrounds] could not delete the removed picture', err);
  });
}
