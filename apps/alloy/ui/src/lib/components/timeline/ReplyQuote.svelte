<script lang="ts">
  import type { TimelineItemDto } from '$lib/generated/index.js';
  import { timelineStore } from '$lib/stores/timeline.svelte.js';
  import { membersStore } from '$lib/stores/members.svelte.js';
  import { displayNameFor } from '$lib/platform/names.js';
  import { getUserColorValue } from '$lib/identity/userColor.js';
  import { sanitizeQuoteHtml } from '$lib/content/html';
  import Icon from '$lib/icons/Icon.svelte';
  import { Reply } from '$lib/icons';

  import { t } from '$lib/i18n';
  interface Props {
    replyTo: TimelineItemDto | null | undefined;
    /** Whether the quote is rendered inside the user's own bubble in bubbles layout. */
    inOwnBubble?: boolean;
    /** Bubbles layout: the quote is its own bubble stacked above the reply, not a panel inside it. */
    stacked?: boolean;
    own?: boolean;
    roomId?: string | null;
  }

  let {
    replyTo,
    inOwnBubble = false,
    stacked = false,
    own = false,
    roomId = timelineStore.roomId
  }: Props = $props();

  const senderId = $derived(replyTo?.sender ?? '');
  const memberName = $derived(
    senderId
      ? membersStore.membersOf(roomId).find((m) => m.user_id === senderId)?.display_name ?? null
      : null
  );
  const senderName = $derived(
    senderId ? displayNameFor(senderId, replyTo?.sender_display_name, memberName) : ''
  );
  const userColor = $derived(
    senderId ? getUserColorValue(senderId) : 'var(--alloy-color-border-prominent)'
  );

  const isUnavailable = $derived(
    !replyTo || replyTo.content.kind === 'Deleted' || quote(replyTo).trim().length === 0
  );

  const excerptText = $derived(
    isUnavailable ? 'Original message unavailable' : quote(replyTo)
  );

  /**
   * A quoted text message shows its formatted body, so a mention or a link inside it reads the same
   * way it does in the message itself. `quote()` above stays the plain-text form: it decides whether
   * there is anything to show at all, and it is what the clipboard copies.
   */
  const excerptHtml = $derived.by(() => {
    if (isUnavailable || !replyTo || replyTo.content.kind !== 'TextMessage') return null;
    const formatted = replyTo.content.data.formatted_body;
    return formatted ? sanitizeQuoteHtml(formatted) : null;
  });

  const isInteractive = $derived(
    Boolean(replyTo?.event_id && timelineStore.hasEvent(replyTo.event_id))
  );

  function jump() {
    if (replyTo?.event_id) {
      timelineStore.jumpTo(replyTo.event_id);
    }
  }
</script>

<script lang="ts" module>
  import type { TimelineItemDto as ModuleTimelineItemDto } from '$lib/generated/index.js';

  /**
   * Plain-text excerpt of a timeline item for replies and clipboard copying.
   */
  export function quote(it: ModuleTimelineItemDto | null | undefined): string {
    if (!it) return '';
    const c = it.content;
    if (c.kind === 'TextMessage') return c.data.body;
    if (c.kind === 'Media') return c.data.body;
    if (c.kind === 'Location') return c.data.description ?? '';
    if (c.kind === 'System') return c.data.text;
    return '';
  }
</script>

