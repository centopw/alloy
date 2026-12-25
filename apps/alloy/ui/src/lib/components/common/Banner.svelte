<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLAttributes } from 'svelte/elements';
  import { Icon, X } from '$lib/icons';
  import { t } from '$lib/i18n';

  export type BannerTone = 'info' | 'warning' | 'error' | 'success';

  interface Props extends Omit<HTMLAttributes<HTMLDivElement>, 'role' | 'title'> {
    tone?: BannerTone;
    title?: string;
    role?: 'alert' | 'status' | 'note';
    dismissible?: boolean;
    dismissLabel?: string;
    ondismiss?: () => void;
    actions?: Snippet;
    children?: Snippet;
    class?: string;
  }

  let {
    tone = 'info',
    title,
    role,
    dismissible = false,
    dismissLabel,
    ondismiss,
    actions,
    children,
    class: className = '',
    ...restProps
  }: Props = $props();

  const resolvedRole = $derived(role ?? (tone === 'error' ? 'alert' : 'status'));
  const resolvedDismissLabel = $derived(dismissLabel ?? t('common-close'));
</script>

<div
  class={['alloy-banner', `tone-${tone}`, className].filter(Boolean).join(' ')}
  data-tone={tone}
  role={resolvedRole}
  {...restProps}
>
  <span class="alloy-banner-indicator" aria-hidden="true"></span>
  <div class="alloy-banner-body">
    {#if title}
      <p class="alloy-banner-title">{title}</p>
    {/if}
    {#if children}
      <div class="alloy-banner-content">
        {@render children()}
      </div>
    {/if}
  </div>
  {#if actions}
    <div class="alloy-banner-actions">
      {@render actions()}
    </div>
  {/if}
  {#if dismissible}
    <button
      type="button"
      class="alloy-banner-dismiss"
      aria-label={resolvedDismissLabel}
      onclick={() => ondismiss?.()}
    >
      <Icon icon={X} size={16} />
    </button>
  {/if}
</div>

<style>
  .alloy-banner {
    --banner-accent: var(--alloy-color-status-info);
    display: flex;
    align-items: flex-start;
    gap: var(--alloy-spacing-scale-3);
    padding: var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-4);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background-color: color-mix(in srgb, var(--banner-accent) 12%, var(--alloy-field-surface));
    color: var(--alloy-color-text-primary);
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-normal);
  }

  .alloy-banner.tone-info {
    --banner-accent: var(--alloy-color-status-info);
  }

  .alloy-banner.tone-warning {
    --banner-accent: var(--alloy-color-status-warning);
  }

  .alloy-banner.tone-error {
    --banner-accent: var(--alloy-color-status-error);
  }

  .alloy-banner.tone-success {
    --banner-accent: var(--alloy-color-status-success);
  }

  .alloy-banner-indicator {
    flex: none;
    align-self: stretch;
    width: 3px;
    border-radius: var(--alloy-radii-full);
    background-color: var(--banner-accent);
  }

  .alloy-banner-body {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .alloy-banner-title {
    margin: 0;
    color: var(--alloy-color-text-primary);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  .alloy-banner-content {
    color: var(--alloy-color-text-primary);
    overflow-wrap: anywhere;
  }

  .alloy-banner-actions {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
  }

  .alloy-banner-dismiss {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--alloy-layout-control-height-sm);
    height: var(--alloy-layout-control-height-sm);
    margin: -2px calc(-1 * var(--alloy-spacing-scale-1)) -2px 0;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    .alloy-banner-dismiss:hover {
      background-color: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }

  .alloy-banner-dismiss:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }

  @media (max-width: 899px) {
    .alloy-banner-dismiss {
      min-width: 44px;
      min-height: 44px;
    }
  }
</style>
