<script lang="ts">
  import { Copy, CornerUpLeft, User } from '$lib/icons';
  import Avatar from '../common/Avatar.svelte';
  import UserName from '../common/UserName.svelte';
  import Select from '../common/Select.svelte';
  import { formatDay, formatTime } from '$lib/content/format';
  import { displayNameFor } from '$lib/platform/names';
  import { copyText } from '$lib/platform/clipboard';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { highlightRuns } from '$lib/content/searchHighlight';
  import { roomSearch, type SearchResult } from '$lib/stores/roomSearch.svelte';
  import { membersStore } from '$lib/stores/members.svelte';
  import { timelineStore } from '$lib/stores/timeline.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';

  import { t } from '$lib/i18n';

  interface Props {
    roomId: string;
    /** The search field's value, used to highlight the matches. */
    query: string;
    onclose: () => void;
  }

  let { roomId, query, onclose }: Props = $props();

  /** Event ID of the hit being jumped to, so its row can show a busy state. */
  let jumpingId: string | null = $state(null);
  /** Set when the last jump could not reach the event (for example, it was redacted or pruned). */
  let missing = $state(false);

  const senderOptions = $derived<{ value: string; label: string }[]>([
    { value: '', label: t('room-search-panel-anyone') },
    ...membersStore.membersOf(roomId).map((m) => ({
      value: m.user_id,
      label: displayNameFor(m.user_id, null, m.display_name ?? null)
    }))
  ]);

  async function jump(hit: SearchResult) {
    missing = false;
    jumpingId = hit.event_id;
    const found = await timelineStore.jumpToEvent(hit.event_id);
    jumpingId = null;
    if (!found) {
      missing = true;
      return;
    }
    // On phones the panel covers the chat, so close it to show the message.
    if (viewport.isPhone) onclose();
  }

  function hitMenu(hit: SearchResult) {
    return () => [
      { id: 'jump', label: t('room-search-panel-jump-to-message'), icon: CornerUpLeft, onselect: () => void jump(hit) },
      { id: 'copy', label: t('common-copy-text'), icon: Copy, onselect: () => void copyText(hit.body) },
      { id: 'user', label: t('user-profile-card-copy-user-id'), icon: User, onselect: () => void copyText(hit.sender) }
    ];
  }

  function timeLabel(ms: number): string {
    return `${formatDay(ms)} ${formatTime(ms)}`;
  }
</script>

<section class="block" aria-label={t('room-info-panel-search-messages')}>
  <div class="group-head">
    <h3>
      {t('room-info-panel-search-messages')}
      {#if roomSearch.mode !== 'idle'}
        <span class="section-count">{roomSearch.results.length}</span>
      {/if}
    </h3>
    <Select
      class="sender"
      label={t('room-search-panel-from')}
      value={roomSearch.sender ?? ''}
      options={senderOptions}
      onchange={(v) => roomSearch.setSender(v || null)}
    />
  </div>

  {#if missing}
    <p class="notice" role="alert">{t('room-search-panel-that-message-is-no-longer-available')}</p>
  {/if}

  {#if roomSearch.loading}
    <p class="hint" role="status">{t('room-search-panel-searching')}</p>
  {:else if roomSearch.error}
    <div class="notice" role="alert">
      <p>{roomSearch.error}</p>
      <button type="button" class="action" onclick={() => roomSearch.setQuery(roomSearch.query)}>
        {t('room-search-panel-try-again')}
      </button>
    </div>
  {:else}
    {#if roomSearch.mode === 'local'}
      <p class="hint" role="note">{t('room-search-panel-searching-messages-loaded-on-this-device')}</p>
    {/if}
    {#if roomSearch.results.length === 0}
      <p class="hint">{t('room-search-panel-no-messages-found')}</p>
    {:else}
      <ul class="results" aria-label={t('room-search-panel-search-results')}>
        {#each roomSearch.results as hit (hit.event_id)}
          <li>
            <button
              type="button"
              class="hit"
              data-result
              disabled={jumpingId !== null}
              onclick={() => void jump(hit)}
              use:contextmenu={hitMenu(hit)}
            >
              <span class="meta">
                <Avatar userId={hit.sender} displayName={hit.sender_display_name} size="sm" />
                <UserName userId={hit.sender} displayName={hit.sender_display_name} roomId={roomId} />
                <time class="time" datetime={new Date(hit.timestamp_millis).toISOString()}>
                  {timeLabel(hit.timestamp_millis)}
                </time>
              </span>
              <span class="snippet">
                {#each highlightRuns(hit.body, query) as run, i (i)}{#if run.match}<mark>{run.text}</mark>{:else}{run.text}{/if}{/each}
              </span>
            </button>
          </li>
        {/each}
      </ul>

      {#if roomSearch.capped}
        <p class="hint">{t('chat-search-results-capped')}</p>
      {/if}
    {/if}
  {/if}
</section>

<style>
  .block {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-2);
    padding: var(--alloy-spacing-scale-4) var(--alloy-spacing-scale-5);
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-card-surface);
  }

  .group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
  }

  .group-head h3 {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    margin: 0;
    font-size: var(--alloy-typography-size-lg);
    font-weight: var(--alloy-typography-weight-semibold);
    letter-spacing: -0.01em;
    color: var(--alloy-color-text-primary);
  }

  .group-head :global(.sender) {
    flex: none;
    max-width: 55%;
  }

  .section-count {
    padding: 2px var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-field-surface);
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-medium);
    font-variant-numeric: tabular-nums;
    color: var(--alloy-color-text-secondary);
  }

  .hint {
    margin: 0;
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-sm);
  }

  .notice {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--alloy-spacing-scale-2);
    margin: 0;
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-status-failed-bg);
    color: var(--alloy-color-status-error);
    font-size: var(--alloy-typography-size-sm);
  }

  .notice p {
    margin: 0;
  }

  .results {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
  }

  .hit {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    width: 100%;
    min-height: var(--alloy-touch-target, 44px);
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: start;
    cursor: pointer;
    overflow: hidden;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    .hit:hover {
      background: var(--alloy-field-surface);
    }
  }

  .hit:active {
    background: var(--alloy-color-surface-hover);
  }

  .hit:focus-visible {
    background: var(--alloy-field-surface);
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }

  .hit:disabled {
    cursor: progress;
  }

  .meta {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    min-width: 0;
  }

  .time {
    flex-shrink: 0;
    margin-inline-start: auto;
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-xs);
  }

  .snippet {
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    overflow-wrap: anywhere;
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-sm);
  }

  mark {
    background: var(--alloy-badge-soft);
    color: var(--alloy-badge-soft-text);
    border-radius: var(--alloy-radii-sm);
  }

  .action {
    align-self: flex-start;
    min-height: var(--alloy-touch-target, 44px);
    padding: 0 var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-primary);
    font: inherit;
    font-weight: var(--alloy-typography-weight-semibold);
    cursor: pointer;
  }

  .action:active:not(:disabled) {
    background: var(--alloy-color-surface-hover);
  }

  .action:disabled {
    opacity: 0.6;
    cursor: progress;
  }
</style>
