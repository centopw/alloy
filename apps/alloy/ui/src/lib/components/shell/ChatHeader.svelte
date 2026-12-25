<script lang="ts">
  import type { RoomSummary } from '$lib/generated/protocol';
  import { Avatar } from '../common';
  import Icon from '$lib/icons/Icon.svelte';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import { CheckCheck, ChevronLeft, Info, Search, Users } from '$lib/icons';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { shortcutLabel } from '$lib/platform/shortcuts';
  import type { MenuItem } from '$lib/stores/contextmenu.svelte';
  import { membersStore } from '$lib/stores/members.svelte';
  import { networkName, roomsStore, roomTitle } from '$lib/stores/rooms.svelte';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';
  import { ui } from '$lib/stores/ui.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { copyItems } from './roomMenus';
  import { forumTopicCount } from './forumTopics';

  import { t } from '$lib/i18n';
  interface Props {
    room: RoomSummary;
    onback?: () => void;
  }
  let { room, onback }: Props = $props();

  const roomId = $derived(room.id);
  const title = $derived(roomTitle(room));
  const phone = $derived(viewport.isPhone);
  const details = $derived(membersStore.detailsOf(roomId));
  const memberCount = $derived(
    details?.member_count ?? (membersStore.membersOf(roomId).length || null)
  );
  // Phones have no inline subtitle on the title row, so the second line carries the member count.
  // A topic shows its forum as the subtitle, so the header reads as a breadcrumb: topic over forum.
  const forum = $derived(room.parent_id ? roomsStore.rooms.find((r) => r.id === room.parent_id) ?? null : null);
  // A forum is a container with no messages and no member list of its own: its count is its topics.
  const topicCount = $derived(room.is_forum ? forumTopicCount(roomsStore.rooms, roomId) : 0);
  const subtitle = $derived(
    forum
      ? roomTitle(forum)
      : room.is_forum
        ? t('forum-topic-count', { count: topicCount })
        : memberCount === null
          ? null
          : t('chat-header-member-count', { count: memberCount })
  );
  const searchShortcut = shortcutLabel('F');
  let avatarSrc = $state<string | null>(null);

  $effect(() => {
    const source = room.avatar;
    let cancelled = false;
    avatarSrc = null;
    void resolveAvatar(source, 44).then((url) => {
      if (!cancelled) avatarSrc = url;
    });
    return () => {
      cancelled = true;
    };
  });

  function headerMenu(): MenuItem[] {
    // A forum holds no messages, so searching inside it would always come back empty.
    const search: MenuItem = {
      id: 'search',
      label: t('chat-header-search-in-room'),
      icon: Search,
      shortcut: searchShortcut,
      onselect: () => ui.openRoomSearch(),
    };
    return [
      { id: 'details', label: t('common-room-details'), icon: Info, onselect: () => ui.openRoomInfo('info') },
      ...(room.is_forum ? [] : [search]),
      { separator: true },
      ...copyItems(room),
      { separator: true },
      {
        id: 'mark-read',
        label: t('common-mark-as-read'),
        icon: CheckCheck,
        disabled: roomsStore.unreadOf(room) === 0,
        onselect: () => roomsStore.markRead(roomId),
      },
    ];
  }

  // The member count and kind live in the room details, which may not have loaded yet. A forum has
  // no member list, only topics, so there is nothing to load for it.
  $effect(() => {
    if (room.is_forum) return;
    void membersStore.loadDetails(roomId).catch(() => {
      /* the header simply shows no member count */
    });
  });
</script>

