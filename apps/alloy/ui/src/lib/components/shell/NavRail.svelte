<script lang="ts">
  import type { Component } from 'svelte';
  import { untrack } from 'svelte';
  import Badge from '../common/Badge.svelte';
  import Button from '../common/Button.svelte';
  import TagDialogs from '../tags/TagDialogs.svelte';
  import AlloyMark from '$lib/icons/AlloyMark.svelte';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import { Archive, Icon, Mail, MessageSquare, Moon, Settings, Sun, User, Users } from '$lib/icons';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { rovingTabStop, rovingTargetIndex } from '$lib/platform/rovingFocus';
  import type { Network } from '$lib/generated';
  import type { MenuItem } from '$lib/stores/contextmenu.svelte';
  import { networkName, ROOM_FILTERS, roomsStore, type RoomFilter } from '$lib/stores/rooms.svelte';
  import { displayTags, TAG_COLOUR_VARS } from '$lib/stores/tags';
  import { tags } from '$lib/stores/tags.svelte';
  import { themeStore } from '$lib/theme/theme.svelte';
  import type { SettingsSectionId } from '$lib/platform/capabilities';
  import { tagCounts as countRoomsPerTag, tagMenuItems } from './tagMenu';
  import { t } from '$lib/i18n';

  interface Props {
    /** True while the Settings view is open beside the rail. */
    settingsOpen?: boolean;
    /** Unread chat count shown beside the Unread view icon (capped at 99+). */
    unreadCount?: number;
    /** Clicking the Alloy mark opens the inbox overview (closes settings and deselects the chat). */
    onoverview?: () => void;
    /** Called whenever a view, network, or tag filter is chosen from the rail (closes settings). */
    onfilterchange?: () => void;
    /** Opens Settings (optionally to a specific section, e.g. 'tags' from the tag context menu). */
    onsettings?: (section?: SettingsSectionId) => void;
  }

  let {
    settingsOpen = false,
    unreadCount = 0,
    onoverview,
    onfilterchange,
    onsettings,
  }: Props = $props();

  type RailIcon = Component<{ size?: number; strokeWidth?: number; class?: string }>;

  const VIEW_ICONS: Record<RoomFilter, RailIcon> = {
    all: MessageSquare,
    unread: Mail,
    direct: User,
    rooms: Users,
    archive: Archive,
  };

  const NETWORK_ORDER: readonly Network[] = ['telegram', 'messenger'];

  let railEl: HTMLElement | undefined = $state();
  let tagDialogs = $state<ReturnType<typeof TagDialogs>>();
  let rovingId = $state<string | null>(null);
  let prevAccountCount = 0;

  /** Distinct networks present in the user's connected accounts, in stable display order. */
  const availableNetworks = $derived.by((): Network[] => {
    const present = new Set<Network>();
    for (const account of roomsStore.accounts) {
      present.add(account.network);
    }
    const ordered: Network[] = [];
    for (const net of NETWORK_ORDER) {
      if (present.has(net)) {
        ordered.push(net);
        present.delete(net);
      }
    }
    for (const net of present) ordered.push(net);
    return ordered;
  });

  /** Hide the network group unless the user has accounts on more than one network. */
  const showNetworks = $derived(availableNetworks.length > 1);

  const tagDefs = $derived(displayTags(tags.defs, roomsStore.rooms));
  const tagById = $derived(new Map(tagDefs.map((d) => [d.id, d] as const)));
  const tagCounts = $derived(countRoomsPerTag(roomsStore.rooms));

  // Clear a tag filter if that tag is deleted while active.
  $effect(() => {
    const activeTag = roomsStore.tagFilter;
    if (activeTag !== null && !tagById.has(activeTag)) {
      roomsStore.tagFilter = null;
    }
  });

  // Clear a network or account filter if its backing account is removed.
  $effect(() => {
    const count = roomsStore.accounts.length;
    untrack(() => {
      roomsStore.reconcileAccountFilters(prevAccountCount > 0);
      prevAccountCount = count;
    });
  });

  const isDark = $derived(themeStore.themeMode !== 'light');
  const cappedUnread = $derived(unreadCount > 99 ? '99+' : String(unreadCount));

  /** Ordered roving-tabindex identifiers matching the rendered focusable controls. */
  const rovingIds = $derived.by(() => {
    const ids: string[] = ['brand'];
    for (const f of ROOM_FILTERS) ids.push(`view:${f.value}`);
    if (showNetworks) {
      for (const net of availableNetworks) ids.push(`net:${net}`);
    }
    for (const def of tagDefs) ids.push(`tag:${def.id}`);
    ids.push('theme', 'settings');
    return ids;
  });

  const activeRovingId = $derived(settingsOpen ? 'settings' : `view:${roomsStore.filter}`);
  const rovingStopId = $derived(rovingTabStop(rovingIds, rovingId, activeRovingId));

  function onItemFocus(id: string) {
    rovingId = id;
  }

  function onItemKeydown(e: KeyboardEvent, id: string) {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    const next = rovingTargetIndex(rovingIds.length, rovingIds.indexOf(id), e.key);
    if (next === null) return;
    const targetId = rovingIds[next];
    if (!targetId) return;
    e.preventDefault();
    rovingId = targetId;
    const el = railEl?.querySelector<HTMLElement>(`[data-rail-id="${CSS.escape(targetId)}"]`);
    if (el) {
      el.focus();
      el.scrollIntoView({ block: 'nearest' });
    }
  }

  function selectView(view: RoomFilter) {
    roomsStore.filter = view;
    onfilterchange?.();
  }

  function toggleNetwork(net: Network) {
    roomsStore.networkFilter = roomsStore.networkFilter === net ? null : net;
    roomsStore.accountFilter = null;
    onfilterchange?.();
  }

  function toggleTag(id: string) {
    roomsStore.tagFilter = roomsStore.tagFilter === id ? null : id;
    onfilterchange?.();
  }

  function toggleTheme() {
    themeStore.setDarkMode(!isDark);
  }

  /** The shared tag menu, with the shared dialogs and this rail's Settings navigation. */
  function tagItems(id: string): MenuItem[] {
    return tagMenuItems(id, tagCounts, {
      onrename: (tagId) => tagDialogs?.rename(tagId),
      onmanage: () => onsettings?.('tags'),
      ondelete: (target) => tagDialogs?.remove(target),
    });
  }
