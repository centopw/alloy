/**
 * Development-only guard that catches oversized thumbnails before they ship.
 *
 * Every caller invokes this behind an `import.meta.env.DEV` check so production bundles contain
 * none of this module or its outline style.
 */

/**
 * Maximum allowed thumbnail edge in pixels.
 * Mirrors `THUMB_EDGE` in `crates/alloy-engine/src/handlers/media.rs` (400×360 CSS cap at 2x).
 */
export const THUMBNAIL_MAX_EDGE = 800;

const STYLE_ATTR = 'data-alloy-dev-thumb-guard';
const warnedMediaIds = new Set<string>();
const avatarMediaIds = new Map<string, string>();

/** Records the media id that resolved to an avatar URL (dev builds only). */
export function registerAvatarMediaId(url: string, mediaId: string): void {
  if (!import.meta.env.DEV) return;
  avatarMediaIds.set(url, mediaId);
}

/** Looks up the media id that resolved to an avatar URL (dev builds only). */
export function avatarMediaIdForUrl(url: string): string | null {
  return import.meta.env.DEV ? (avatarMediaIds.get(url) ?? null) : null;
}

/** Drops recorded avatar URL → media id mappings (tests / cache resets). */
export function clearAvatarMediaIds(): void {
  if (!import.meta.env.DEV) return;
  avatarMediaIds.clear();
}

function ensureDevOutlineStyle(): void {
  if (!import.meta.env.DEV || typeof document === 'undefined' || !document.head) return;
  if (document.head.querySelector(`style[${STYLE_ATTR}]`)) return;
  const style = document.createElement('style');
  style.setAttribute(STYLE_ATTR, '');
  style.textContent =
    'img[data-oversized] { outline: 3px solid var(--alloy-color-status-error) !important; outline-offset: -3px; }';
  document.head.appendChild(style);
}

/**
 * Checks a loaded thumbnail `<img>` against `THUMBNAIL_MAX_EDGE`.
 *
 * When either natural dimension exceeds the bound, marks the image with `data-oversized` (styled
 * with a danger outline in dev) and logs one `console.warn` per media id containing the id and
 * both sizes. Returns `true` when oversized.
 */
export function checkThumbnailBounds(img: HTMLImageElement, mediaId: string): boolean {
  if (!import.meta.env.DEV) return false;
  const { naturalWidth, naturalHeight } = img;
  if (naturalWidth > THUMBNAIL_MAX_EDGE || naturalHeight > THUMBNAIL_MAX_EDGE) {
    ensureDevOutlineStyle();
    img.setAttribute('data-oversized', `${naturalWidth}x${naturalHeight}`);
    if (!warnedMediaIds.has(mediaId)) {
      warnedMediaIds.add(mediaId);
      console.warn(
        `[alloy-dev] oversized thumbnail ${mediaId}: ${naturalWidth}x${naturalHeight} exceeds ${THUMBNAIL_MAX_EDGE}px`,
      );
    }
    return true;
  }
  img.removeAttribute('data-oversized');
  return false;
}

/** Clears the once-per-media-id warning cache (tests). */
export function resetThumbnailGuardForTests(): void {
  if (!import.meta.env.DEV) return;
  warnedMediaIds.clear();
}
