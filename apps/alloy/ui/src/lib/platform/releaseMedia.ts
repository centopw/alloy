/**
 * Svelte action that releases a media element's decoder and buffers when it leaves the page.
 *
 * WebKit keeps a `<video>`/`<audio>` element's decoder and buffers alive after the element leaves
 * the DOM until the JS garbage collector happens to run, which in practice never happens inside
 * the app's WKWebView. Pausing, dropping `src` and calling `load()` frees the decoder and buffers
 * immediately. Because the timeline is virtualized, every scroll past a video would otherwise
 * leak its memory.
 *
 * Use as `<video use:releaseMedia ...>` or `<audio use:releaseMedia ...>`.
 */
export function releaseMedia(node: HTMLMediaElement): { destroy(): void } {
  return {
    destroy() {
      node.pause();
      node.removeAttribute('src');
      node.load();
    },
  };
}
