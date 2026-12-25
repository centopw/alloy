<script lang="ts">
  import { Button } from '$lib/components/common';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import HistoryPinSection from './HistoryPinSection.svelte';
  import { session, networkLabel } from '$lib/stores/session.svelte';
  import type { Account, AccountId, ConnectionStatus } from '$lib/generated/index.js';

  import { t } from '$lib/i18n';

  interface Props {
    /** Closes the settings dialog; used once the last account is gone and the section is empty. */
    onclose?: () => void;
  }

  let { onclose }: Props = $props();

  const accounts = $derived(session.accounts);

  function statusLabel(status: ConnectionStatus): string {
    if (typeof status === 'object') {
      return t('account-status-reconnecting', { attempt: status.Reconnecting.attempt });
    }
    switch (status) {
      case 'Connecting':
        return t('account-status-connecting');
      case 'Syncing':
        return t('account-status-syncing');
      case 'Connected':
        return t('account-state-active');
      case 'Disconnected':
        return t('account-status-disconnected');
      case 'Terminated':
        return t('account-status-terminated');
    }
    return t('account-status-disconnected');
  }

  /** Lifecycle state first (a dead session is not "connected"), then the connector's live status. */
  function stateLabel(account: Account): string {
    switch (account.state) {
      case 'needs_relogin':
        return t('account-state-needs-relogin');
      case 'disabled':
        return t('account-state-disabled');
      case 'pending':
        return t('account-state-pending');
      case 'active': {
        const status = session.statuses[account.id];
        return status ? statusLabel(status) : t('account-state-active');
      }
    }
    return t('account-state-active');
  }

  function isAccountHealthy(account: Account): boolean {
    if (account.state !== 'active') return false;
    const status = session.statuses[account.id];
    return status === undefined || status === 'Connected' || status === 'Syncing' || status === 'Connecting';
  }

  function accountName(account: Account): string {
    return account.display_name ?? account.remote_user_id ?? t('account-unnamed');
  }

  async function logOut(accountId: AccountId) {
    await session.logout(accountId).catch(() => {});
    // With nothing left the section has no content and the app is back on onboarding.
    if (session.accounts.length === 0) onclose?.();
  }
</script>

<section class="section card--accounts" aria-label={t('account-connected-accounts')}>
  <div class="section-head">
    <div class="section-text">
      <h2 class="section-title">{t('account-connected-accounts')}</h2>
      <p class="muted">{t('account-connected-accounts-hint')}</p>
    </div>
    <Button variant="primary" onclick={() => session.openAddAccount()}>{t('account-add')}</Button>
  </div>

  {#if accounts.length === 0}
    <p class="muted">{t('account-no-account-is-connected')}</p>
  {:else}
    <ul class="accounts">
      {#each accounts as account (account.id)}
        {@const healthy = isAccountHealthy(account)}
        <li class="account" data-account-id={account.id}>
          <div class="identity-wrap">
            <span class="account-icon" aria-hidden="true">
              <NetworkIcon network={account.network} label={networkLabel(account.network)} size={18} />
            </span>
            <div class="identity">
              <span class="name" dir="auto">{accountName(account)}</span>
              <span class="meta">
                <span>{networkLabel(account.network)}</span>
                <span aria-hidden="true">·</span>
                <span class="status" class:offline={!healthy} data-status={healthy ? 'connected' : 'disconnected'}>
                  <span class="status-dot" aria-hidden="true"></span>
                  {stateLabel(account)}
                </span>
              </span>
            </div>
          </div>
          <div class="row-actions">
            {#if account.state === 'needs_relogin'}
              <Button
                variant="secondary"
                size="sm"
                class="sky-action"
                disabled={session.busy}
                onclick={() => session.openReconnect(account.network)}
                >{t('account-reconnect')}</Button
              >
            {/if}
            <Button
              variant="secondary"
              size="sm"
              class="sky-action"
              disabled={session.busy}
              onclick={() => void logOut(account.id)}
              >{t('account-log-out')}</Button
            >
          </div>
          <HistoryPinSection
            capabilities={account.capabilities}
            busy={session.busy}
            onenrol={(pin) => session.enrolHistory(account.id, pin)}
          />
        </li>
      {/each}
    </ul>
  {/if}

  {#if session.error}<p class="error" role="alert">{session.error}</p>{/if}
</section>

<style>
  .section {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-4);
    padding: var(--alloy-spacing-scale-5) var(--alloy-spacing-scale-6);
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-tint-sky);
    color: var(--alloy-tint-sky-text);
    min-width: 0;
  }
  .section-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-4);
    flex-wrap: wrap;
  }
  .section-text {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
  }
  .section-title {
    margin: 0;
    font-size: var(--alloy-typography-size-xl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.02em;
    line-height: var(--alloy-typography-line-height-tight);
    color: var(--alloy-tint-sky-text);
  }
  .muted {
    margin: 0;
    font-size: var(--alloy-font-size-row);
    color: var(--alloy-tint-sky-text-secondary);
  }
  .accounts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .account {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-3);
    min-height: var(--alloy-layout-control-height);
    padding: var(--alloy-spacing-scale-3) 0;
    border-top: 1px solid color-mix(in srgb, var(--alloy-tint-sky-text) 10%, transparent);
  }
  .account:first-child {
    border-top: none;
    padding-top: 0;
  }
  /* The card's own padding closes the bottom: its last row adds no tail of its own, so the space
     below the PIN row matches the space above the title. */
  .account:last-child {
    padding-bottom: 0;
  }
  .identity-wrap {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    min-width: 0;
    flex: 1;
  }
  .account-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 36px;
    height: 36px;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-tint-sky-control);
    color: var(--alloy-tint-sky-text);
    flex-shrink: 0;
  }
  .identity {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .name {
    font-size: var(--alloy-font-size-title);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-tint-sky-text);
    overflow-wrap: anywhere;
  }
  .meta {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-font-size-preview);
    font-variant-numeric: tabular-nums;
    color: var(--alloy-tint-sky-text-secondary);
  }
  .status {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-tint-sky-text);
  }
  .status-dot {
    width: 7px;
    height: 7px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-status-success);
    flex-shrink: 0;
  }
  .status.offline {
    color: var(--alloy-color-status-error);
  }
  .status.offline .status-dot {
    background: var(--alloy-color-status-error);
  }
  .row-actions {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex-shrink: 0;
  }
  .row-actions :global(.sky-action) {
    background: var(--alloy-card-surface);
    color: var(--alloy-color-text-primary);
  }
  @media (hover: hover) {
    .row-actions :global(.sky-action:not(:disabled):hover) {
      background: var(--alloy-field-surface);
    }
  }
  .error {
    margin: 0;
    color: var(--alloy-color-status-error);
    font-size: var(--alloy-font-size-preview);
  }
  @media (max-width: 899px) {
    .section {
      padding: var(--alloy-spacing-scale-4);
    }
    .section-head {
      flex-direction: column;
      align-items: stretch;
    }
    .account {
      flex-direction: column;
      align-items: stretch;
    }
    .row-actions {
      justify-content: flex-end;
    }
  }
</style>
