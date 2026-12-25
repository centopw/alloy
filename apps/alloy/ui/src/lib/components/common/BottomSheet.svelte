<script lang="ts">
  import type { Snippet } from 'svelte';
  import { tick } from 'svelte';
  import { pushBack } from '$lib/platform/backstack';
  import { handleModalTabKey } from '$lib/platform/focusTrap';
  import { portal } from '$lib/platform/portal';

  /** Downward drag distance (px) that dismisses the sheet. */
  const DISMISS_PX = 80;
  /** Minimum downward drag (px) paired with a fast flick to dismiss. */
  const FLICK_MIN_PX = 24;
  /** Downward pointer velocity (px/ms) that triggers a flick dismiss. */
  const DISMISS_VELOCITY = 0.5;
  /** Upward drag distance (px) that expands an expandable sheet to full height. */
  const EXPAND_PX = 40;
  /** Upward pointer velocity (px/ms) that triggers a flick expand. */
  const EXPAND_VELOCITY = -0.5;

  interface Props {
    open: boolean;
    onclose: () => void;
    children: Snippet;
    ariaLabel?: string;
    ariaLabelledBy?: string;
    /** Layering z-index for the portalled backdrop. */
    zIndex?: number | string;
    /** Optional fixed initial height (e.g. '65dvh') before expansion. */
    height?: string;
    /** Allow dragging upward on the grab bar to snap to full height. */
    expandable?: boolean;
    /** Controlled expanded (full-height) state. */
    expanded?: boolean;
    /** Called when a drag gesture toggles the expanded state. */
    onexpandchange?: (expanded: boolean) => void;
    /** Optional custom backdrop click handler; defaults to calling `onclose`. */
    onbackdropclick?: () => void;
    /** Whether BottomSheet handles Escape itself (set false when the host coordinates Escape). */
    handleEscape?: boolean;
    /** Bindable reference to the sheet dialog element. */
    sheetEl?: HTMLDivElement | undefined;
    class?: string;
  }

  let {
    open,
    onclose,
    children,
    ariaLabel,
    ariaLabelledBy,
    zIndex = 'var(--alloy-z-modal-nested)',
    height,
    expandable = false,
    expanded = $bindable(false),
    onexpandchange,
    onbackdropclick,
    handleEscape = true,
    sheetEl = $bindable<HTMLDivElement | undefined>(undefined),
    class: className = '',
  }: Props = $props();

  let dragY = $state(0);
  let dragging = $state(false);
  let dragStartY: number | null = null;
  let lastY = 0;
  let lastTime = 0;
  let velocityY = 0;
  let rawDeltaY = 0;

  // Android Back closes the sheet.
  $effect(() => {
    if (!open) return;
    return pushBack(() => onclose());
  });

  // Reset transient drag state whenever the sheet closes.
  $effect(() => {
    if (!open) {
      dragging = false;
      dragStartY = null;
      dragY = 0;
      rawDeltaY = 0;
      velocityY = 0;
    }
  });

  // Focus management: move focus into the sheet on open (without stealing focus from a child that
  // already claimed it) and restore focus to the opener on close.
  $effect(() => {
    if (!open) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    void tick().then(() => {
      if (sheetEl && !sheetEl.contains(document.activeElement)) {
        sheetEl.focus();
      }
    });
    return () => {
      if (opener?.isConnected) opener.focus();
    };
  });

  // Escape dismisses (bubble phase so capture-phase popovers/menus above the sheet handle Escape first).
  $effect(() => {
    if (!open || !handleEscape) return;
    const onWindowKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        onclose();
      }
    };
    window.addEventListener('keydown', onWindowKey);
    return () => window.removeEventListener('keydown', onWindowKey);
  });

  function eventTime(e: PointerEvent): number {
    return e.timeStamp > 0 ? e.timeStamp : performance.now();
  }

  function onGrabDown(e: PointerEvent) {
    dragging = true;
    dragStartY = e.clientY;
    lastY = e.clientY;
    lastTime = eventTime(e);
    velocityY = 0;
    rawDeltaY = 0;
    dragY = 0;
    (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
  }

  function onGrabMove(e: PointerEvent) {
    if (dragStartY === null) return;
    const now = eventTime(e);
    const dt = now - lastTime;
    if (dt > 0) {
      velocityY = (e.clientY - lastY) / dt;
      lastY = e.clientY;
      lastTime = now;
    }
    rawDeltaY = e.clientY - dragStartY;
    dragY = Math.max(0, rawDeltaY);
  }

  function onGrabEnd() {
    if (dragStartY === null) return;
    dragStartY = null;
    dragging = false;

    const shouldDismiss =
      dragY >= DISMISS_PX || (dragY >= FLICK_MIN_PX && velocityY >= DISMISS_VELOCITY);
    const shouldExpand =
      expandable &&
      !expanded &&
      (rawDeltaY <= -EXPAND_PX || (rawDeltaY <= -FLICK_MIN_PX && velocityY <= EXPAND_VELOCITY));

    dragY = 0;
    rawDeltaY = 0;
    velocityY = 0;

    if (shouldDismiss) {
      onclose();
    } else if (shouldExpand) {
      expanded = true;
      onexpandchange?.(true);
    }
  }

  function onGrabCancel() {
    dragStartY = null;
    dragging = false;
    dragY = 0;
    rawDeltaY = 0;
    velocityY = 0;
  }

  function onBackdropClick(e: MouseEvent) {
    if (e.target !== e.currentTarget) return;
    if (onbackdropclick) {
      onbackdropclick();
    } else {
      onclose();
    }
  }

  function onSheetKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && handleEscape) {
      e.stopPropagation();
      onclose();
    } else if (handleModalTabKey(e, sheetEl, document.activeElement)) {
      e.preventDefault();
    }
  }
