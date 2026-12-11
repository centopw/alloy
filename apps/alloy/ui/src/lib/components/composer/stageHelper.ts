import { attachmentSize, importPastedImagePath, localFileUrl } from '$lib/platform/files';

/** How the composer should render a staged file's thumbnail. */
export type StagedKind = 'image' | 'video' | 'file';

export interface StagedPicture {
  path: string;
  name: string;
  kind: StagedKind;
  preview: string | null;
  /** Bytes, or null while the shell has not answered. The preview card shows it when known. */
  size: number | null;
}

const IMAGE_EXTENSION = /\.(png|jpe?g|gif|webp|bmp|avif|heic)$/i;
const VIDEO_EXTENSION = /\.(mp4|m4v|mov|webm|mkv|ogv)$/i;

/** Which element draws this file's thumbnail, decided from its extension. */
export function stagedKind(path: string): StagedKind {
  if (IMAGE_EXTENSION.test(path)) return 'image';
  if (VIDEO_EXTENSION.test(path)) return 'video';
  return 'file';
}

/**
 * A URL the webview may render for a picture or a video, or null for a file that has no thumbnail.
 * Videos use the same asset URL as pictures: the webview draws its own poster frame from it.
 */
export async function stagedPreview(path: string): Promise<string | null> {
  if (stagedKind(path) === 'file') return null;
  try {
    return await localFileUrl(path);
  } catch {
    return null;
  }
}

/**
 * Whether a staged file is larger than the chat's upload cap. A size or a cap nobody reported
 * never rejects: the engine still checks the file when it is queued.
 */
export function overUploadCap(size: number | null, maxUploadBytes: number | null | undefined): boolean {
  return size !== null && typeof maxUploadBytes === 'number' && size > maxUploadBytes;
}

/**
 * Splits freshly staged items into the ones the chat accepts and the ones its upload cap refuses,
 * so an oversized file is turned away at the strip instead of failing after Send.
 */
export function splitByUploadCap<T extends { size: number | null }>(
  items: readonly T[],
  maxUploadBytes: number | null | undefined
): { accepted: T[]; refused: T[] } {
  const accepted: T[] = [];
  const refused: T[] = [];
  for (const item of items) (overUploadCap(item.size, maxUploadBytes) ? refused : accepted).push(item);
  return { accepted, refused };
}

/** Builds the staged item for a file already copied into the app's pick cache. */
export async function stageFile(path: string): Promise<StagedPicture> {
  // Both are shell round-trips, and neither needs the other.
  const [preview, size] = await Promise.all([stagedPreview(path), attachmentSize(path)]);
  return {
    path,
    name: path.split(/[\\/]/).pop() ?? path,
    kind: stagedKind(path),
    preview,
    size,
  };
}

/**
 * Converts a cached or copied image path into a staged picture ready for sending.
 * The path should be the result of nativeClipboardImage() or similar; it will be
 * imported into the pick cache and prepared for display.
 */
export async function stagePictureFromPath(cachedPath: string): Promise<StagedPicture | null> {
  try {
    const path = await importPastedImagePath(cachedPath);
    if (!path) return null;
    return await stageFile(path);
  } catch {
    return null;
  }
}
