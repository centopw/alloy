<script lang="ts">
  /**
   * Storage settings: the bounded media cache size and the optional encrypted archive folder.
   *
   * Every write replaces a whole top-level settings key, because `SetSetting` does exactly that:
   * the archive object is rebuilt from the values this component holds, so flipping the toggle
   * never drops the folder. `archive_state` belongs to the engine and is never written here.
   */
  import { invoke } from '@tauri-apps/api/core';
  import { onMount } from 'svelte';
  import { TextField } from '$lib/components/common';
  import {
    SettingButtonRow,
    SettingGroup,
    SettingRow,
    SettingToggle,
  } from '$lib/components/settings/controls';
  import { client } from '$lib/ipc';
  import { errorMessage, expect } from '$lib/stores/errors';

  import { t } from '$lib/i18n';
  /** Cap shown before the engine reports one: the engine's own 5 GiB default. */
  const DEFAULT_CAP_MIB = 5120;
  const BYTES_PER_MIB = 1_048_576;
  /** Below this the cache cannot hold a single large video, so it is refused rather than stored. */
  const MIN_CAP_MIB = 100;
  /** Largest accepted cap (1 TiB); beyond it the byte count stops being a safe integer. */
  const MAX_CAP_MIB = 1_048_576;

  const id = $props.id();

  let capMiB = $state(DEFAULT_CAP_MIB);
  let capText = $state(String(DEFAULT_CAP_MIB));
  let capError = $state<string | null>(null);
  let savingCap = $state(false);

  let archiveEnabled = $state(false);
  let archiveFolder = $state<string | null>(null);
  let archiveError = $state<string | null>(null);
  let savingArchive = $state(false);
  let pickingFolder = $state(false);

  function storedArchive(value: unknown): { enabled: boolean; folder: string | null } {
    if (!value || typeof value !== 'object') return { enabled: false, folder: null };
    const entry = value as { enabled?: unknown; folder?: unknown };
    return {
      enabled: entry.enabled === true,
      folder: typeof entry.folder === 'string' && entry.folder !== '' ? entry.folder : null,
    };
  }

  onMount(async () => {
    try {
      const settings = expect(await client.invoke({ action: 'GetSettings' }), 'SettingsRetrieved');
      const values = JSON.parse(settings.payload.settings_json || '{}') as Record<string, unknown>;

      const cache = values.media_cache as { cap_bytes?: unknown } | undefined;
      if (typeof cache?.cap_bytes === 'number' && Number.isSafeInteger(cache.cap_bytes)) {
        capMiB = Math.round(cache.cap_bytes / BYTES_PER_MIB);
        capText = String(capMiB);
      }

      const archive = storedArchive(values.archive);
      archiveEnabled = archive.enabled;
      archiveFolder = archive.folder;
    } catch (e) {
      // The cache cap keeps its default and the archive stays off; the user can retry by reopening.
      archiveError = errorMessage(e);
    }
  });

  async function writeSetting(key: string, value: unknown): Promise<void> {
    expect(
      await client.invoke({ action: 'SetSetting', params: { key, value_json: JSON.stringify(value) } }),
      'SettingSet'
    );
  }

  function archiveObject(enabled: boolean, folder: string | null) {
    return { enabled, folder };
  }

  async function commitCap() {
    const raw = capText.trim();
    if (!/^\d+$/.test(raw)) {
      capError = t('settings-storage-cache-not-integer');
      return;
    }
    const mib = Number(raw);
    if (mib < MIN_CAP_MIB) {
      capError = t('settings-storage-cache-too-small', { min: MIN_CAP_MIB });
      return;
    }
    if (mib > MAX_CAP_MIB) {
      capError = t('settings-storage-cache-too-large', { max: MAX_CAP_MIB });
      return;
    }
    if (savingCap || mib === capMiB) {
      capError = null;
      return;
    }
    savingCap = true;
    capError = null;
    try {
      await writeSetting('media_cache', { cap_bytes: mib * BYTES_PER_MIB });
      capMiB = mib;
      capText = String(mib);
    } catch (e) {
      capError = errorMessage(e);
    } finally {
      savingCap = false;
    }
  }

  async function chooseFolder() {
    if (pickingFolder) return;
    pickingFolder = true;
    archiveError = null;
    try {
      const picked = await invoke<string | null>('pick_archive_folder');
      if (picked === null) return;
      await writeSetting('archive', archiveObject(archiveEnabled, picked));
      archiveFolder = picked;
    } catch (e) {
      archiveError = errorMessage(e);
    } finally {
      pickingFolder = false;
    }
  }

  async function setArchiveEnabled(next: boolean) {
    if (archiveFolder === null || savingArchive) return;
    const previous = archiveEnabled;
    // Optimistic, so the switch follows the click; a rejected write puts it back where it was.
    archiveEnabled = next;
    savingArchive = true;
    archiveError = null;
    try {
      await writeSetting('archive', archiveObject(next, archiveFolder));
    } catch (e) {
      archiveEnabled = previous;
      archiveError = errorMessage(e);
    } finally {
      savingArchive = false;
    }
  }
</script>

<section class="section">
  <SettingGroup
    title={t('settings-storage-cache-title')}
    description={t('settings-storage-cache-description')}
  >
    <SettingRow label={t('settings-storage-cache-size')} forId="{id}-cap" busy={savingCap}>
      <div class="cap">
        <TextField
          id="{id}-cap"
          value={capText}
          inputmode="numeric"
          autocomplete="off"
          spellcheck={false}
          class="cap-field"
          oninput={(e) => (capText = e.currentTarget.value)}
          onchange={() => void commitCap()}
        />
        <span class="unit">{t('settings-storage-cache-unit')}</span>
      </div>
    </SettingRow>
    {#if capError}
      <p class="error" role="alert">{capError}</p>
    {/if}
  </SettingGroup>

  <SettingGroup
    title={t('settings-storage-archive-title')}
    description={t('settings-storage-archive-description')}
  >
    <SettingButtonRow
      label={t('settings-storage-folder')}
      description={archiveFolder ?? t('settings-storage-no-folder')}
      buttonLabel={t('settings-storage-choose')}
      busy={pickingFolder}
      onclick={() => void chooseFolder()}
    />
    {#if archiveError}
      <p class="error" role="alert">{archiveError}</p>
    {/if}
    <SettingToggle
      label={t('settings-storage-archive-toggle')}
      description={t('settings-storage-archive-note')}
      checked={archiveEnabled}
      disabled={archiveFolder === null}
      disabledReason={t('settings-storage-choose-folder-first')}
      onchange={(value) => void setArchiveEnabled(value)}
    />
  </SettingGroup>
</section>

<style>
  .section {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-6);
  }
  .cap {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex-shrink: 0;
  }
  .cap :global(.cap-field) {
    width: 8rem;
    font-variant-numeric: tabular-nums;
    text-align: right;
  }
  .unit {
    font-size: var(--alloy-font-size-preview);
    color: var(--alloy-color-text-muted);
  }
  .error {
    margin: 0;
    padding: var(--alloy-spacing-scale-2) 0;
    font-size: var(--alloy-font-size-preview);
    color: var(--alloy-color-status-error);
    overflow-wrap: anywhere;
  }
</style>
