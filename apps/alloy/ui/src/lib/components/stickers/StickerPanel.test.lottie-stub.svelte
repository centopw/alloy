<script lang="ts">
  let { src, paused, onready }: { src: string; paused: boolean; onready?: () => void; onfailure?: () => void } = $props();
  $effect(() => {
    void src;
    void paused;
    onready?.();
  });
</script>

<div data-sticker-player="lottie" data-src={src}></div>
