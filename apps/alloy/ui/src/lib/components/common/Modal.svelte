<script lang="ts">
  import type { Snippet } from 'svelte';
  import { tick } from 'svelte';
  import Icon from '$lib/icons/Icon.svelte';
  import { X } from '$lib/icons';
  import { pushBack } from '$lib/platform/backstack';
  import { handleModalTabKey } from '$lib/platform/focusTrap';
  import { portal } from '$lib/platform/portal';
  import { viewport } from '$lib/stores/viewport.svelte';
  import BottomSheet from './BottomSheet.svelte';

  import { t } from '$lib/i18n';
  interface Props {
    open: boolean;
    title: string;
    onclose: () => void;
    children: Snippet;
    width?: string;
    /** Extra controls before the title, for dialogs whose own close button sits at the left. */
    headerStart?: Snippet;
    /** Extra controls at the far right of the header, next to the close button. */
    headerEnd?: Snippet;
    /** False when the dialog supplies its own close control, so the header shows exactly one. */
    closable?: boolean;
  }
  let {
    open,
    title,
    onclose,
    children,
    width = '520px',
    headerStart,
    headerEnd,
    closable = true
  }: Props = $props();

  let dialog: HTMLDivElement | undefined = $state();

  // Desktop: Android Back / focus management (mobile delegates these to BottomSheet).
  $effect(() => {
    if (!open || viewport.isPhone) return;
    return pushBack(() => onclose());
  });

  $effect(() => {
    if (!open || viewport.isPhone) return;
    const opener = document.activeElement as HTMLElement | null;
    // A dialog that already put the keyboard somewhere inside itself keeps that focus; the generic
    // landing spot is only for dialogs that do not choose one.
    void tick().then(() => {
      if (dialog && !dialog.contains(document.activeElement)) dialog.focus();
    });
    return () => {
      opener?.focus?.();
    };
  });

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.stopPropagation();
      onclose();
    } else if (handleModalTabKey(e, dialog, document.activeElement)) {
      e.preventDefault();
    }
  }
</script>

{#snippet modalBody()}
  <header>
    {#if headerStart}
      <div class="header-side">{@render headerStart()}</div>
    {/if}
    <h2>{title}</h2>
    {#if headerEnd || closable}
      <div class="header-side">
        {#if headerEnd}{@render headerEnd()}{/if}
        {#if closable}
          <button type="button" aria-label={t('common-close')} onclick={onclose}><Icon icon={X} size={20} /></button>
        {/if}
      </div>
    {/if}
  </header>
  <div class="content scroll-y">{@render children()}</div>
{/snippet}

{#if open}
  {#if viewport.isPhone}
    <BottomSheet {open} {onclose} ariaLabel={title} zIndex={65}>
      {@render modalBody()}
    </BottomSheet>
  {:else}
    <!-- A dialog can be opened from inside a pane that scrolls and clips (the room list, the
         conversation, the composer): those flat, opaque panes use `overflow: hidden` and layout
         containment, which can clip or trap overlays inside a pane's stacking context. Portalling
         the overlay to the body keeps every dialog centred on the window and unclipped, wherever
         its trigger lives. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="backdrop" use:portal onclick={onclose}>
      <div
        class="dialog"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabindex="-1"
        style="--alloy-modal-width: min({width}, 94vw);"
        bind:this={dialog}
        onclick={(e) => e.stopPropagation()}
        onkeydown={onKey}
      >
        {@render modalBody()}
      </div>
    </div>
  {/if}
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: var(--alloy-color-scrim);
    display: grid;
    place-items: center;
    /* Above Settings (60) so a dialog opened from it is visible at once; below the media viewer (70). */
    z-index: 65;
    animation: alloy-fade-in var(--alloy-motion-duration-normal) ease-out backwards;
  }
  .dialog {
    width: var(--alloy-modal-width);
    max-height: min(
      88dvh,
      calc(100dvh - var(--alloy-spacing-scale-8) - var(--alloy-safe-area-top) - var(--alloy-safe-area-bottom))
    );
    display: flex;
    flex-direction: column;
    background: var(--alloy-glass-fill-strong);
    color: var(--alloy-color-text-primary);
    border: 1px solid var(--alloy-glass-rim);
    border-radius: var(--alloy-glass-radius-shell);
    box-shadow: var(--alloy-glass-shadow), var(--alloy-glass-highlight);
    outline: 0;
    animation: alloy-dialog-in var(--alloy-motion-duration-normal) var(--alloy-motion-easing-enter, cubic-bezier(0.16, 1, 0.3, 1)) backwards;
  }
  header {
    display: flex;
    flex: none;
    justify-content: space-between;
    align-items: center;
    height: var(--alloy-layout-header-height);
    padding: 0 var(--alloy-layout-gutter);
    border-bottom: 1px solid var(--alloy-glass-rim);
  }
  h2 {
    margin: 0;
    font-size: var(--alloy-typography-size-lg);
  }
  header button {
    border: 0;
    background: transparent;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    border-radius: var(--alloy-radii-full);
    width: 32px;
    height: 32px;
    display: grid;
    place-items: center;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      transform var(--alloy-motion-duration-instant) var(--alloy-motion-easing-ease);
  }
  @media (hover: hover) {
    header button:hover {
      background: var(--alloy-glass-control);
    }
  }
  header button:active {
    background: var(--alloy-glass-control-hover);
    color: var(--alloy-color-text-primary);
    transform: scale(0.95);
  }
  header button:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  /* Controls a dialog adds to its own header; they inherit the round button styling above. */
  .header-side {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
  }
  .content {
    flex: 1 1 auto;
    min-height: 0;
    padding: var(--alloy-layout-gutter);
    overflow-y: auto;
    overscroll-behavior: contain;
    -webkit-overflow-scrolling: touch;
    touch-action: pan-y;
  }

  @media (max-width: 899px), (pointer: coarse) {
    header button {
      width: var(--alloy-touch-target);
      height: var(--alloy-touch-target);
    }
  }

  @keyframes alloy-fade-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  @keyframes alloy-dialog-in {
    from {
      opacity: 0;
      transform: scale(0.96) translateY(6px);
    }
    to {
      opacity: 1;
      transform: none;
    }
  }
</style>
