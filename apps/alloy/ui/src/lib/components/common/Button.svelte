<script lang="ts">
  import type { Component, Snippet } from 'svelte';
  import { Icon } from '$lib/icons';

  export type ButtonVariant = 'primary' | 'secondary' | 'ghost' | 'danger' | 'link';

  interface Props {
    variant?: ButtonVariant;
    size?: 'sm' | 'md' | 'lg';
    disabled?: boolean;
    loading?: boolean;
    type?: 'button' | 'submit' | 'reset';
    icon?: Component<{ size?: number; strokeWidth?: number; class?: string }>;
    ariaLabel?: string;
    tooltip?: string;
    shortcut?: string;
    onclick?: (event: MouseEvent) => void;
    children?: Snippet;
    class?: string;
  }

  let {
    variant = 'primary',
    size = 'md',
    disabled = false,
    loading = false,
    type = 'button',
    icon,
    ariaLabel,
    tooltip,
    shortcut,
    onclick,
    children,
    class: className = ''
  }: Props = $props();

  const iconSizes: Record<string, 16 | 20 | 24> = {
    sm: 16,
    md: 20,
    lg: 24
  };
</script>

<button
  {type}
  disabled={disabled || loading}
  aria-busy={loading || undefined}
  aria-label={ariaLabel}
  data-tooltip={tooltip}
  data-shortcut={shortcut}
  {onclick}
  class="alloy-button variant-{variant} size-{size} {className}"
  class:icon-only={!!icon && !children}
>
  {#if icon}
    <Icon {icon} size={iconSizes[size] || 20} strokeWidth={1.75} />
  {/if}
  {#if children}
    {@render children()}
  {/if}
</button>

<style>
  .alloy-button {
    box-sizing: border-box;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px; /* token-audit: control rhythm between the 4px and 8px layout steps */
    height: var(--alloy-layout-control-height);
    padding: 0 14px; /* token-audit: control inset, sized by the button not the layout grid */
    border: 1px solid transparent;
    border-radius: var(--alloy-radii-md);
    font-family: inherit;
    font-size: var(--alloy-typography-size-base, 14px);
    font-weight: var(--alloy-typography-weight-medium, 500);
    line-height: inherit;
    white-space: nowrap;
    user-select: none;
    cursor: pointer;
    transition: background-color var(--alloy-motion-duration-fast, 150ms) ease, border-color var(--alloy-motion-duration-fast, 150ms) ease, transform var(--alloy-motion-duration-instant, 75ms) ease;
  }
  .alloy-button:disabled {
    cursor: not-allowed;
    opacity: 0.5;
  }
  .alloy-button:active:not(:disabled) {
    transform: scale(0.98);
  }
  .size-sm {
    height: var(--alloy-layout-control-height-sm);
    padding: 0 10px; /* token-audit: control inset, sized by the button not the layout grid */
    font-size: var(--alloy-typography-size-sm, 12px);
  }
  .size-lg {
    padding: 0 18px; /* token-audit: control inset, sized by the button not the layout grid */
    font-size: var(--alloy-typography-size-lg, 16px);
  }
  /* Icon-only buttons are square at their height. */
  .alloy-button.icon-only {
    width: var(--alloy-layout-control-height);
    padding: 0;
  }
  .alloy-button.icon-only.size-sm {
    width: var(--alloy-layout-control-height-sm);
  }
  .variant-primary {
    background-color: var(--alloy-color-accent-fill);
    color: var(--alloy-color-text-on-accent);
    border-color: transparent;
  }
  .variant-secondary {
    background-color: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-primary);
    border-color: var(--alloy-color-border-prominent);
  }
  .variant-ghost {
    background-color: transparent;
    color: var(--alloy-color-text-primary);
    border-color: transparent;
  }
  .variant-danger {
    /* The dedicated fill keeps the white label at 4.5:1; status.error itself is tuned for
       error TEXT on every surface (A11Y-09), while text.on_accent is Ink for Copper (ADR 0023). */
    background-color: var(--alloy-danger-fill, var(--alloy-color-status-error));
    color: var(--alloy-danger-text);
    border-color: transparent;
  }
  .variant-link {
    display: inline;
    height: auto;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-sm);
    background-color: transparent;
    color: var(--alloy-color-text-link);
    font-size: inherit;
    font-weight: inherit;
    line-height: inherit;
    white-space: normal;
    text-align: start;
    text-decoration: none;
    touch-action: manipulation;
  }
  .variant-link:active:not(:disabled) {
    transform: none;
    text-decoration: underline;
    opacity: 0.75;
  }
  @media (hover: hover) {
    .variant-primary:not(:disabled):hover {
      background-color: var(--alloy-color-accent-hover);
    }
    .variant-secondary:not(:disabled):hover {
      background-color: var(--alloy-color-surface-hover);
    }
    .variant-ghost:not(:disabled):hover {
      background-color: var(--alloy-color-surface-hover);
    }
    .variant-danger:not(:disabled):hover {
      filter: brightness(0.9);
    }
    .variant-link:not(:disabled):hover {
      text-decoration: underline;
      text-underline-offset: 2px;
    }
  }
  /* Touch: every button is a full-size target, whatever its desktop size. */
  @media (max-width: 899px) {
    .alloy-button {
      min-height: 44px;
      min-width: 44px;
    }
  }
  @media (max-width: 899px), (pointer: coarse) {
    .alloy-button.variant-link {
      display: inline-flex;
      align-items: center;
      min-height: var(--alloy-touch-target, 44px);
      min-width: 0;
    }
  }
  .alloy-button:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
</style>
