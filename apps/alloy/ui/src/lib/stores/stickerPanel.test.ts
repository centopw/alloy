import { afterEach, describe, expect, it, vi } from 'vitest';
import { stickerPanel } from './stickerPanel.svelte';
import { ui } from './ui.svelte';

describe('stickerPanel store', () => {
  afterEach(() => {
    stickerPanel.close();
    ui.closeRoomInfo();
  });

  it('opens on the requested tab (defaulting to emoji) and delivers picked emoji without closing', () => {
    const onEmoji = vi.fn();
    stickerPanel.open({ onEmoji });

    expect(stickerPanel.isOpen).toBe(true);
    expect(stickerPanel.tab).toBe('emoji');

    stickerPanel.pickEmoji('🦊');
    expect(onEmoji).toHaveBeenCalledWith('🦊');
    // Side panel stays open across picks until explicitly closed.
    expect(stickerPanel.isOpen).toBe(true);

    stickerPanel.open({ tab: 'stickers', onEmoji });
    expect(stickerPanel.tab).toBe('stickers');
  });

  it('closes room info when opened and closes itself when room info or room search opens', () => {
    ui.openRoomInfo('info');
    expect(ui.roomInfoOpen).toBe(true);
    expect(stickerPanel.isOpen).toBe(false);

    stickerPanel.open({ tab: 'stickers', onEmoji: vi.fn() });
    expect(stickerPanel.isOpen).toBe(true);
    expect(ui.roomInfoOpen).toBe(false);

    ui.openRoomInfo('media');
    expect(ui.roomInfoOpen).toBe(true);
    expect(stickerPanel.isOpen).toBe(false);

    stickerPanel.open({ tab: 'emoji', onEmoji: vi.fn() });
    expect(stickerPanel.isOpen).toBe(true);

    ui.openRoomSearch();
    expect(ui.roomSearchOpen).toBe(true);
    expect(stickerPanel.isOpen).toBe(false);
  });

  it('allows updating the emoji target callback across room switches', () => {
    const first = vi.fn();
    const second = vi.fn();
    stickerPanel.open({ tab: 'emoji', onEmoji: first });
    stickerPanel.setOnEmoji(second);
    stickerPanel.pickEmoji('🎉');

    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledWith('🎉');
  });
});
