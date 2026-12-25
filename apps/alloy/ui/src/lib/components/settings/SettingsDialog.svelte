<script lang="ts">
  import { untrack, type Component } from 'svelte';
  import {
    Icon,
    X,
    ChevronLeft,
    ChevronRight,
    User,
    ShieldCheck,
    Palette,
    Bell,
    SlidersHorizontal,
    Info,
  } from '$lib/icons';
  import { pushBack } from '$lib/platform/backstack';
  import { handleModalTabKey } from '$lib/platform/focusTrap';
  import { portal } from '$lib/platform/portal';
  import { session } from '$lib/stores/session.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import {
    capabilities,
    currentEnv,
    filterSettingsGroups,
    SETTINGS_GROUPS_DEF,
    type RawSettingsGroup,
    type SettingsSectionId,
  } from '$lib/platform/capabilities';
  import { cachedImport } from '$lib/platform/lazyComponent';
  import { IconButton } from '../common';
  import SettingGroup from './controls/SettingGroup.svelte';

  const loadAccount = cachedImport(() => import('./sections/Account.svelte'));
  const loadNetworks = cachedImport(() => import('./sections/Networks.svelte'));
  const loadAppearance = cachedImport(() => import('./sections/Appearance.svelte'));
  const loadNotifications = cachedImport(() => import('./sections/Notifications.svelte'));
  const loadPreferences = cachedImport(() => import('./sections/Preferences.svelte'));
  const loadKeyboard = cachedImport(() => import('./sections/Keyboard.svelte'));
  const loadSidebarPrefs = cachedImport(() => import('./sections/SidebarPrefs.svelte'));
  const loadSecurityPrivacy = cachedImport(() => import('./sections/SecurityPrivacy.svelte'));
  const loadStorageArchive = cachedImport(() => import('./sections/StorageArchive.svelte'));
  const loadHelpAbout = cachedImport(() => import('./sections/HelpAbout.svelte'));
  const loadTags = cachedImport(() => import('./sections/Tags.svelte'));
  const loadPermissions = cachedImport(() => import('./sections/Permissions.svelte'));
  const loadDebug = cachedImport(() => import('./sections/Debug.svelte'));
  const loadDevicesSyncLive = cachedImport(() => import('./sync/DevicesSyncLive.svelte'));

  import { t } from '$lib/i18n';
  interface Props {
    open: boolean;
    onclose: () => void;
    /** Page to show when the settings view opens (for example 'tags' from the room list's tag menu). */
    initialSection?: SettingsSectionId;
  }
  let { open, onclose, initialSection }: Props = $props();

  /**
   * Devices & Sync is a section of its own, contributed here rather than through
   * `SETTINGS_GROUPS_DEF` so this slice does not have to widen the shared section-id union. It sits
   * under Security & Privacy in the user-settings group.
   */
  const DEVICES_SYNC = 'devices-sync' as const;
  type Section = SettingsSectionId | typeof DEVICES_SYNC;

  type NavIcon = Component<{ size?: number; strokeWidth?: number; class?: string }>;

  const CANONICAL_SECTIONS: ReadonlySet<SettingsSectionId> = new Set([
    'account',
    'security-privacy',
    'appearance',
    'notifications',
    'preferences',
    'help-about',
  ]);

  const NAV_ICONS: Partial<Record<SettingsSectionId, { icon: NavIcon; phoneIcon?: NavIcon }>> = {
    account: { icon: User },
    'security-privacy': { icon: ShieldCheck },
    appearance: { icon: Palette },
    notifications: { icon: Bell },
    preferences: { icon: SlidersHorizontal },
    'help-about': { icon: Info },
  };

  /** Maps legacy section IDs to their consolidated parent so deep links continue to work. */
  function normalizeSection(id: Section): Section {
    switch (id) {
      case 'networks':
        return 'account';
      case 'sidebar':
        return 'appearance';
      case 'permissions':
        return 'notifications';
      case 'tags':
        return 'preferences';
      case 'keyboard':
      case 'debug':
        return 'help-about';
      default:
        return id;
    }
  }

  const GROUPS: RawSettingsGroup<NavIcon>[] = SETTINGS_GROUPS_DEF.map((group) => ({
    ...group,
    items: group.items
      .filter((item) => CANONICAL_SECTIONS.has(item.id))
      .map((item) => ({
        ...item,
        icon: NAV_ICONS[item.id]?.icon,
        phoneIcon: NAV_ICONS[item.id]?.phoneIcon,
      })),
  })).filter((group) => group.items.length > 0);

  const caps = $derived(capabilities(currentEnv(viewport.isPhone)));
  const visibleGroups = $derived(filterSettingsGroups(GROUPS, caps));

  // Nav groups are the platform-filtered ones plus the locally contributed Devices & Sync page.
  const navGroups = $derived.by(() => {
    const groups: { label: string; items: { id: Section; label: string; icon?: NavIcon }[] }[] =
      visibleGroups.map((group) => ({
        label: group.label,
        items: group.items.map((item) => ({ id: item.id, label: item.label, icon: item.icon })),
      }));
    const devices = {
      id: DEVICES_SYNC,
      label: t('settings-devices-sync'),
      icon: ShieldCheck,
    };
    const user = groups.find((group) =>
      group.items.some((entry) => entry.id === 'security-privacy')
    );
    if (user) {
      const at = user.items.findIndex((entry) => entry.id === 'security-privacy');
      user.items.splice(at + 1, 0, devices);
    } else if (groups.length > 0) {
      groups[0].items.push(devices);
    } else {
      groups.push({ label: '', items: [devices] });
    }
    return groups;
  });
  const allSections = $derived(navGroups.flatMap((group) => group.items));

  let section = $state<Section>('account');

  // If the stored section is no longer available after a viewport change, fall back to the first available section.
  $effect(() => {
    if (allSections.length > 0 && !allSections.some((item) => item.id === section)) {
      section = allSections[0].id;
    }
  });

  const sectionLabel = $derived(allSections.find((item) => item.id === section)?.label ?? '');
  let mobileView = $state<'nav' | 'content'>('nav');

  function openSection(id: Section) {
    section = normalizeSection(id);
    mobileView = 'content';
  }

  // Android Back closes settings; inside a section on phone it first returns to the section list.
  $effect(() => {
    if (!open) return;
    const rawTarget = initialSection;
    const target = rawTarget ? normalizeSection(rawTarget) : undefined;
    if (target && untrack(() => allSections).some((item) => item.id === target)) {
      section = target;
      mobileView = 'content';
    } else {
      mobileView = 'nav';
    }
    return pushBack(() => onclose());
  });
  $effect(() => {
    if (!open || mobileView !== 'content') return;
    return pushBack(() => (mobileView = 'nav'));
  });
  let panel: HTMLElement | undefined = $state();

  // Move focus into the page/dialog on open and return it to the opener on close.
  $effect(() => {
    if (!open) return;
    const returnTo = document.activeElement as HTMLElement | null;
    untrack(() => panel)?.focus();
    return () => returnTo?.focus?.();
  });

  // Escape closes on both desktop and phones. Tab trapping runs ONLY on phones (full-screen modal);
  // on desktop (>= 900px) the navigation rail beside the page stays visible and keyboard-reachable.
  $effect(() => {
    if (!open) return;
    function onKey(e: KeyboardEvent) {
      if (session.addingAccount) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onclose();
        return;
      }
      if (viewport.isPhone && e.key === 'Tab' && handleModalTabKey(e, panel, document.activeElement)) {
        e.preventDefault();
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });
</script>

{#if open}
  <div
    class="settings-surface"
    class:is-phone={viewport.isPhone}
    data-settings-page
    use:portal
  >
    <div
      class="panel"
      data-view={mobileView}
      role="dialog"
      aria-modal={viewport.isPhone ? 'true' : undefined}
      aria-labelledby="settings-title"
      tabindex="-1"
      bind:this={panel}
    >
      <nav class="nav" aria-labelledby="settings-title">
        <header class="nav-header">
          <h1 id="settings-title" class="nav-title">{t('common-settings')}</h1>
          <IconButton
            class="nav-close"
            icon={X}
            ariaLabel={t('settings-dialog-close-settings')}
            title={t('settings-dialog-close-settings')}
            onclick={onclose}
          />
        </header>

        {#each navGroups as group (group.label)}
          <div class="group">
            {#if group.label}
              <h2 class="group-label">{group.label}</h2>
            {/if}
            {#each group.items as item (item.id)}
              <button
                type="button"
                class="nav-item"
                aria-current={section === item.id ? 'page' : undefined}
                onclick={() => openSection(item.id)}
              >
                {#if item.icon}
                  <span class="nav-icon" aria-hidden="true"><Icon icon={item.icon} size={20} /></span>
                {/if}
                <span class="nav-label">{item.label}</span>
                <span class="nav-chevron" aria-hidden="true"><Icon icon={ChevronRight} size={20} /></span>
              </button>
            {/each}
          </div>
        {/each}
      </nav>

      <div class="content" role="region" aria-labelledby="settings-section-title">
        <header class="mobile-header">
          <IconButton
            class="back"
            icon={ChevronLeft}
            ariaLabel={t('settings-dialog-back-to-settings')}
            title={t('settings-dialog-back-to-settings')}
            onclick={() => (mobileView = 'nav')}
          />
          <h2 class="mobile-header-title">{sectionLabel}</h2>
        </header>

        <div class="scroll">
          <div class="column">
            <header class="column-header">
              <h2 id="settings-section-title" class="section-heading">{sectionLabel}</h2>
              <IconButton
                class="close"
                icon={X}
                ariaLabel={t('settings-dialog-close-settings')}
                title={t('settings-dialog-close-settings')}
                onclick={onclose}
              />
            </header>

            {#if section === 'account'}
              {#await loadAccount() then Account}
                <Account {onclose} />
              {/await}
              {#await loadNetworks() then Networks}
                <Networks />
              {/await}
            {:else if section === 'security-privacy'}
              {#await loadSecurityPrivacy() then SecurityPrivacy}
                <SecurityPrivacy />
              {/await}
              {#await loadStorageArchive() then StorageArchive}
                <StorageArchive />
              {/await}
            {:else if section === 'devices-sync'}
              {#await loadDevicesSyncLive() then DevicesSyncLive}
                <DevicesSyncLive />
              {/await}
            {:else if section === 'appearance'}
              {#await loadAppearance() then Appearance}
                <Appearance />
              {/await}
              {#await loadSidebarPrefs() then SidebarPrefs}
                <SidebarPrefs />
              {/await}
            {:else if section === 'notifications'}
              {#await loadNotifications() then Notifications}
                <Notifications onOpenPermissions={() => openSection('notifications')} />
              {/await}
              {#await loadPermissions() then Permissions}
                <Permissions />
              {/await}
            {:else if section === 'preferences'}
              {#await loadPreferences() then Preferences}
                <Preferences />
              {/await}
              <SettingGroup title={t('sidebar-tags')}>
                {#await loadTags() then Tags}
                  <Tags />
                {/await}
              </SettingGroup>
            {:else}
              {#if caps.keyboardShortcuts}
                {#await loadKeyboard() then Keyboard}
                  <Keyboard />
                {/await}
              {/if}
              {#await loadHelpAbout() then HelpAbout}
                <HelpAbout />
              {/await}
              {#await loadDebug() then Debug}
                <Debug />
              {/await}
            {/if}
          </div>
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  /* Desktop (>= 900px): page covering everything right of the navigation rail on the shell canvas,
     with no scrim and no window-style dialog frame so the rail remains visible and clickable.
     The left edge is the shell grid's own rail column — window margin, then the rail width — so it
     starts where the rail's column ends instead of under the rail's active pill. */
  .settings-surface {
    position: fixed;
    top: 0;
    right: 0;
    bottom: 0;
    left: calc(
      var(--alloy-safe-area-left) + var(--alloy-shell-gap) + var(--alloy-layout-rail-width)
    );
    z-index: var(--alloy-z-modal);
    display: flex;
    background: var(--alloy-shell-canvas);
    padding-top: max(0px, calc(var(--alloy-titlebar-lights-inset) / 4));
  }

  .panel {
    display: flex;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    background: transparent;
    outline: none;
  }

  /* Quiet section navigation at the left on canvas. */
  .nav {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-2);
    width: 224px;
    min-height: 0;
    flex-shrink: 0;
    padding: var(--alloy-spacing-scale-5) var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-6);
    overflow-y: auto;
    overscroll-behavior: contain;
    -webkit-overflow-scrolling: touch;
    touch-action: pan-y;
    background: transparent;
  }

  .nav-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
    padding: 0 var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-2);
  }

  .nav-title {
    margin: 0;
    min-width: 0;
    overflow: hidden;
    font-size: var(--alloy-typography-size-xl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.02em;
    white-space: nowrap;
    text-overflow: ellipsis;
    color: var(--alloy-color-text-primary);
  }

  .group {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .group + .group {
    margin-top: var(--alloy-spacing-scale-2);
  }

  .group-label {
    margin: 0;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-semibold);
    color: var(--alloy-color-text-muted);
  }

  .nav-item {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    width: 100%;
    min-height: var(--alloy-layout-control-height);
    margin: 0;
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    font: inherit;
    font-size: var(--alloy-font-size-row);
    font-weight: var(--alloy-typography-weight-medium);
    text-align: left;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-fluent);
  }

  @media (hover: hover) {
    .nav-item:hover {
      background: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }

  .nav-item:active {
    background: var(--alloy-nav-active-surface);
    color: var(--alloy-color-text-primary);
  }

  .nav-item[aria-current='page'] {
    background: var(--alloy-nav-active-surface);
    color: var(--alloy-color-text-primary);
    font-weight: var(--alloy-typography-weight-semibold);
  }

  .nav-item[aria-current='page']::before {
    content: '';
    position: absolute;
    left: 0;
    top: 50%;
    width: 3px;
    height: 18px;
    transform: translateY(-50%);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-nav-indicator);
  }

  .nav-icon {
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
    color: inherit;
  }

  .nav-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nav-chevron {
    display: none;
    flex-shrink: 0;
    color: var(--alloy-color-text-muted);
  }

  .nav-item:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }

  .content {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
    flex-direction: column;
    overscroll-behavior: contain;
    touch-action: pan-y;
    background: transparent;
  }

  .mobile-header,
  .nav-header :global(.nav-close) {
    display: none;
  }

  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overscroll-behavior: contain;
    -webkit-overflow-scrolling: touch;
    touch-action: pan-y;
    padding: var(--alloy-spacing-scale-5) var(--alloy-spacing-scale-6) var(--alloy-spacing-scale-7);
  }

  /* One comfortable centred reading column (~720px) of rounded cards. */
  .column {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-shell-gap);
    width: 100%;
    max-width: 720px;
    margin-inline: auto;
  }

  .column-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-3);
    padding: var(--alloy-spacing-scale-1) 0 var(--alloy-spacing-scale-2);
  }

  .section-heading {
    flex: 1;
    min-width: 0;
    margin: 0;
    font-size: var(--alloy-typography-size-xxl);
    font-weight: var(--alloy-typography-weight-bold);
    letter-spacing: -0.025em;
    line-height: var(--alloy-typography-line-height-tight);
    color: var(--alloy-color-text-primary);
    overflow-wrap: anywhere;
  }

  /* Phones (<= 899px): full-screen drill-down in Copper Fluent card look. */
  @media (max-width: 899px) {
    .settings-surface {
      left: 0;
      padding: 0;
    }

    .panel {
      height: 100dvh;
      max-height: 100dvh;
      padding: var(--alloy-safe-area-top) var(--alloy-safe-area-right) 0 var(--alloy-safe-area-left);
    }

    .nav {
      width: 100%;
      padding: 0 var(--alloy-shell-gap) calc(var(--alloy-spacing-scale-5) + var(--alloy-safe-area-bottom));
    }

    .nav-header {
      min-height: var(--alloy-layout-header-height);
      padding: 0 var(--alloy-spacing-scale-1);
    }

    .nav-header :global(.nav-close) {
      display: inline-flex;
    }

    .group {
      padding: var(--alloy-spacing-scale-2);
      border-radius: var(--alloy-card-radius);
      background: var(--alloy-card-surface);
    }

    .group + .group {
      margin-top: var(--alloy-shell-gap);
    }

    .group-label {
      padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-1);
    }

    .nav-item {
      gap: var(--alloy-spacing-scale-3);
      min-height: 48px;
      padding: 0 var(--alloy-spacing-scale-3);
      color: var(--alloy-color-text-primary);
    }

    .nav-item[aria-current='page'] {
      background: transparent;
    }

    .nav-item[aria-current='page']::before {
      display: none;
    }

    .nav-chevron {
      display: inline-flex;
    }

    .panel[data-view='nav'] .content {
      display: none;
    }

    .panel[data-view='content'] .nav {
      display: none;
    }

    .mobile-header {
      display: flex;
      align-items: center;
      gap: var(--alloy-spacing-scale-2);
      min-height: var(--alloy-layout-header-height);
      padding: 0 var(--alloy-spacing-scale-3);
      flex-shrink: 0;
    }

    .mobile-header-title {
      flex: 1;
      min-width: 0;
      margin: 0;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
      font-size: var(--alloy-typography-size-xl);
      font-weight: var(--alloy-typography-weight-bold);
      color: var(--alloy-color-text-primary);
    }

    .column-header {
      display: none;
    }

    .scroll {
      padding: var(--alloy-spacing-scale-2) var(--alloy-shell-gap)
        calc(var(--alloy-spacing-scale-5) + var(--alloy-safe-area-bottom));
    }

    .column {
      max-width: none;
    }
  }
</style>