</script>

{#if open}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="backdrop"
    style:z-index={zIndex}
    use:portal
    onclick={onBackdropClick}
  >
    <div
      class="sheet {className}"
      class:dragging
      class:expanded={expandable && expanded}
      role="dialog"
      aria-modal="true"
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      tabindex="-1"
      style:height={!(expandable && expanded) && height ? height : undefined}
      style:transform={dragY > 0 ? `translateY(${dragY}px)` : undefined}
      bind:this={sheetEl}
      onclick={(e) => e.stopPropagation()}
      onkeydown={onSheetKey}
    >
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="grab"
        data-sheet-grab
        aria-hidden="true"
        onpointerdown={onGrabDown}
        onpointermove={onGrabMove}
        onpointerup={onGrabEnd}
        onpointercancel={onGrabCancel}
      >
        <span class="grab-bar"></span>
      </div>
      {@render children()}
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: end stretch;
    background: var(--alloy-color-scrim);
    animation: alloy-sheet-fade-in var(--alloy-motion-duration-normal) ease-out backwards;
  }

  .sheet {
    display: flex;
    flex-direction: column;
    box-sizing: border-box;
    width: 100%;
    max-width: 100%;
    max-height: min(
      90dvh,
      calc(100dvh - var(--alloy-safe-area-top) - var(--alloy-spacing-scale-4))
    );
    padding: 0 var(--alloy-safe-area-right) var(--alloy-safe-area-bottom) var(--alloy-safe-area-left);
    overflow: hidden;
    background: var(--alloy-glass-fill-strong);
    color: var(--alloy-color-text-primary);
    border: 1px solid var(--alloy-glass-rim);
    border-left: 0;
    border-right: 0;
    border-bottom: 0;
    border-radius: var(--alloy-card-radius) var(--alloy-card-radius) 0 0;
    box-shadow: var(--alloy-glass-shadow), var(--alloy-glass-highlight);
    outline: 0;
    overscroll-behavior: contain;
    transition:
      transform var(--alloy-motion-duration-normal) ease-out,
      height var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
    animation: alloy-sheet-up var(--alloy-motion-duration-normal) var(--alloy-motion-easing-enter, ease-out) backwards;
  }

  .sheet.dragging {
    transition: none;
  }

  .sheet.expanded {
    height: calc(100dvh - var(--alloy-safe-area-top) - var(--alloy-spacing-scale-2));
    max-height: calc(100dvh - var(--alloy-safe-area-top) - var(--alloy-spacing-scale-2));
  }

  .grab {
    display: flex;
    justify-content: center;
    align-items: center;
    flex: none;
    height: 28px;
    touch-action: none;
    cursor: grab;
  }

  .grab:active {
    cursor: grabbing;
  }

  .grab-bar {
    width: 40px;
    height: 4px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-border-prominent);
  }

  @keyframes alloy-sheet-fade-in {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  @keyframes alloy-sheet-up {
    from {
      transform: translateY(100%);
    }
    to {
      transform: translateY(0);
    }
  }
</style>
