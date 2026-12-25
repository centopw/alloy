<script lang="ts">
  import { untrack } from 'svelte';
  import Avatar from '../common/Avatar.svelte';
  import { Button } from '$lib/components/common';
  import Icon from '$lib/icons/Icon.svelte';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import { Search } from '$lib/icons';
  import AlloyMark from '$lib/icons/AlloyMark.svelte';
  import { shortcutLabel } from '$lib/platform/shortcuts';
  import { formatListTime } from '$lib/content/format';
  import type { Account, RoomSummary } from '$lib/generated';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';
  import { networkName, roomTitle, roomsStore } from '$lib/stores/rooms.svelte';
  import { activityOf } from '$lib/stores/roomSort';

  import { t } from '$lib/i18n';

  interface Props {
    /** Opens the command palette, the one search surface the shell already owns. */
    onjump: () => void;
    onpick: (roomId: string) => void;
    /** Optional callback to open account settings from the connected-accounts card. */
    onmanage?: () => void;
  }
  let { onjump, onpick, onmanage }: Props = $props();

  /** A start list is a nudge, not a second room list: four rows read at a glance. */
  const MAX_PICKS = 4;

  /** Only text the user can still send counts as unfinished; a cleared draft is gone. */
  function hasDraft(room: RoomSummary): boolean {
    const draft = roomsStore.draftOf(room);
    return draft !== null && draft.trim() !== '';
  }

  /**
   * Every chat the start screen can name, one row per conversation: the whole stored list minus
   * archived chats, with a forum's topics folded into the forum row the same way the unread total
   * folds them. The user's active filter, tag and search never narrow this: the start screen
   * counts chats that are waiting, not chats that happen to be on screen.
   */
  const chats = $derived.by(() => {
    const rooms = roomsStore.rooms.filter((room) => !room.archived);
    const byId = new Map(rooms.map((room) => [room.id, room]));
    const entries = new Map<string, { room: RoomSummary; unread: boolean; messages: number }>();
    for (const room of rooms) {
      const parent = room.parent_id ? byId.get(room.parent_id) : undefined;
      const representative = parent ?? room;
      let entry = entries.get(representative.id);
      if (!entry) {
        entry = { room: representative, unread: false, messages: 0 };
        entries.set(representative.id, entry);
      }
      // The forum row itself wins as the title when both it and a topic report.
      if (room.id === representative.id) entry.room = room;
      if (roomsStore.isUnread(room)) entry.unread = true;
      entry.messages += roomsStore.unreadOf(room);
    }
    return [...entries.values()].sort((a, b) => activityOf(b.room) - activityOf(a.room));
  });

  const unread = $derived(chats.filter((entry) => entry.unread));
  const unreadMessages = $derived(unread.reduce((sum, entry) => sum + entry.messages, 0));
  const recent = $derived(chats.slice(0, MAX_PICKS));

  /** Drafts follow the same rule everywhere else: a chat that still holds sendable text. */
  const drafts = $derived(
    roomsStore.rooms
      .filter((room) => !room.archived && hasDraft(room))
      .sort((a, b) => activityOf(b) - activityOf(a))
      .slice(0, MAX_PICKS)
  );

  const accounts = $derived(roomsStore.accounts);

  /**
   * Avatars keyed by media id, so a chat that changes its picture resolves again instead of
   * keeping the old URL. The size bucket is the room list's own, so a row usually costs no fetch.
   */
  let avatars = $state<Record<string, string | null>>({});

  const pictured = $derived([
    ...unread.slice(0, MAX_PICKS).map((entry) => entry.room),
    ...recent.map((entry) => entry.room),
    ...drafts,
  ]);

  $effect(() => {
    for (const room of pictured) {
      const source = room.avatar;
      // Untracked on purpose: writing the cache must not re-run this effect.
      if (!source || untrack(() => source.media_id in avatars)) continue;
      void resolveAvatar(source, 36).then((url) => {
        avatars = { ...avatars, [source.media_id]: url };
      });
    }
  });

  function avatarOf(room: RoomSummary): string | null {
    return room.avatar ? (avatars[room.avatar.media_id] ?? null) : null;
  }

  /** One quiet status per recent row: when the chat last moved, if the network told us. */
  function statusOf(room: RoomSummary): string {
    if (hasDraft(room)) return t('inbox-start-draft');
    const at = activityOf(room);
    return at > 0 ? formatListTime(at) : '';
  }

  function draftOf(room: RoomSummary): string {
    return roomsStore.draftOf(room)?.trim() ?? '';
  }

  function accountName(account: Account): string {
    const who = account.display_name ?? account.remote_user_id ?? networkName(account.network);
    return `${networkName(account.network)} · ${who}`;
  }

  function accountConnected(account: Account): boolean {
    return account.state === 'active';
  }
