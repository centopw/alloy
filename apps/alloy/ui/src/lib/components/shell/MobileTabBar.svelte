<script lang="ts">
  import { Badge } from '../common';
  import { Icon, MessageSquare, Moon, Settings, Sun } from '$lib/icons';
  import { themeStore } from '$lib/theme/theme.svelte';

  import { t } from '$lib/i18n';
  // Two destinations plus the theme switch: a phone shows one pane at a time, so the bar carries
  // the chat list, the settings menu and the one appearance toggle the rail shows on desktop.
  type Tab = 'chats' | 'settings';

  let {
    active,
    onchats,
    onsettings,
    unread = 0,
  }: {
    active: Tab;
    onchats?: () => void;
    onsettings?: () => void;
    unread?: number;
  } = $props();

  const badge = $derived(unread > 99 ? '99+' : String(unread));
  const chatsLabel = $derived(
    unread > 0 ? t('mobile-tab-bar-chats-with-unread', { count: badge }) : t('mobile-tab-bar-chats')
  );
  const isDark = $derived(themeStore.themeMode !== 'light');

  function toggleTheme() {
    themeStore.setDarkMode(!isDark);
  }
</script>

<nav class="tabbar" aria-label={t('mobile-tab-bar-primary')}>
  <button
    type="button"
    class="tab"
    class:active={active === 'chats'}
    aria-current={active === 'chats' ? 'page' : undefined}
    onclick={() => onchats?.()}
  >
    <span class="glyph">
      <Icon icon={MessageSquare} size={24} />
      {#if unread > 0}
        <Badge count={unread} class="tab-badge" aria-hidden="true" />
      {/if}
    </span>
    <span class="label">{t('mobile-tab-bar-chats')}</span>
    {#if unread > 0}
      <span class="sr-only">, {chatsLabel.replace(/^[^,]*, /, '')}</span>
    {/if}
  </button>
  <button
    type="button"
    class="tab"
    class:active={active === 'settings'}
    aria-current={active === 'settings' ? 'page' : undefined}
    onclick={() => onsettings?.()}
  >
    <span class="glyph"><Icon icon={Settings} size={24} /></span>
    <span class="label">{t('common-settings')}</span>
  </button>
  <button type="button" class="tab" aria-pressed={isDark} onclick={toggleTheme}>
    <span class="glyph"><Icon icon={isDark ? Sun : Moon} size={24} /></span>
    <span class="label">{t('rail-theme')}</span>
  </button>
</nav>

<style>
  .tabbar {
    display: flex;
    /* Full width of the list card above it, on the canvas like the other phone cards. */
    flex: 0 0 auto;
    width: 100%;
    box-sizing: border-box;
    height: 72px;
    margin-bottom: calc(var(--alloy-shell-gap) + var(--alloy-safe-area-bottom));
    padding: var(--alloy-spacing-scale-2);
    border: 0;
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-segment-track);
  }

  .tab {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 2px;
    /* The bottom inset is the active tab's copper bar: it sits under the label, never on it. */
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-2);
    border: 0;
    border-radius: var(--alloy-radii-lg);
    background: transparent;
    color: var(--alloy-color-text-muted);
    font: inherit;
    cursor: pointer;
    -webkit-tap-highlight-color: transparent;
  }

  .tab.active {
    background: var(--alloy-segment-thumb);
    color: var(--alloy-color-text-primary);
  }

  /* The active tab keeps a short copper bar under the label, matching the preview. It lives in the
     padding reserved below the label, so it never touches the text. */
  .tab.active::after {
    content: '';
    position: absolute;
    bottom: 2px;
    width: 18px;
    height: 3px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-nav-indicator);
  }

  .glyph {
    position: relative;
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    border-radius: var(--alloy-radii-full);
    transition: background-color 90ms var(--alloy-motion-easing-fluent);
  }

  .label {
    font-size: var(--alloy-font-size-meta);
    font-weight: var(--alloy-typography-weight-medium);
    line-height: 1;
  }

  /* Beside the glyph, not on it: a 20px count pill over a 24px icon hides its top corner. */
  :global(.tab-badge) {
    position: absolute;
    top: 0;
    left: calc(100% - 3px);
  }

  @media (hover: hover) {
    .tab:hover {
      color: var(--alloy-color-text-primary);
    }
  }

  /* Pressed state: the platform flash is off, so a tap needs its own acknowledgement. Transient
     only — the active pill and copper bar are what say which page is current. */
  .tab:active .glyph {
    background: color-mix(in srgb, var(--alloy-color-accent-primary) 10%, transparent);
    transition-duration: 90ms;
  }
  .tab:active .label {
    color: var(--alloy-color-text-primary);
  }

  .tab:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
  }

  .sr-only {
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
