<script lang="ts">
  import type { AnimationItem } from 'lottie-web';

  let { src, paused, onready, onfailure }: {
    src: string;
    paused: boolean;
    onready: () => void;
    onfailure: () => void;
  } = $props();

  let container: HTMLDivElement;
  let player = $state.raw<AnimationItem>();
  let visible = $state(false);

  $effect(() => {
    const observer = new IntersectionObserver(([entry]) => (visible = entry.isIntersecting));
    observer.observe(container);
    return () => observer.disconnect();
  });

  $effect(() => {
    if (visible && !paused) player?.play();
    else player?.pause();
  });

  $effect(() => {
    const controller = new AbortController();
    const { signal } = controller;

    async function load(url: string) {
      const response = await fetch(url, { signal });
      if (!response.ok || !response.body) throw new Error('Missing sticker data');
      const stream = response.body.pipeThrough(new DecompressionStream('gzip'));
      const animationData = JSON.parse(await new Response(stream).text());
      // Telegram stickers are self-contained vector animations.
      if (!Array.isArray(animationData.layers) || animationData.assets?.some((asset: { p?: string }) => asset.p)
        || animationData.fonts || animationData.segments) throw new Error('Invalid sticker');
      const { default: lottie } = await import('lottie-web/build/player/lottie_light');
      if (signal.aborted) return;
      player = lottie.loadAnimation({ container, animationData, renderer: 'svg', loop: true, autoplay: true });
      player.addEventListener('DOMLoaded', onready);
      player.addEventListener('data_failed', onfailure);
      player.addEventListener('error', onfailure);
    }

    load(src).catch(() => {
      if (!signal.aborted) onfailure();
    });
    return () => {
      controller.abort();
      player?.destroy();
      player = undefined;
    };
  });
</script>

<div bind:this={container} style="position: absolute; inset: 0;"></div>
