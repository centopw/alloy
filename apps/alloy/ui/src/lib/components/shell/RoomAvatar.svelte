<script lang="ts">
  import { Avatar } from '../common';
  import type { MediaSource } from '$lib/generated';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';

  interface Props {
    roomId: string;
    displayName: string;
    source?: MediaSource | null;
    size?: number;
    shape?: 'circle' | 'rounded';
  }
  let { roomId, displayName, source = null, size = 36, shape = 'circle' }: Props = $props();

  let src = $state<string | null>(null);
  let resolvedKey = '';

  // Resolve chat avatars only while the row is mounted, backed by the session media cache.
  $effect(() => {
    const current = source;
    const px = size;
    if (!current) {
      resolvedKey = '';
      src = null;
      return;
    }
    const key = `${current.media_id}|${px}`;
    if (key === resolvedKey) return;
    let cancelled = false;
    src = null;
    void Promise.resolve(resolveAvatar(current, px)).then((url) => {
      if (cancelled) return;
      resolvedKey = key;
      src = url;
    });
    return () => {
      cancelled = true;
    };
  });
</script>

<Avatar userId={roomId} {displayName} {src} mediaId={source?.media_id ?? null} {size} {shape} />
