<script lang="ts">
  /**
   * Alloy switch. Behaviour (role, aria-checked, Space/Enter, focus) comes from Bits UI via the
   * vendored shadcn-svelte Switch; this wrapper keeps the props API every call site already uses.
   * ADR 0005's 44px touch target is restored in mobile.css, keyed on `[data-slot='switch']`, so the
   * visible track keeps the primitive's size. See decision 0012.
   */
  import { Switch as SwitchPrimitive } from '$lib/components/ui/switch/index.js';
  import { cn } from '$lib/utils.js';

  interface Props {
    checked?: boolean;
    label: string;
    disabled?: boolean;
    onchange?: (checked: boolean) => void;
    class?: string;
  }

  let {
    checked = $bindable(false),
    label,
    disabled = false,
    onchange,
    class: className = ''
  }: Props = $props();
</script>

<SwitchPrimitive
  bind:checked
  {disabled}
  aria-label={label}
  onCheckedChange={(next: boolean) => onchange?.(next)}
  class={cn('alloy-toggle p-0', className)}
/>

<style>
  :global(button.alloy-toggle[data-slot='switch']) {
    box-sizing: border-box;
    width: 44px;
    height: 26px;
    padding: 3px;
    border: 0;
    border-radius: var(--alloy-radii-full);
    background-color: var(--alloy-switch-track);
    box-shadow: none;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  :global(button.alloy-toggle[data-slot='switch'][data-state='checked']) {
    background-color: var(--alloy-switch-track-on);
  }

  :global(button.alloy-toggle[data-slot='switch']:focus-visible) {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
    box-shadow: none;
  }

  :global(button.alloy-toggle[data-slot='switch'] [data-slot='switch-thumb']) {
    width: 20px;
    height: 20px;
    border-radius: var(--alloy-radii-full);
    background-color: var(--alloy-switch-thumb);
    transform: none;
    translate: 0 0;
    transition: translate var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  :global(button.alloy-toggle[data-slot='switch'][data-state='checked'] [data-slot='switch-thumb']) {
    translate: 18px 0;
  }

  :global([dir='rtl'] button.alloy-toggle[data-slot='switch'][data-state='checked'] [data-slot='switch-thumb']),
  :global(button.alloy-toggle[data-slot='switch'][dir='rtl'][data-state='checked'] [data-slot='switch-thumb']) {
    translate: -18px 0;
  }

  @media (forced-colors: active) {
    :global(button.alloy-toggle[data-slot='switch']) {
      border: 1px solid ButtonText;
    }
  }
</style>
