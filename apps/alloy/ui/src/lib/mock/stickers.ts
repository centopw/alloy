/**
 * Embedded stickers for the dev preview (`pnpm dev`).
 *
 * The animated payloads are self-contained and small enough to live inline without network
 * fetches or fixture binaries; the static stickers are self-made SVGs. Imported only by
 * `seed.ts` (dev-only).
 */

/**
 * 160×160 pulsing Copper badge encoded as 12 fps yuv420p VP9 WebM (3,065 bytes).
 * Guards inline muted looping `.webm` video sticker playback in `MediaView`.
 */
const WEBM_STICKER_B64 =
  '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';

/**
 * 512×512 rotating/pulsing Copper star Lottie JSON, gzipped (375 bytes).
 * Guards gzipped `.tgs` vector sticker decoding and SVG playback in `LottieSticker`.
 */
const TGS_STICKER_B64 =
  'H4sIAAAAAAACE7VTTW+DMAz9K9M7WyjhI21z2/5CjygHVGiL2hVE0DaE8t8nh7Qrgx13iAG/2H7PNiM+oJFFmygF4dhBJ4JQt9CC0LTQShA+oTMZE87heXuHxuv12gwv+77oXvZ9fbhUHQhlWfrIwtqqt9C5IVyLoer4fXzA9a2EloR+gE5DPs4Egu08crHQIxo2hQ+5QEshHKELPul9+Yje41xAGELN8Bd/REptDGGAzqVxNCWbkCRJAiKMc+RzqJAkUcI4vt/OiudxpoiPYKyYY4LE5Ld/k9vGtI1JiiVJerJ3wiRphTQ92buAqXQQkYRiUggK5z/LqYU2xxjsuWiraeQ8Ypx4sn7Kb0V5qkCo+x/U+rkPvmvTXrT9rL9qOY3Q727m5fWo564dx9Z25otTVjq/Jzcc3CwueqFM8ngF4fCLRLST3MeMbSrVUw+XSysfqXrWu66nWPXOWd2Hu65/Wd0ZZxa/tOXFdMZ9A9681LEABAAA';

export const WEBM_STICKER_DATA_URL = `data:video/webm;base64,${WEBM_STICKER_B64}`;
export const WEBM_STICKER_BYTES = 3_065;

export const TGS_STICKER_DATA_URL = `data:application/x-tgsticker;base64,${TGS_STICKER_B64}`;
export const TGS_STICKER_BYTES = 375;

/** Copper star on a transparent background; static sticker and animated-sticker still. */
function copperStarSvg(size: number): string {
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 512 512">` +
    '<polygon points="256,40 312,196 476,196 344,292 392,452 256,360 120,452 168,292 36,196 200,196" ' +
    'fill="#c97b4a" stroke="#7a3f22" stroke-width="20" stroke-linejoin="round"/>' +
    '<circle cx="256" cy="256" r="44" fill="#f5efe6"/>' +
    '</svg>'
  );
}

/** Copper badge on a transparent background; static sticker. */
function copperBadgeSvg(size: number): string {
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 512 512">` +
    '<circle cx="256" cy="256" r="208" fill="#b8693d" stroke="#7a3f22" stroke-width="24"/>' +
    '<circle cx="256" cy="256" r="152" fill="none" stroke="#f5efe6" stroke-width="18"/>' +
    '<text x="256" y="288" text-anchor="middle" font-family="system-ui, sans-serif" font-weight="700" ' +
    'font-size="112" fill="#f5efe6">Cu</text>' +
    '</svg>'
  );
}

const svgDataUrl = (svg: string): string => `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;

const COPPER_STAR_STICKER_SVG = copperStarSvg(512);
const COPPER_BADGE_STICKER_SVG = copperBadgeSvg(512);

export const COPPER_STAR_STICKER_DATA_URL = svgDataUrl(COPPER_STAR_STICKER_SVG);
export const COPPER_STAR_STICKER_THUMB_DATA_URL = svgDataUrl(copperStarSvg(256));
export const COPPER_STAR_STICKER_BYTES = new TextEncoder().encode(COPPER_STAR_STICKER_SVG).length;

export const COPPER_BADGE_STICKER_DATA_URL = svgDataUrl(COPPER_BADGE_STICKER_SVG);
export const COPPER_BADGE_STICKER_THUMB_DATA_URL = svgDataUrl(copperBadgeSvg(256));
export const COPPER_BADGE_STICKER_BYTES = new TextEncoder().encode(COPPER_BADGE_STICKER_SVG).length;
