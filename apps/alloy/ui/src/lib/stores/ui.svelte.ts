import { stickerPanel } from './stickerPanel.svelte.js';

/**
 * App-level UI state shared between the shell and the settings menu. Everything here is
 * device-local: which panel is open, never anything a network knows about.
 */
export type RoomInfoTab = 'info' | 'media' | 'files' | 'links' | 'members';

class UiStore {
  /** Developer HUD overlay (dev builds only). */
  hudVisible = $state(false);
  /** Room info panel (details, shared media, notes, members, search) on the right of the conversation. */
  roomInfoOpen = $state(false);
  roomInfoTab = $state<RoomInfoTab>('info');
  /** The panel's search field is searching, so its results replace the active tab. */
  roomSearchOpen = $state(false);
  /**
   * Bumped whenever something asks for the panel's search field. The panel focuses the field on
   * every change, including the first one after it mounts (it is loaded lazily).
   */
  searchFocusRequest = $state(0);

  /** Opens the room info panel for the active room on `tab`. */
  openRoomInfo(tab: RoomInfoTab = 'info') {
    stickerPanel.close();
    this.roomInfoTab = tab;
    this.roomInfoOpen = true;
    this.roomSearchOpen = false;
    this.searchFocusRequest = 0;
  }

  closeRoomInfo() {
    this.roomInfoOpen = false;
    this.roomSearchOpen = false;
    this.searchFocusRequest = 0;
  }

  toggleRoomInfo(tab: RoomInfoTab = 'info') {
    if (this.roomInfoOpen && this.roomInfoTab === tab && !this.roomSearchOpen) {
      this.closeRoomInfo();
    } else {
      this.openRoomInfo(tab);
    }
  }

  /** Opens the panel on whatever tab it was showing and focuses its search field. */
  openRoomSearch() {
    stickerPanel.close();
    this.roomInfoOpen = true;
    this.roomSearchOpen = true;
    this.searchFocusRequest += 1;
  }

  closeRoomSearch() {
    this.closeRoomInfo();
  }

  toggleRoomSearch() {
    if (this.roomSearchOpen) this.closeRoomSearch();
    else this.openRoomSearch();
  }

  /** The panel's search field went back to empty, so the active tab shows again. */
  searchCleared() {
    this.roomSearchOpen = false;
  }
}

export const ui = new UiStore();
