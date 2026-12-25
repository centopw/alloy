<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import Sidebar from './Sidebar.svelte';
  import NavRail from './NavRail.svelte';
  import ChatHeader from './ChatHeader.svelte';
  import TopicsRail from './TopicsRail.svelte';
  import MobileTabBar from './MobileTabBar.svelte';
  import Timeline from '../timeline/Timeline.svelte';
  import Composer from '../composer/Composer.svelte';
  import UploadStrip from '../composer/UploadStrip.svelte';
  import SelectionBar from '../timeline/SelectionBar.svelte';
  import { timelineStore } from '$lib/stores/timeline.svelte';
  import { forwardStore } from '$lib/stores/forward.svelte';
  import { startMuteTimer } from '$lib/stores/muteTimer.svelte';
  import ResizeHandle from '../common/ResizeHandle.svelte';
  import Modal from '../common/Modal.svelte';
  import BottomSheet from '../common/BottomSheet.svelte';
  import {
    chatBackgroundPickerRoom,
    closeChatBackgroundPicker,
  } from '$lib/stores/chatBackground.svelte';
  import ConnectionBanner from './ConnectionBanner.svelte';
  import { connectivity } from '$lib/stores/connectivity.svelte';
  import { session } from '$lib/stores/session.svelte';
  import { client } from '$lib/ipc';
  import { pushBack } from '$lib/platform/backstack';
  import { capabilities, currentEnv, type SettingsSectionId } from '$lib/platform/capabilities';
  import { roomsStore, roomTitle } from '$lib/stores/rooms.svelte';
  import { tags } from '$lib/stores/tags.svelte';
  import { roomInfo } from '$lib/stores/roomInfo.svelte';
  import { layout, LAYOUT_LIMITS, SIDEBAR_RAIL_WIDTH } from '$lib/stores/layout.svelte';
  import { ui } from '$lib/stores/ui.svelte';
  import { stickerPanel } from '$lib/stores/stickerPanel.svelte';
  import { stickers } from '$lib/stores/stickers.svelte';
  import { prefs, installPrefsEffects } from '$lib/stores/prefs.svelte';
  import { notifier } from '$lib/stores/notifier.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { updatesStore } from '$lib/stores/updates.svelte';
  import { focusComposer, shouldFocusComposer } from '$lib/platform/typeToFocus';
  import { refreshStore } from '$lib/stores/refresh.svelte';
  import { cachedImport } from '$lib/platform/lazyComponent';
  import { listen } from '@tauri-apps/api/event';
  import { isTauriShell } from '$lib/platform/notify';
  import PermissionsGate from './PermissionsGate.svelte';
  import InboxStart from './InboxStart.svelte';
  import { focusChatEntry, focusRoomList, focusRoomRow, focusSkipTarget } from '$lib/platform/shellFocus';
  import { applyWindowTitle } from '$lib/platform/windowTitle';
  import { topicsOf } from './forumTopics';

  import { t } from '$lib/i18n';

  const loadRoomInfoPanel = cachedImport(() => import('./RoomInfoPanel.svelte'));
  const loadStickerPanel = cachedImport(() => import('../stickers/StickerPanel.svelte'));
  const loadCommandPalette = cachedImport(() => import('./CommandPalette.svelte'));
  const loadForwardDialog = cachedImport(() => import('../timeline/ForwardDialog.svelte'));
  const loadDeleteConfirm = cachedImport(() => import('../timeline/DeleteConfirm.svelte'));
  const loadChatBackground = cachedImport(
    () => import('../settings/controls/ChatBackground.svelte'),
  );
  const loadSettingsDialog = cachedImport(() => import('../settings/SettingsDialog.svelte'));
  const loadOnboarding = cachedImport(() => import('$lib/components/onboarding/Onboarding.svelte'));
  const loadChangelogDialog = cachedImport(
    () => import('$lib/components/updates/ChangelogDialog.svelte'),
  );
  const loadHud = cachedImport(() => import('../dev/Hud.svelte'));

  let paletteOpen = $state(false);
  let settingsOpen = $state(false);
  let settingsSection = $state<SettingsSectionId | undefined>();
  function openSettings(section?: SettingsSectionId) {
    settingsSection = section;
    settingsOpen = true;
  }
  let pane = $state<'list' | 'chat'>('list');
  // Focus bookkeeping for the phone's one-screen-at-a-time layout: the room the chat was opened
  // from (so Back can return to its row) and whether the window is focused (the window title only
  // carries the unread count while the app is in the background).
  let chatOriginId = $state<string | null>(null);
  let windowFocused = $state(typeof document === 'undefined' ? true : document.hasFocus());
  let hudVisible = $state(false);
  let innerWidth = $state(1280);
  // Active ResizeHandle drag: disables the shell grid transition so the column follows the pointer 1:1.
  let resizingHandle = $state<'sidebar' | 'details' | null>(null);
  const resizing = $derived(resizingHandle !== null);

  function endResize() {
    resizingHandle = null;
  }

  /** Tracks pointer drag lifecycle bubbling from a child ResizeHandle without modifying it. */
  function trackResize(node: HTMLElement, which: 'sidebar' | 'details') {
    const onDown = (e: PointerEvent) => {
      if (e.button === 0) resizingHandle = which;
    };
    const onEnd = () => {
      if (resizingHandle === which) resizingHandle = null;
    };
    node.addEventListener('pointerdown', onDown);
    node.addEventListener('pointerup', onEnd);
    node.addEventListener('pointercancel', onEnd);
    node.addEventListener('lostpointercapture', onEnd);
    return {
      destroy() {
        node.removeEventListener('pointerdown', onDown);
        node.removeEventListener('pointerup', onEnd);
        node.removeEventListener('pointercancel', onEnd);
        node.removeEventListener('lostpointercapture', onEnd);
        onEnd();
      },
    };
  }

  // ADR 0002 breakpoints: wide >= 1100px, medium 900-1099px, narrow < 900px.
  const breakpoint = $derived<'wide' | 'medium' | 'narrow'>(
    innerWidth >= 1100 ? 'wide' : innerWidth >= 900 ? 'medium' : 'narrow'
  );

  const active = $derived(roomsStore.active);
  const activeId = $derived(roomsStore.active?.id ?? null);

  // A forum is a container without messages of its own: the conversation belongs to one of its
  // topics, and the rail beside it lists the siblings. `forumId` is the forum the rail lists,
  // whether the forum itself or one of its topics is selected.
  const forumId = $derived(
    active ? (active.is_forum ? active.id : (active.parent_id ?? null)) : null
  );
  const railForum = $derived(
    forumId ? (roomsStore.rooms.find((r) => r.id === forumId) ?? null) : null
  );
  // Topics of the rail's forum, newest activity first; the redirect below and the forum's empty
  // state read the same list the rail renders.
  const railTopics = $derived(forumId ? topicsOf(roomsStore.rooms, forumId) : []);
  // Only a conversation accepts typed input: a forum itself has no composer, a topic does.
  const composerOpen = $derived(activeId !== null && !(active?.is_forum ?? false));

  // Phones (<= 899px) show one pane at a time and add a bottom tab bar.
  const phone = $derived(viewport.isPhone);
  // On desktop/medium the sticker panel shares the side slot with RoomInfoPanel; on phones it uses BottomSheet.
  const stickerSideOpen = $derived(!phone && activeId !== null && stickerPanel.isOpen);
  const infoOpen = $derived(activeId !== null && (ui.roomInfoOpen || stickerSideOpen));
  // Wide: a side column. Medium: a rounded overlay over the chat. Narrow: the same overlay, shown
  // only while a chat is open (the list pane has no chat).
  const infoMode = $derived<'column' | 'overlay' | 'none'>(
    !infoOpen
      ? 'none'
      : breakpoint === 'wide'
        ? 'column'
        : breakpoint === 'medium' || pane === 'chat'
          ? 'overlay'
          : 'none'
  );

  // Phone sticker BottomSheet expansion mirrors EmojiPickerHost.
  let stickerSearchFocused = $state(false);
  let stickerSearching = $state(false);
  let stickerSheetExpanded = $state(false);
  const isStickerSheetExpanded = $derived(
    phone && (stickerSearchFocused || stickerSearching || stickerSheetExpanded)
  );
  $effect(() => {
    if (!stickerPanel.isOpen) {
      stickerSearchFocused = false;
      stickerSearching = false;
      stickerSheetExpanded = false;
    }
  });
  const caps = $derived(capabilities(currentEnv(viewport.isPhone)));
  const tabActive = $derived<'chats' | 'settings'>(settingsOpen ? 'settings' : 'chats');
  // One count for the badge, the tab bar and the window title: the store's chat count, so a forum
  // counts once for its topics instead of once per topic (`unreadChatCount`).
  const unreadTotal = $derived(roomsStore.unreadChatCount);

  // Skip links: only offer a pane that is actually on screen. On phones the list and the
  // conversation replace each other, so the link to the hidden pane is not rendered at all. On
  // desktop the collapsed list becomes a compact avatar rail, so both panes stay on screen.
  const roomListVisible = $derived(!phone || pane === 'list');
  const conversationVisible = $derived(phone ? pane === 'chat' : true);
  const sidebarCompact = $derived(breakpoint !== 'narrow' && layout.sidebarCollapsed);

  // The room menu opens one chat's background picker at a time; the dialog lives in the shell so it
  // sits above the panes and keeps the phone sheet behaviour of every other dialog.
  const backgroundPickerId = $derived(chatBackgroundPickerRoom());
  const backgroundPickerTitle = $derived.by(() => {
    const room = backgroundPickerId
      ? roomsStore.rooms.find((r) => r.id === backgroundPickerId)
      : undefined;
    return room
      ? t('chat-background-for-chat', { room: roomTitle(room) })
      : t('chat-background-title');
  });

  // The window/task-switcher title names the open room and shows the unread chat count only while
  // the app is in the background (a focused window already shows its badges).
  $effect(() => {
    if (typeof document === 'undefined') return;
    applyWindowTitle({
      roomName: active ? roomTitle(active) : null,
      unreadCount: unreadTotal,
      focused: windowFocused,
      appName: t('brand-name'),
    });
  });

  function showChats() {
    settingsOpen = false;
  }

  /** The rail's Alloy mark: back to the start pane, with settings closed and no chat selected. */
  function openOverview() {
    settingsOpen = false;
    paletteOpen = false;
    roomsStore.select(null);
    if (breakpoint === 'narrow') pane = 'list';
  }

  onMount(() => {
    // The window title carries unread messages only while the window is in the background.
    const syncWindowFocus = () => {
      windowFocused = document.hasFocus() && !document.hidden;
    };
    syncWindowFocus();
    window.addEventListener('focus', syncWindowFocus);
    window.addEventListener('blur', syncWindowFocus);
    document.addEventListener('visibilitychange', syncWindowFocus);
    const teardownPrefs = installPrefsEffects();
    void prefs.load();
    void roomsStore.start();
    const stopUpdates = updatesStore.start();
    void tags.load();
    notifier.start();
    // Notification clicks name the chat to open: a DOM event from web notifications, a Tauri event
    // from desktop ones. Both carry the chat id as a string.
    const onOpenRoom = (e: Event) => {
      const detail = e instanceof CustomEvent ? e.detail : undefined;
      const roomId = typeof detail === 'string' ? detail.trim() : '';
      if (roomId) {
        pick(roomId);
      }
    };
    window.addEventListener('alloy-open-room', onOpenRoom);
    // Desktop notification clicks come from the Rust side as a Tauri event, not a DOM event.
    // `disposed` covers teardown before `listen` resolves: the late unlisten is called at once.
    let disposed = false;
    let unlistenNativeRoom: (() => void) | null = null;
    if (isTauriShell()) {
      listen<string>('alloy-open-room', (e) => {
        onOpenRoom(new CustomEvent('alloy-open-room', { detail: e.payload }));
      })
        .then((fn) => {
          if (disposed) fn();
          else unlistenNativeRoom = fn;
        })
        .catch((err: unknown) => {
          console.warn('[shell] could not listen for notification clicks', err);
        });
    }
    const stopConnectivity = connectivity.start(
      () => client.invoke({ action: 'ListAccounts' }),
      (account_id) => client.invoke({ action: 'ReconnectAccount', params: { account_id } })
    );
    const stopReconnect = connectivity.onReconnect(() => {
      void tags.load();
      void prefs.load();
    });
    return () => {
      window.removeEventListener('focus', syncWindowFocus);
      window.removeEventListener('blur', syncWindowFocus);
      document.removeEventListener('visibilitychange', syncWindowFocus);
      window.removeEventListener('alloy-open-room', onOpenRoom);
      disposed = true;
      unlistenNativeRoom?.();
      notifier.stop();
      stopReconnect();
      stopConnectivity();
      void roomsStore.stop();
      stopUpdates();
      tags.reset();
      roomInfo.reset();
      stickerPanel.close();
      stickers.reset();
      // Cached chat timelines belong to the signed-in account, not to the install.
      timelineStore.clearCache();
      roomsStore.clearReadMarks();
      teardownPrefs();
    };
  });

  // Timed mutes end on their own; this restores the chat's notifications.
  $effect(() => startMuteTimer());

  // A forum is never the open conversation: anything that selects the container itself (a stale
  // link, a notification payload, the room list row) lands in its most recently active topic.
  // Once a topic is selected this effect stops, so the redirect cannot loop.
  $effect(() => {
    if (!active?.is_forum) return;
    const newest = railTopics[0];
    if (newest) pick(newest.id);
  });

  // Room info and room search belong to the room they were opened for.
  $effect(() => {
    void activeId;
    untrack(() => {
      if (ui.roomInfoOpen) ui.closeRoomInfo();
    });
  });

  // Clear active resize state if the pointer releases outside the handle or window loses focus.
  $effect(() => {
    if (!resizing) return;
    window.addEventListener('pointerup', endResize);
    window.addEventListener('pointercancel', endResize);
    window.addEventListener('blur', endResize);
    return () => {
      window.removeEventListener('pointerup', endResize);
      window.removeEventListener('pointercancel', endResize);
      window.removeEventListener('blur', endResize);
    };
  });

  // On narrow layouts an open room info or sticker overlay takes a Back entry.
  $effect(() => {
    if (breakpoint !== 'narrow' || infoMode !== 'overlay') return;
    return pushBack(() => {
      if (ui.roomInfoOpen) ui.closeRoomInfo();
      else stickerPanel.close();
    });
  });

  // On phones the system Back button returns from a chat to the room list instead of leaving the app.
  let releaseChatBack: (() => void) | null = null;

  /**
   * Opens the conversation. On a phone the list is hidden with `display: none`, which drops the
   * focused room row out of the page, so focus moves to the room heading (or the composer when no
   * heading is rendered). TalkBack announces the new screen when the heading takes focus.
   */
  async function openChat(roomId: string) {
    pane = 'chat';
    chatOriginId = roomId;
    if (breakpoint === 'narrow' && !releaseChatBack) {
      releaseChatBack = pushBack(() => {
        releaseChatBack = null;
        void backToList();
      });
    }
    if (breakpoint !== 'narrow') return;
    await tick();
    focusChatEntry();
  }

  /** Returns from the conversation to the phone room list and puts focus back on its room row. */
  async function backToList() {
    const origin = chatOriginId;
    if (releaseChatBack) {
      releaseChatBack();
      releaseChatBack = null;
    }
    pane = 'list';
    if (breakpoint !== 'narrow' || origin === null) return;
    await tick();
    focusRoomRow(origin);
  }

  function pick(roomId: string) {
    showChats();
    roomsStore.select(roomId);
    paletteOpen = false;
    void openChat(roomId);
  }

  /** Skip links: move focus to a landmark instead of relying on the hash-scroll behaviour. */
  function skipTo(id: string) {
    focusSkipTarget(id);
  }

  function onKeydown(e: KeyboardEvent) {
    if (import.meta.env.DEV && (e.key === 'F2' || (e.ctrlKey && e.key === 'h'))) {
      e.preventDefault();
      hudVisible = !hudVisible;
      return;
    }
    // Typing anywhere in a conversation starts a message; the keystroke follows focus into the field.
    // A forum itself has no composer and no messages to search, so it keeps the keyboard; a topic
    // inside one is a conversation and accepts both.
    if (composerOpen && !paletteOpen && !settingsOpen && prefs.typeToFocus && shouldFocusComposer(e)) {
      focusComposer();
    }
    const mod = e.metaKey || e.ctrlKey;
    if (mod && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      paletteOpen = !paletteOpen;
    } else if (mod && e.key.toLowerCase() === 'f' && composerOpen && caps.keyboardShortcuts) {
      e.preventDefault();
      ui.toggleRoomSearch();
    } else if (mod && e.key === ',') {
      e.preventDefault();
      openSettings();
    } else if ((mod && e.key.toLowerCase() === 'r') || e.key === 'F5') {
      // A page reload would drop the engine connection state; refresh sync and the open chat instead.
      e.preventDefault();
      void refreshStore.run();
    }
  }
