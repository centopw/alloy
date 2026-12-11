import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  connectivity,
  PROBE_INTERVAL_MS,
  RESUME_HIDDEN_THRESHOLD_MS,
} from './connectivity.svelte';
import { errorMessage, isNetworkError, OFFLINE_MESSAGE } from './errors';

const RAW =
  'error sending request for url (https://matrix.hce.vn/_matrix/client/v3/user/@cent:hce.vn/account_data/chat.alloy.prefs)';

describe('network errors', () => {
  it('recognises transport failures from the SDK and the browser', () => {
    expect(isNetworkError({ code: 'network_error', message: RAW })).toBe(true);
    expect(isNetworkError({ message: 'dns error: failed to lookup address information' })).toBe(true);
    expect(isNetworkError(new TypeError('Failed to fetch'))).toBe(true);
  });

  it('does not treat a refusal from the server as being offline', () => {
    expect(isNetworkError({ code: 'network_error', message: 'M_FORBIDDEN: You are not allowed to do that' })).toBe(false);
    expect(isNetworkError({ message: 'The room does not exist' })).toBe(false);
  });

  it('shows a plain sentence, never the request URL', () => {
    expect(errorMessage({ code: 'network_error', message: RAW })).toBe(OFFLINE_MESSAGE);
    expect(errorMessage({ message: 'Room not found' })).toBe('Room not found');
    expect(errorMessage(undefined)).toBe('Something went wrong');
  });
});

describe('connectivity', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    connectivity.reset();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('goes offline on a network failure but ignores other failures', () => {
    connectivity.noteFailure({ message: 'M_FORBIDDEN' });
    expect(connectivity.offline).toBe(false);
    connectivity.noteFailure({ message: RAW });
    expect(connectivity.offline).toBe(true);
  });

  it('probes while offline, comes back when the probe succeeds and runs the reconnect hooks once', async () => {
    const probe = vi.fn().mockRejectedValueOnce({ message: RAW }).mockResolvedValue(undefined);
    const hook = vi.fn();
    const stop = connectivity.start(probe);
    const unhook = connectivity.onReconnect(hook);

    connectivity.noteFailure({ message: RAW });
    await vi.advanceTimersByTimeAsync(PROBE_INTERVAL_MS);
    expect(connectivity.offline).toBe(true);
    expect(hook).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(PROBE_INTERVAL_MS);
    expect(connectivity.offline).toBe(false);
    expect(hook).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(PROBE_INTERVAL_MS * 3);
    expect(probe).toHaveBeenCalledTimes(2);
    unhook();
    stop();
  });

  it('counts a refusal from the server as reachable', async () => {
    const stop = connectivity.start(() => Promise.reject({ code: 'forbidden', message: 'M_FORBIDDEN: not allowed' }));
    connectivity.noteFailure({ message: RAW });
    expect(connectivity.offline).toBe(true);
    await vi.advanceTimersByTimeAsync(PROBE_INTERVAL_MS);
    expect(connectivity.offline).toBe(false);
    stop();
  });

  it('tracks one connector state per account and lists the ones that are not live', () => {
    connectivity.noteStatus('acc-1', 'Connected');
    connectivity.noteStatus('acc-2', { Reconnecting: { attempt: 2, next_retry_millis: 1500 } });
    expect(connectivity.statusOf('acc-1')).toBe('Connected');
    expect(connectivity.disconnectedAccounts).toEqual(['acc-2']);

    connectivity.noteStatus('acc-2', 'Connected');
    expect(connectivity.disconnectedAccounts).toEqual([]);

    connectivity.forgetAccount('acc-1');
    expect(connectivity.statusOf('acc-1')).toBeUndefined();
  });

  it('follows the browser online and offline events', async () => {
    const hook = vi.fn();
    const stop = connectivity.start(() => Promise.resolve());
    connectivity.onReconnect(hook);

    window.dispatchEvent(new Event('offline'));
    expect(connectivity.offline).toBe(true);
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(0);
    expect(connectivity.offline).toBe(false);
    expect(hook).toHaveBeenCalledTimes(1);
    stop();
  });

  it('invokes reconnectAccount for offline accounts on retryNow and browser online (skipping live and terminated)', async () => {
    const probe = vi.fn().mockResolvedValue(undefined);
    const reconnectAccount = vi.fn().mockResolvedValue(undefined);
    const stop = connectivity.start(probe, reconnectAccount);

    connectivity.noteStatus('acc-live', 'Connected');
    connectivity.noteStatus('acc-retry', { Reconnecting: { attempt: 2, next_retry_millis: 4000 } });
    connectivity.noteStatus('acc-disc', 'Disconnected');
    connectivity.noteStatus('acc-dead', 'Terminated');

    await connectivity.retryNow();
    expect(reconnectAccount).toHaveBeenCalledTimes(2);
    expect(reconnectAccount).toHaveBeenCalledWith('acc-retry');
    expect(reconnectAccount).toHaveBeenCalledWith('acc-disc');

    reconnectAccount.mockClear();
    window.dispatchEvent(new Event('offline'));
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(0);
    expect(reconnectAccount).toHaveBeenCalledTimes(2);
    expect(reconnectAccount).toHaveBeenCalledWith('acc-retry');
    expect(reconnectAccount).toHaveBeenCalledWith('acc-disc');
    stop();
  });

  it('nudges offline accounts on visibilitychange only after a long hidden gap', async () => {
    const probe = vi.fn().mockResolvedValue(undefined);
    const reconnectAccount = vi.fn().mockResolvedValue(undefined);
    const stop = connectivity.start(probe, reconnectAccount);

    let hidden = false;
    const descriptor = Object.getOwnPropertyDescriptor(document, 'hidden');
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden });

    try {
      connectivity.noteStatus('acc-offline', { Reconnecting: { attempt: 3, next_retry_millis: 8000 } });

      // Short tab switch (< RESUME_HIDDEN_THRESHOLD_MS) must not trigger reconnect.
      hidden = true;
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(RESUME_HIDDEN_THRESHOLD_MS - 1000);
      hidden = false;
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(0);
      expect(reconnectAccount).not.toHaveBeenCalled();

      // Long hidden gap (>= RESUME_HIDDEN_THRESHOLD_MS, e.g. desktop sleep) triggers reconnect.
      hidden = true;
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(RESUME_HIDDEN_THRESHOLD_MS + 5000);
      hidden = false;
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(0);
      expect(reconnectAccount).toHaveBeenCalledTimes(1);
      expect(reconnectAccount).toHaveBeenCalledWith('acc-offline');

      // When every account is live, a long hidden gap does not tear down healthy connections.
      reconnectAccount.mockClear();
      connectivity.noteStatus('acc-offline', 'Connected');
      hidden = true;
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(RESUME_HIDDEN_THRESHOLD_MS + 5000);
      hidden = false;
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(0);
      expect(reconnectAccount).not.toHaveBeenCalled();
    } finally {
      if (descriptor) Object.defineProperty(document, 'hidden', descriptor);
      else delete (document as unknown as Record<string, unknown>).hidden;
      stop();
    }
  });
});
