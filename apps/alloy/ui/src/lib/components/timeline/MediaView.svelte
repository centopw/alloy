<script lang="ts">
  import { client } from '$lib/ipc';
  import type { MediaSource } from '$lib/generated';
  import { formatBytes } from '$lib/content/format';
  import { localFileUrl } from '$lib/platform/files';
  import { releaseMedia } from '$lib/platform/releaseMedia';
  import { themeStore } from '$lib/theme/theme.svelte';
  import LottieSticker from './LottieSticker.svelte';
  import MediaLightbox from './MediaLightbox.svelte';
  import { prefs } from '$lib/stores/prefs.svelte';
  import { Icon, Download, Play } from '$lib/icons';
  import { checkThumbnailBounds } from '../common/thumbnailGuard';
  import { t } from '$lib/i18n';
  interface Props {
    /** The stored media object; its bytes are fetched through `GetMedia`. */
    source: MediaSource;
    mimeType: string;
    /** Caption, or the file name for attachments. */
    body: string;
    /** `image`, `video`, `file` or `sticker`; audio and voice notes use `AudioPlayer`. */
    mediaKind: string;
    sizeBytes: number;
    width?: number | null;
    height?: number | null;
    /** Optional event ID for the caller's own bookkeeping. */
    eventId?: string | null;
    /** Saves a file row through the caller's download path; omitted for callers that cannot save. */
    ondownload?: (() => void) | null;
  }

  let {
    source,
    mimeType,
    body,
    mediaKind,
    sizeBytes,
    width = null,
    height = null,
    ondownload = null,
  }: Props = $props();

  let thumbSrc = $state<string | null>(null);
  /** Set while the picture is open at full size; the lightbox reads it. */
  let lightboxSrc = $state<string | null>(null);
  let fileSrc = $state<string | null>(null);
  let failed = $state(false);
  let loadingFile = $state(false);
  // Bumped by Retry: the fetch effect re-runs for the same source.
  let attempt = $state(0);

  const sticker = $derived(mediaKind === 'sticker');
  const animated = $derived(sticker && (mimeType === 'video/webm' || mimeType === 'application/x-tgsticker'));
  const stickerLabel = $derived(body.trim() || t('timeline-preview-sticker'));
  const reducedMotion = $derived(
    themeStore.preferences.prefersReducedMotion || themeStore.systemPreferences.prefersReducedMotion,
  );
  let stickerSrc = $state<string | null>(null);
  let stickerReady = $state(false);
  let previewFailed = $state(false);
  const visual = $derived(mediaKind === 'image' || sticker);
  const video = $derived(mediaKind === 'video');
  const loadFailed = $derived((visual || video) && failed);
  const aspect = $derived(width && height ? `${width} / ${height}` : '4 / 3');
  /**
   * The frame's own width: the 400px cap, or less when the 360px height cap binds first. It has to
   * be definite. A percentage-width image inside a shrink-to-fit message box contributes its
   * natural width to the box, so a frame that is only clamped by `max-width` ends up narrower
   * than the bubble around it and sits off to one side with the timestamp far away.
   */
  const ratio = $derived(width && height ? width / height : 4 / 3);
  /** A caption that is only the file name belongs to the attachment row, not to the picture. */
  const caption = $derived(body || t('media-view-attachment'));
  /**
   * Splits the file name so truncation eats the stem, never the extension. The extension doubles as
   * the file-type label; an unknown or over-long suffix stays part of the name instead of becoming
   * a made-up type.
   */
  const fileParts = $derived.by(() => {
    const name = caption;
    const dot = name.lastIndexOf('.');
    const suffix = dot > 0 && dot < name.length - 1 ? name.slice(dot + 1) : '';
    const known = /^[A-Za-z0-9]{1,5}$/.test(suffix);
    return {
      base: known ? name.slice(0, dot) : name,
      ext: known ? `.${suffix}` : '',
      kind: known ? suffix.toUpperCase() : '',
    };
  });

  function retryLoad() { attempt += 1; }

  const onThumbLoad = import.meta.env.DEV
    ? (e: Event) => checkThumbnailBounds(e.currentTarget as HTMLImageElement, source.media_id) : undefined;

  async function fetchPath(kind: 'thumbnail' | 'file', mime: string | null): Promise<string> {
    const res = await client.invoke({
      action: 'GetMedia',
      params: { source, kind, mime_type: mime },
    });
    if (res.type !== 'Media') throw new Error(`unexpected response: ${res.type}`);
    return await localFileUrl(res.payload.path);
  }

  // Pictures show the cached file. The engine has no poster for a video (GetMedia serves the one
  // file), so a video keeps its placeholder under the play badge until it is played.
  $effect(() => {
    const mime = visual ? mimeType : null;
    // Reading `attempt` makes a retry re-run the fetch for the same source.
    void attempt;
    if (mime === null) return;
    let cancelled = false;
    thumbSrc = null;
    failed = false;
    previewFailed = false;
    stickerSrc = null;
    stickerReady = false;
    const animation = animated;
    if (animation) {
      fetchPath('file', mime)
        .then((url) => {
          if (!cancelled) stickerSrc = url;
        })
        .catch(() => {
          if (!cancelled) failed = true;
        });
    }
    fetchPath('thumbnail', mime)
      .then((url) => {
        // Without a preview GetMedia returns the original, including TGS cached as .bin.
        if (!cancelled && (!animation || /\.(webp|png|jpe?g)(?:[?#]|$)/i.test(url))) thumbSrc = url;
      })
      .catch(() => {
        if (!cancelled && !animation) failed = true;
      });
    return () => {
      cancelled = true;
    };
  });

  // Autoplay is best-effort: if the file cannot be fetched, the poster stays and Play still opens it.
  $effect(() => {
    if (!video || !prefs.autoplayMedia) return;
    let cancelled = false;
    fileSrc = null;
    void fetchPath('file', mimeType)
      .then((url) => {
        if (!cancelled) fileSrc = url;
      })
      .catch(() => {
        if (!cancelled) fileSrc = null;
      });
    return () => {
      cancelled = true;
    };
  });

  /** Images open full size; videos play in place when the file is already cached. */
  async function openFullSize() {
    if (visual) {
      try {
        // The picture opens in the app, not in whatever the operating system associates with the
        // file: handing a path to the opener showed nothing on builds that refuse local paths.
        lightboxSrc = await fetchPath('file', mimeType);
      } catch {
        failed = true;
      }
      return;
    }
    if (fileSrc) return;
    loadingFile = true;
    try {
      fileSrc = await fetchPath('file', mimeType);
    } catch {
      failed = true;
    } finally {
      loadingFile = false;
    }
  }
</script>

{#snippet frameContent()}
  {#if video && fileSrc}
    <!-- svelte-ignore a11y_media_has_caption -->
    <video use:releaseMedia src={fileSrc} controls autoplay={prefs.autoplayMedia} playsinline aria-label={body || t('media-view-video')}></video>
  {:else if thumbSrc}
    <img src={thumbSrc} alt={body} loading="lazy" onload={onThumbLoad} onerror={() => { if (sticker) previewFailed = true; else failed = true; }} />
  {:else}
    <div class="placeholder" aria-busy="true"></div>
  {/if}
{/snippet}

{#if loadFailed}
  <div class="frame frame-error" style="min-height: 120px;" role="group" aria-label={t('media-view-media-did-not-load')}>
    <span class="error-text">
      {sticker ? t('media-view-sticker-error') : video ? t('media-view-video-error') : t('media-view-image-error')}
    </span>
    <button type="button" class="retry" onclick={retryLoad}>{t('common-retry')}</button>
  </div>
{:else if animated || (sticker && previewFailed)}
  <div class="frame sticker" style="aspect-ratio: {aspect}; --ratio: {ratio};" role="img" aria-label={stickerLabel}>
    {#if stickerSrc}
      {#if mimeType === 'video/webm'}
        {#key reducedMotion}
          <video
            use:releaseMedia
            src={stickerSrc}
            autoplay={!reducedMotion}
            muted
            loop
            playsinline
            preload="auto"
            onloadeddata={() => (stickerReady = true)}
            onerror={() => { stickerReady = false; stickerSrc = null; }}
          ></video>
        {/key}
      {:else}
        <LottieSticker src={stickerSrc} paused={reducedMotion} onready={() => (stickerReady = true)}
          onfailure={() => { stickerReady = false; stickerSrc = null; }} />
      {/if}
    {/if}
    {#if !stickerReady}
      {#if thumbSrc && !previewFailed}
        <img src={thumbSrc} alt="" onload={onThumbLoad} onerror={() => (previewFailed = true)} />
      {:else}
        <span>{stickerLabel}</span>
      {/if}
    {/if}
  </div>
{:else if visual || video}
  <button
    class="frame frame-open"
    type="button"
    style="aspect-ratio: {aspect}; --ratio: {ratio};"
    aria-label={t('media-open', { name: body || mediaKind })}
    onclick={() => void openFullSize()}
    disabled={loadingFile}
  >
    {#if video && !fileSrc}
      <span class="play" aria-hidden="true"><Icon icon={Play} size={24} /></span>
    {/if}
    {@render frameContent()}
  </button>
{:else}
  <!-- One surface, one save affordance: the document is the message, so nothing wraps it in a
       second bubble and the only control is the leading circle. -->
  <div class="file">
    {#if ondownload}
      <button
        type="button"
        class="file-download"
        aria-label={t('media-download', { name: body || t('media-attachment') })}
        title={t('media-view-download')}
        onclick={ondownload}
      >
        <Icon icon={Download} size={20} />
      </button>
    {/if}
    <span class="file-copy">
      <span class="file-name" title={caption}>
        <span class="file-base">{fileParts.base}</span>{#if fileParts.ext}<span class="file-ext">{fileParts.ext}</span>{/if}
      </span>
      <span class="file-meta">
        {#if fileParts.kind}<span class="file-kind">{fileParts.kind}</span><span aria-hidden="true">·</span>{/if}<span>{formatBytes(sizeBytes)}</span>
      </span>
    </span>
  </div>
{/if}

{#if lightboxSrc}
  <MediaLightbox
    src={lightboxSrc}
    alt={caption}
    onclose={() => (lightboxSrc = null)}
    ondownload={ondownload ? () => ondownload?.() : null}
  />
{/if}

<style>
  .frame {
    position: relative;
    width: min(400px, calc(360px * var(--ratio, 1.3333)));
    max-width: 100%;
    min-width: min(120px, 100%);
    border: 1px solid var(--alloy-color-border-subtle);
    border-radius: var(--alloy-bubble-radius-nested);
    overflow: hidden;
  }
  .sticker {
    display: grid;
    place-items: center;
    border: none;
    color: var(--alloy-color-text-secondary);
    overflow-wrap: anywhere;
  }
  .sticker img,
  .sticker video {
    position: absolute;
    inset: 0;
    object-fit: contain;
  }
  .frame-open {
    cursor: pointer;
  }
  .frame-open:hover {
    opacity: 0.85;
  }
  .frame-open {
    padding: 0;
    border: none;
    background: none;
  }
  button.frame-open:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
    border-radius: var(--alloy-bubble-radius-nested);
  }

  /* A video that has not been fetched yet shows its poster under a play badge. */
  .play {
    position: absolute;
    inset: 50% auto auto 50%;
    display: grid;
    place-items: center;
    width: 48px;
    height: 48px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-scrim);
    color: var(--alloy-danger-text);
    translate: -50% -50%;
  }

  img,
  video {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  /* A file row carries the save control, a name, its type and size on one line. It hugs an ordinary
     name, keeps a comfortable floor, and never passes its parent: the floor and cap both yield to
     100%, so a 320px phone shrinks the row instead of overflowing, and a long unbroken name takes
     the ellipsis on the stem while the extension stays whole. */
  .file {
    display: flex;
    flex-direction: row;
    gap: var(--alloy-spacing-scale-3);
    align-items: center;
    box-sizing: border-box;
    width: fit-content;
    min-width: min(200px, 100%);
    max-width: 100%;
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    border: 1px solid var(--file-border, var(--alloy-color-border-subtle));
    border-radius: var(--alloy-bubble-radius-nested);
    background: var(--file-surface, var(--alloy-color-surface-elevated));
    color: inherit;
  }

  .file-copy {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    align-items: flex-start;
    min-width: 0;
  }

  /* The save control never hides: it is the only affordance on touch. A quiet tinted circle at
     rest, Copper on hover or keyboard focus (Ink on Copper), and a 44px target on touch. */
  .file-download {
    display: inline-grid;
    flex: none;
    place-items: center;
    width: 36px;
    height: 36px;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-full);
    background: color-mix(in srgb, currentColor 8%, transparent);
    color: inherit;
    cursor: pointer;
    transition:
      background-color var(--alloy-motion-duration-fast) ease-out,
      color var(--alloy-motion-duration-fast) ease-out;
  }

  /* `accent-fill` is the Copper panel; `accent-primary` is the deep Copper used for text and rings,
     and Ink on it would not clear AA. */
  .file-download:hover,
  .file-download:focus-visible {
    background: var(--alloy-color-accent-fill);
    color: var(--alloy-color-text-on-accent);
  }

  .file-download:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }

  @media (pointer: coarse), (max-width: 899px) {
    .file-download {
      width: 44px;
      height: 44px;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .file-download {
      transition: none;
    }
  }

  /* The name is a row of two parts: the stem gives up characters, the extension never does. */
  .file-name {
    display: flex;
    align-items: baseline;
    max-width: 100%;
    min-width: 0;
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: var(--alloy-typography-line-height-normal);
    color: inherit;
  }

  .file-base {
    overflow: hidden;
    min-width: 0;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .file-ext {
    flex: none;
    white-space: nowrap;
  }

  .file-meta {
    display: flex;
    gap: var(--alloy-spacing-scale-1);
    align-items: baseline;
    font-size: var(--alloy-typography-size-xs);
    font-variant-numeric: tabular-nums;
    color: color-mix(in srgb, currentColor 82%, transparent);
  }

  .file-kind {
    font-weight: var(--alloy-typography-weight-semibold);
    letter-spacing: 0.02em;
  }

  /* The thumbnail is still being fetched: a sweeping sheen, never a still grey block. */
  .placeholder {
    width: 100%;
    height: 100%;
    background: linear-gradient(
      100deg,
      var(--alloy-color-surface-hover) 30%,
      var(--alloy-color-surface-subtle) 50%,
      var(--alloy-color-surface-hover) 70%
    );
    background-size: 220% 100%;
    animation: media-skeleton 1.4s ease-in-out infinite;
  }
  @keyframes media-skeleton {
    0% {
      background-position: 220% 0;
    }
    100% {
      background-position: -220% 0;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .placeholder {
      animation: none;
    }
  }
  .frame-error {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--alloy-spacing-scale-2);
    padding: var(--alloy-spacing-scale-3);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-sm);
    text-align: center;
  }
  .retry {
    border: 1px solid var(--alloy-color-border-subtle);
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-color-surface-elevated);
    color: var(--alloy-color-text-primary);
    font: inherit;
    padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-3);
    cursor: pointer;
  }
  .retry:hover {
    background: var(--alloy-color-surface-hover);
  }
  .retry:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
</style>
