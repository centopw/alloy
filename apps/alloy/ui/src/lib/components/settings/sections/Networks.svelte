<script lang="ts">
  import { onMount } from 'svelte';
  import { SettingGroup } from '$lib/components/settings/controls';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import NetworkSettingsForm from './NetworkSettingsForm.svelte';
  import TelegramAppForm from './TelegramAppForm.svelte';
  import { errorMessage } from '$lib/stores/errors';
  import { session, networkLabel } from '$lib/stores/session.svelte';

  import { t } from '$lib/i18n';

  let error = $state<string | null>(null);

  onMount(() => {
    void load();
  });

  /** The list and the pair are engine state: read both so the section never shows a stale answer. */
  async function load() {
    try {
      await Promise.all([session.loadNetworks(), session.refreshTelegramApp()]);
      error = null;
    } catch (e) {
      error = errorMessage(e);
    }
  }
</script>

<section class="section">
  <div class="section-head">
    <div class="section-text">
      <h2 class="section-title">{t('settings-networks-title')}</h2>
      <p class="muted">{t('settings-networks-hint')}</p>
    </div>
  </div>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  {#if session.networks.length > 0}
    <ul class="networks">
      {#each session.networks as info (info.network)}
        <li class="network" data-network={info.network}>
          <!-- The platform's own glyph, with the name as the label: the glyph is decorative, so a
               network is announced once. A network without a glyph still reads by name. -->
          <span class="network-name">
            <span class="network-icon" aria-hidden="true">
              <NetworkIcon network={info.network} label={networkLabel(info.network)} size={14} />
            </span>
            <span>{networkLabel(info.network)}</span>
          </span>
          <span class="network-state" class:ready={info.ready}>
            {info.ready ? t('settings-networks-ready') : t('settings-networks-needs-setup')}
          </span>
        </li>
      {/each}
    </ul>
  {/if}

  <SettingGroup
    title={t('settings-networks-telegram-app')}
    description={t('settings-networks-telegram-app-description')}
  >
    <TelegramAppForm />
  </SettingGroup>

  <!-- Runtime settings exist only where the engine declared them: a network without a setup block
       (its sidecar missing, its credentials absent) shows none, so nothing writes into a void. -->
  {#each session.networks as info (info.network)}
    {#if info.network !== 'telegram' && info.setup && info.setup.settings.length > 0}
      <SettingGroup
        title={networkLabel(info.network)}
        description={t('settings-networks-settings-description')}
      >
        <NetworkSettingsForm {info} />
      </SettingGroup>
    {/if}
  {/each}
</section>

<style>
  .section {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-6);
  }
  .section-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-4);
  }
  .section-text {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
  }
  .section-title {
    margin: 0;
    font-size: var(--alloy-font-size-title);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-text-primary);
  }
  .muted {
    margin: 0;
    font-size: var(--alloy-font-size-preview);
    color: var(--alloy-color-text-muted);
  }
  .networks {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .network {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-4);
    min-height: var(--alloy-layout-control-height);
    padding: var(--alloy-spacing-scale-2) 0;
    border-top: 1px solid var(--alloy-color-border-subtle);
  }
  .network:first-child {
    border-top: none;
  }
  .network-name {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    font-size: var(--alloy-font-size-row);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-text-primary);
  }
  .network-icon {
    display: flex;
    flex: none;
    color: var(--alloy-color-text-muted);
  }
  .network-icon :global(svg) {
    display: block;
  }
  .network[data-network='telegram'] .network-icon {
    color: var(--alloy-color-source-telegram);
  }
  .network[data-network='messenger'] .network-icon {
    color: var(--alloy-color-source-messenger);
  }
  .network-state {
    padding: 2px var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-status-draft-bg);
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-medium);
    color: var(--alloy-color-text-primary);
  }
  .network-state.ready {
    background: var(--alloy-color-status-sent-bg);
  }
  .error {
    margin: 0;
    font-size: var(--alloy-font-size-preview);
    color: var(--alloy-color-status-error);
    overflow-wrap: anywhere;
  }
</style>
