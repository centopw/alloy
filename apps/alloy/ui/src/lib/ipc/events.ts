import type { EngineEvent, RoomId, SubscriptionId } from '../generated/index.js';
import type { EventHandler, Transport, Unsubscribe } from './transport.js';

/**
 * What a handler is about, so the engine's traffic reaches only the handlers that act on it.
 *
 * A page runs one channel: every event the engine emits crosses IPC once, and the client used to
 * hand each of them to every subscriber. `room` and `subscription` let a subscriber say which slice
 * of that stream it wants; account-wide events (connection status, the account list, toasts) still
 * reach everyone unless it opts out of them. Omitted scope = every event, as before.
 */
export interface EventScope {
  /** One conversation's events: its timeline diffs, typing notices and upload progress. */
  room?: RoomId | null;
  /** One subscription's diffs (room list or timeline), before and after its id is known. */
  subscription?: SubscriptionId | null;
  /** Also receive account-wide events — connection status, accounts, toasts. Default true. */
  accountWide?: boolean;
}

/**
 * The things an event is about, as routing keys. Empty means account-wide: the event names no room
 * and no subscription, so it belongs to whoever listens to the account itself.
 */
export function eventKeys(event: EngineEvent): readonly string[] {
  switch (event.type) {
    case 'RoomListDiff':
      return [`subscription:${event.payload.subscription_id}`];
    case 'TimelineDiff':
      // A timeline diff belongs to its subscription and to its room: the room id is known before
      // the subscribe response returns, so a room-scoped handler sees the reset it was opened for.
      return [`subscription:${event.payload.subscription_id}`, `room:${event.payload.room_id}`];
    case 'TypingNotice':
    case 'UploadProgress':
      return [`room:${event.payload.room_id}`];
    default:
      return [];
  }
}

interface Entry {
  handler: EventHandler;
  /** Keys this handler accepts, or null for every event. */
  keys: ReadonlySet<string> | null;
  accountWide: boolean;
}

/**
 * Fans the transport's single event stream out by what each event is about. Ten subscribers no
 * longer mean ten calls per event, and a room-scoped subscriber never sees another room's diffs.
 */
export class EventRouter {
  private entries = new Map<EventHandler, Entry>();
  private unlisten: Unsubscribe | null = null;
  /** How many entries narrow the stream; zero keeps the plain fan-out fast path. */
  private scoped = 0;

  constructor(private readonly transport: Transport) {}

  subscribe(handler: EventHandler, scope?: EventScope): Unsubscribe {
    const keys = keysOf(scope);
    this.entries.set(handler, { handler, keys, accountWide: scope?.accountWide ?? true });
    if (keys) this.scoped += 1;
    if (!this.unlisten) this.unlisten = this.transport.subscribe((event) => this.dispatch(event));
    return () => this.remove(handler);
  }

  private remove(handler: EventHandler) {
    const entry = this.entries.get(handler);
    if (!entry) return;
    this.entries.delete(handler);
    if (entry.keys) this.scoped -= 1;
    if (this.entries.size === 0 && this.unlisten) {
      this.unlisten();
      this.unlisten = null;
    }
  }

  private dispatch(event: EngineEvent) {
    if (this.scoped === 0) {
      for (const entry of this.entries.values()) this.call(entry, event);
      return;
    }
    const keys = eventKeys(event);
    for (const entry of this.entries.values()) {
      if (entry.keys === null) this.call(entry, event);
      else if (keys.length === 0) {
        if (entry.accountWide) this.call(entry, event);
      } else if (matches(entry.keys, keys)) this.call(entry, event);
    }
  }

  /** One broken subscriber must not cost the others their event. */
  private call(entry: Entry, event: EngineEvent) {
    try {
      entry.handler(event);
    } catch (err) {
      console.error('[EventRouter] Error in event handler:', err);
    }
  }
}

function keysOf(scope: EventScope | undefined): ReadonlySet<string> | null {
  if (!scope) return null;
  const keys = new Set<string>();
  if (scope.room) keys.add(`room:${scope.room}`);
  if (scope.subscription) keys.add(`subscription:${scope.subscription}`);
  return keys.size === 0 ? null : keys;
}

function matches(accepted: ReadonlySet<string>, keys: readonly string[]): boolean {
  for (const key of keys) if (accepted.has(key)) return true;
  return false;
}
