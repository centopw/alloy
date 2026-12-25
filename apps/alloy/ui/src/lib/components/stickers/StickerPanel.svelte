<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { VList, type VListHandle } from 'virtua/svelte';
  import type { StickerDto, StickerPackKindDto } from '$lib/generated';
  import { stickerPanel, type StickerPanelTab } from '$lib/stores/stickerPanel.svelte';
  import { stickers } from '$lib/stores/stickers.svelte';
  import { roomsStore } from '$lib/stores/rooms.svelte';
  import { timelineStore } from '$lib/stores/timeline.svelte';
  import { contextMenu } from '$lib/stores/contextmenu.svelte';
  import { nextRovingIndex, rovingTabindex } from '$lib/platform/roving';
  import { focusComposer } from '$lib/platform/typeToFocus';
  import { Icon, Clock, Plus, Search, StickyNote, Trophy, X } from '$lib/icons';
  import { Button, EmojiPicker, IconButton, TextField } from '../common';
  import StickerTile from './StickerTile.svelte';
  import { t } from '$lib/i18n';

  interface Props {
    roomId: string;
    onclose?: () => void;
    onsearchfocus?: (focused: boolean) => void;
    onsearching?: (active: boolean) => void;
  }

  let { roomId, onclose, onsearchfocus, onsearching }: Props = $props();

  type SectionKind = StickerPackKindDto | 'recent';

  interface StickerSection {
    id: string;
    kind: SectionKind;
    title: string;
    stickers: StickerDto[];
  }

  type PanelRow =
    | {
        kind: 'header';
        key: string;
        sectionId: string;
        sectionKind: SectionKind;
        title: string;
        count: number;
      }
    | {
        kind: 'tiles';
        key: string;
        sectionId: string;
        sectionKind: SectionKind;
        packTitle: string;
        isSaved: boolean;
        tileRowIndex: number;
        stickers: StickerDto[];
      };

  interface FlatTile {
    key: string;
    sticker: StickerDto;
    rowIndex: number;
    tileRowIndex: number;
    colIndex: number;
  }

  const VS16 = /\uFE0F/g;
  const uid = $props.id();

  function normalizeEmoji(value: string): string {
    return value.replace(VS16, '').trim();
  }

  function escapeAttr(value: string): string {
    if (typeof CSS !== 'undefined' && typeof CSS.escape === 'function') {
      return CSS.escape(value);
    }
    return value.replace(/["\\]/g, '\\$&');
  }

  const TABS: { id: StickerPanelTab; label: () => string }[] = [
    { id: 'emoji', label: () => t('sticker-panel-tab-emoji') },
    { id: 'stickers', label: () => t('sticker-panel-tab-stickers') },
  ];

  let panelEl = $state<HTMLElement | null>(null);
  let tablistEl = $state<HTMLDivElement | null>(null);
  let viewportEl = $state<HTMLDivElement | null>(null);
  let searchInput = $state<HTMLInputElement | null>(null);
  let vlist = $state<VListHandle | undefined>(undefined);

  let query = $state('');
  let columns = $state(4);
  /** The single hovered or focused tile key across the whole panel (at most one player mounts). */
  let activeTileKey = $state<string | null>(null);
  /** Roving tabindex target in the sticker grid. */
  let focusedKey = $state<string | null>(null);
  let lastFocusedIndex = 0;
  let gridHadFocus = false;
  let activeSectionId = $state<string | null>(null);
  let loadedOnce = false;

  const activeTab = $derived(stickerPanel.tab);
  const activeTabIndex = $derived(activeTab === 'stickers' ? 1 : 0);
  const searching = $derived(query.trim().length > 0);

  const room = $derived(
    roomsStore.rooms.find((r) => r.id === roomId) ??
      (roomsStore.active?.id === roomId ? roomsStore.active : null),
  );
  const stickersAsPhotos = $derived(room?.stickers_as_photos === true);

  // Notify BottomSheet host when search is active on phones.
  $effect(() => {
    onsearching?.(activeTab === 'stickers' && searching);
  });

  // Load the library on first open if it has not been populated yet.
  $effect(() => {
    if (activeTab !== 'stickers' || loadedOnce) return;
    loadedOnce = true;
    if (
      untrack(() => stickers.packs.length === 0 && stickers.recent.length === 0 && !stickers.loading)
    ) {
      void stickers.load();
    }
  });

  // Responsive column count derived from the panel's actual width.
  $effect(() => {
    const el = viewportEl;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const syncCols = (width: number) => {
      if (width <= 0) return;
      const next = width < 250 ? 3 : width < 380 ? 4 : 5;
      if (next !== columns) columns = next;
    };
    syncCols(el.clientWidth);
    const ro = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? el.clientWidth;
      syncCols(width);
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  /** Lookup of pack title by pack id so Recent tiles carry their owning pack name. */
  const packTitlesById = $derived.by(() => {
    const map = new Map<string, string>();
    for (const pack of stickers.packs) {
      map.set(pack.id, pack.title);
    }
    return map;
  });

  /** Sections in canonical order: Saved, Recent, Telegram favourites, then Telegram sets. */
  const allSections = $derived.by((): StickerSection[] => {
    const saved: StickerSection[] = [];
    const favourites: StickerSection[] = [];
    const sets: StickerSection[] = [];

    for (const pack of stickers.packs) {
      if (pack.stickers.length === 0) continue;
      if (pack.kind === 'saved') {
        saved.push({
          id: pack.id,
          kind: 'saved',
          title: pack.title || t('sticker-panel-section-saved'),
          stickers: pack.stickers,
        });
      } else if (pack.kind === 'telegram_favourites') {
        favourites.push({
          id: pack.id,
          kind: 'telegram_favourites',
          title: pack.title || t('sticker-panel-section-favourites'),
          stickers: pack.stickers,
        });
      } else {
        sets.push({
          id: pack.id,
          kind: 'telegram_set',
          title: pack.title,
          stickers: pack.stickers,
        });
      }
    }

    const sections: StickerSection[] = [...saved];
    if (stickers.recent.length > 0) {
      sections.push({
        id: '__recent__',
        kind: 'recent',
        title: t('sticker-panel-section-recent'),
        stickers: stickers.recent,
      });
    }
    sections.push(...favourites, ...sets);
    return sections;
  });

  /** Sections filtered by emoji query (normalized without variation selector U+FE0F). */
  const visibleSections = $derived.by((): StickerSection[] => {
    const needle = normalizeEmoji(query);
    if (!needle) return allSections;
    const matched: StickerSection[] = [];
    for (const sec of allSections) {
      const hits: StickerDto[] = [];
      for (const s of sec.stickers) {
        if (s.emoji && normalizeEmoji(s.emoji).includes(needle)) {
          hits.push(s);
        }
      }
      if (hits.length > 0) {
        matched.push({ ...sec, stickers: hits });
      }
    }
    return matched;
  });

  /** Flattened virtual list entries + O(1) lookup indices for keyboard and pack-strip jumps. */
  const layoutData = $derived.by(() => {
    const rows: PanelRow[] = [];
    const sectionRowIndex = new Map<string, number>();
    const flatTiles: FlatTile[] = [];
    const flatIndexByKey = new Map<string, number>();
    const tileRows: Array<{ rowIndex: number; startFlatIndex: number; count: number }> = [];
    const cols = Math.max(1, columns);

    for (const sec of visibleSections) {
      sectionRowIndex.set(sec.id, rows.length);
      rows.push({
        kind: 'header',
        key: `h:${sec.id}`,
        sectionId: sec.id,
        sectionKind: sec.kind,
        title: sec.title,
        count: sec.stickers.length,
      });

      for (let offset = 0; offset < sec.stickers.length; offset += cols) {
        const slice = sec.stickers.slice(offset, offset + cols);
        const rowIndex = rows.length;
        const tileRowIndex = tileRows.length;
        const startFlatIndex = flatTiles.length;
        tileRows.push({ rowIndex, startFlatIndex, count: slice.length });

        rows.push({
          kind: 'tiles',
          key: `r:${sec.id}:${offset}`,
          sectionId: sec.id,
          sectionKind: sec.kind,
          packTitle: sec.title,
          isSaved: sec.kind === 'saved',
          tileRowIndex,
          stickers: slice,
        });

        for (let col = 0; col < slice.length; col++) {
          const sticker = slice[col];
          const key = `${sec.id}:${sticker.id}`;
          flatIndexByKey.set(key, flatTiles.length);
          flatTiles.push({
            key,
            sticker,
            rowIndex,
            tileRowIndex,
            colIndex: col,
          });
        }
      }
    }

    return { rows, sectionRowIndex, flatTiles, flatIndexByKey, tileRows };
  });

  const effectiveFocusedKey = $derived(
    focusedKey && layoutData.flatIndexByKey.has(focusedKey)
      ? focusedKey
      : (layoutData.flatTiles[0]?.key ?? null),
  );
  const focusedRowIndices = $derived.by(() => {
    if (!effectiveFocusedKey) return undefined;
    const idx = layoutData.flatIndexByKey.get(effectiveFocusedKey);
    if (idx === undefined) return undefined;
    return [layoutData.flatTiles[idx].rowIndex];
  });

  // Live updates: if StickersChanged removes the focused or active sticker, recover cleanly to a neighbour.
  $effect(() => {
    const { flatTiles, flatIndexByKey } = layoutData;
    const currentFocused = untrack(() => focusedKey);
    const currentActive = untrack(() => activeTileKey);

    if (currentActive && !flatIndexByKey.has(currentActive)) {
      activeTileKey = null;
    }

    if (currentFocused && !flatIndexByKey.has(currentFocused)) {
      if (flatTiles.length === 0) {
        focusedKey = null;
        if (gridHadFocus) {
          gridHadFocus = false;
          searchInput?.focus();
        }
        return;
      }
      const nextIdx = Math.min(lastFocusedIndex, flatTiles.length - 1);
      const neighbour = flatTiles[nextIdx];
      focusedKey = neighbour.key;
      lastFocusedIndex = nextIdx;
      const shouldFocus =
        gridHadFocus ||
        (typeof document !== 'undefined' &&
          (document.activeElement === null ||
            document.activeElement === document.body ||
            !panelEl?.contains(document.activeElement)));
      if (shouldFocus) {
        focusFlatTile(neighbour);
      }
    }
  });

  function focusFlatTile(tile: FlatTile) {
    activeTileKey = tile.key;
    vlist?.scrollToIndex(tile.rowIndex, { align: 'nearest' });
    const selector = `[data-tile-key="${escapeAttr(tile.key)}"]`;
    const immediate = viewportEl?.querySelector<HTMLElement>(selector);
    if (immediate) {
      immediate.focus();
      return;
    }
    void tick().then(() => {
      viewportEl?.querySelector<HTMLElement>(selector)?.focus();
    });
  }

  function closePanel() {
    if (onclose) onclose();
    else stickerPanel.close();
  }

  function closeAndReturnFocus() {
    closePanel();
    if (!focusComposer()) {
      void tick().then(() => focusComposer());
    }
  }

  function onPanelKeydown(e: KeyboardEvent) {
    if (e.key === 'Escape' && !contextMenu.isOpen) {
      e.preventDefault();
      e.stopPropagation();
      closeAndReturnFocus();
    }
  }

  function selectTab(tab: StickerPanelTab) {
    stickerPanel.setTab(tab);
  }

  function onTabKeydown(e: KeyboardEvent, index: number) {
    const next = nextRovingIndex(index, TABS.length, e.key, {
      orientation: 'horizontal',
      rtl: typeof document !== 'undefined' && document.documentElement.dir === 'rtl',
    });
    if (next === null) return;
    e.preventDefault();
    selectTab(TABS[next].id);
    tablistEl?.querySelectorAll<HTMLElement>('[role="tab"]')[next]?.focus();
  }

  function onTileKeydown(e: KeyboardEvent, tileKey: string) {
    const { flatTiles, flatIndexByKey, tileRows } = layoutData;
    const idx = flatIndexByKey.get(tileKey);
    if (idx === undefined) return;
    const current = flatTiles[idx];
    let targetIdx: number | null = null;

    if (e.key === 'ArrowRight') {
      targetIdx = Math.min(idx + 1, flatTiles.length - 1);
    } else if (e.key === 'ArrowLeft') {
      targetIdx = Math.max(idx - 1, 0);
    } else if (e.key === 'ArrowDown') {
      const nextRow = tileRows[current.tileRowIndex + 1];
      if (nextRow) {
        targetIdx = nextRow.startFlatIndex + Math.min(current.colIndex, nextRow.count - 1);
      }
    } else if (e.key === 'ArrowUp') {
      const prevRow = tileRows[current.tileRowIndex - 1];
      if (prevRow) {
        targetIdx = prevRow.startFlatIndex + Math.min(current.colIndex, prevRow.count - 1);
      }
    } else if (e.key === 'Home') {
      targetIdx = 0;
    } else if (e.key === 'End') {
      targetIdx = flatTiles.length - 1;
    }

    if (targetIdx === null || targetIdx === idx) return;
    e.preventDefault();
    const target = flatTiles[targetIdx];
    focusedKey = target.key;
    lastFocusedIndex = targetIdx;
    gridHadFocus = true;
    focusFlatTile(target);
  }

  function onTileActivate(tileKey: string, viaFocus: boolean) {
    activeTileKey = tileKey;
    if (viaFocus) {
      focusedKey = tileKey;
      const idx = layoutData.flatIndexByKey.get(tileKey);
      if (idx !== undefined) lastFocusedIndex = idx;
      gridHadFocus = true;
    }
  }

  function onTileDeactivate(tileKey: string) {
    if (activeTileKey === tileKey) {
      activeTileKey = null;
    }
  }

  function onViewportFocusOut(e: FocusEvent) {
    const next = e.relatedTarget as Node | null;
    if (next && !viewportEl?.contains(next)) {
      gridHadFocus = false;
    }
  }

  function sendSticker(sticker: StickerDto) {
    const replyTo = timelineStore.roomId === roomId ? (timelineStore.replyTo?.event_id ?? null) : null;
    if (replyTo) timelineStore.cancelCompose();
    void stickers.send(roomId, sticker, replyTo);
  }

  function jumpToSection(sectionId: string) {
    if (searching) query = '';
    activeSectionId = sectionId;
    void tick().then(() => {
      const idx = layoutData.sectionRowIndex.get(sectionId);
      if (idx !== undefined) {
        vlist?.scrollToIndex(idx, { align: 'start' });
      }
    });
  }

  function packInitial(title: string): string {
    const trimmed = title.trim();
    if (!trimmed) return '#';
    return [...trimmed][0].toUpperCase();
  }

  function tilePackTitle(row: Extract<PanelRow, { kind: 'tiles' }>, sticker: StickerDto): string {
    if (row.sectionKind === 'recent') {
      return packTitlesById.get(sticker.pack_id) || row.packTitle;
    }
    return row.packTitle;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<aside
  class="sticker-panel"
  aria-label={t('sticker-panel-title')}
  bind:this={panelEl}
  onkeydown={onPanelKeydown}
>
  <header class="panel-head">
    <div
      class="tabs"
      role="tablist"
      aria-label={t('sticker-panel-tabs')}
      bind:this={tablistEl}
    >
      {#each TABS as tab, i (tab.id)}
        {@const selected = activeTab === tab.id}
        <div
          id="{uid}-tab-{tab.id}"
          class="tab"
          class:selected
          role="tab"
          aria-selected={selected}
          aria-controls="{uid}-panel-{tab.id}"
          tabindex={rovingTabindex(i, activeTabIndex)}
          onclick={() => selectTab(tab.id)}
          onkeydown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              selectTab(tab.id);
              return;
            }
            onTabKeydown(e, i);
          }}
        >
          {tab.label()}
        </div>
      {/each}
    </div>
    <IconButton
      icon={X}
      size="sm"
      ariaLabel={t('sticker-panel-close')}
      tooltip={t('common-close')}
      onclick={closeAndReturnFocus}
    />
  </header>

  {#if activeTab === 'emoji'}
    <div
      id="{uid}-panel-emoji"
      class="tab-panel emoji-panel"
      role="tabpanel"
      aria-labelledby="{uid}-tab-emoji"
    >
      <EmojiPicker
        onpick={(emoji) => stickerPanel.pickEmoji(emoji)}
        onclose={closeAndReturnFocus}
        {onsearchfocus}
        {onsearching}
      />
    </div>
  {:else}
    <div
      id="{uid}-panel-stickers"
      class="tab-panel stickers-panel"
      role="tabpanel"
      aria-labelledby="{uid}-tab-stickers"
    >
      {#if stickersAsPhotos}
        <p class="photo-note" data-photo-note>{t('sticker-panel-photos-note')}</p>
      {/if}

      <div class="search-row">
        <TextField
          bind:value={query}
          bind:el={searchInput}
          icon={Search}
          type="search"
          placeholder={t('sticker-panel-search-placeholder')}
          aria-label={t('sticker-panel-search-label')}
          onfocus={() => onsearchfocus?.(true)}
          onblur={() => onsearchfocus?.(false)}
        />
      </div>

      <div
        class="status-line"
        class:visually-hidden={!stickers.statusNotice}
        role="status"
        aria-live="polite"
        aria-atomic="true"
      >
        {stickers.statusNotice ?? ''}
      </div>

      {#if stickers.error}
        <div class="error-line" role="alert">
          <span class="error-text">{stickers.error}</span>
          <IconButton
            icon={X}
            size="sm"
            ariaLabel={t('sticker-panel-dismiss-error')}
            tooltip={t('common-close')}
            onclick={() => stickers.clearError()}
          />
        </div>
      {/if}

      <div
        class="grid-viewport"
        bind:this={viewportEl}
        onfocusout={onViewportFocusOut}
      >
        {#if stickers.loading && layoutData.rows.length === 0}
          <p class="empty-state">{t('sticker-panel-loading')}</p>
        {:else if layoutData.rows.length === 0}
          <div class="empty-state">
            <p>{searching ? t('sticker-panel-no-matches') : t('sticker-panel-empty')}</p>
            {#if !searching}
              <Button variant="secondary" size="sm" icon={Plus} onclick={() => void stickers.importFile()}>
                {t('sticker-panel-import')}
              </Button>
            {/if}
          </div>
        {:else}
          <VList
            bind:this={vlist}
            data={layoutData.rows}
            getKey={(row: PanelRow) => row.key}
            itemSize={72}
            bufferSize={240}
            ssrCount={12}
            keepMounted={focusedRowIndices}
            aria-label={t('sticker-panel-grid-label')}
            style="height: 100%; width: 100%; overflow-x: hidden; overscroll-behavior: contain;"
          >
            {#snippet children(row: PanelRow)}
              {#if row.kind === 'header'}
                <div
                  class="section-header"
                  data-section-header={row.sectionId}
                  data-section-kind={row.sectionKind}
                >
                  <span class="section-title" data-section-title title={row.title}>{row.title}</span>
                  <span class="section-count" aria-hidden="true">{row.count}</span>
                </div>
              {:else}
                <div class="tile-row" style:--sticker-cols={columns}>
                  {#each row.stickers as sticker (sticker.id)}
                    {@const tileKey = `${row.sectionId}:${sticker.id}`}
                    <StickerTile
                      {sticker}
                      {tileKey}
                      packTitle={tilePackTitle(row, sticker)}
                      active={activeTileKey === tileKey}
                      converting={stickers.converting.has(sticker.id)}
                      tabindex={effectiveFocusedKey === tileKey ? 0 : -1}
                      isSaved={row.isSaved}
                      onactivate={(viaFocus) => onTileActivate(tileKey, viaFocus)}
                      ondeactivate={() => onTileDeactivate(tileKey)}
                      onsend={() => sendSticker(sticker)}
                      onremove={row.isSaved ? () => void stickers.remove(sticker.id) : undefined}
                      onkeydown={(e) => onTileKeydown(e, tileKey)}
                    />
                  {/each}
                </div>
              {/if}
            {/snippet}
          </VList>
        {/if}
      </div>

      <div class="pack-strip" role="toolbar" aria-label={t('sticker-panel-packs')}>
        <div class="pack-scroll">
          {#each allSections as sec (sec.id)}
            <div
              class="pack-btn"
              class:current={activeSectionId === sec.id}
              role="button"
              tabindex="0"
              aria-label={sec.title}
              title={sec.title}
              data-pack-jump={sec.id}
              onclick={() => jumpToSection(sec.id)}
              onkeydown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  jumpToSection(sec.id);
                }
              }}
            >
              {#if sec.kind === 'saved'}
                <Icon icon={StickyNote} size={16} />
              {:else if sec.kind === 'recent'}
                <Icon icon={Clock} size={16} />
              {:else if sec.kind === 'telegram_favourites'}
                <Icon icon={Trophy} size={16} />
              {:else}
                <span class="pack-monogram" aria-hidden="true">{packInitial(sec.title)}</span>
              {/if}
            </div>
          {/each}
        </div>
        <IconButton
          icon={Plus}
          size="sm"
          ariaLabel={t('sticker-panel-import')}
          tooltip={t('sticker-panel-import')}
          onclick={() => void stickers.importFile()}
        />
      </div>
    </div>
  {/if}
</aside>

<style>
  .sticker-panel {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    background: var(--alloy-color-surface-panel);
    color: var(--alloy-color-text-primary);
  }

  .panel-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
    flex: none;
    min-width: 0;
    padding: var(--alloy-spacing-scale-2);
    border-bottom: 1px solid var(--alloy-color-border-subtle);
  }

  .tabs {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    min-width: 0;
    flex: 1 1 auto;
  }

  .tab {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-height: 28px;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
    border-radius: var(--alloy-radii-md);
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: var(--alloy-typography-line-height-tight);
    cursor: pointer;
    user-select: none;
    white-space: nowrap;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }

  .tab:hover {
    background: var(--alloy-color-surface-hover);
    color: var(--alloy-color-text-primary);
  }

  .tab.selected {
    background: var(--alloy-color-accent-subtle);
    color: var(--alloy-color-accent-primary);
  }

  .tab:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }

  .tab-panel {
    display: flex;
    flex-direction: column;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }

  .photo-note {
    flex: none;
    margin: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-2) 0;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-status-draft-bg);
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-xs);
    line-height: var(--alloy-typography-line-height-normal);
  }

  .search-row {
    flex: none;
    padding: var(--alloy-spacing-scale-2);
  }

  .status-line {
    flex: none;
    margin: 0 var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-1);
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-xs);
    line-height: var(--alloy-typography-line-height-normal);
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

  .error-line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
    flex: none;
    margin: 0 var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-2);
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-status-failed-bg);
    color: var(--alloy-color-status-error);
    font-size: var(--alloy-typography-size-xs);
    line-height: var(--alloy-typography-line-height-normal);
  }

  .error-text {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .grid-viewport {
    position: relative;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }

  .empty-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--alloy-spacing-scale-3);
    height: 100%;
    padding: var(--alloy-spacing-scale-4);
    text-align: center;
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-sm);
  }

  .empty-state p {
    margin: 0;
  }

  .section-header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--alloy-spacing-scale-2);
    width: 100%;
    max-width: 100%;
    min-width: 0;
    overflow: hidden;
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-1);
    box-sizing: border-box;
  }

  .section-title {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-bold);
    line-height: var(--alloy-typography-line-height-normal);
    text-transform: uppercase;
    letter-spacing: var(--alloy-letter-spacing-caps);
  }

  .section-count {
    flex: none;
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-xs);
    font-variant-numeric: tabular-nums;
  }

  .tile-row {
    display: grid;
    grid-template-columns: repeat(var(--sticker-cols, 4), minmax(0, 1fr));
    gap: var(--alloy-spacing-scale-1);
    width: 100%;
    min-width: 0;
    padding: 0 var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-1);
    box-sizing: border-box;
  }

  .pack-strip {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    flex: none;
    min-width: 0;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    border-top: 1px solid var(--alloy-color-border-subtle);
    background: var(--alloy-color-surface-panel);
  }

  .pack-scroll {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    flex: 1 1 auto;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }

  .pack-scroll::-webkit-scrollbar {
    display: none;
  }

  .pack-btn {
    display: inline-grid;
    place-items: center;
    flex: none;
    width: 28px;
    height: 28px;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
    user-select: none;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }

  .pack-btn:hover {
    background: var(--alloy-color-surface-hover);
    color: var(--alloy-color-text-primary);
  }

  .pack-btn.current {
    background: var(--alloy-color-accent-subtle);
    color: var(--alloy-color-accent-primary);
  }

  .pack-btn:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 1px;
  }

  .pack-monogram {
    font-size: var(--alloy-typography-size-xs);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: 1;
  }

  @media (max-width: 899px), (pointer: coarse) {
    .tab {
      min-height: var(--alloy-touch-target);
    }
    .pack-btn {
      width: var(--alloy-touch-target);
      height: var(--alloy-touch-target);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .tab,
    .pack-btn {
      transition: none;
    }
  }
</style>
