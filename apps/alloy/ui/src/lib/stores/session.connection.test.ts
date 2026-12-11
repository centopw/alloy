import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Account, EngineEvent } from '../generated/index.js';
import { client } from '../ipc/index.js';
import { connectivity } from './connectivity.svelte.js';
import { SessionStore } from './session.svelte.js';

function makeAccount(id: string): Account {
  return {
    id,
    network: 'telegram',
    remote_user_id: 'u-1',
    display_name: 'Ada',
    avatar: null,
    state: 'active',
    capabilities: {
      edit: true,
      edit_window_secs: null,
      delete_for_everyone: true,
      reactions: true,
      max_reactions_per_user: null,
      replies: true,
      threads: false,
      typing: true,
      read_receipts: true,
      delivered_receipts: false,
      voice: true,
      polls: false,
      location: false,
      max_upload_bytes: null,
      formatted_text: false,
      pin_chats: true,
      pin_messages: true,
      topics: false,
      history: { pin_backup: false, enrolled: false },
    },
  };
}

describe('session <-> connectivity status unification (CONN-7)', () => {
  beforeEach(() => {
    connectivity.reset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    connectivity.reset();
  });

  it('forwards ConnectionStatus into connectivity, shares one status source, and calls forgetAccount on logout', async () => {
    let listener: ((event: EngineEvent) => void) | null = null;
    vi.spyOn(client, 'subscribe').mockImplementation((handler) => {
      listener = handler;
      return () => {
        listener = null;
      };
    });
    vi.spyOn(client, 'invoke').mockResolvedValue({
      type: 'AccountsList',
      payload: { accounts: [makeAccount('acc-1'), makeAccount('acc-2')] },
    });
    vi.spyOn(client, 'logout').mockResolvedValue({
      type: 'LoggedOut',
      payload: { account_id: 'acc-1' },
    });

    const store = new SessionStore();
    await store.boot();
    expect(listener).not.toBeNull();

    const reconnecting = { Reconnecting: { attempt: 2, next_retry_millis: 4000 } };
    listener!({
      type: 'ConnectionStatus',
      payload: { account_id: 'acc-1', status: reconnecting },
    });
    listener!({
      type: 'ConnectionStatus',
      payload: { account_id: 'acc-2', status: 'Connected' },
    });

    // Single source of truth: both connectivity and session.statuses see the same update.
    expect(connectivity.statusOf('acc-1')).toEqual(reconnecting);
    expect(connectivity.disconnectedAccounts).toEqual(['acc-1']);
    expect(store.statuses['acc-1']).toEqual(reconnecting);
    expect(store.statuses['acc-2']).toBe('Connected');

    // Logging out acc-1 forgets it from connectivity as well as session.statuses.
    await store.logout('acc-1');
    expect(connectivity.statusOf('acc-1')).toBeUndefined();
    expect(connectivity.disconnectedAccounts).toEqual([]);
    expect(store.statuses['acc-1']).toBeUndefined();
    expect(connectivity.statusOf('acc-2')).toBe('Connected');

    // An AccountsChanged event dropping acc-2 also calls forgetAccount on connectivity.
    listener!({
      type: 'AccountsChanged',
      payload: { accounts: [] },
    });
    expect(connectivity.statusOf('acc-2')).toBeUndefined();
    expect(store.statuses['acc-2']).toBeUndefined();
  });
});
