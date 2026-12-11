import { invoke, Channel } from '@tauri-apps/api/core';
import type { EngineCommand, EngineResponse, EngineEvent } from '../generated/index.js';
import type { Transport, EventHandler, Unsubscribe } from './transport.js';

/**
 * Tauri IPC Transport implementation.
 * Communicates with Tauri Rust backend using `alloy_invoke` and `alloy_subscribe`.
 */
export class TauriTransport implements Transport {
  private handlers = new Set<EventHandler>();
  private channel: Channel<EngineEvent> | null = null;
  /**
   * The `alloy_subscribe` call in flight, kept so commands can wait for it.
   *
   * The engine only delivers events through the channel `alloy_subscribe` registers, so a
   * `SubscribeRoomList` sent before that registration completes loses the initial
   * `RoomListDiff::Reset` and the room list never leaves its loading state.
   */
  private subscribing: Promise<void> | null = null;

  async invoke(command: EngineCommand): Promise<EngineResponse> {
    await this.ensureSubscribed();
    return await invoke<EngineResponse>('alloy_invoke', { command });
  }

  subscribe(handler: EventHandler): Unsubscribe {
    this.handlers.add(handler);
    void this.ensureSubscribed();

    return () => {
      this.handlers.delete(handler);
    };
  }

  private ensureSubscribed(): Promise<void> {
    if (this.subscribing) return this.subscribing;

    this.channel = new Channel<EngineEvent>();
    this.channel.onmessage = (event: EngineEvent) => {
      for (const handler of this.handlers) {
        try {
          handler(event);
        } catch (err) {
          console.error('[TauriTransport] Error in event handler:', err);
        }
      }
    };

    this.subscribing = invoke('alloy_subscribe', { onEvent: this.channel })
      .then(() => undefined)
      .catch((err) => {
        // Without a channel no event arrives, but commands still work: report the failure and let
        // the next subscription attempt retry instead of blocking every command forever.
        console.error('[TauriTransport] Failed to subscribe to backend events:', err);
        this.subscribing = null;
        this.channel = null;
      });
    return this.subscribing;
  }
}