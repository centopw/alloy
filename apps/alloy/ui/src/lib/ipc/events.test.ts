import { describe, expect, it } from 'vitest';
import { AlloyClient } from './client.js';
import type { EventHandler, Transport } from './transport.js';
import type { EngineEvent, EngineResponse } from '../generated/index.js';

/**
 * Stands in for the real channel: the test pushes engine events into whatever the client
 * registered, exactly as `alloy_subscribe` or the bridge socket does.
 */
class EmittingTransport implements Transport {
  private handlers = new Set<EventHandler>();

  invoke(): Promise<EngineResponse> {
    return Promise.reject(new Error('no command in this test'));
  }

  subscribe(handler: EventHandler) {
    this.handlers.add(handler);
    return () => {
      this.handlers.delete(handler);
    };
  }

  /** How many handlers the transport itself fans out to: one per client, not one per subscriber. */
  get subscriberCount() {
    return this.handlers.size;
  }

  emit(event: EngineEvent) {
    for (const handler of [...this.handlers]) handler(event);
  }
}

const roomListDiff = (subscriptionId: string): EngineEvent =>
  ({
    type: 'RoomListDiff',
    payload: { subscription_id: subscriptionId, diff: { type: 'Clear' } },
  }) as EngineEvent;

const timelineDiff = (subscriptionId: string, roomId: string): EngineEvent =>
  ({
    type: 'TimelineDiff',
    payload: {
      subscription_id: subscriptionId,
      room_id: roomId,
      diff: { type: 'Clear' },
    },
  }) as EngineEvent;

const typingNotice = (roomId: string): EngineEvent =>
  ({ type: 'TypingNotice', payload: { room_id: roomId, users: [] } }) as EngineEvent;

const uploadProgress = (roomId: string): EngineEvent =>
  ({
    type: 'UploadProgress',
    payload: { room_id: roomId, txn_id: 't1', sent_bytes: 1, total_bytes: 2 },
  }) as EngineEvent;

const connectionStatus = (): EngineEvent =>
  ({ type: 'ConnectionStatus', payload: { account_id: 'a1', status: 'Connected' } }) as EngineEvent;

const toast = (): EngineEvent =>
  ({ type: 'ToastNotice', payload: { message: 'hi', level: 'info' } }) as EngineEvent;

function harness() {
  const transport = new EmittingTransport();
  const client = new AlloyClient(transport);
  return { transport, client };
}

describe('event routing', () => {
  it('delivers a room-list diff only to the handler scoped to that subscription', () => {
    const { transport, client } = harness();
    const a: EngineEvent[] = [];
    const b: EngineEvent[] = [];
    client.subscribe((e) => a.push(e), { subscription: 'a' });
    client.subscribe((e) => b.push(e), { subscription: 'b' });

    transport.emit(roomListDiff('a'));
    expect(a.map((e) => e.type)).toEqual(['RoomListDiff']);
    expect(b).toEqual([]);

    transport.emit(roomListDiff('b'));
    expect(b.map((e) => e.type)).toEqual(['RoomListDiff']);
    // The second diff was never handed to A: one event, one delivery.
    expect(a).toHaveLength(1);
  });

  it('still delivers account-wide events to every handler that wants them', () => {
    const { transport, client } = harness();
    const a: EngineEvent[] = [];
    const b: EngineEvent[] = [];
    const all: EngineEvent[] = [];
    client.subscribe((e) => a.push(e), { subscription: 'a' });
    client.subscribe((e) => b.push(e), { subscription: 'b' });
    client.subscribe((e) => all.push(e));

    transport.emit(connectionStatus());
    transport.emit(toast());

    expect(a.map((e) => e.type)).toEqual(['ConnectionStatus', 'ToastNotice']);
    expect(b.map((e) => e.type)).toEqual(['ConnectionStatus', 'ToastNotice']);
    expect(all.map((e) => e.type)).toEqual(['ConnectionStatus', 'ToastNotice']);
  });

  it('routes a room’s conversation events by room id, before its subscription id is known', () => {
    const { transport, client } = harness();
    const mine: EngineEvent[] = [];
    const other: EngineEvent[] = [];
    client.subscribe((e) => mine.push(e), { room: 'r1' });
    client.subscribe((e) => other.push(e), { room: 'r2' });

    transport.emit(timelineDiff('s1', 'r1'));
    transport.emit(typingNotice('r1'));
    transport.emit(uploadProgress('r1'));
    transport.emit(timelineDiff('s2', 'r2'));

    expect(mine.map((e) => e.type)).toEqual(['TimelineDiff', 'TypingNotice', 'UploadProgress']);
    expect(other.map((e) => e.type)).toEqual(['TimelineDiff']);
  });

  it('can withhold the account feed from a handler that opted out of it', () => {
    const { transport, client } = harness();
    const quiet: EngineEvent[] = [];
    client.subscribe((e) => quiet.push(e), { room: 'r1', accountWide: false });

    transport.emit(connectionStatus());
    transport.emit(toast());
    transport.emit(timelineDiff('s1', 'r1'));

    expect(quiet.map((e) => e.type)).toEqual(['TimelineDiff']);
  });

  it('registers one transport subscription for every handler and drops it with the last', () => {
    const { transport, client } = harness();
    const first = client.subscribe(() => {});
    const second = client.subscribe(() => {}, { room: 'r1' });
    expect(transport.subscriberCount).toBe(1);

    first();
    expect(transport.subscriberCount).toBe(1);
    second();
    expect(transport.subscriberCount).toBe(0);
  });

  it('keeps one handler’s throw out of the others’ delivery', () => {
    const { transport, client } = harness();
    const received: EngineEvent[] = [];
    const consoleError = console.error;
    console.error = () => {};
    try {
      client.subscribe(() => {
        throw new Error('handler is broken');
      });
      client.subscribe((e) => received.push(e));

      transport.emit(toast());
      expect(received).toHaveLength(1);
    } finally {
      console.error = consoleError;
    }
  });
});
