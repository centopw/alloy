<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    description?: string;
    children: Snippet;
  }

  let { title, description, children }: Props = $props();
</script>

<section class="group">
  <header class="header">
    <h3 class="title">{title}</h3>
    {#if description}
      <p class="description">{description}</p>
    {/if}
  </header>
  <div class="body">
    {@render children()}
  </div>
</section>

<style>
  .group {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-4);
    padding: var(--alloy-spacing-scale-5) var(--alloy-spacing-scale-6);
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-card-surface);
    min-width: 0;
  }

  .header {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
  }

  .title {
    margin: 0;
    font-size: var(--alloy-typography-size-xl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.02em;
    line-height: var(--alloy-typography-line-height-tight);
    color: var(--alloy-color-text-primary);
  }

  .description {
    margin: 0;
    font-size: var(--alloy-font-size-row);
    color: var(--alloy-color-text-secondary);
  }

  .body {
    display: flex;
    flex-direction: column;
  }

  @media (max-width: 899px) {
    .group {
      padding: var(--alloy-spacing-scale-4);
      gap: var(--alloy-spacing-scale-3);
    }
  }
</style>
