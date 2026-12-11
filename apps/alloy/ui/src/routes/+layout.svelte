<script lang="ts">
  import "@fontsource-variable/inter";
  import "@fontsource-variable/jetbrains-mono";
  import "../lib/tokens.css";
  import "../lib/layout.css";
  import "../lib/mobile.css";
  // shadcn-svelte token bridge (decision 0012). Imported last: its Tailwind utilities live in a
  // cascade layer, so the unlayered alloy CSS above always keeps the final say.
  import "../app.css";
  import { onMount } from "svelte";
  import ProfileCardHost from '$lib/components/shell/ProfileCardHost.svelte';
  import EmojiPickerHost from '$lib/components/common/EmojiPickerHost.svelte';
  import { themeStore } from "$lib/theme/theme.svelte";
  import ContextMenu from "$lib/components/common/ContextMenu.svelte";
  import TooltipLayer from "$lib/components/common/TooltipLayer.svelte";
  import { installNativeMenuGuard } from "$lib/platform/nativeMenu";
  import { installTitlebar } from "$lib/platform/titlebar";

  let { children } = $props();

  // Android hands the insets to the native activity (see MainActivity.kt): the web layer adds none.
  if (typeof document !== 'undefined' && /Android/i.test(navigator.userAgent) && '__TAURI_INTERNALS__' in window) {
    document.documentElement.dataset.insets = 'native';
  }

  onMount(() => {
    const stopMenuGuard = installNativeMenuGuard(document);
    const stopTitlebar = installTitlebar(document);
    return () => {
      stopMenuGuard();
      stopTitlebar();
    };
  });
</script>

{@render children()}

<ContextMenu />
<TooltipLayer />
<ProfileCardHost />
<EmojiPickerHost />

<style>
  /* The document never scrolls: the page is pinned to the viewport and only inner regions scroll.
     Safe-area insets are applied by the shell itself (AdaptiveShell), not here. */
  :global(html, body) {
    position: fixed;
    inset: 0;
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    overflow: hidden;
    overscroll-behavior: none;
    box-sizing: border-box;
    background-color: var(--alloy-color-surface-canvas);
    color: var(--alloy-color-text-primary);
    font-family: var(--alloy-typography-font-family-sans);
    -webkit-font-smoothing: antialiased;
  }

  :global(*, *::before, *::after) {
    box-sizing: border-box;
  }
</style>
