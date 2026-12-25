<script lang="ts">
  import { client } from '$lib/ipc';
  import type { StickerDto } from '$lib/generated';
  import { localFileUrl } from '$lib/platform/files';
  import { releaseMedia } from '$lib/platform/releaseMedia';
  import { contextmenu } from '$lib/platform/contextmenu';
  import type { MenuItem } from '$lib/stores/contextmenu.svelte';
  import { isStaticImageUrl, stickerMimeForFormat } from '$lib/stores/stickers.svelte';
  import { themeStore } from '$lib/theme/theme.svelte';
  import { Trash2 } from '$lib/icons';
  import LottieSticker from '../timeline/LottieSticker.svelte';
  import { checkThumbnailBounds } from '../common/thumbnailGuard';
  import { t } from '$lib/i18n';

  interface Props {
    sticker: StickerDto;
    tileKey: string;
    packTitle: string;
    active: boolean;
    converting: boolean;
    tabindex: 0 | -1;
    isSaved: boolean;
    onactivate: (viaFocus: boolean) => void;
    ondeactivate: () => void;
    onsend: () => void;
    onremove?: () => void;
    onkeydown?: (e: KeyboardEvent) => void;
  }

  let {
    sticker,
    tileKey,
    packTitle,
    active,
    converting,
    tabindex,
    isSaved,
    onactivate,
    ondeactivate,
    onsend,
    onremove,
    onkeydown,
  }: Props = $props();

  const animated = $derived(sticker.format !== 'static');
  const reducedMotion = $derived(
    themeStore.preferences.prefersReducedMotion || themeStore.systemPreferences.prefersReducedMotion,
  );
  const accessibleName = $derived(
    sticker.emoji?.trim() ? `${sticker.emoji.trim()} ${packTitle}` : packTitle,
  );

  let thumbSrc = $state<string | null>(null);
  let thumbFailed = $state(false);
  let animSrc = $state<string | null>(null);
  let animReady = $state(false);

  const onThumbLoad = import.meta.env.DEV
    ? (e: Event) => checkThumbnailBounds(e.currentTarget as HTMLImageElement, sticker.id)
    : undefined;

  async function fetchMediaUrl(mediaId: string, kind: 'thumbnail' | 'file'): Promise<string> {
    const res = await client.invoke({
      action: 'GetMedia',
      params: {
        source: { media_id: mediaId },
        kind,
        mime_type: stickerMimeForFormat(sticker.format),
      },
    });
    if (res.type !== 'Media') throw new Error(`unexpected response: ${res.type}`);
    return await localFileUrl(res.payload.path);
  }

  // Resolve still thumbnail for idle tile display. Animated files (.tgs / .webm) are never fed to <img>.
  $effect(() => {
    const filePath = sticker.file_path;
    const mediaId = sticker.media_id;
    const format = sticker.format;
    let cancelled = false;
    thumbSrc = null;
    thumbFailed = false;

    void (async () => {
      if (filePath) {
        try {
          const url = await localFileUrl(filePath);
          if (!cancelled && (format === 'static' || isStaticImageUrl(url))) {
            thumbSrc = url;
            return;
          }
        } catch {
          // Fall through to media_id thumbnail if available.
        }
      }
      if (mediaId) {
        try {
          const url = await fetchMediaUrl(mediaId, 'thumbnail');
          if (!cancelled && (format === 'static' || isStaticImageUrl(url))) {
            thumbSrc = url;
          }
        } catch {
          // Keep neutral fallback.
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  });

  // Resolve animated payload ONLY while this tile is hovered or focused.
  $effect(() => {
    if (!active || !animated) {
      animSrc = null;
      animReady = false;
      return;
    }
    const filePath = sticker.file_path;
    const mediaId = sticker.media_id;
    let cancelled = false;
    animReady = false;

    // Fast path when a non-static file_path is already directly usable (e.g. Saved .tgs/.webm or dev data URL).
    if (filePath && !isStaticImageUrl(filePath) && (filePath.startsWith('data:') || !mediaId)) {
      void localFileUrl(filePath)
        .then((url) => {
          if (!cancelled) animSrc = url;
        })
        .catch(() => {
          if (!cancelled) animSrc = null;
        });
      return () => {
        cancelled = true;
      };
    }

    void (async () => {
      try {
        if (mediaId) {
          const url = await fetchMediaUrl(mediaId, 'file');
          if (!cancelled) animSrc = url;
        } else if (filePath) {
          const url = await localFileUrl(filePath);
          if (!cancelled) animSrc = url;
        }
      } catch {
        if (!cancelled) animSrc = null;
      }
    })();

    return () => {
      cancelled = true;
    };
  });

  function tileMenu(): MenuItem[] {
    if (!isSaved || !onremove) return [];
    return [
      {
        id: 'remove-sticker',
        label: t('sticker-panel-remove'),
        icon: Trash2,
        danger: true,
        onselect: onremove,
      },
    ];
  }

  function handleKeydown(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      onsend();
      return;
    }
    onkeydown?.(e);
  }
</script>

<div
  class="tile"
  class:active
  class:converting
  role="button"
  {tabindex}
  aria-label={accessibleName}
  aria-busy={converting || undefined}
  data-sticker-tile
  data-sticker-id={sticker.id}
  data-tile-key={tileKey}
  use:contextmenu={tileMenu}
  onclick={onsend}
  onkeydown={handleKeydown}
  onmouseenter={() => onactivate(false)}
  onmouseleave={ondeactivate}
  onfocus={() => onactivate(true)}
  onblur={ondeactivate}
>
  <span class="media" aria-hidden="true">
    {#if active && animated && animSrc}
      {#if sticker.format === 'video'}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video
          use:releaseMedia
          data-sticker-player="video"
          src={animSrc}
          autoplay={!reducedMotion}
          muted
          loop
          playsinline
          preload="auto"
          onloadeddata={() => (animReady = true)}
          onerror={() => {
            animReady = false;
            animSrc = null;
          }}
        ></video>
      {:else}
        <LottieSticker
          src={animSrc}
          paused={reducedMotion}
          onready={() => (animReady = true)}
          onfailure={() => {
            animReady = false;
            animSrc = null;
          }}
        />
      {/if}
    {/if}
    {#if !active || !animated || !animReady}
      {#if thumbSrc && !thumbFailed}
        <img
          src={thumbSrc}
          alt=""
          loading="lazy"
          decoding="async"
          onload={onThumbLoad}
          onerror={() => (thumbFailed = true)}
        />
      {:else if sticker.emoji}
        <span class="glyph">{sticker.emoji}</span>
      {:else}
        <span class="placeholder"></span>
      {/if}
    {/if}
  </span>

  {#if animated}
    <span class="anim-dot" aria-hidden="true"></span>
  {/if}

  {#if converting}
    <span class="converting-veil" aria-hidden="true">
      <span class="spinner"></span>
    </span>
  {/if}
</div>

<style>
  .tile {
    position: relative;
    display: grid;
    place-items: center;
    aspect-ratio: 1;
    width: 100%;
    min-width: 0;
    padding: var(--alloy-spacing-scale-1);
    border-radius: var(--alloy-radii-md);
    background: transparent;
    cursor: pointer;
    user-select: none;
    touch-action: manipulation;
    transition: background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }

  .tile:hover,
  .tile.active {
    background: var(--alloy-color-surface-hover);
  }

  .tile:active {
    background: var(--alloy-color-surface-active);
  }

  .tile:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: -2px;
  }

  .media {
    position: relative;
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    overflow: hidden;
    pointer-events: none;
  }

  .media img,
  .media video {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }

  .glyph {
    font-size: 2rem;
    line-height: 1;
  }

  .placeholder {
    width: 68%;
    height: 68%;
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-surface-subtle);
  }

  .anim-dot {
    position: absolute;
    right: 5px;
    bottom: 5px;
    width: 6px;
    height: 6px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-accent-primary);
    pointer-events: none;
  }

  .converting-veil {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    border-radius: var(--alloy-radii-md);
    background: color-mix(in srgb, var(--alloy-color-surface-canvas) 55%, transparent);
    pointer-events: none;
  }

  .spinner {
    width: 18px;
    height: 18px;
    border: 2px solid var(--alloy-color-border-prominent);
    border-top-color: var(--alloy-color-accent-primary);
    border-radius: var(--alloy-radii-full);
    animation: sticker-spin 700ms linear infinite;
  }

  @keyframes sticker-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .tile {
      transition: none;
    }
    .spinner {
      animation: none;
    }
  }
</style>