{#snippet avatarEl()}
  <Avatar userId={roomId} displayName={title} src={avatarSrc} size={44} shape="circle" decorative />
{/snippet}

<header class="head" data-tauri-drag-region use:contextmenu={headerMenu}>
  <button type="button" class="icon back" aria-label={t('chat-header-back-to-rooms')} onclick={() => onback?.()} use:contextmenu={() => [{ id: 'back', label: t('chat-header-back-to-rooms'), icon: ChevronLeft, onselect: () => onback?.() }]}>
    <Icon icon={ChevronLeft} size={20} />
  </button>
  <h1 class="heading" tabindex="-1" data-chat-entry data-tauri-drag-region>
    <button
      type="button"
      class="identity"
      data-tooltip={t('chat-header-room-info-2')}
      onclick={() => ui.toggleRoomInfo()}
    >
      <span class="avatar-slot">{@render avatarEl()}</span>
      <!-- The identity is one block: the large bold name, then the network + member/topic meta
           directly under it, so both lines share a left edge on every viewport. -->
      <span class="identity-text">
        <span class="title">{title}</span>
        <span class="meta">
          <!-- Source identification (ADR 0023): the platform's own glyph beside its name. The glyph
               is decorative — the name is the label, so assistive tech announces the source once. -->
          <span class="net" data-network={room.network}>
            <span class="net-icon" aria-hidden="true">
              <NetworkIcon network={room.network} label={networkName(room.network)} size={13} />
            </span>
            <span class="net-name">{networkName(room.network)}</span>
          </span>
          {#if subtitle}
            <span class="meta-sep" aria-hidden="true">·</span>
            <!-- A topic reads topic over forum; a forum shows its topic count instead. -->
            <span class="sub">{subtitle}</span>
          {/if}
        </span>
      </span>
      <span class="sr-only">, {t('chat-header-room-info-2')}</span>
    </button>
  </h1>
  <div class="actions">
    <button
      type="button"
      class="icon"
      use:contextmenu={() => [{ id: 'details', label: t('common-room-details'), icon: Info, onselect: () => ui.toggleRoomInfo('info') }]}
      aria-label={t('chat-header-room-info-button')}
      aria-pressed={ui.roomInfoOpen && ui.roomInfoTab === 'info'}
      onclick={() => ui.toggleRoomInfo('info')}
    >
      <Icon icon={Info} size={20} />
    </button>
    {#if !phone}
    <button
      type="button"
      class="icon"
      use:contextmenu={() => [{ id: 'members', label: t('chat-header-show-members'), icon: Users, onselect: () => ui.toggleRoomInfo('members') }]}
      aria-label={t('chat-header-member-list')}
      aria-pressed={ui.roomInfoOpen && ui.roomInfoTab === 'members'}
      onclick={() => ui.toggleRoomInfo('members')}
    >
      <Icon icon={Users} size={20} />
    </button>
    {/if}
    {#if !room.is_forum}
      <button
        type="button"
        class="icon"
        use:contextmenu={() => [{ id: 'search', label: t('chat-header-search-in-room'), icon: Search, onselect: () => ui.openRoomSearch() }]}
        aria-label={t('chat-header-search-in-room')}
        data-tooltip={t('chat-header-search-in-room')}
        data-shortcut={searchShortcut}
        onclick={() => ui.openRoomSearch()}
      >
        <Icon icon={Search} size={20} />
      </button>
    {/if}
  </div>
</header>

<style>
  /* One row, one rail: the header starts where the conversation's bubbles start, so the identity,
     the pinned bar and the composer all share a left edge. No hairline under the header. */
  .head {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex-shrink: 0;
    min-width: 0;
    min-height: 64px;
    padding: var(--alloy-spacing-scale-3) var(--conversation-rail, var(--alloy-layout-gutter))
      var(--alloy-spacing-scale-2)
      max(var(--conversation-rail, var(--alloy-layout-gutter)), var(--chat-header-lead, 0px));
    background: transparent;
  }
  .heading {
    display: flex;
    flex: 1 1 0;
    min-width: 0;
    margin: 0;
    font-size: inherit;
    font-weight: inherit;
  }
  /* The heading takes programmatic focus when a phone opens a conversation. Left unstyled it kept
     the UA's blue ring, which reads as a foreign control in this shell: give it the copper ring the
     shell's other programmatic focus targets use, inset so it stays inside the header row. */
  .heading:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
    border-radius: var(--alloy-radii-sm);
  }
  /* The identity is a block: 44px avatar column and a two-line text column. It hugs its content so
     the rest of the `h1` stays a drag region and the window can still be moved from its header. */
  .identity {
    display: flex;
    flex: 0 1 auto;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    min-width: 0;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .avatar-slot {
    display: inline-flex;
    flex: none;
  }
  .identity-text {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    min-width: 0;
  }
  .identity:hover .title {
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .identity:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--alloy-typography-size-xl);
    font-weight: var(--alloy-typography-weight-bold);
    line-height: var(--alloy-typography-line-height-tight);
    letter-spacing: -0.02em;
    color: var(--alloy-color-text-primary);
  }
  /* Quiet single metadata line under the title: network glyph + name, optional dot + member count. */
  .meta {
    display: flex;
    align-items: center;
    gap: 6px; /* token-audit: optical spacing between network label, dot separator and count */
    min-width: 0;
    font-size: var(--alloy-typography-size-sm);
    line-height: var(--alloy-typography-line-height-tight);
    color: var(--alloy-color-text-secondary);
  }
  .net {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px; /* token-audit: optical spacing between the 13px source glyph and its label */
    color: var(--alloy-color-text-secondary);
    font-weight: var(--alloy-typography-weight-regular);
  }
  .net-icon {
    display: flex;
    flex: none;
    color: var(--alloy-color-text-secondary);
  }
  .net-icon :global(svg) {
    display: block;
  }
  .meta-sep {
    flex: none;
    color: var(--alloy-color-text-secondary);
  }
  /* The one subtitle: member count, topic's forum, or forum's topic count. */
  .sub {
    min-width: 0;
    margin: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--alloy-color-text-secondary);
    text-align: left;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    margin-left: auto;
    flex: none;
  }
  .icon {
    flex: none;
    display: grid;
    place-items: center;
    width: var(--alloy-layout-control-height);
    height: var(--alloy-layout-control-height);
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
    .icon:hover {
      background: var(--alloy-field-surface);
      color: var(--alloy-color-text-primary);
    }
  }
  .icon[aria-pressed='true'] {
    background: var(--alloy-nav-active-surface);
    color: var(--alloy-color-text-primary);
  }
  .icon:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  .back {
    display: none;
  }
  /* Narrow layouts show the room list as a separate pane, so the header needs a way back.
     Every control keeps the 44px touch target through --alloy-layout-control-height. */
  @media (max-width: 899px) {
    .back {
      display: grid;
    }
    .head {
      min-height: var(--alloy-layout-header-height);
      padding: var(--alloy-spacing-scale-2) var(--conversation-rail, var(--alloy-layout-gutter));
    }
    .identity {
      gap: var(--alloy-spacing-scale-2);
    }
  }
</style>
