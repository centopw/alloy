<script lang="ts">
  import { untrack } from 'svelte';
  import Avatar from '../common/Avatar.svelte';
  import Icon from '$lib/icons/Icon.svelte';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import { Search } from '$lib/icons';
  import AlloyMark from '$lib/icons/AlloyMark.svelte';
  import { shortcutLabel } from '$lib/platform/shortcuts';
  import { formatListTime } from '$lib/content/format';
  import type { RoomSummary } from '$lib/generated';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';
  import { networkName, roomTitle, roomsStore } from '$lib/stores/rooms.svelte';
  import { activityOf } from '$lib/stores/roomSort';

  import { t } from '$lib/i18n';

  interface Props {
    /** Opens the command palette, the one search surface the shell already owns. */
    onjump: () => void;
    onpick: (roomId: string) => void;
  }
  let { onjump, onpick }: Props = $props();

  /** A start list is a nudge, not a second room list: four rows read at a glance. */
  const MAX_PICKS = 4;

  /** Only text the user can still send counts as unfinished; a cleared draft is gone. */
  function hasDraft(room: RoomSummary): boolean {
    const draft = roomsStore.draftOf(room);
    return draft !== null && draft.trim() !== '';
  }

  /**
   * Avatars keyed by media id, so a chat that changes its picture resolves again instead of
   * keeping the old URL. The size bucket is the room list's own, so a row usually costs no fetch.
   */
  let avatars = $state<Record<string, string | null>>({});

  /**
   * `visible` is the user's own list, so the active filter, tag, network and search query apply
   * and archived chats never do. Drafts outrank pins; with neither, the list falls back to the
   * chats that moved most recently.
   */
  const picks = $derived.by(() => {
    const listed = roomsStore.visible.filter((room) => !room.archived);
    const drafts = listed.filter(hasDraft);
    const pinned = listed.filter((room) => room.pinned && !hasDraft(room));
    if (drafts.length === 0 && pinned.length === 0) {
      // A stable sort keeps the list's own order for chats that moved at the same time.
      listed.sort((a, b) => activityOf(b) - activityOf(a));
      return { mode: 'recent' as const, rooms: listed.slice(0, MAX_PICKS) };
    }
    return { mode: 'resume' as const, rooms: [...drafts, ...pinned].slice(0, MAX_PICKS) };
  });

  $effect(() => {
    for (const room of picks.rooms) {
      const source = room.avatar;
      // Untracked on purpose: writing the cache must not re-run this effect.
      if (!source || untrack(() => source.media_id in avatars)) continue;
      void resolveAvatar(source, 36).then((url) => {
        avatars = { ...avatars, [source.media_id]: url };
      });
    }
  });

  /** One quiet status per row: why it is here, or when it last moved. */
  function statusOf(room: RoomSummary): string {
    if (hasDraft(room)) return t('inbox-start-draft');
    if (room.pinned) return t('sidebar-pinned');
    const at = activityOf(room);
    return at > 0 ? formatListTime(at) : '';
  }
</script>

