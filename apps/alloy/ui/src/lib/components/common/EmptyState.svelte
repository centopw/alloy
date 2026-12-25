<script lang="ts">
  import type { Component, Snippet } from 'svelte';
  import type { HTMLAttributes } from 'svelte/elements';
  import { Icon } from '$lib/icons';

  type IconComponent = Component<{ size?: number; strokeWidth?: number; class?: string }>;

  interface Props extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
    title?: string;
    description?: string;
    icon?: IconComponent;
    compact?: boolean;
    role?: 'status' | 'note';
    actions?: Snippet;
    children?: Snippet;
    class?: string;
  }

  let {
    title,
    description,
    icon,
    compact = false,
    role,
    actions,
    children,
    class: className = '',
    ...restProps
  }: Props = $props();
</script>

<div
  class={['alloy-empty-state', compact && 'compact', className].filter(Boolean).join(' ')}
  {role}
  {...restProps}
>
  {#if icon}
    <span class="alloy-empty-state-icon" aria-hidden="true">
      <Icon {icon} size={24} />
    </span>
  {/if}
  {#if title}
    <p class="alloy-empty-state-title">{title}</p>
  {/if}
  {#if description}
    <p class="alloy-empty-state-description">{description}</p>
  {/if}
  {#if children}
    <div class="alloy-empty-state-body">
      {@render children()}
    </div>
  {/if}
  {#if actions}
    <div class="alloy-empty-state-actions">
      {@render actions()}
    </div>
  {/if}
</div>

<style>
  .alloy-empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--alloy-spacing-scale-3);
    padding: var(--alloy-spacing-scale-6) var(--alloy-spacing-scale-4);
    color: var(--alloy-color-text-secondary);
    text-align: center;
  }

  .alloy-empty-state.compact {
    gap: var(--alloy-spacing-scale-2);
    padding: var(--alloy-spacing-scale-4) var(--alloy-spacing-scale-3);
  }

  .alloy-empty-state-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 44px;
    height: 44px;
    border-radius: var(--alloy-radii-md);
    background-color: var(--alloy-field-surface);
    color: var(--alloy-color-text-secondary);
  }

  .alloy-empty-state-title {
    margin: 0;
    color: var(--alloy-color-text-primary);
    font-size: var(--alloy-typography-size-base);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: var(--alloy-typography-line-height-normal);
  }

  .alloy-empty-state-description,
  .alloy-empty-state-body {
    margin: 0;
    max-width: 42ch;
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-normal);
  }

  .alloy-empty-state-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: var(--alloy-spacing-scale-2);
    margin-top: var(--alloy-spacing-scale-1);
  }
</style>
