import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { Account, EngineEvent } from '$lib/generated/index.js';
import { client } from '$lib/ipc';
import { connectivity } from '$lib/stores/connectivity.svelte';
import { SessionStore } from '$lib/stores/session.svelte';
import ConnectionBanner from './ConnectionBanner.svelte';

const adaptiveShellSource = readFileSync(
  resolve(process.cwd(), 'src/lib/components/shell/AdaptiveShell.svelte'),
  'utf8'
);

function makeAccount(id: string, displayName: string): Account {
  return {
    id,
    network: 'telegram',
    remote_user_id: id,
    display_name: displayName,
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

describe('ConnectionBanner & AdaptiveShell connectivity wiring (CONN-7, CONN-10)', () => {
  beforeEach(() => {
    connectivity.reset();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    connectivity.reset();
  });

  it('renders on ConnectionStatus events and invokes ReconnectAccount on Reconnect and Retry now', async () => {
    let listener: ((event: EngineEvent) => void) | null = null;
    vi.spyOn(client, 'subscribe').mockImplementation((handler) => {
      listener = handler;
      return () => {
        listener = null;
      };
    });
    const invokeSpy = vi.spyOn(client, 'invoke').mockImplementation(async (cmd) => {
      if (cmd.action === 'ListAccounts') {
        return {
          type: 'AccountsList',
          payload: { accounts: [makeAccount('acc-1', 'Alice'), makeAccount('acc-2', 'Bob')] },
        };
      }
      if (cmd.action === 'ReconnectAccount') {
        return { type: 'AccountReconnected' };
      }
      return { type: 'AccountReconnected' };
    });

    const store = new SessionStore();
    await store.boot();

    const target = document.createElement('div');
    document.body.appendChild(target);
    const component = mount(ConnectionBanner, { target });
    flushSync();

    // Initially hidden when no account is disconnected.
    expect(target.querySelector('.banner')).toBeNull();

    // ConnectionStatus event flows through session -> connectivity -> ConnectionBanner.
    listener!({
      type: 'ConnectionStatus',
      payload: {
        account_id: 'acc-1',
        status: { Reconnecting: { attempt: 2, next_retry_millis: 4000 } },
      },
    });
    listener!({
      type: 'ConnectionStatus',
      payload: {
        account_id: 'acc-2',
        status: 'Connected',
      },
    });
    flushSync();

    const banner = target.querySelector('.banner');
    expect(banner).not.toBeNull();
    const accountRows = target.querySelectorAll('.accounts .account');
    expect(accountRows).toHaveLength(1);

    // Per-account "Reconnect" button invokes ReconnectAccount for acc-1.
    const rowButton = accountRows[0].querySelector('button');
    expect(rowButton).not.toBeNull();
    rowButton!.click();
    await Promise.resolve();
    expect(invokeSpy).toHaveBeenCalledWith({
      action: 'ReconnectAccount',
      params: { account_id: 'acc-1' },
    });

    // "Retry now" button invokes ReconnectAccount for offline accounts (acc-1, not acc-2).
    invokeSpy.mockClear();
    const buttons = [...target.querySelectorAll('button')];
    const retryNowButton = buttons[buttons.length - 1];
    retryNowButton.click();
    await Promise.resolve();
    await Promise.resolve();
    expect(invokeSpy).toHaveBeenCalledWith({
      action: 'ReconnectAccount',
      params: { account_id: 'acc-1' },
    });
    expect(invokeSpy).not.toHaveBeenCalledWith({
      action: 'ReconnectAccount',
      params: { account_id: 'acc-2' },
    });

    // Returning to Connected hides the banner.
    listener!({
      type: 'ConnectionStatus',
      payload: { account_id: 'acc-1', status: 'Connected' },
    });
    flushSync();
    expect(target.querySelector('.banner')).toBeNull();

    unmount(component);
    target.remove();
  });

  it('disposes stopReconnect on unmount and wires ReconnectAccount instead of GetTagCatalog in AdaptiveShell', () => {
    expect(adaptiveShellSource).toContain('stopReconnect();');
    expect(adaptiveShellSource).toContain("action: 'ReconnectAccount'");
    expect(adaptiveShellSource).not.toContain("connectivity.start(() => client.invoke({ action: 'GetTagCatalog' }))");
  });
});
