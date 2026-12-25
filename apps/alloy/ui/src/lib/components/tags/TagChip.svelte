<script lang="ts">
  import type { TagColour } from '$lib/generated/index.js';
  import { TAG_COLOUR_VARS } from '$lib/stores/tags.js';

  interface Props {
    label: string;
    /** Omitted for chips without a tag (the "All" chip). */
    colour?: TagColour;
    count?: number;
    pressed: boolean;
    /** Hover text for a chip whose label alone is ambiguous (the grouping toggle). */
    title?: string;
    onclick: () => void;
  }
  let { label, colour, count, pressed, title, onclick }: Props = $props();
</script>

<button type="button" class="chip" class:pressed aria-pressed={pressed} {title} {onclick}>
  {#if colour}<span class="dot" style:background-color={TAG_COLOUR_VARS[colour]}></span>{/if}
  <span class="label">{label}</span>
  {#if count !== undefined}<span class="count">{count}</span>{/if}
</button>

<style>
  /* One chip style with the sidebar's network toggles: a filled field pill, no border, so the row
     of networks, tags and Group reads as one set. */
  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex: 0 0 auto;
    height: 32px;
    padding: 0 var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-primary);
    font: inherit;
    font-size: var(--alloy-font-size-meta);
    white-space: nowrap;
    cursor: pointer;
  }
  .chip:hover {
    background: var(--alloy-color-surface-hover);
  }
  .chip.pressed {
    background: var(--alloy-badge-soft);
    color: var(--alloy-badge-soft-text);
  }
  .chip:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: var(--alloy-radii-full);
    flex: 0 0 auto;
  }
  .count {
    opacity: 0.8;
  }
  /* Phones keep a 44px touch target in the merged filter strip. */
  @media (max-width: 899px) {
    .chip {
      height: 44px;
    }
  }
</style>
