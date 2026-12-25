<script lang="ts">
  import type { HTMLAttributes } from 'svelte/elements';

  export type BadgeVariant = 'default' | 'muted' | 'solid';

  interface Props extends HTMLAttributes<HTMLSpanElement> {
    count?: number | string;
    variant?: BadgeVariant;
    max?: number;
    class?: string;
  }

  let {
    count,
    variant = 'default',
    max = 99,
    class: className = '',
    ...restProps
  }: Props = $props();

  const displayCount = $derived.by(() => {
    if (typeof count === 'number') {
      if (count > max) return `${max}+`;
      return count.toString();
    }
    return count ?? '';
  });
</script>

{#if count !== undefined && count !== null && count !== 0 && count !== '0'}
  <span
    class={['alloy-badge', className].filter(Boolean).join(' ')}
    data-variant={variant}
    {...restProps}
  >
    {displayCount}
  </span>
{/if}

<style>
  .alloy-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 20px;
    height: 20px;
    padding: 0 6px; /* token-audit: badge inset, set by the 20px pill height */
    border-radius: var(--alloy-radii-full);
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: 1;
    font-variant-numeric: tabular-nums;
    background-color: var(--alloy-badge-soft);
    color: var(--alloy-badge-soft-text);
    user-select: none;
    box-sizing: border-box;
  }

  .alloy-badge[data-variant='muted'] {
    background-color: var(--alloy-field-surface);
    color: var(--alloy-color-text-secondary);
  }

  .alloy-badge[data-variant='solid'] {
    min-width: 18px;
    height: 16px;
    padding: 0 var(--alloy-spacing-scale-1);
    font-weight: var(--alloy-typography-weight-bold);
    background-color: var(--alloy-unread-badge, var(--alloy-color-accent-fill));
    color: var(--alloy-color-text-on-accent);
  }
</style>
