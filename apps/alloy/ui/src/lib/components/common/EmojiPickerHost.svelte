<script lang="ts">
  import EmojiPicker from './EmojiPicker.svelte';
  import BottomSheet from './BottomSheet.svelte';
  import { portal } from '$lib/platform/portal';
  import { placeAnchor } from '$lib/platform/contextmenu';
  import { contextMenu } from '$lib/stores/contextmenu.svelte';
  import { emojiPicker } from '$lib/stores/emojiPicker.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { handleModalTabKey } from '$lib/platform/focusTrap';

  import { t } from '$lib/i18n';
  const POPOVER = { width: 360, height: 420 };

  /**
   * Set on every pointerdown (capture phase, registered before ContextMenu's), so the backdrop click
   * that follows can tell that the same press already dismissed an open skin-tone menu.
   */
  let menuWasOpenAtPress = false;

  let searchFocused = $state(false);
  let searching = $state(false);
  let userExpanded = $state(false);

  let returnFocus: HTMLElement | null = null;
  let popoverEl: HTMLElement | null = $state(null);

  /** Keep Tab inside the open desktop popover dialog (A11Y-16); mobile delegates to BottomSheet. */
  function onPopoverKey(e: KeyboardEvent) {
    const root = (e.currentTarget as HTMLElement | null) ?? popoverEl;
    if (handleModalTabKey(e, root, document.activeElement)) e.preventDefault();
  }

  const popoverPos = $derived.by(() => {
    const anchor = emojiPicker.anchor;
    if (!anchor || viewport.isPhone) return null;
    return placeAnchor(anchor, POPOVER, {
      width: window.innerWidth,
      height: window.innerHeight
    });
  });

  const isExpanded = $derived(viewport.isPhone && (searchFocused || searching || userExpanded));

  $effect(() => {
    const onPress = () => {
      menuWasOpenAtPress = contextMenu.isOpen;
    };
    window.addEventListener('pointerdown', onPress, true);
    return () => window.removeEventListener('pointerdown', onPress, true);
  });

  $effect(() => {
    if (!emojiPicker.isOpen || viewport.isPhone) return;
    const prior = document.activeElement;
    returnFocus = prior instanceof HTMLElement ? prior : null;
    return () => {
      if (returnFocus?.isConnected) returnFocus.focus();
      returnFocus = null;
    };
  });

  $effect(() => {
    if (!emojiPicker.isOpen) return;
    const onKey = (e: KeyboardEvent) => {
      // Escape belongs to an open skin-tone menu first; ContextMenu handles it.
      if (e.key === 'Escape' && !contextMenu.isOpen) {
        e.preventDefault();
        e.stopPropagation();
        emojiPicker.close();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  $effect(() => {
    // Only desktop popovers close on resize; on phones the soft keyboard resizes the viewport.
    if (!emojiPicker.isOpen || viewport.isPhone) return;
    const onResize = () => emojiPicker.close();
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  });

  $effect(() => {
    if (!emojiPicker.isOpen) {
      searchFocused = false;
      searching = false;
      userExpanded = false;
    }
  });

  function dismissFromBackdrop() {
    if (menuWasOpenAtPress) {
      menuWasOpenAtPress = false;
      return;
    }
    emojiPicker.close();
  }

  function pick(emoji: string) {
    emojiPicker.pick(emoji);
  }

  function close() {
    searchFocused = false;
    searching = false;
    userExpanded = false;
    emojiPicker.close();
  }
</script>

{#if emojiPicker.isOpen && emojiPicker.anchor}
  {#if viewport.isPhone}
    <BottomSheet
      open={true}
      onclose={close}
      onbackdropclick={dismissFromBackdrop}
      handleEscape={false}
      ariaLabel={t('emoji-picker-host-emoji-picker')}
      zIndex="var(--alloy-z-popover)"
      height="65dvh"
      expandable
      expanded={isExpanded}
      onexpandchange={(v) => (userExpanded = v)}
    >
      <div class="content">
        <EmojiPicker
          onpick={pick}
          onclose={close}
          onsearchfocus={(f) => (searchFocused = f)}
          onsearching={(s) => (searching = s)}
        />
      </div>
    </BottomSheet>
  {:else if popoverPos}
    <div class="backdrop" role="presentation" use:portal onclick={dismissFromBackdrop}></div>
    <div
      class="popover"
      role="dialog"
      aria-label={t('emoji-picker-host-emoji-picker')}
      tabindex="-1"
      use:portal
      bind:this={popoverEl}
      onkeydown={onPopoverKey}
      style:left="{popoverPos.x}px"
      style:top="{popoverPos.y}px"
    >
      <EmojiPicker onpick={pick} onclose={close} autofocus />
    </div>
  {/if}
{/if}

<style>
  /* Desktop: a transparent click-catcher under a floating popover. */
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: var(--alloy-z-popover);
    background: transparent;
  }

  .popover {
    position: fixed;
    z-index: calc(var(--alloy-z-popover) + 1);
    box-sizing: border-box;
    width: 360px;
    height: min(420px, calc(100vh - 16px));
    overflow: hidden;
    border: 1px solid var(--alloy-glass-rim);
    border-radius: var(--alloy-glass-radius-panel);
    background: var(--alloy-glass-fill-strong);
    box-shadow: var(--alloy-glass-shadow);
  }

  .content {
    display: flex;
    flex-direction: column;
    flex: 1 1 0;
    min-height: 0;
  }
</style>
