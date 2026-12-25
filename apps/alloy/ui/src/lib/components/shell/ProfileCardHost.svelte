<script lang="ts">
  import { profileCard } from '$lib/stores/profileCard.svelte';
  import { roomsStore } from '$lib/stores/rooms.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { portal } from '$lib/platform/portal';
  import BottomSheet from '../common/BottomSheet.svelte';
  import UserProfileCard from './UserProfileCard.svelte';
  import { insertMention } from '../composer/Composer.svelte';

  import { t } from '$lib/i18n';
  const CARD_WIDTH = 320;
  const MARGIN = 8;

  let cardEl = $state<HTMLElement | null>(null);
  let cardHeight = $state(0);
  let viewportWidth = $state(typeof window === 'undefined' ? 1280 : window.innerWidth);
  let viewportHeight = $state(typeof window === 'undefined' ? 800 : window.innerHeight);
  let returnFocus: HTMLElement | null = null;

  $effect(() => {
    const update = () => {
      viewportWidth = window.innerWidth;
      viewportHeight = window.innerHeight;
    };
    update();
    window.addEventListener('resize', update);
    return () => {
      window.removeEventListener('resize', update);
    };
  });

  const position = $derived.by(() => {
    const at = profileCard.at;
    if (!at) return { left: MARGIN, top: MARGIN };
    const maxLeft = Math.max(MARGIN, viewportWidth - CARD_WIDTH - MARGIN);
    const maxTop = Math.max(MARGIN, viewportHeight - cardHeight - MARGIN);
    return {
      left: Math.min(Math.max(MARGIN, at.x), maxLeft),
      top: Math.min(Math.max(MARGIN, at.y), maxTop),
    };
  });

  // Track the card's rendered height so the desktop popover can stay inside the viewport.
  $effect(() => {
    const el = cardEl;
    if (!el || viewport.isPhone) return;
    cardHeight = el.offsetHeight;
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      cardHeight = el.offsetHeight;
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  // Desktop focus management: move focus into the popover on open, restore it on close.
  // Mobile delegates focus management, focus trap, Escape, and pushBack to BottomSheet.
  $effect(() => {
    if (!profileCard.isOpen || viewport.isPhone) return;
    returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    queueMicrotask(() => cardEl?.focus());
    return () => {
      const target = returnFocus;
      returnFocus = null;
      target?.focus?.();
    };
  });

  // Desktop: Escape and outside pointerdown close the floating popover.
  $effect(() => {
    if (!profileCard.isOpen || viewport.isPhone) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        profileCard.close();
      }
    };
    const onPointer = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (cardEl && target && cardEl.contains(target)) return;
      profileCard.close();
    };
    window.addEventListener('keydown', onKey);
    document.addEventListener('pointerdown', onPointer, true);
    return () => {
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('pointerdown', onPointer, true);
    };
  });

  function onMessage(roomId: string) {
    roomsStore.select(roomId);
    profileCard.close();
  }

  /**
   * Writes `@Name ` into the open composer and closes the card. A mention with nowhere to go
   * leaves the card open, since the press did nothing.
   */
  function onMention(userId: string) {
    if (!insertMention(userId)) return;
    profileCard.close();
  }
</script>

{#if profileCard.isOpen && profileCard.userId}
  {#if viewport.isPhone}
    <BottomSheet
      open={true}
      onclose={() => profileCard.close()}
      ariaLabel={t('profile-card-host-user-profile')}
      zIndex="var(--alloy-z-popover, 100)"
    >
      <div class="sheet-content">
        <UserProfileCard
          userId={profileCard.userId}
          roomId={profileCard.roomId}
          onclose={() => profileCard.close()}
          onmessage={onMessage}
          onmention={onMention}
        />
      </div>
    </BottomSheet>
  {:else}
    <div
      bind:this={cardEl}
      class="host"
      use:portal
      style={`left: ${position.left}px; top: ${position.top}px; width: ${CARD_WIDTH}px;`}
      role="dialog"
      aria-modal="false"
      aria-label={t('profile-card-host-user-profile')}
      tabindex="-1"
    >
      <UserProfileCard
        userId={profileCard.userId}
        roomId={profileCard.roomId}
        onclose={() => profileCard.close()}
        onmessage={onMessage}
        onmention={onMention}
      />
    </div>
  {/if}
{/if}

<style>
  /* Desktop floating layer (DESIGN.md Tier 3): opaque card surface, a hairline rim and the only drop
     shadow, so the card cannot dissolve into the white conversation card behind it. The phone draws
     the same card inside BottomSheet, which already carries that rim and shadow. */
  .host {
    position: fixed;
    z-index: var(--alloy-z-popover, 100);
    box-sizing: border-box;
    max-height: calc(100vh - 2 * var(--alloy-spacing-scale-2));
    overflow: auto;
    background: var(--alloy-card-surface);
    color: var(--alloy-color-text-primary);
    border: 1px solid var(--alloy-color-border-floating, var(--alloy-color-border-subtle));
    border-radius: var(--alloy-card-radius);
    box-shadow: var(--alloy-elevation-lg);
  }

  .host:focus {
    outline: none;
  }

  .sheet-content {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    padding-bottom: var(--alloy-spacing-scale-4);
  }
</style>
