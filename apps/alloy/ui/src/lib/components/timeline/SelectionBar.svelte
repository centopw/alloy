<script lang="ts">
  import { IconButton } from '$lib/components/common';
  import { Copy, Forward, Trash2, X } from '$lib/icons';
  import { pushBack } from '$lib/platform/backstack';
  import { forwardStore } from '$lib/stores/forward.svelte';
  import { timelineStore, isConfirmed } from '$lib/stores/timeline.svelte';
  import { quote } from './ReplyQuote.svelte';

  import { t } from '$lib/i18n';
  const items = $derived(timelineStore.selectedItems);
  const count = $derived(timelineStore.selectedIds.length);
  /** Deleting is only offered when the account may delete for everyone and every row is confirmed. */
  const canDelete = $derived(
    timelineStore.capabilities?.delete_for_everyone === true &&
      items.length > 0 &&
      items.every(isConfirmed)
  );
  const copyable = $derived(items.some((i) => quote(i) !== ''));

  // Android Back and Escape leave selection mode.
  $effect(() => pushBack(() => timelineStore.endSelect()));

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') timelineStore.endSelect();
  }

  function copy() {
    const text = items.map((i) => quote(i)).filter((t) => t !== '').join('\n\n');
    void navigator.clipboard.writeText(text);
    timelineStore.endSelect();
  }

  function forward() {
    const roomId = timelineStore.roomId;
    if (!roomId) return;
    const ids = items.flatMap((i) => (i.event_id ? [i.event_id] : []));
    timelineStore.endSelect();
    forwardStore.begin(roomId, ids);
  }

  function remove() {
    timelineStore.pendingDelete = items;
    timelineStore.endSelect();
  }
</script>

<svelte:window onkeydown={onKey} />

<header class="bar" aria-label={t('selection-bar-selected-messages')}>
  <IconButton
    icon={X}
    size="lg"
    ariaLabel={t('selection-bar-cancel-selection')}
    tooltip={t('common-cancel')}
    onclick={() => timelineStore.endSelect()}
  />
  <h2 class="count" aria-live="polite">{count} {t('selection-bar-selected')}</h2>
  <IconButton
    icon={Copy}
    size="lg"
    ariaLabel={t('selection-bar-copy-selected-messages')}
    tooltip={t('common-copy')}
    disabled={!copyable}
    onclick={copy}
  />
  <IconButton
    icon={Forward}
    size="lg"
    ariaLabel={t('selection-bar-forward-selected-messages')}
    tooltip={t('selection-bar-forward')}
    onclick={forward}
  />
  <IconButton
    icon={Trash2}
    size="lg"
    variant="danger"
    ariaLabel={t('selection-bar-delete-selected-messages')}
    tooltip={t('common-delete')}
    disabled={!canDelete}
    onclick={remove}
  />
</header>

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    min-height: var(--alloy-layout-header-height);
    padding: 0 var(--alloy-spacing-scale-3);
    border-bottom: 1px solid var(--alloy-color-border-hairline);
    background: transparent;
  }
  .count {
    flex: 1;
    margin: 0;
    font-size: var(--alloy-typography-size-base);
    font-weight: var(--alloy-typography-weight-semibold);
  }
</style>