<section class="start" aria-labelledby="inbox-start-title">
  <h1 id="inbox-start-title" class="wordmark">
    <span class="mark"><AlloyMark size={30} /></span>
    <span>{t('brand-name')}</span>
  </h1>

  <button type="button" class="jump" onclick={onjump}>
    <Icon icon={Search} size={20} />
    <span class="jump-label">{t('inbox-start-search')}</span>
    <kbd>{shortcutLabel('K')}</kbd>
  </button>

  {#if picks.rooms.length > 0}
    <div class="resume">
      <h2 class="resume-title">
        {picks.mode === 'recent' ? t('inbox-start-recent') : t('inbox-start-continue')}
      </h2>
      <ul>
        {#each picks.rooms as room (room.id)}
          <li>
            <button
              type="button"
              class="pick"
              data-room-id={room.id}
              onclick={() => onpick(room.id)}
            >
              <Avatar
                userId={room.id}
                displayName={roomTitle(room)}
                src={room.avatar ? (avatars[room.avatar.media_id] ?? null) : null}
                size={32}
                shape={room.is_direct ? 'circle' : 'rounded'}
              />
              <span class="pick-text">
                <span class="pick-name">{roomTitle(room)}</span>
                <!-- Decorative: the network's name beside it is already read out. -->
                <span class="pick-source" data-network={room.network}>
                  <span class="source-icon" aria-hidden="true">
                    <NetworkIcon network={room.network} label={networkName(room.network)} size={14} />
                  </span>
                  <span class="pick-network">{networkName(room.network)}</span>
                </span>
              </span>
              <span class="pick-meta">{statusOf(room)}</span>
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}
</section>

<style>
  /* The start pane: wordmark, one search action, a short list. Flat surfaces, hairlines and
     spacing only; copper belongs to the mark. It shrinks and scrolls rather than clipping, so on
     a short window the last row is still reachable by keyboard and mouse. */
  .start {
    display: flex;
    flex: 0 1 auto;
    flex-direction: column;
    min-height: 0;
    width: min(100% - 48px, 420px);
    margin: auto;
    /* 4px inline is ring room inside the scroll box; the bottom pad counts inside the centred
       box, so the block sits just above the midpoint. The top pad only matters once the box is
       capped by a short window. */
    padding: clamp(var(--alloy-spacing-scale-2), 4vh, var(--alloy-spacing-scale-6))
      var(--alloy-spacing-scale-1) clamp(0px, 12vh, calc(var(--alloy-spacing-scale-8) * 3));
    overflow-y: auto;
    color: var(--alloy-color-text-primary);
  }
  /* Rows keep their height when the column is capped: only the box scrolls, nothing squashes. */
  .start > * {
    flex: none;
  }
  .wordmark {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    margin: 0;
    font-size: var(--alloy-typography-size-xxl);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: var(--alloy-typography-line-height-tight);
    letter-spacing: -0.02em;
  }
  /* The one accent in the composition: the authentic mark, never the wordmark text. */
  .mark {
    display: flex;
    color: var(--alloy-color-accent-fill);
  }
  .jump {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    width: 100%;
    height: 48px;
    margin-top: var(--alloy-spacing-scale-4);
    padding: 0 var(--alloy-spacing-scale-3) 0 var(--alloy-spacing-scale-4);
    border: 1px solid var(--alloy-color-border-hairline);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-surface-panel);
    color: var(--alloy-color-text-secondary);
    font: inherit;
    font-size: var(--alloy-font-size-title);
    text-align: left;
    cursor: pointer;
    transition:
      background var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      border-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }
  @media (hover: hover) {
    .jump:hover {
      border-color: var(--alloy-color-border-subtle);
      background: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }
  .jump:active {
    background: var(--alloy-color-surface-hover);
    color: var(--alloy-color-text-primary);
  }
  .jump:focus-visible,
  .pick:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  .jump-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .jump kbd {
    flex: none;
    margin-left: auto;
    /* One pixel under the 4px step and two under the 8px step: the chip hugs the meta text
       without inflating the key cap. */
    padding: calc(var(--alloy-spacing-scale-1) - 1px) calc(var(--alloy-spacing-scale-2) - 2px);
    border: 1px solid var(--alloy-color-border-hairline);
    border-radius: var(--alloy-radii-sm);
    background: color-mix(in srgb, var(--alloy-color-text-primary) 4%, transparent);
    font-family: inherit;
    font-size: var(--alloy-font-size-meta);
    line-height: 1;
    color: var(--alloy-color-text-muted);
  }
  .resume {
    margin-top: var(--alloy-spacing-scale-6);
  }
  .resume-title {
    margin: 0 0 var(--alloy-spacing-scale-2);
    padding-left: var(--alloy-spacing-scale-2);
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-semibold);
    letter-spacing: 0.01em;
    color: var(--alloy-color-text-muted);
  }
  .resume ul {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .pick {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    width: 100%;
    min-height: 52px;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-primary);
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: background var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }
  @media (hover: hover) {
    .pick:hover {
      background: var(--alloy-color-surface-hover);
    }
  }
  .pick:active {
    background: var(--alloy-color-surface-hover);
  }
  .pick-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .pick-name {
    overflow: hidden;
    font-size: var(--alloy-font-size-title);
    font-weight: var(--alloy-typography-weight-medium);
    line-height: var(--alloy-typography-line-height-tight);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pick-source {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    font-size: var(--alloy-font-size-preview);
    color: var(--alloy-color-text-muted);
  }
  .source-icon {
    display: flex;
    flex: none;
    /* The same source tokens the sidebar's list dot uses, so a chat reads the same in both. */
    color: var(--alloy-color-text-secondary);
  }
  .pick-source[data-network='telegram'] .source-icon {
    color: var(--alloy-color-source-telegram);
  }
  .pick-source[data-network='messenger'] .source-icon {
    color: var(--alloy-color-source-messenger);
  }
  .pick-source :global(svg) {
    display: block;
  }
  .pick-meta {
    font-size: var(--alloy-font-size-meta);
    font-variant-numeric: tabular-nums;
    color: var(--alloy-color-text-muted);
    white-space: nowrap;
  }
  @media (max-width: 899px), (pointer: coarse) {
    .jump,
    .pick {
      min-height: var(--alloy-touch-target, 44px);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .jump,
    .pick {
      transition: none;
    }
  }
</style>
