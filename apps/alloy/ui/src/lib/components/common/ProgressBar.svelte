<script lang="ts">
  /**
   * Alloy progress bar. Behaviour (role="progressbar", aria-valuemin/max/now, data-state) comes
   * from Bits UI via the vendored shadcn-svelte Progress primitive; this wrapper supplies Alloy
   * sizing, token styling, and an indeterminate sweep animation with reduced-motion support.
   * See decision 0012.
   */
  import type { Progress as ProgressPrimitive } from 'bits-ui';
  import { Progress } from '$lib/components/ui/progress/index.js';
  import { cn, type WithoutChildrenOrChild } from '$lib/utils.js';

  export type ProgressBarSize = 'xs' | 'sm' | 'md';

  interface Props extends Omit<WithoutChildrenOrChild<ProgressPrimitive.RootProps>, 'value' | 'max'> {
    /** Progress value between 0 and `max`, or `null`/`undefined` for indeterminate progress. */
    value?: number | null;
    max?: number;
    /** Track height preset: xs (2px), sm (4px), md (6px). */
    size?: ProgressBarSize;
    /** Remove border-radius when positioned flush against a container edge. */
    flush?: boolean;
    class?: string;
  }

  let {
    value = null,
    max = 100,
    size = 'sm',
    flush = false,
    class: className = '',
    ...restProps
  }: Props = $props();

  const indeterminate = $derived(value === null || value === undefined);
</script>

<div
  class={cn('alloy-progress', `size-${size}`, flush && 'flush', indeterminate && 'indeterminate', className)}
>
  <Progress
    value={indeterminate ? null : value}
    {max}
    class="alloy-progress-track"
    {...restProps}
  />
</div>

<style>
  .alloy-progress {
    position: relative;
    width: 100%;
    min-width: 0;
  }

  .alloy-progress :global([data-slot='progress']) {
    position: relative;
    width: 100%;
    overflow: hidden;
    border-radius: var(--alloy-radii-full);
    background-color: var(--alloy-color-surface-hover);
  }

  .alloy-progress.size-xs :global([data-slot='progress']) {
    height: 2px;
    background-color: var(--alloy-color-border-subtle);
  }

  .alloy-progress.size-sm :global([data-slot='progress']) {
    height: 4px;
    background-color: var(--alloy-color-border-subtle);
  }

  .alloy-progress.size-md :global([data-slot='progress']) {
    height: 6px;
  }

  .alloy-progress.flush :global([data-slot='progress']) {
    border-radius: 0;
  }

  .alloy-progress :global([data-slot='progress-indicator']) {
    height: 100%;
    width: 100%;
    border-radius: inherit;
    background-color: var(--alloy-color-accent-primary);
    transition: transform var(--alloy-motion-duration-fast) ease-out;
  }

  .alloy-progress.indeterminate :global([data-slot='progress-indicator']) {
    width: 38%;
    animation: alloy-progress-sweep 1.2s ease-in-out infinite;
  }

  @keyframes alloy-progress-sweep {
    0% {
      transform: translateX(-110%);
    }
    100% {
      transform: translateX(270%);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .alloy-progress.indeterminate :global([data-slot='progress-indicator']) {
      animation: none;
      width: 100%;
      transform: none !important;
      opacity: 0.4;
    }
  }

  :global(:root[data-reduced-motion='true']) .alloy-progress.indeterminate :global([data-slot='progress-indicator']) {
    animation: none;
    width: 100%;
    transform: none !important;
    opacity: 0.4;
  }
</style>
