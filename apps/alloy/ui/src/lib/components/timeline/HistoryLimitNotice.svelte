<script lang="ts">
  import type { HistoryLimit } from '$lib/generated';
  import { historyLimitNotice } from './historyLimit';

  interface Props {
    /** The reason paging stopped short; `null` while nothing was reported. */
    limit: HistoryLimit | null;
  }

  let { limit }: Props = $props();

  const text = $derived(historyLimitNotice(limit));
</script>

{#if text}
  <p class="history-limit" role="note">{text}</p>
{/if}

<style>
  .history-limit {
    margin: var(--alloy-spacing-scale-2) auto 0;
    width: fit-content;
    max-width: calc(100% - 2 * var(--alloy-layout-gutter));
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-font-size-preview);
    text-align: center;
  }
</style>
