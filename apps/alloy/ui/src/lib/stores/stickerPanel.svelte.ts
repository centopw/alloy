import { ui } from './ui.svelte.js';

export type StickerPanelTab = 'emoji' | 'stickers';

export interface StickerPanelOpenOptions {
  tab?: StickerPanelTab;
  onEmoji: (emoji: string) => void;
}

/**
 * State for the docked Emoji + Stickers side panel (and phone bottom sheet).
 *
 * Shares the side slot with `RoomInfoPanel`: opening one closes the other. Unlike room info,
 * the panel stays open across message sends and room switches until explicitly closed.
 */
class StickerPanelStore {
  isOpen = $state(false);
  tab = $state<StickerPanelTab>('emoji');
  #onEmoji: ((emoji: string) => void) | null = null;

  open(options: StickerPanelOpenOptions): void {
    this.tab = options.tab ?? 'emoji';
    this.#onEmoji = options.onEmoji;
    ui.closeRoomInfo();
    this.isOpen = true;
  }

  setTab(tab: StickerPanelTab): void {
    this.tab = tab;
  }

  /** Keeps the emoji target attached to whichever composer is currently active. */
  setOnEmoji(cb: ((emoji: string) => void) | null): void {
    this.#onEmoji = cb;
  }

  /** Delivers a picked emoji to the composer while keeping the panel open. */
  pickEmoji(emoji: string): void {
    this.#onEmoji?.(emoji);
  }

  close(): void {
    if (!this.isOpen) return;
    this.isOpen = false;
  }

  toggle(options: StickerPanelOpenOptions): void {
    if (this.isOpen) {
      this.close();
    } else {
      this.open(options);
    }
  }
}

export const stickerPanel = new StickerPanelStore();