</script>

<svelte:window onkeydown={onKeydown} bind:innerWidth />

<div class="frame" class:offline={connectivity.offline || connectivity.disconnectedAccounts.length > 0}>
{#if (conversationVisible || roomListVisible) && !settingsOpen}
  <!-- First Tab stop: keyboard users jump over the navigation entirely (A11Y-06). Each link is
       only rendered while the pane it targets is actually on screen; phones show one pane at a
       time. The links are visually hidden until focused so they add no chrome to the shell, and
       they stay out of the way while Settings covers the panes they would jump into. -->
  <nav class="skip-links" aria-label={t('adaptive-shell-skip-links')}>
    {#if conversationVisible}
      <a
        class="skip-link"
        href="#conversation"
        onclick={(e) => {
          e.preventDefault();
          skipTo('conversation');
        }}>{t('adaptive-shell-skip-to-conversation')}</a>
    {/if}
    {#if roomListVisible}
      <a
        class="skip-link"
        href="#room-list"
        onclick={(e) => {
          e.preventDefault();
          focusRoomList();
        }}>{t('adaptive-shell-skip-to-room-list')}</a>
    {/if}
  </nav>
{/if}
<ConnectionBanner />
{#if updatesStore.changelogOpen}
  {#await loadChangelogDialog() then ChangelogDialog}
    <ChangelogDialog />
  {/await}
{/if}
{#if forwardStore.open}
  {#await loadForwardDialog() then ForwardDialog}
    <ForwardDialog />
  {/await}
{/if}
{#if (timelineStore.pendingDelete?.length ?? 0) > 0}
  {#await loadDeleteConfirm() then DeleteConfirm}
    <DeleteConfirm />
  {/await}
{/if}
<Modal
  open={backgroundPickerId !== null}
  title={backgroundPickerTitle}
  onclose={closeChatBackgroundPicker}
>
  {#if backgroundPickerId !== null}
    <!-- Stays open after a choice so the preview, the "use for new chats" row and any inline
         failure stay on screen; the picker is closed from its header, Escape or Back. -->
    {#await loadChatBackground() then ChatBackground}
      <ChatBackground roomId={backgroundPickerId} />
    {/await}
  {/if}
</Modal>
<div
  class="shell"
  data-layout={breakpoint}
  data-pane={pane}
  data-side={infoMode}
  data-sidebar={layout.sidebarCollapsed ? 'collapsed' : 'expanded'}
  data-resizing={resizing ? 'true' : undefined}
  style:--sidebar-width="{layout.sidebarWidth}px"
  style:--sidebar-rail-width="{SIDEBAR_RAIL_WIDTH}px"
  style:--details-width="{layout.detailsWidth}px"
>
  {#if breakpoint !== 'narrow'}
    <!-- The rail owns views, networks, tags, theme and Settings on desktop and medium windows;
         every choice drives the same roomsStore filters the list already reads. -->
    <NavRail
      settingsOpen={settingsOpen}
      unreadCount={unreadTotal}
      onoverview={openOverview}
      onfilterchange={() => (settingsOpen = false)}
      onsettings={(section) => openSettings(section)}
    />
  {/if}
  <!-- While Settings covers them, the list, conversation and details leave the Tab order and the
       accessibility tree; the rail stays live so its settings entry can close the view again. -->
  <div class="nav" inert={settingsOpen}>
    <div class="list-body" id="room-list" tabindex="-1">
      <Sidebar
        compact={sidebarCompact}
        {resizing}
        onselect={pick}
        onsettings={openSettings}
        onexpand={() => layout.setSidebarCollapsed(false)}
        onsearch={() => (paletteOpen = true)}
      />
    </div>
    {#if phone}
      <MobileTabBar
        active={tabActive}
        onchats={showChats}
        onsettings={() => openSettings()}
        unread={unreadTotal}
      />
    {/if}
  </div>

  {#if breakpoint !== 'narrow'}
    <!-- The handle stays mounted while the list is hidden: dragging the left edge opens the
         list again, so collapsing is never a one-way door. -->
    <div class="split split-sidebar" use:trackResize={'sidebar'} inert={settingsOpen}>
      <ResizeHandle
        value={layout.sidebarWidth}
        min={LAYOUT_LIMITS.sidebarWidth.min}
        max={LAYOUT_LIMITS.sidebarWidth.max}
        defaultValue={LAYOUT_LIMITS.sidebarWidth.default}
        label={t('adaptive-shell-resize-sidebar')}
        edge="end"
        collapseBelow={LAYOUT_LIMITS.sidebarWidth.min - 40}
        collapsed={layout.sidebarCollapsed}
        collapsedWidth={SIDEBAR_RAIL_WIDTH}
        collapsedText={t('resize-handle-compact')}
        onexpand={() => layout.setSidebarCollapsed(false)}
        onchange={(v) => {
          if (layout.sidebarCollapsed) layout.setSidebarCollapsed(false);
          layout.set('sidebarWidth', v);
        }}
        ondone={endResize}
        oncollapse={() => layout.setSidebarCollapsed(true)}
      />
    </div>
  {/if}

  <main
    class="chat-pane"
    class:with-topics-rail={Boolean(active && activeId && railForum && railTopics.length > 0)}
    id="conversation"
    tabindex="-1"
    inert={settingsOpen}
  >
    <div
      class="chat"
      class:with-conversation={active !== null && activeId !== null}
    >
      {#if active && activeId}
        {#if railForum && railTopics.length > 0}
          <!-- The forum's topics stay beside the messages: switching is one click, without leaving
               the conversation. On a phone the same rail is a chip strip above the header. -->
          <TopicsRail forum={railForum} onpick={pick} />
        {/if}
        <div class="conversation">
          {#if timelineStore.selecting && !active.is_forum}
            <!-- Selection replaces the header; keep the view's h1 in the outline for the duration. -->
            <h1 class="visually-hidden">{roomTitle(active)}</h1>
            <SelectionBar />
          {:else}
            <!-- The header names the conversation, and on a phone it is also the way back to the
                 room list, so a forum keeps it even when it has no topic to open. -->
            <ChatHeader room={active} onback={backToList} />
          {/if}
          {#if active.is_forum}
            <!-- A forum holds no messages of its own and no composer: with no topic there is nothing
                 to read, so the pane only says why it is empty. While the newest topic is being
                 selected the pane stays blank instead of claiming the forum is empty. -->
            {#if railTopics.length === 0}
              <div class="forum-empty">
                <p>{t('topics-rail-empty')}</p>
              </div>
            {/if}
          {:else}
            <Timeline roomId={activeId} title={roomTitle(active)} isDirect={active.is_direct} />
          {/if}
        </div>
      {:else}
        <div class="drag-strip" data-tauri-drag-region aria-hidden="true"></div>
        <!-- No chat is open: the start pane names Alloy, offers the one search the shell owns, and
             lists a few real places to continue. It owns its own heading (h1). -->
        <InboxStart
          onjump={() => (paletteOpen = true)}
          onpick={pick}
          onmanage={() => openSettings('account')}
        />
      {/if}
    </div>
    <!-- The composer sits outside the card on the window chrome, full width under it (forum topics
         included), so the card frames only the conversation. -->
    {#if composerOpen && activeId}
      <div class="composer-dock">
        <UploadStrip roomId={activeId} />
        <Composer roomId={activeId} />
      </div>
    {/if}
  </main>

  {#if infoMode === 'column'}
    <div class="split split-details" use:trackResize={'details'} inert={settingsOpen}>
      <ResizeHandle
        value={layout.detailsWidth}
        min={LAYOUT_LIMITS.detailsWidth.min}
        max={LAYOUT_LIMITS.detailsWidth.max}
        defaultValue={LAYOUT_LIMITS.detailsWidth.default}
        label={t('adaptive-shell-resize-side-panel')}
        edge="start"
        onchange={(v) => layout.set('detailsWidth', v)}
        ondone={endResize}
      />
    </div>
  {/if}

  {#if infoMode !== 'none' && active && activeId}
    <!-- The wrapper stays transparent: the panels draw their own cards on the canvas. Only the
         sticker panel, which predates the card layout, still needs one from here. -->
    <div class="side" class:sticker-card={stickerSideOpen} inert={settingsOpen}>
      {#if ui.roomInfoOpen}
        {#await loadRoomInfoPanel() then RoomInfoPanel}
          <RoomInfoPanel
            roomId={activeId}
            initialTab={ui.roomInfoTab}
            searchFocusRequest={ui.searchFocusRequest}
            ontabchange={(tab) => ui.openRoomInfo(tab)}
            onsearchclear={() => ui.searchCleared()}
            onclose={() => ui.closeRoomInfo()}
          />
        {/await}
      {:else if stickerSideOpen}
        {#await loadStickerPanel() then StickerPanel}
          <StickerPanel
            roomId={activeId}
            onclose={() => stickerPanel.close()}
          />
        {/await}
      {/if}
    </div>
  {/if}
</div>
</div>

{#if phone && stickerPanel.isOpen && activeId && pane === 'chat'}
  <BottomSheet
    open={true}
    onclose={() => stickerPanel.close()}
    ariaLabel={t('sticker-panel-title')}
    zIndex={100}
    height="65dvh"
    expandable
    expanded={isStickerSheetExpanded}
    onexpandchange={(v) => (stickerSheetExpanded = v)}
  >
    <div class="sticker-sheet-content">
      {#await loadStickerPanel() then StickerPanel}
        <StickerPanel
          roomId={activeId}
          onclose={() => stickerPanel.close()}
          onsearchfocus={(f) => (stickerSearchFocused = f)}
          onsearching={(s) => (stickerSearching = s)}
        />
      {/await}
    </div>
  </BottomSheet>
{/if}

{#if paletteOpen}
  {#await loadCommandPalette() then CommandPalette}
    <CommandPalette open={paletteOpen} onclose={() => (paletteOpen = false)} onpick={pick} />
  {/await}
{/if}
{#if settingsOpen}
  {#await loadSettingsDialog() then SettingsDialog}
    <SettingsDialog open={settingsOpen} initialSection={settingsSection} onclose={() => (settingsOpen = false)} />
  {/await}
{/if}
{#if session.addingAccount}
  {#await loadOnboarding() then Onboarding}
    <Onboarding />
  {/await}
{/if}
<PermissionsGate onopensettings={() => openSettings('permissions')} />
{#if import.meta.env.DEV && hudVisible}
  {#await loadHud() then Hud}
    <Hud bind:visible={hudVisible} />
  {/await}
{/if}

<style>
  /* The window frame shares its quiet chrome surface with the sidebar; the conversation sits
     inside it as an inset card with a hairline rim and rounded corners. */
  .frame {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    background: var(--alloy-color-surface-subtle);
  }
  /* The banner card keeps the window gutter above it; the shell keeps its own gutter below it. */
  .frame.offline .shell {
    padding-top: var(--alloy-shell-gap);
  }
  /* First Tab stop (A11Y-06): off-screen until focused, so keyboard users can jump over the
     navigation without the links adding chrome for pointer users. */
  .skip-links {
    position: fixed;
    top: var(--alloy-spacing-scale-2);
    left: var(--alloy-spacing-scale-2);
    z-index: var(--alloy-z-drawer);
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    transform: translateY(calc(-100% - var(--alloy-spacing-scale-8)));
    transition: transform var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }
  .skip-links:focus-within {
    transform: none;
  }
  .skip-link {
    display: inline-flex;
    align-items: center;
    min-height: var(--alloy-touch-target, 44px);
    padding: 0 var(--alloy-spacing-scale-4);
    border: 1px solid var(--alloy-glass-rim-strong);
    border-radius: var(--alloy-radii-lg);
    background: var(--alloy-glass-fill-strong);
    box-shadow: var(--alloy-glass-shadow);
    color: var(--alloy-color-text-primary);
    font-size: var(--alloy-font-size-row);
    font-weight: var(--alloy-typography-weight-semibold);
    text-decoration: none;
  }
  .skip-link:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  /* A heading that only the accessibility tree sees (selection mode keeps the view's h1). */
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
  /* Skip-link targets are focused programmatically: no ring for pointer clicks, but a visible one
     when the focus came from the keyboard. */
  .chat-pane:focus,
  .list-body:focus {
    outline: none;
  }
  .chat-pane:focus-visible,
  .list-body:focus-visible {
    outline: 1px solid var(--alloy-focus-ring-quiet);
    outline-offset: -1px;
  }
  @media (prefers-reduced-motion: reduce) {
    .skip-links {
      transition: none;
    }
  }
  .shell {
    position: relative;
    flex: 1;
    min-height: 0;
    display: grid;
    /* Rail, chat-list card, conversation, details: borderless cards on the window canvas, separated
       by the shell gap instead of hairlines. */
    grid-template-columns: var(--alloy-layout-rail-width) var(--sidebar-width, 348px) minmax(0, 1fr);
    column-gap: var(--alloy-shell-gap);
    box-sizing: border-box;
    overflow: hidden;
    /* Every card keeps the same gutter to the window edge, plus the phone's safe areas. */
    padding: calc(var(--alloy-safe-area-top) + var(--alloy-shell-gap))
      calc(var(--alloy-safe-area-right) + var(--alloy-shell-gap))
      calc(var(--alloy-safe-area-bottom) + var(--alloy-shell-gap))
      calc(var(--alloy-safe-area-left) + var(--alloy-shell-gap));
    background: var(--alloy-shell-canvas);
    color: var(--alloy-color-text-primary);
    transition: grid-template-columns var(--alloy-motion-duration-slow) var(--alloy-motion-easing-enter);
  }
  .shell[data-side='column'] {
    grid-template-columns:
      var(--alloy-layout-rail-width) var(--sidebar-width, 348px) minmax(0, 1fr)
      var(--details-width, 320px);
  }
  /* The chat list collapsed to a compact avatar rail: the conversation takes the freed pixels. */
  .shell[data-layout='wide'][data-sidebar='collapsed'],
  .shell[data-layout='medium'][data-sidebar='collapsed'] {
    grid-template-columns: var(--alloy-layout-rail-width) var(--sidebar-rail-width, 72px) minmax(0, 1fr);
    transition: grid-template-columns var(--alloy-motion-duration-normal) var(--alloy-motion-easing-ease-in-out);
  }
  .shell[data-layout='wide'][data-sidebar='collapsed'][data-side='column'],
  .shell[data-layout='medium'][data-sidebar='collapsed'][data-side='column'] {
    grid-template-columns:
      var(--alloy-layout-rail-width) var(--sidebar-rail-width, 72px) minmax(0, 1fr)
      var(--details-width, 320px);
  }
  /* Follow the pointer 1:1 while a resize handle drag is active. */
  .shell[data-resizing],
  .shell[data-layout='wide'][data-sidebar='collapsed'][data-resizing],
  .shell[data-layout='medium'][data-sidebar='collapsed'][data-resizing] {
    transition: none;
  }
  /* Handles sit centred in the gutter between two cards, so a drag on the gap feels like the seam. */
  .split {
    position: absolute;
    top: var(--alloy-shell-gap);
    bottom: var(--alloy-shell-gap);
    display: flex;
    width: 10px;
    z-index: calc(var(--alloy-z-sticky) - 2);
  }
  .split-sidebar {
    left: calc(
      var(--alloy-shell-gap) + var(--alloy-layout-rail-width) + var(--alloy-shell-gap) +
        var(--sidebar-width, 348px) + var(--alloy-shell-gap) / 2 - 5px
    );
    transition: left var(--alloy-motion-duration-slow) var(--alloy-motion-easing-enter);
  }
  /* Collapsed rail: the handle stays on the rail's trailing edge so dragging right opens the list. */
  .shell[data-layout='wide'][data-sidebar='collapsed'] .split-sidebar,
  .shell[data-layout='medium'][data-sidebar='collapsed'] .split-sidebar {
    left: calc(
      var(--alloy-shell-gap) + var(--alloy-layout-rail-width) + var(--alloy-shell-gap) +
        var(--sidebar-rail-width, 72px) + var(--alloy-shell-gap) / 2 - 5px
    );
    transition: left var(--alloy-motion-duration-normal) var(--alloy-motion-easing-ease-in-out);
  }
  .shell[data-resizing] .split-sidebar,
  .shell[data-layout='wide'][data-sidebar='collapsed'][data-resizing] .split-sidebar,
  .shell[data-layout='medium'][data-sidebar='collapsed'][data-resizing] .split-sidebar {
    transition: none;
  }
  .split-details {
    right: calc(
      var(--alloy-shell-gap) + var(--details-width, 320px) + var(--alloy-shell-gap) / 2 - 5px
    );
  }

  /* Rail and card column: the rail sits directly on the canvas, the chat list is its own card. */
  .nav {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    background: transparent;
  }
  .list-body {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-card-surface);
  }

  /* Conversation pane: frames the inset chat card above and the full-width composer dock below on
     the window chrome. Owns the shared rail variables and the positioning anchor for an expanded
     composer growing over the card below the header and the dock. */
  .chat-pane {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: var(--alloy-shell-gap);
    min-width: 0;
    min-height: 0;
    padding: 0;
    --alloy-layout-gutter: 12px;
    /* One vertical rail per conversation: the chat header, the pinned bar, the composer and the
       message bubbles all start at the same inset (the gutter plus the row's own padding). */
    --conversation-rail: calc(var(--alloy-layout-gutter) + var(--alloy-layout-row-pad-x));
    /* Top padding of the vertical forum rail on desktop; narrow windows stack the rail horizontally
       and reserve overlay title-bar clearance on `.chat-pane` itself. */
    --chat-rail-lead: var(--alloy-spacing-scale-2);
    /* Bounds for an expanded composer anchored to `.chat-pane`, covering the conversation card
       below its header and the composer card below it, with no window padding outside the cards. */
    --alloy-composer-expand-top: calc(var(--alloy-layout-header-height) + 1px);
    --alloy-composer-expand-right: 0px;
    --alloy-composer-expand-bottom: 0px;
    --alloy-composer-expand-left: 0px;
  }
  .chat-pane.with-topics-rail {
    --alloy-composer-expand-left: 89px;
  }

  /* Conversation card: a borderless card on the canvas, matching the list, composer and details. */
  .chat {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    border: 0;
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-chat-surface);
  }
  /* An open conversation puts the forum rail at the left edge; the messages keep the rest of the
     pane and scroll on their own, so the rail never moves with the timeline. */
  .chat.with-conversation {
    flex-direction: row;
  }
  .conversation {
    display: flex;
    flex: 1 1 auto;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  /* Below the card on the window chrome, exactly as wide as the card. Stays static so an expanded
     composer inside it positions against `.chat-pane`. */
  .composer-dock {
    flex: none;
    min-width: 0;
  }
  /* macOS overlay title bar: the empty pane has no header, so this strip keeps the window draggable
     and the lights over empty space. Other platforms keep their native title bar. */
  .drag-strip {
    display: none;
    flex: none;
    height: var(--alloy-layout-header-height);
  }
  :root[data-titlebar='overlay'] .drag-strip {
    display: block;
  }

  /* The details wrapper is transparent: RoomInfoPanel draws its own pastel-card column. The
     sticker panel predates the card layout, so it still gets the card from the wrapper. */
  .side {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    margin: 0;
    background: transparent;
  }
  /* An overlay details panel sits over the chat card, so it needs its own opaque canvas and the
     window gap around it: transparent, the chat's bubbles and timestamps showed through the 12px
     gaps between its cards. */
  .shell[data-side='overlay'] .side {
    background: var(--alloy-shell-canvas);
    padding: var(--alloy-shell-gap);
  }
  .shell[data-side='overlay'] .side.sticker-card {
    background: var(--alloy-card-surface);
  }
  .side.sticker-card {
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-card-surface);
  }
  .sticker-sheet-content {
    display: flex;
    flex-direction: column;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
  }
  .shell[data-side='overlay'] .side {
    position: absolute;
    top: var(--alloy-shell-edge);
    right: var(--alloy-shell-edge);
    bottom: var(--alloy-shell-edge);
    z-index: var(--alloy-z-sticky);
    width: min(var(--details-width, 320px), calc(100% - 2 * var(--alloy-shell-edge)));
    margin: 0;
    border: 1px solid var(--alloy-glass-rim);
    border-radius: var(--alloy-glass-radius-panel);
    box-shadow: var(--alloy-glass-shadow);
  }

  /* A forum with no topics yet: the header names it, the pane says why it is empty. */
  .forum-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    margin: auto;
    padding: var(--alloy-spacing-scale-6) var(--alloy-layout-gutter);
    text-align: center;
  }
  .forum-empty p {
    margin: 0;
    max-width: 34ch;
    font-size: var(--alloy-typography-size-sm);
    color: var(--alloy-color-text-muted);
  }

  /* Phone (narrow): one screen at a time. The list screen is the chat list and the bottom tab bar;
     the chat screen is the conversation. Only inner lists scroll. */
  .shell[data-layout='narrow'] {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    transition: none;
    /* One card at a time, with the window gutter and safe areas around it; the tab bar pads the
       bottom safe area itself on the list screen. */
    padding: calc(var(--alloy-safe-area-top) + var(--alloy-shell-gap))
      calc(var(--alloy-safe-area-right) + var(--alloy-shell-gap)) 0
      calc(var(--alloy-safe-area-left) + var(--alloy-shell-gap));
  }
  .shell[data-layout='narrow'][data-pane='chat'] {
    padding-bottom: calc(var(--alloy-safe-area-bottom) + var(--alloy-shell-gap));
  }
  /* The nav column carries the list card and the tab bar, both on the canvas. */
  .shell[data-layout='narrow'] .nav {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-shell-gap);
    min-height: 0;
    overflow: hidden;
    background: transparent;
  }
  /* On narrow non-fullscreen macOS windows (680-899px) the shell has no rail, so reserve top
     clearance for the overlay traffic lights (0px on phones, fullscreen, and other platforms). */
  .shell[data-layout='narrow'] .chat-pane {
    padding: calc(var(--alloy-titlebar-lights-inset) / 2) 0 0;
    gap: var(--alloy-shell-gap);
    --alloy-layout-gutter: var(--alloy-spacing-scale-4);
    /* The phone rail is the gutter itself: rows are full-bleed, so their own padding lands here. */
    --conversation-rail: var(--alloy-layout-gutter);
    --alloy-composer-expand-top: calc(
      var(--alloy-titlebar-lights-inset) / 2 + var(--alloy-layout-header-height) + 1px
    );
    --alloy-composer-expand-right: 0px;
    --alloy-composer-expand-bottom: 0px;
    --alloy-composer-expand-left: 0px;
  }
  .shell[data-layout='narrow'] .chat {
    /* The topic rail becomes a horizontal strip above the header on a phone. */
    flex-direction: column;
  }
  .shell[data-layout='narrow'] .list-body {
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    flex: 1 1 0;
    min-height: 0;
  }
  .shell[data-layout='narrow'][data-pane='list'] .chat-pane {
    display: none;
  }
  .shell[data-layout='narrow'][data-pane='chat'] .nav {
    display: none;
  }
  /* Room info takes the whole screen, sliding in from the right. */
  .shell[data-layout='narrow'][data-side='overlay'] .side {
    position: fixed;
    inset: 0;
    z-index: calc(var(--alloy-z-drawer) - 10);
    width: auto;
    height: 100dvh;
    max-height: 100dvh;
    border: 0;
    border-radius: 0;
    background: var(--alloy-glass-fill-strong);
    box-shadow: none;
    padding: max(var(--alloy-safe-area-top), calc(var(--alloy-titlebar-lights-inset) / 2))
      var(--alloy-safe-area-right) 0 var(--alloy-safe-area-left);
    animation: alloy-panel-in var(--alloy-motion-duration-normal) ease-out;
  }
  @keyframes alloy-panel-in {
    from {
      transform: translateX(100%);
    }
    to {
      transform: none;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .shell,
    .shell[data-layout='wide'][data-sidebar='collapsed'],
    .shell[data-layout='medium'][data-sidebar='collapsed'],
    .split-sidebar,
    .shell[data-layout='wide'][data-sidebar='collapsed'] .split-sidebar,
    .shell[data-layout='medium'][data-sidebar='collapsed'] .split-sidebar {
      transition: none;
    }
  }
  :global(:root[data-reduced-motion='true']) .shell,
  :global(:root[data-reduced-motion='true']) .shell[data-layout='wide'][data-sidebar='collapsed'],
  :global(:root[data-reduced-motion='true']) .shell[data-layout='medium'][data-sidebar='collapsed'],
  :global(:root[data-reduced-motion='true']) .split-sidebar,
  :global(:root[data-reduced-motion='true']) .shell[data-layout='wide'][data-sidebar='collapsed'] .split-sidebar,
  :global(:root[data-reduced-motion='true']) .shell[data-layout='medium'][data-sidebar='collapsed'] .split-sidebar {
    transition: none;
  }
</style>