</script>

<nav class="nav-rail" bind:this={railEl} aria-label={t('rail-navigation')}>
  <!-- macOS overlay title bar clearance: keeps traffic lights over empty draggable chrome and
       drops automatically in fullscreen or on other platforms. -->
  <div class="rail-drag-strip" data-tauri-drag-region aria-hidden="true"></div>

  <div class="rail-top">
    <Button
      variant="ghost"
      class="rail-brand"
      data-rail-id="brand"
      aria-label={t('brand-name')}
      data-tooltip={t('brand-name')}
      tabindex={rovingStopId === 'brand' ? 0 : -1}
      onfocus={() => onItemFocus('brand')}
      onkeydown={(e) => onItemKeydown(e, 'brand')}
      onclick={() => onoverview?.()}
    >
      <AlloyMark size={24} />
    </Button>

    <ul class="rail-group" aria-label={t('rail-views')}>
      {#each ROOM_FILTERS as view (view.value)}
        {@const itemId = `view:${view.value}`}
        {@const current = !settingsOpen && roomsStore.filter === view.value}
        <li>
          <Button
            variant="ghost"
            class="rail-item rail-item--view"
            data-rail-id={itemId}
            data-rail-view={view.value}
            aria-current={current ? 'page' : undefined}
            tabindex={rovingStopId === itemId ? 0 : -1}
            onfocus={() => onItemFocus(itemId)}
            onkeydown={(e) => onItemKeydown(e, itemId)}
            onclick={() => selectView(view.value)}
          >
            <span class="rail-icon-wrap">
              <Icon icon={VIEW_ICONS[view.value]} size={20} />
              {#if view.value === 'unread' && unreadCount > 0}
                <Badge count={unreadCount} variant="solid" max={99} class="rail-unread-badge" aria-hidden="true" />
              {/if}
            </span>
            <span class="rail-label">{view.label}</span>
            {#if view.value === 'unread' && unreadCount > 0}
              <span class="visually-hidden">, {cappedUnread} {t('sidebar-unread')}</span>
            {/if}
          </Button>
        </li>
      {/each}
    </ul>
  </div>

  <!-- Only the networks + tags middle region scrolls when the window is short or there are many tags. -->
  <div class="rail-middle">
    {#if showNetworks}
      <ul class="rail-group" aria-label={t('rail-networks')}>
        {#each availableNetworks as net (net)}
          {@const itemId = `net:${net}`}
          {@const pressed = roomsStore.networkFilter === net}
          <li>
            <Button
              variant="ghost"
              class="rail-item rail-item--toggle"
              data-rail-id={itemId}
              data-rail-network={net}
              aria-pressed={pressed}
              tabindex={rovingStopId === itemId ? 0 : -1}
              onfocus={() => onItemFocus(itemId)}
              onkeydown={(e) => onItemKeydown(e, itemId)}
              onclick={() => toggleNetwork(net)}
            >
              <span class="rail-icon-wrap" aria-hidden="true">
                <NetworkIcon network={net} label={networkName(net)} size={18} />
              </span>
              <span class="rail-label">{networkName(net)}</span>
            </Button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if tagDefs.length > 0}
      <ul class="rail-group" aria-label={t('rail-tags')}>
        {#each tagDefs as def (def.id)}
          {@const itemId = `tag:${def.id}`}
          {@const pressed = roomsStore.tagFilter === def.id}
          <li use:contextmenu={() => tagItems(def.id)}>
            <Button
              variant="ghost"
              class="rail-item rail-item--toggle rail-item--tag"
              data-rail-id={itemId}
              data-rail-tag={def.id}
              aria-pressed={pressed}
              data-tooltip={def.name.length > 9 ? t('sidebar-tags-label', { tags: def.name }) : undefined}
              tabindex={rovingStopId === itemId ? 0 : -1}
              onfocus={() => onItemFocus(itemId)}
              onkeydown={(e) => onItemKeydown(e, itemId)}
              onclick={() => toggleTag(def.id)}
            >
              <span
                class="rail-tag-dot"
                aria-hidden="true"
                style:background-color={TAG_COLOUR_VARS[def.colour ?? 'grey']}
              ></span>
              <span class="rail-label">{def.name}</span>
            </Button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>

  <div class="rail-bottom">
    <Button
      variant="ghost"
      class="rail-item"
      data-rail-id="theme"
      data-rail-theme
      aria-pressed={isDark}
      tabindex={rovingStopId === 'theme' ? 0 : -1}
      onfocus={() => onItemFocus('theme')}
      onkeydown={(e) => onItemKeydown(e, 'theme')}
      onclick={toggleTheme}
    >
      <span class="rail-icon-wrap">
        <Icon icon={isDark ? Sun : Moon} size={20} />
      </span>
      <span class="rail-label">{t('rail-theme')}</span>
    </Button>

    <Button
      variant="ghost"
      class="rail-item rail-item--view"
      data-rail-id="settings"
      data-rail-settings
      aria-current={settingsOpen ? 'page' : undefined}
      tabindex={rovingStopId === 'settings' ? 0 : -1}
      onfocus={() => onItemFocus('settings')}
      onkeydown={(e) => onItemKeydown(e, 'settings')}
      onclick={() => onsettings?.()}
    >
      <span class="rail-icon-wrap">
        <Icon icon={Settings} size={20} />
      </span>
      <span class="rail-label">{t('common-settings')}</span>
    </Button>
  </div>
</nav>

<TagDialogs bind:this={tagDialogs} />

<style>
  .nav-rail {
    width: var(--alloy-layout-rail-width);
    flex: 0 0 var(--alloy-layout-rail-width);
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: var(--alloy-spacing-scale-3);
    /* 6px horizontal inset leaves 76px items centred in the 88px canvas rail. */
    padding: var(--alloy-shell-gap) 6px; /* token-audit: 6px horizontal inset centres 76px items in 88px rail */
    background: var(--alloy-shell-canvas);
    color: var(--alloy-color-text-secondary);
    user-select: none;
    min-height: 0;
    overflow: hidden;
    box-sizing: border-box;
  }

  .rail-drag-strip {
    display: none;
    flex: none;
    height: calc(var(--alloy-titlebar-lights-inset) / 2);
  }

  :global(:root[data-titlebar='overlay']:not([data-fullscreen='true'])) .rail-drag-strip {
    display: block;
  }

  .rail-top {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex-shrink: 0;
  }

  /* The rail's controls are the shared Button; these global rules give it the rail's column
     layout (icon over label) instead of the control's default row. */
  :global(.nav-rail .rail-brand) {
    width: 48px;
    height: 40px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-primary);
    cursor: pointer;
    flex-shrink: 0;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    :global(.nav-rail .rail-brand:hover) {
      background: var(--alloy-color-surface-hover);
    }
  }

  .rail-middle {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-3);
    scrollbar-width: none;
  }

  .rail-middle::-webkit-scrollbar {
    display: none;
  }

  .rail-bottom {
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .rail-group {
    list-style: none;
    margin: 0;
    padding: 0;
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  :global(.nav-rail .rail-item) {
    position: relative;
    width: 100%;
    height: auto;
    min-height: 46px;
    padding: 5px var(--alloy-spacing-scale-1); /* token-audit: 5px vertical padding balances 46px rail item */
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-secondary);
    font-family: inherit;
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-regular);
    line-height: var(--alloy-typography-line-height-tight);
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 3px;
    cursor: pointer;
    scroll-margin: var(--alloy-spacing-scale-2);
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  :global(.nav-rail .rail-item--tag) {
    min-height: 40px;
    gap: var(--alloy-spacing-scale-1);
  }

  @media (hover: hover) {
    :global(.nav-rail .rail-item:hover) {
      background: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }

  :global(.nav-rail .rail-item:focus-visible),
  :global(.nav-rail .rail-brand:focus-visible) {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
  }

  /* Active View / Settings: subtle neutral fill + short copper indicator pill at start edge. */
  :global(.nav-rail .rail-item--view[aria-current='page']) {
    background: var(--alloy-nav-active-surface);
    color: var(--alloy-color-text-primary);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  :global(.nav-rail .rail-item--view::before) {
    content: '';
    position: absolute;
    inset-inline-start: 0;
    top: 50%;
    width: 3px;
    height: 20px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-nav-indicator);
    transform: translateY(-50%) scaleY(0);
    opacity: 0;
    transition:
      transform var(--alloy-motion-duration-normal) var(--alloy-motion-easing-fluent),
      opacity var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  :global(.nav-rail .rail-item--view[aria-current='page']::before) {
    transform: translateY(-50%) scaleY(1);
    opacity: 1;
  }

  /* Active Network / Tag toggle: subtle neutral fill without left pill. */
  :global(.nav-rail .rail-item--toggle[aria-pressed='true']) {
    background: var(--alloy-nav-active-surface);
    color: var(--alloy-color-text-primary);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  .rail-icon-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    flex-shrink: 0;
  }

  /* Unread badge sits beside the icon — strictly clear of the 20x20 icon box. */
  .rail-icon-wrap :global(.rail-unread-badge) {
    position: absolute;
    top: -4px;
    inset-inline-start: calc(100% + 2px);
    pointer-events: none;
  }

  .rail-label {
    font-size: var(--alloy-typography-size-xs);
    line-height: var(--alloy-typography-line-height-tight);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }

  .rail-tag-dot {
    width: 10px;
    height: 10px;
    border-radius: var(--alloy-radii-full);
    flex-shrink: 0;
  }

  .visually-hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
    border: 0;
  }
</style>
