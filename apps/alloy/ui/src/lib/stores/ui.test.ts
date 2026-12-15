import { describe, expect, it, beforeEach } from 'vitest';
import { ui } from './ui.svelte';

describe('ui room panel', () => {
  beforeEach(() => {
    ui.closeRoomInfo();
    ui.roomInfoTab = 'info';
  });

  it('opens the panel and focuses search without changing the active tab', () => {
    ui.openRoomInfo('members');
    const before = ui.searchFocusRequest;
    ui.openRoomSearch();
    expect(ui.roomInfoOpen).toBe(true);
    expect(ui.roomInfoTab).toBe('members');
    expect(ui.roomSearchOpen).toBe(true);
    expect(ui.searchFocusRequest).toBe(before + 1);
  });

  it('shows the tab again once the search field is cleared', () => {
    ui.openRoomInfo('members');
    ui.openRoomSearch();
    ui.searchCleared();
    expect(ui.roomInfoOpen).toBe(true);
    expect(ui.roomInfoTab).toBe('members');
    expect(ui.roomSearchOpen).toBe(false);
  });

  it('toggles the panel closed only when it is already on that tab', () => {
    ui.openRoomInfo('members');
    ui.toggleRoomInfo('members');
    expect(ui.roomInfoOpen).toBe(false);

    ui.openRoomInfo('members');
    ui.toggleRoomInfo('info');
    expect(ui.roomInfoOpen).toBe(true);
    expect(ui.roomInfoTab).toBe('info');
  });

  it('closes the panel and resets the focus request', () => {
    ui.openRoomSearch();
    ui.closeRoomInfo();
    expect(ui.roomInfoOpen).toBe(false);
    expect(ui.roomSearchOpen).toBe(false);
    expect(ui.searchFocusRequest).toBe(0);
  });
});
