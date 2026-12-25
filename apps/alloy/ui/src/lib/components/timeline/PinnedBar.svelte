<script lang="ts">
  import type { TimelineItemDto } from '$lib/generated';
  import { timelineStore } from '$lib/stores/timeline.svelte';
  import { membersStore } from '$lib/stores/members.svelte';
  import { displayNameFor } from '$lib/platform/names';
  import { contextmenu } from '$lib/platform/contextmenu';
  import type { MenuItem } from '$lib/stores/contextmenu.svelte';
  import { messagePreview } from './a11y';
  import Icon from '$lib/icons/Icon.svelte';
  import { Pin, PinOff, X } from '$lib/icons';
  import { t } from '$lib/i18n';

  interface Props {
    roomId: string;
    /** Short label of a non-text message (photo, file, voice note); shared with the timeline's previews. */
    kindLabel: (item: TimelineItemDto) => string;
  }
  let { roomId, kindLabel }: Props = $props();

  /** Newest first, straight from the store's merged view. */
  const pinned = $derived(timelineStore.pinned);
  /** Which pinned message the bar shows: 0 is the newest, each click moves one older and wraps. */
  let cursor = $state(0);
  /** Local-only dismissal for the active room so X hides the bar without unpinning remotely. */
  let dismissedForRoom = $state<string | null>(null);
  const activeRoom = $derived(timelineStore.roomId ?? roomId);
  // A new room, or a pin added or removed, starts over at the newest pin instead of pointing past the end.
  $effect(() => {
    void roomId;
    void pinned.length;
    cursor = 0;
  });
  const current = $derived(pinned[Math.min(cursor, Math.max(0, pinned.length - 1))] ?? null);

  const senderName = $derived.by(() => {
    if (!current) return '';
    const member = membersStore.membersOf(roomId).find((m) => m.user_id === current.sender);
    return displayNameFor(current.sender, current.sender_display_name, member?.display_name ?? null);
  });
  const preview = $derived(current ? messagePreview(current, kindLabel) : '');
  /** "1 of N" counts from the newest pin; `cursor` is zero-based. */
  const position = $derived(pinned.length === 0 ? 0 : Math.min(cursor, pinned.length - 1) + 1);

  /** Shows the pinned message the bar points at and moves on to the next older one for the next click. */
  function show() {
    if (!current?.event_id) return;
    const eventId = current.event_id;
    cursor = pinned.length > 1 ? (cursor + 1) % pinned.length : 0;
    void timelineStore.jumpToEvent(eventId);
  }

  function dismiss() {
    dismissedForRoom = timelineStore.roomId ?? roomId;
  }

  function unpin() {
    if (!current) return;
    void timelineStore.setPinned(current, false);
  }

  function menuItems(): MenuItem[] {
    if (!current) return [];
    return [
      { id: 'unpin', label: t('pinned-bar-unpin'), icon: PinOff, onselect: unpin },
    ];
  }
</script>

{#if current && dismissedForRoom !== activeRoom}
  <div class="pinned-bar" role="group" aria-label={t('pinned-bar-pinned-messages')} use:contextmenu={menuItems}>
    <span class="pin-glyph" aria-hidden="true"><Icon icon={Pin} size={16} /></span>
    <button
      type="button"
      class="jump"
      onclick={show}
    >
      <span class="sender">{senderName}:</span>
      <span class="preview">{preview}</span>
      <span class="sr-only">, {t('pinned-bar-pinned-message-context', { position, count: pinned.length })}</span>
    </button>
    {#if pinned.length > 1}
      <span class="counter" aria-hidden="true">{t('pinned-bar-position', { position, count: pinned.length })}</span>
    {/if}
    <button type="button" class="unpin" onclick={dismiss} aria-label={t('common-close')} data-tooltip={t('common-close')}>
      <Icon icon={X} size={16} />
    </button>
  </div>
{/if}

<style>
  /* Compact 42px rounded row on the field surface, inset on the conversation rail so its edges
     align with the header and bubbles. No hairline dividers. */
  .pinned-bar {
    display: flex;
    flex-shrink: 0;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    height: 42px;
    margin: 0 var(--conversation-rail, var(--alloy-layout-gutter)) var(--alloy-spacing-scale-1);
    padding: 0 var(--alloy-spacing-scale-1) 0 var(--alloy-spacing-scale-3);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-field-surface);
    min-width: 0;
  }
  .pin-glyph {
    display: inline-flex;
    flex: none;
    color: var(--alloy-color-text-secondary);
  }
  /* The one line: `author: preview`, truncated with an ellipsis before the counter. */
  .jump {
    display: flex;
    flex: 1 1 0;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
    height: 100%;
    padding: 0 var(--alloy-spacing-scale-1);
    border: 0;
    border-radius: var(--alloy-radii-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: start;
    cursor: pointer;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }
  /* `overflow: hidden` is what draws the ellipsis, and it clips at the line box: a tight 1.15 line
     on 13px type shaves the descenders of every g, j, p, q and y, and a Vietnamese stacked mark
     (ế, ộ) far more. The normal line box has the headroom those glyphs need. */
  .sender,
  .preview {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    line-height: var(--alloy-typography-line-height-normal);
  }
  .sender {
    flex: none;
    max-width: 45%;
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-text-primary);
  }
  .preview {
    min-width: 0;
    font-size: var(--alloy-typography-size-sm);
    color: var(--alloy-color-text-secondary);
  }
  .counter {
    flex: none;
    font-size: var(--alloy-typography-size-xs);
    color: var(--alloy-color-text-secondary);
    font-variant-numeric: tabular-nums;
  }
  .unpin {
    display: inline-grid;
    flex: none;
    place-items: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }
  @media (hover: hover) {
    .jump:hover,
    .unpin:hover {
      background: var(--alloy-color-surface-hover);
    }
    .unpin:hover {
      color: var(--alloy-color-text-primary);
    }
  }
  .jump:focus-visible,
  .unpin:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
  }
  /* Phones: 44px row and 44px close touch target flush on the right edge. */
  @media (max-width: 899px) {
    .pinned-bar {
      height: 44px;
      margin-bottom: var(--alloy-spacing-scale-2);
      padding-right: 0;
    }
    .unpin {
      width: 44px;
      height: 44px;
    }
  }
</style>
