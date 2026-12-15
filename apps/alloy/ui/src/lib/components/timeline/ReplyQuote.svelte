<script lang="ts">
  import type { TimelineItemDto } from '$lib/generated/index.js';
  import { timelineStore } from '$lib/stores/timeline.svelte.js';
  import { membersStore } from '$lib/stores/members.svelte.js';
  import { mentionSegments } from '$lib/stores/mentions.js';
  import { displayNameFor } from '$lib/platform/names.js';
  import { getUserColorValue } from '$lib/identity/userColor.js';
  import { sanitizeQuoteHtml } from '$lib/content/html';

  import { t } from '$lib/i18n';
  interface Props {
    replyTo: TimelineItemDto | null | undefined;
    /** The quote is drawn inside the sender's own bubble, so its plate comes from the bubble. */
    inOwnBubble?: boolean;
    roomId?: string | null;
  }

  let { replyTo, inOwnBubble = false, roomId = timelineStore.roomId }: Props = $props();

  const senderId = $derived(replyTo?.sender ?? '');
  const memberName = $derived(membersStore.displayNameOf(roomId, senderId));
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
    isUnavailable ? t('reply-quote-unavailable') : quote(replyTo)
  );

  /**
   * A quoted text message shows its formatted body, so a mention or a link inside it reads the same
   * way it does in the message itself. `quote()` above stays the plain-text form: it decides whether
   * there is anything to show at all, and it is what the clipboard copies.
   */
  const excerptHtml = $derived.by(() => {
    if (isUnavailable || !replyTo || replyTo.content.kind !== 'TextMessage') return null;
    const formatted = replyTo.content.data.formatted_body;
    if (!formatted) return null;
    const members = formatted.includes('@') ? membersStore.membersOf(roomId) : [];
    return sanitizeQuoteHtml(formatted, members);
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
    <!-- A mention in the quoted text is a person, not a URL. It keeps the chip and its colour, but
         not the click: the quote is itself the control that jumps to the original, and a control
         inside a control is neither valid nor operable. -->
    {#each mentionSegments(excerptText, excerptText.includes('@') ? membersStore.membersOf(roomId) : []) as segment}
      {#if segment.kind === 'text'}
        {segment.text}
      {:else}
        <span class="alloy-pill">{segment.text}</span>
      {/if}
    {/each}
  {/if}
{/snippet}

{#if isInteractive}
  <button
    type="button"
    class="alloy-quote reply-quote interactive"
    class:alloy-quote--own={inOwnBubble}
    class:own-bubble={inOwnBubble}
    style="--alloy-quote-color: {userColor};"
    onclick={jump}
  >
    {#if senderName}
      <span class="alloy-quote-sender sender">{senderName}</span>
    {/if}
    <span class="alloy-quote-excerpt excerpt" class:unavailable={isUnavailable}>{@render excerptBody()}</span>
    <!-- Names both the action and whose message it lands on, so the control is not one of several
         identical "Jump to original message" buttons in a thread. -->
    <span class="sr-only">
      , {senderName
        ? t('reply-quote-jump-to-message', { name: senderName })
        : t('reply-quote-jump-action')}
    </span>
  </button>
{:else}
  <div
    class="alloy-quote reply-quote"
    class:alloy-quote--own={inOwnBubble}
    class:own-bubble={inOwnBubble}
    style="--alloy-quote-color: {userColor};"
  >
    {#if senderName}
      <span class="alloy-quote-sender sender">{senderName}</span>
    {/if}
    <span class="alloy-quote-excerpt excerpt" class:unavailable={isUnavailable}>{@render excerptBody()}</span>
  </div>
{/if}

<style>
  /* Visual anatomy lives in `.alloy-quote` (`layout.css`), shared with the composer reply banner.
     Only interactive states, unavailable formatting and embedded mention pills belong here. */
  .excerpt.unavailable {
    font-style: italic;
  }

  /* A mention in the quoted text is a person, not a URL: the same chip the message body draws, so a
     formatted pill and a plain-text `@token` read alike here and in the message. */
  .excerpt :global(.alloy-pill) {
    padding: 0 var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-status-mention);
    color: var(--alloy-color-text-on-accent);
    text-decoration: none;
    font-weight: var(--alloy-typography-weight-medium);
  }

  .reply-quote.interactive {
    cursor: pointer;
    text-align: start;
  }

  @media (hover: hover) {
    .reply-quote.interactive:hover {
      background: color-mix(
        in srgb,
        var(--alloy-quote-color, var(--alloy-color-border-prominent)) 14%,
        transparent
      );
    }
    .reply-quote.interactive.own-bubble:hover {
      background: color-mix(
        in srgb,
        var(--alloy-color-bubble-own-text) 14%,
        var(--alloy-color-bubble-own-background)
      );
    }
  }

  .reply-quote.interactive:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }

  @media (max-width: 899px) {
    .reply-quote.interactive {
      min-height: 44px;
      justify-content: center;
    }
  }
</style>
