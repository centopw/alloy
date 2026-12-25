<script lang="ts">
  import { getInitials } from '$lib/identity/initials';
  import {
    AVATAR_WHITE,
    getUserColorValue,
    getUserColorVar,
    pickAvatarOnColor
  } from '$lib/identity/userColor';
  import { themeStore } from '$lib/theme/theme.svelte';
  import { avatarMediaIdForUrl, checkThumbnailBounds } from './thumbnailGuard';

  import { t } from '$lib/i18n';
  interface Props {
    userId?: string;
    displayName?: string | null;
    /** A URL the webview can load directly (already resolved through the media cache). */
    src?: string | null;
    /** Optional stored media id for dev-only oversized-thumbnail diagnostics. */
    mediaId?: string | null;
    /** Named preset, or a diameter in CSS pixels. */
    size?: 'xs' | 'sm' | 'md' | 'lg' | 'xl' | number;
    /** Circles throughout the app: people, chats and groups alike. `rounded` is for a square tile
     *  that is not an identity, never for a room. */
    shape?: 'circle' | 'rounded';
    presence?: 'online' | 'away' | 'busy' | 'offline' | null;
    alt?: string;
    /** Omit role="img" and aria-label when a parent button already names the user or room. */
    decorative?: boolean;
    class?: string;
  }

  let {
    userId,
    displayName,
    src = null,
    mediaId = null,
    size = 'md',
    shape = 'circle',
    presence = null,
    alt,
    decorative = false,
    class: className = ''
  }: Props = $props();

  /** The image URL that last failed to load, so a failed source falls back to initials. */
  let failedSrc = $state<string | null>(null);

  const sizePixels: Record<string, number> = {
    xs: 20,
    sm: 28,
    md: 36,
    lg: 48,
    xl: 64
  };

  const fontSizes: Record<string, number> = {
    xs: 10,
    sm: 12,
    md: 14,
    lg: 18,
    xl: 24
  };

  const dotSizes: Record<string, number> = {
    xs: 6,
    sm: 8,
    md: 10,
    lg: 12,
    xl: 14
  };

  const currentSize = $derived(typeof size === 'number' ? size : (sizePixels[size] ?? 36));
  const currentFontSize = $derived(
    typeof size === 'number' ? Math.round(size * 0.38) : (fontSizes[size] ?? 14)
  );
  const currentDotSize = $derived(
    typeof size === 'number'
      ? Math.min(14, Math.max(6, Math.round(size * 0.22)))
      : (dotSizes[size] ?? 10)
  );
  const initials = $derived(getInitials(displayName, userId));
  const userColor = $derived(getUserColorValue(userId));
  const effectiveAlt = $derived(alt || displayName || userId || 'Avatar');
  /**
   * A11Y-20: `role="img"` makes descendants presentational, so presence has to live in the
   * accessible name instead of a child label. The name is announced once: the inner <img> is
   * decorative (`alt=""`) and the dot is `aria-hidden`.
   */
  const accessibleName = $derived(
    presence ? `${effectiveAlt}, ${t('avatar-presence-status', { presence })}` : effectiveAlt
  );

  /** A11Y-01: initials colour comes from the resolved fill, not a fixed white. */
  let rootEl = $state<HTMLElement | undefined>();
  let onColor = $state<string>(AVATAR_WHITE);

  /** Resolve the avatar fill from computed style (`--avatar-bg` resolves `var(--alloy-color-user-N)`). */
  function resolveAvatarFill(element: HTMLElement): string | null {
    const computed = getComputedStyle(element).backgroundColor;
    if (computed && computed !== 'transparent' && computed !== 'rgba(0, 0, 0, 0)') return computed;
    if (typeof document === 'undefined') return null;
    return getComputedStyle(document.documentElement).getPropertyValue(getUserColorVar(userId)).trim() || null;
  }

  $effect(() => {
    // Re-run after a theme switch (the palette has changed by then) and when a reusable row hands
    // this instance a different user. Both are reactive reads, not values the effect uses.
    void themeStore.activeTheme;
    void userId;
    if (!rootEl) return;
    onColor = pickAvatarOnColor(resolveAvatarFill(rootEl));
  });

  const imageSrc = $derived(src || null);

  const onImageLoad = import.meta.env.DEV
    ? (e: Event) => {
        const id =
          mediaId ??
          (imageSrc ? avatarMediaIdForUrl(imageSrc) : null) ??
          (userId ? `avatar:${userId}` : 'avatar');
        checkThumbnailBounds(e.currentTarget as HTMLImageElement, id);
      }
    : undefined;
</script>

<div
  class="alloy-avatar {className}"
  data-shape={shape}
  style:--avatar-size="{currentSize}px"
  style:--avatar-font-size="{currentFontSize}px"
  style:--avatar-dot-size="{currentDotSize}px"
  style:--avatar-bg={userColor}
  style:--avatar-color={onColor}
  bind:this={rootEl}
  role={decorative ? undefined : 'img'}
  aria-label={decorative ? undefined : accessibleName}
  aria-hidden={decorative ? 'true' : undefined}
>
  {#if imageSrc && imageSrc !== failedSrc}
    <img
      class="alloy-avatar-image"
      src={imageSrc}
      alt=""
      onload={onImageLoad}
      onerror={() => (failedSrc = imageSrc)}
    />
  {:else}
    <span
      class="alloy-avatar-initials"
      aria-hidden="true"
      data-initials={initials}
    ></span>
  {/if}

  {#if presence}
    <span
      class="alloy-avatar-presence"
      data-presence={presence}
      aria-hidden="true"
    ></span>
  {/if}
</div>

<style>
  .alloy-avatar {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--avatar-size);
    height: var(--avatar-size);
    min-width: var(--avatar-size);
    min-height: var(--avatar-size);
    border-radius: var(--alloy-radii-full);
    background-color: var(--avatar-bg);
    color: var(--avatar-color);
    font-size: var(--avatar-font-size);
    font-weight: var(--alloy-typography-weight-semibold);
    user-select: none;
    overflow: visible;
  }

  .alloy-avatar[data-shape='rounded'] {
    border-radius: min(calc(var(--avatar-size) * 0.28), var(--alloy-radii-lg));
  }

  .alloy-avatar-image {
    width: 100%;
    height: 100%;
    object-fit: cover;
    border-radius: inherit;
  }

  .alloy-avatar-initials {
    line-height: 1;
  }

  .alloy-avatar-initials::before {
    content: attr(data-initials);
  }

  .alloy-avatar-presence {
    position: absolute;
    bottom: 0;
    right: 0;
    width: var(--avatar-dot-size);
    height: var(--avatar-dot-size);
    border-radius: var(--alloy-radii-full);
    border: 2px solid var(--alloy-color-surface-canvas);
    box-sizing: content-box;
  }

  .alloy-avatar-presence[data-presence='online'] {
    background-color: var(--alloy-color-status-online);
  }

  .alloy-avatar-presence[data-presence='away'] {
    background-color: var(--alloy-color-status-away);
  }

  .alloy-avatar-presence[data-presence='busy'] {
    background-color: var(--alloy-color-status-busy);
  }

  .alloy-avatar-presence[data-presence='offline'] {
    background-color: var(--alloy-color-status-offline);
  }
</style>
