<script lang="ts">
  import type { Component } from 'svelte';
  import { Icon } from '$lib/icons';

  export type IconButtonSize = 'sm' | 'md' | 'lg';
  export type IconButtonShape = 'rounded' | 'circle';
  export type IconButtonVariant = 'ghost' | 'surface' | 'danger';

  interface Props {
    icon: Component<{ size?: number; strokeWidth?: number; class?: string }>;
    ariaLabel: string;
    size?: IconButtonSize;
    shape?: IconButtonShape;
    variant?: IconButtonVariant;
    iconSize?: 16 | 20 | 24;
    tooltip?: string;
    title?: string;
    shortcut?: string;
    disabled?: boolean;
    type?: 'button' | 'submit' | 'reset';
    el?: HTMLButtonElement | null;
    onclick?: (event: MouseEvent) => void;
    class?: string;
  }

  let {
    icon,
    ariaLabel,
    size = 'md',
    shape = 'rounded',
    variant = 'ghost',
    iconSize,
    tooltip,
    title,
    shortcut,
    disabled = false,
    type = 'button',
    el = $bindable(null),
    onclick,
    class: className = '',
  }: Props = $props();

  const defaultIconSizes: Record<IconButtonSize, 16 | 20 | 24> = {
    sm: 16,
    md: 20,
    lg: 20,
  };

  const resolvedIconSize = $derived(iconSize ?? defaultIconSizes[size]);
</script>

<button
  bind:this={el}
  {type}
  {disabled}
  aria-label={ariaLabel}
  {title}
  data-tooltip={tooltip}
  data-shortcut={shortcut}
  {onclick}
  class="alloy-icon-button size-{size} shape-{shape} variant-{variant} {className}"
>
  <Icon {icon} size={resolvedIconSize} />
</button>

<style>
  .alloy-icon-button {
    box-sizing: border-box;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    touch-action: manipulation;
    transition:
      background-color var(--alloy-motion-duration-fast, 150ms) var(--alloy-motion-easing-ease, ease),
      color var(--alloy-motion-duration-fast, 150ms) var(--alloy-motion-easing-ease, ease),
      transform var(--alloy-motion-duration-instant, 75ms) var(--alloy-motion-easing-ease, ease);
  }

  .size-sm {
    width: 28px;
    height: 28px;
  }

  .size-md {
    width: 32px;
    height: 32px;
  }

  .size-lg {
    width: 40px;
    height: 40px;
  }

  .shape-rounded {
    border-radius: var(--alloy-radii-md);
  }

  .shape-circle {
    border-radius: var(--alloy-radii-full);
  }

  .variant-surface {
    border: 1px solid var(--alloy-glass-rim);
    background: var(--alloy-glass-fill-strong);
    color: var(--alloy-color-text-primary);
  }

  .variant-danger:not(:disabled) {
    color: var(--alloy-color-status-error);
  }

  .alloy-icon-button:disabled {
    opacity: 0.4;
    cursor: default;
  }

  @media (hover: hover) {
    .variant-ghost:not(:disabled):hover {
      background: var(--alloy-glass-control, var(--alloy-color-surface-hover));
      color: var(--alloy-color-text-primary);
    }

    .variant-surface:not(:disabled):hover {
      background: var(--alloy-glass-control-hover, var(--alloy-color-surface-hover));
    }

    .variant-danger:not(:disabled):hover {
      background: var(--alloy-glass-control, var(--alloy-color-surface-hover));
      color: var(--alloy-color-status-error);
    }
  }

  .alloy-icon-button:active:not(:disabled) {
    background: var(--alloy-glass-control-hover, var(--alloy-color-surface-active));
    color: var(--alloy-color-text-primary);
    transform: scale(0.95);
  }

  .variant-danger:active:not(:disabled) {
    color: var(--alloy-color-status-error);
  }

  .alloy-icon-button:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }

  @media (max-width: 899px), (pointer: coarse) {
    .alloy-icon-button {
      width: var(--alloy-touch-target, 44px);
      height: var(--alloy-touch-target, 44px);
    }
  }
</style>
