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
    pressed?: boolean;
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
    pressed,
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
  aria-pressed={pressed}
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
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      transform var(--alloy-motion-duration-instant) var(--alloy-motion-easing-fluent);
  }

  .size-sm {
    width: var(--alloy-layout-control-height-sm);
    height: var(--alloy-layout-control-height-sm);
  }

  .size-md {
    width: var(--alloy-layout-control-height);
    height: var(--alloy-layout-control-height);
  }

  .size-lg {
    width: 40px;
    height: 40px;
  }

  /* Copper Fluent soft square (12px radius via --alloy-radii-md). */
  .shape-rounded {
    border-radius: var(--alloy-radii-md);
  }

  .shape-circle {
    border-radius: var(--alloy-radii-full);
  }

  .variant-surface {
    background: var(--alloy-field-surface);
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
      background: var(--alloy-field-surface);
      color: var(--alloy-color-text-primary);
    }

    .variant-surface:not(:disabled):hover {
      background: var(--alloy-color-surface-hover);
    }

    .variant-danger:not(:disabled):hover {
      background: var(--alloy-field-surface);
      color: var(--alloy-color-status-error);
    }
  }

  .alloy-icon-button:not(:disabled):where(:active, [aria-pressed='true']) {
    background: var(--alloy-nav-active-surface);
    color: var(--alloy-color-text-primary);
  }

  .alloy-icon-button:active:not(:disabled) {
    transform: scale(0.95);
  }

  .variant-danger:not(:disabled):where(:active, [aria-pressed='true']) {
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
