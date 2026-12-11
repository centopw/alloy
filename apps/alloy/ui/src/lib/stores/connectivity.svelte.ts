import type { AccountId, ConnectionStatus } from '../generated/index.js';
import { isNetworkError } from './errors.js';

/** How often a lost connection is probed again. */
export const PROBE_INTERVAL_MS = 5000;

/** Minimum hidden duration (ms) before returning to visibility nudges offline accounts to reconnect. */
export const RESUME_HIDDEN_THRESHOLD_MS = 30_000;

/** True when a connector is up and the user can expect live updates. */
export function isLiveStatus(status: ConnectionStatus | undefined): boolean {
  return status === 'Connected' || status === 'Syncing' || status === 'Connecting';
}

/**
 * Whether the app can reach its networks.
 *
 * Three signals feed it: the browser's own online flag (instant, but only says the device has a
 * link), the per-account `ConnectionStatus` stream, and network failures seen on engine calls.
 * Local engine calls keep succeeding while offline, so a success never clears a failure: only the
 * probe does. When the connection comes back (or after a long hidden gap such as desktop sleep)
 * offline accounts are nudged via `ReconnectAccount` and every registered hook runs.
 */
class Connectivity {
  browserOnline = $state(typeof navigator === 'undefined' ? true : navigator.onLine);
  unreachable = $state(false);
  /** Latest connector state per account, as reported by the engine (single source of truth). */
  statuses = $state<Record<AccountId, ConnectionStatus>>({});
  #wasOffline = false;
  #hooks = new Set<() => void>();
  #probe: (() => Promise<unknown>) | null = null;
  #reconnectAccount: ((accountId: AccountId) => Promise<unknown>) | null = null;
  #probing = $state(false);
  #hiddenAt: number | null = null;

  /** True while a probe or reconnect pass is in flight, so the banner can show that "Retry now" is working. */
  get probing(): boolean {
    return this.#probing;
  }

  /** True when `start()` registered an account reconnect handler (used by `ConnectionBanner`). */
  get hasReconnectHandler(): boolean {
    return this.#reconnectAccount !== null;
  }

  get offline(): boolean {
    return !this.browserOnline || this.unreachable;
  }

  /** Accounts currently reconnecting, disconnected, or terminated, in the order they were reported. */
  get disconnectedAccounts(): AccountId[] {
    return Object.entries(this.statuses)
      .filter(([, status]) => !isLiveStatus(status))
      .map(([accountId]) => accountId);
  }

  /** Offline accounts that can be nudged with `ReconnectAccount` (excludes `Terminated` / needs-relogin). */
  get offlineAccounts(): AccountId[] {
    return Object.entries(this.statuses)
      .filter(([, status]) => !isLiveStatus(status) && status !== 'Terminated')
      .map(([accountId]) => accountId);
  }

  statusOf(accountId: AccountId): ConnectionStatus | undefined {
    return this.statuses[accountId];
  }

  /** Records one account's connector state. */
  noteStatus(accountId: AccountId, status: ConnectionStatus) {
    this.statuses = { ...this.statuses, [accountId]: status };
  }

  /** Forgets an account's state (logout). */
  forgetAccount(accountId: AccountId) {
    if (!Object.hasOwn(this.statuses, accountId)) return;
    const next = { ...this.statuses };
    delete next[accountId];
    this.statuses = next;
  }

  /** An engine call failed: remember it when the cause was the network, not the engine's answer. */
  noteFailure(e: unknown) {
    if (!isNetworkError(e)) return;
    this.unreachable = true;
    this.#sync();
  }

  /** Runs `hook` each time the connection returns after being lost. Returns the unsubscribe function. */
  onReconnect(hook: () => void): () => void {
    this.#hooks.add(hook);
    return () => this.#hooks.delete(hook);
  }

  /** Reconnects offline accounts and probes reachability now instead of waiting for the next tick. */
  async retryNow() {
    if ((!this.#probe && !this.#reconnectAccount) || this.#probing) return;
    this.#probing = true;
    try {
      const targets = this.offlineAccounts;
      if (this.#reconnectAccount && targets.length > 0) {
        await Promise.allSettled(targets.map((id) => this.#reconnectAccount!(id)));
        // Confirm whether the engine itself is reachable so a per-connector network error does not
        // mask the per-account banner behind a generic "engine unreachable" state.
        if (this.#probe && this.unreachable) {
          await this.#runProbe();
        }
      } else if (this.#probe) {
        await this.#runProbe();
      }
    } finally {
      this.#probing = false;
      this.#sync();
    }
  }

  async #runProbe() {
    if (!this.#probe) return;
    try {
      await this.#probe();
      this.unreachable = false;
    } catch (e) {
      // A refusal from the engine still means it answered; only a transport failure keeps us offline.
      this.unreachable = isNetworkError(e);
    }
  }

  async #probeReachability() {
    if (!this.#probe || this.#probing) return;
    this.#probing = true;
    try {
      await this.#runProbe();
    } finally {
      this.#probing = false;
      this.#sync();
    }
  }

  /**
   * Starts listening for browser online/offline events, long hidden-to-visible resume gaps, and
   * periodic probing while unreachable.
   */
  start(
    probe: () => Promise<unknown>,
    reconnectAccount?: (accountId: AccountId) => Promise<unknown>
  ): () => void {
    this.#probe = probe;
    this.#reconnectAccount = reconnectAccount ?? null;
    this.#hiddenAt = typeof document !== 'undefined' && document.hidden ? Date.now() : null;
    const goOnline = () => {
      this.browserOnline = true;
      this.#sync();
      void this.retryNow();
    };
    const goOffline = () => {
      this.browserOnline = false;
      this.#sync();
    };
    const onVisibilityChange = () => {
      if (typeof document === 'undefined') return;
      if (document.hidden) {
        if (this.#hiddenAt === null) this.#hiddenAt = Date.now();
        return;
      }
      const hiddenFor = this.#hiddenAt !== null ? Date.now() - this.#hiddenAt : 0;
      this.#hiddenAt = null;
      if (hiddenFor >= RESUME_HIDDEN_THRESHOLD_MS && (this.offline || this.offlineAccounts.length > 0)) {
        void this.retryNow();
      }
    };
    window.addEventListener('online', goOnline);
    window.addEventListener('offline', goOffline);
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibilityChange);
    }
    const timer = setInterval(() => {
      if (this.offline) void this.#probeReachability();
    }, PROBE_INTERVAL_MS);
    return () => {
      window.removeEventListener('online', goOnline);
      window.removeEventListener('offline', goOffline);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibilityChange);
      }
      clearInterval(timer);
      this.#probe = null;
      this.#reconnectAccount = null;
      this.#hiddenAt = null;
    };
  }

  /** Forget everything (tests, sign-out). */
  reset() {
    this.unreachable = false;
    this.browserOnline = true;
    this.#wasOffline = false;
    this.#probing = false;
    this.#hiddenAt = null;
    this.statuses = {};
  }

  #sync() {
    const now = this.offline;
    const reconnected = this.#wasOffline && !now;
    this.#wasOffline = now;
    if (reconnected) for (const hook of this.#hooks) hook();
  }
}

export const connectivity = new Connectivity();