{#snippet excerptBody()}
  {#if excerptHtml}
    {@html excerptHtml}
  {:else}
    {excerptText}
  {/if}
{/snippet}

{#snippet quoteBubble()}
  {#if isInteractive}
    <button
      type="button"
      class="reply-quote interactive"
      class:own-bubble={inOwnBubble || (stacked && own)}
      class:stacked
      style="--quote-border-color: {userColor};"
      onclick={jump}
    >
      {#if senderName && !stacked}
        <span class="sender" style="color: {userColor};">{senderName}</span>
      {/if}
      <span class="excerpt" class:unavailable={isUnavailable}>{@render excerptBody()}</span>
      <span class="sr-only">, {stacked ? t('reply-quote-jump-to-message', { name: senderName || t('common-user') }) : t('reply-quote-jump-action')}</span>
    </button>
  {:else}
    <div
      class="reply-quote"
      class:own-bubble={inOwnBubble || (stacked && own)}
      class:stacked
      style="--quote-border-color: {userColor};"
    >
      {#if senderName && !stacked}
        <span class="sender" style="color: {userColor};">{senderName}</span>
      {/if}
      <span class="excerpt" class:unavailable={isUnavailable}>{@render excerptBody()}</span>
    </div>
  {/if}
{/snippet}

{#if stacked}
  <!-- The header names the quoted message and sits outside both cards: the pair is two separately
       rounded surfaces with a small gap, never a glued column of different widths. ADR 0014 keeps the
       quoted sender's colour on the card's spine and on their name here. -->
  <span class="reply-header" style="--quote-border-color: {userColor};">
    <Icon icon={Reply} size={16} />
    <span class="reply-header-text">{t('reply-quote-reply-to')} <span class="reply-header-name">{senderName || t('common-user')}</span></span>
  </span>
  {@render quoteBubble()}
{:else}
  {@render quoteBubble()}
{/if}

<style>
  .reply-quote {
    display: flex;
    max-width: 36rem;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    width: 100%;
    min-width: 0;
    max-width: 100%;
    box-sizing: border-box;
    text-align: start;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    margin: 2px 0 var(--alloy-spacing-scale-1) 0;
    border: 0;
    border-left: 3px solid var(--quote-border-color, var(--alloy-color-border-prominent));
    border-radius: var(--alloy-radii-sm);
    background: color-mix(in srgb, var(--alloy-color-surface-hover) 35%, transparent);
    font: inherit;
    color: inherit;
    text-decoration: none;
  }

  /* Stacked reply: the header names the message, then the quote is its own rounded card above the
     reply bubble. Each card hugs its content, so a short reply next to a long quote no longer turns
     the width difference into a notch. The sender colour stays as an inset spine. */
  .reply-header {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    max-width: 100%;
    min-width: 0;
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-tight);
  }
  .reply-header-text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .reply-header-name {
    color: var(--quote-border-color, var(--alloy-color-text-primary));
    font-weight: var(--alloy-typography-weight-semibold);
  }
  /* A mention in the quoted text is a person, not a URL. The quote's anchor has already become a span
     (a link inside this card would be an interactive inside an interactive), so only the chip is left. */
  .excerpt :global(.alloy-pill) {
    color: var(--alloy-color-accent-primary);
    background: var(--alloy-color-accent-subtle);
    border-radius: var(--alloy-radii-full);
    padding: 0 var(--alloy-spacing-scale-2);
    text-decoration: none;
  }
  .reply-quote.stacked {
    position: relative;
    width: fit-content;
    max-width: 100%;
    margin: 0;
    padding: var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-3)
      calc(var(--alloy-spacing-scale-3) + var(--alloy-spacing-scale-2));
    border: 0;
    border-radius: var(--alloy-bubble-radius);
    background: color-mix(
      in srgb,
      var(--quote-border-color, var(--alloy-color-border-prominent)) 7%,
      var(--alloy-bubble-other-surface)
    );
  }
  /* A border-left would be clipped by the 20px radius, so the spine sits inside the card. */
  .reply-quote.stacked::before {
    content: '';
    position: absolute;
    top: var(--alloy-spacing-scale-2);
    bottom: var(--alloy-spacing-scale-2);
    left: var(--alloy-spacing-scale-2);
    width: 2px;
    border-radius: var(--alloy-radii-full);
    background: var(--quote-border-color, var(--alloy-color-border-prominent));
  }
  .reply-quote.stacked .excerpt {
    -webkit-line-clamp: 3;
    line-clamp: 3;
  }
  /* On the saturated own bubble the quote is a lighter plate of the same blue, not a grey card. */
  .reply-quote.stacked.own-bubble {
    background: color-mix(
      in srgb,
      var(--alloy-color-bubble-own-text) 12%,
      var(--alloy-color-bubble-own-background)
    );
    --quote-spine: color-mix(
      in srgb,
      var(--alloy-color-bubble-own-text) 55%,
      var(--quote-border-color)
    );
  }
  .reply-quote.stacked.own-bubble::before {
    background: var(--quote-spine, var(--quote-border-color));
  }
  .reply-quote.stacked.own-bubble .sender {
    color: var(--alloy-color-bubble-own-text);
  }

  .reply-quote.own-bubble {
    background: color-mix(in srgb, var(--alloy-color-surface-canvas) 40%, transparent);
  }

  .reply-quote.interactive {
    cursor: pointer;
  }

  @media (hover: hover) {
    .reply-quote.interactive:hover {
      background: color-mix(in srgb, var(--alloy-color-surface-hover) 65%, transparent);
    }
    .reply-quote.interactive.own-bubble:hover {
      background: color-mix(in srgb, var(--alloy-color-surface-canvas) 60%, transparent);
    }
  }

  .reply-quote.interactive:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }

  .sender {
    display: block;
    max-width: 100%;
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: var(--alloy-typography-line-height-tight);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .excerpt {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
    text-overflow: ellipsis;
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-normal);
    color: var(--alloy-color-text-secondary);
    word-break: break-word;
    overflow-wrap: anywhere;
  }

  .reply-quote.own-bubble .excerpt {
    color: color-mix(in srgb, var(--alloy-color-bubble-own-text) 82%, transparent);
  }

  .excerpt.unavailable {
    font-style: italic;
  }

  @media (max-width: 899px) {
    .reply-quote.interactive {
      min-height: 44px;
      padding: var(--alloy-spacing-scale-2);
    }
    /* The spine is inset inside the card, so the excerpt has to start after it. The tap-target
       rule above must not put the text on top of the spine on a phone. */
    .reply-quote.stacked.interactive {
      padding-left: calc(var(--alloy-spacing-scale-3) + var(--alloy-spacing-scale-2));
    }
  }
</style>