</script>

<section class="start" aria-labelledby="inbox-start-title">
  <header class="top">
    <h1 id="inbox-start-title" class="wordmark">
      <span class="mark"><AlloyMark size={30} /></span>
      <span>{t('brand-name')}</span>
    </h1>

    <button type="button" class="jump" onclick={onjump}>
      <Icon icon={Search} size={20} />
      <span class="jump-label">{t('inbox-start-search')}</span>
      <kbd>{shortcutLabel('K')}</kbd>
    </button>
  </header>

  <article class="card card--hero">
    {#if unread.length > 0}
      <div class="card-head">
        <div class="card-copy">
          <h2 class="display">{t('inbox-start-waiting', { count: unread.length })}</h2>
          {#if unreadMessages > 0}
            <p class="lead">{t('inbox-start-unread-total', { count: unreadMessages })}</p>
          {/if}
        </div>
        <Button class="hero-open" onclick={() => onpick(unread[0].room.id)}>
          {t('inbox-start-open-chat', { name: roomTitle(unread[0].room) })}
        </Button>
      </div>

      <ul class="unread-list">
        {#each unread.slice(0, MAX_PICKS) as entry (entry.room.id)}
          <li>
            <button
              type="button"
              class="pick"
              data-room-id={entry.room.id}
              onclick={() => onpick(entry.room.id)}
            >
              <Avatar
                userId={entry.room.id}
                displayName={roomTitle(entry.room)}
                src={avatarOf(entry.room)}
                size={32}
                shape="circle"
              />
              <span class="pick-text">
                <span class="pick-name">{roomTitle(entry.room)}</span>
                <span class="pick-source" data-network={entry.room.network}>
                  <span class="source-icon" aria-hidden="true">
                    <NetworkIcon
                      network={entry.room.network}
                      label={networkName(entry.room.network)}
                      size={14}
                    />
                  </span>
                  <span class="pick-network">{networkName(entry.room.network)}</span>
                </span>
              </span>
              {#if entry.messages > 0}
                <span class="count">{entry.messages}</span>
              {/if}
            </button>
          </li>
        {/each}
      </ul>
    {:else}
      <div class="card-head">
        <div class="card-copy">
          <h2 class="display">{t('inbox-start-all-read')}</h2>
        </div>
      </div>
      {#if recent.length > 0}
        <h3 class="subhead">{t('inbox-start-recent')}</h3>
        <ul class="recent-list">
          {#each recent as entry (entry.room.id)}
            <li>
              <button
                type="button"
                class="pick"
                data-room-id={entry.room.id}
                onclick={() => onpick(entry.room.id)}
              >
                <Avatar
                  userId={entry.room.id}
                  displayName={roomTitle(entry.room)}
                  src={avatarOf(entry.room)}
                  size={32}
                  shape="circle"
                />
                <span class="pick-text">
                  <span class="pick-name">{roomTitle(entry.room)}</span>
                  <span class="pick-source" data-network={entry.room.network}>
                    <span class="source-icon" aria-hidden="true">
                      <NetworkIcon
                        network={entry.room.network}
                        label={networkName(entry.room.network)}
                        size={14}
                      />
                    </span>
                    <span class="pick-network">{networkName(entry.room.network)}</span>
                  </span>
                </span>
                <span class="pick-meta">{statusOf(entry.room)}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    {/if}
  </article>

  <div class="lower">
    {#if drafts.length > 0}
      <article class="card card--drafts">
        <div class="card-copy">
          <h2 class="card-title">{t('inbox-start-drafts')}</h2>
          <p class="card-note">{t('inbox-start-drafts-note')}</p>
        </div>
        <ul class="draft-list">
          {#each drafts as room (room.id)}
            <li>
              <button
                type="button"
                class="draft"
                data-room-id={room.id}
                onclick={() => onpick(room.id)}
              >
                <span class="draft-head">
                  <Avatar
                    userId={room.id}
                    displayName={roomTitle(room)}
                    src={avatarOf(room)}
                    size={28}
                    shape="circle"
                  />
                  <span class="draft-name">{roomTitle(room)}</span>
                  <span class="source-icon" aria-hidden="true">
                    <NetworkIcon
                      network={room.network}
                      label={networkName(room.network)}
                      size={14}
                    />
                  </span>
                </span>
                <span class="draft-text">{draftOf(room)}</span>
              </button>
            </li>
          {/each}
        </ul>
      </article>
    {/if}

    {#if accounts.length > 0}
      <article class="card card--accounts">
        <div class="card-head">
          <div class="card-copy">
            <h2 class="card-title">{t('inbox-start-accounts')}</h2>
          </div>
          {#if onmanage}
            <button type="button" class="manage" onclick={onmanage}>
              {t('inbox-start-manage')}
            </button>
          {/if}
        </div>
        <ul class="account-list">
          {#each accounts as account (account.id)}
            <li class="account-row">
              <span class="account-icon" aria-hidden="true">
                <NetworkIcon
                  network={account.network}
                  label={networkName(account.network)}
                  size={18}
                />
              </span>
              <span class="account-main">
                <span class="account-name">{accountName(account)}</span>
              </span>
              <span class="status" class:is-off={!accountConnected(account)}>
                <span class="status-dot" aria-hidden="true"></span>
                {accountConnected(account)
                  ? t('inbox-start-connected')
                  : t('inbox-start-disconnected')}
              </span>
            </li>
          {/each}
        </ul>
      </article>
    {/if}
  </div>
</section>

<style>
  /* The start pane: wordmark, one search action, then the cards that answer "what now?" from real
     data — who is waiting, what is half written, which accounts are connected. It scrolls rather
     than clipping, so a short window still reaches every row. */
  .start {
    display: flex;
    flex: 0 1 auto;
    flex-direction: column;
    gap: var(--alloy-shell-gap);
    min-height: 0;
    width: min(100% - var(--alloy-spacing-scale-6) * 2, 980px);
    margin: 0 auto;
    padding: clamp(var(--alloy-spacing-scale-3), 4vh, var(--alloy-spacing-scale-6))
      var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-6);
    overflow-y: auto;
    overscroll-behavior: contain;
    -webkit-overflow-scrolling: touch;
  }

  .top {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    min-width: 0;
  }

  .wordmark {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    margin: 0;
    flex-shrink: 0;
    font-size: var(--alloy-typography-size-xl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.02em;
    color: var(--alloy-color-text-primary);
  }

  .mark {
    display: inline-flex;
    color: var(--alloy-color-accent-primary);
  }

  .jump {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex: 1;
    min-width: 0;
    min-height: var(--alloy-layout-control-height);
    padding: 0 var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-field-surface);
    color: var(--alloy-color-text-secondary);
    font: inherit;
    font-size: var(--alloy-font-size-row);
    text-align: left;
    cursor: pointer;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    .jump:hover {
      background: var(--alloy-color-surface-hover);
    }
  }

  .jump:focus-visible,
  .pick:focus-visible,
  .draft:focus-visible,
  .manage:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }

  .jump-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .jump kbd {
    flex-shrink: 0;
    padding: 2px var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-card-surface);
    font-family: inherit;
    font-size: var(--alloy-font-size-meta);
    color: var(--alloy-color-text-muted);
  }

  .card {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-4);
    min-width: 0;
    padding: var(--alloy-spacing-scale-5) var(--alloy-spacing-scale-5) var(--alloy-spacing-scale-4);
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-card-surface);
  }

  .card--hero {
    background: var(--alloy-tint-mint);
    color: var(--alloy-tint-mint-text);
    /* The waiting list is laid out by the card's own width, not the window's. */
    container-type: inline-size;
  }

  .card--drafts {
    background: var(--alloy-tint-coral);
    color: var(--alloy-tint-coral-text);
  }

  .card--accounts {
    background: var(--alloy-tint-sky);
    color: var(--alloy-tint-sky-text);
  }

  .lower {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(320px, 1fr));
    /* Both cards share the row's height instead of stopping at their own content. */
    align-items: stretch;
    gap: var(--alloy-shell-gap);
  }

  .card-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-4);
    min-width: 0;
  }

  .card-copy {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
  }

  .display {
    margin: 0;
    font-size: var(--alloy-typography-size-xxl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.025em;
    line-height: var(--alloy-typography-line-height-tight);
    overflow-wrap: anywhere;
  }

  .lead {
    margin: 0;
    font-size: var(--alloy-font-size-row);
    color: var(--alloy-tint-mint-text-secondary);
  }

  .card-title {
    margin: 0;
    font-size: var(--alloy-typography-size-xl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.02em;
    line-height: var(--alloy-typography-line-height-tight);
  }

  .card-note,
  .subhead {
    margin: 0;
    font-size: var(--alloy-font-size-row);
  }

  .card-note {
    color: var(--alloy-tint-coral-text-secondary);
  }

  .subhead {
    padding-top: var(--alloy-spacing-scale-2);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-tint-mint-text-secondary);
  }

  .card-head :global(.hero-open) {
    flex-shrink: 0;
  }

  .unread-list,
  .recent-list {
    display: grid;
    /* One row of chats; the container steps up to two or four even columns once the card is wide
       enough that no chat is left alone on a row of its own. */
    grid-template-columns: minmax(0, 1fr);
    gap: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-4);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  /* Two columns from a card that still leaves each row a readable name. */
  @container (min-width: 520px) {
    .unread-list,
    .recent-list {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  /* Four columns once four rows fit side by side: 4 x 200px names, three gaps, and the card's own
     40px gutters. */
  @container (min-width: 880px) {
    .unread-list,
    .recent-list {
      grid-template-columns: repeat(4, minmax(0, 1fr));
    }
  }

  .draft-list,
  .account-list {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-4);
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
    margin: 0;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    .pick:hover {
      background: color-mix(in srgb, currentColor 8%, transparent);
    }
  }

  .pick-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .pick-name,
  .draft-name,
  .account-name {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .pick-name {
    font-size: var(--alloy-font-size-row);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  .pick-source {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
  }

  .source-icon {
    display: inline-flex;
    flex-shrink: 0;
    align-items: center;
    color: inherit;
    opacity: 0.8;
  }

  .pick-network {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    font-size: var(--alloy-font-size-meta);
    color: var(--alloy-tint-mint-text-secondary);
  }

  .pick-meta {
    flex-shrink: 0;
    font-size: var(--alloy-font-size-meta);
    color: var(--alloy-tint-mint-text-secondary);
  }

  .count {
    min-width: 24px;
    padding: 2px var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-tint-mint-control);
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-semibold);
    text-align: center;
    color: var(--alloy-tint-mint-text);
  }

  .draft {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-2);
    width: 100%;
    margin: 0;
    padding: var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-tint-coral-control);
    color: var(--alloy-tint-coral-text);
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    .draft:hover {
      /* A neutral wash of the card's own ink: mixing 40% solid currentColor into the fill drops
         the secondary text under 4.5:1 in every theme. */
      background: color-mix(in srgb, currentColor 10%, var(--alloy-tint-coral-control));
    }
  }

  .draft-head {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    min-width: 0;
  }

  .draft-name {
    flex: 1;
    font-size: var(--alloy-font-size-row);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  .draft-text {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    overflow: hidden;
    font-size: var(--alloy-font-size-row);
    color: var(--alloy-tint-coral-text-secondary);
    overflow-wrap: anywhere;
  }

  .manage {
    flex-shrink: 0;
    min-height: var(--alloy-layout-control-height);
    padding: 0 var(--alloy-spacing-scale-4);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-tint-sky-control);
    color: var(--alloy-tint-sky-text);
    font: inherit;
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-semibold);
    cursor: pointer;
  }

  @media (hover: hover) {
    .manage:hover {
      background: color-mix(in srgb, currentColor 10%, var(--alloy-tint-sky-control));
    }
  }

  .account-list {
    grid-template-columns: 1fr;
  }

  .account-row {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    min-width: 0;
    padding: var(--alloy-spacing-scale-2) 0;
    border-top: 1px solid color-mix(in srgb, var(--alloy-tint-sky-text) 12%, transparent);
  }

  .account-row:first-child {
    border-top: 0;
  }

  .account-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    width: 36px;
    height: 36px;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-tint-sky-control);
    color: var(--alloy-tint-sky-text);
  }

  .account-main {
    flex: 1;
    min-width: 0;
  }

  .account-name {
    display: block;
    font-size: var(--alloy-font-size-row);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  .status {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    flex-shrink: 0;
    font-size: var(--alloy-font-size-meta);
    color: var(--alloy-tint-sky-text-secondary);
  }

  .status-dot {
    width: 8px;
    height: 8px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-status-success);
  }

  .status.is-off .status-dot {
    background: var(--alloy-color-status-warning);
  }

  @media (max-width: 899px) {
    .start {
      width: 100%;
      padding: var(--alloy-spacing-scale-3);
    }

    .top {
      flex-wrap: wrap;
    }

    .card {
      padding: var(--alloy-spacing-scale-4);
    }

    .card-head {
      flex-direction: column;
      align-items: stretch;
    }

    .card-head :global(.hero-open) {
      width: 100%;
    }

    .unread-list,
    .recent-list,
    .draft-list {
      grid-template-columns: 1fr;
    }

    .pick {
      min-height: var(--alloy-touch-target, 44px);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .jump,
    .pick,
    .draft {
      transition: none;
    }
  }
</style>
