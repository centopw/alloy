<script lang="ts">
  import { ProgressBar } from '$lib/components/common';
  import { formatBytes } from '$lib/content/format';
  import { hasKnownSize, uploadPercent, uploadsStore } from '$lib/stores/uploads.svelte';

  import { t } from '$lib/i18n';
  interface Props {
    roomId: string;
  }
  let { roomId }: Props = $props();

  const uploads = $derived(uploadsStore.inRoom(roomId));

  /*
   * A progress record only means something once the engine reports a size. The engine emits a
   * `0 of 0` event as soon as the upload starts, and treating that as real progress froze the bar
   * at 0% with no sweep — the "looks stuck" report. Until `total > 0`, stay indeterminate.
   */
</script>

{#if uploads.length > 0}
  <ul class="uploads" aria-label={t('upload-strip-uploads-in-progress')}>
    {#each uploads as upload (upload.txnId)}
      {@const progress = uploadsStore.progressFor(upload.txnId)}
      {@const hasSize = hasKnownSize(progress)}
      {@const percent = uploadPercent(progress)}
      <li class="upload">
        <span class="name">{upload.name}</span>
        <ProgressBar
          value={hasSize ? percent : null}
          size="md"
          class="upload-progress"
          aria-label={t('upload-strip-uploading-name', { name: upload.name })}
          aria-valuetext={hasSize ? t('upload-strip-progress-of', { sent: formatBytes(progress.sent), total: formatBytes(progress.total) }) : t('upload-strip-uploading')}
        />
        <span class="meta">{hasSize ? `${percent}%` : t('upload-strip-uploading-2')}</span>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .uploads {
    flex: none;
    list-style: none;
    margin: 0 var(--conversation-rail, var(--alloy-layout-gutter)) var(--alloy-spacing-scale-2);
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-2);
  }
  .upload {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    padding: var(--alloy-spacing-scale-2) var(--alloy-layout-row-pad-x);
    border: 1px solid var(--alloy-color-border-hairline);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-surface-elevated);
    font-size: var(--alloy-typography-size-sm);
    color: var(--alloy-color-text-primary);
  }
  .name {
    flex: 0 1 40%;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .upload :global(.upload-progress) {
    flex: 1;
  }
  .meta {
    color: var(--alloy-color-text-secondary);
    font-variant-numeric: tabular-nums;
  }
  @media (max-width: 899px) {
    .upload {
      min-height: 44px;
    }
  }
</style>
