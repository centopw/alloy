<script lang="ts">
  import { Avatar, Button, Modal, TextField } from '../common';
  import { Search } from '$lib/icons';
  import { forwardStore } from '$lib/stores/forward.svelte';
  import { contextMenu } from '$lib/stores/contextmenu.svelte';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';
  import { roomsStore, roomTitle } from '$lib/stores/rooms.svelte';
  import { activityOf } from '$lib/stores/roomSort';

  import { t } from '$lib/i18n';
  let query = $state('');
  /** Resolved avatar URLs by room id; null while a lookup runs. */
  let avatars = $state<Record<string, string | null>>({});

  $effect(() => {
    if (forwardStore.open) query = '';
  });

  // Chats you can send to, most recently active first.
  const targets = $derived(
    roomsStore.rooms
      .filter((r) => !r.archived)
      .filter((r) => !query.trim() || roomTitle(r).toLowerCase().includes(query.trim().toLowerCase()))
      .toSorted((a, b) => activityOf(b) - activityOf(a)),
  );

  $effect(() => {
    for (const room of targets) {
      if (Object.hasOwn(avatars, room.id)) continue;
      avatars = { ...avatars, [room.id]: null };
      void resolveAvatar(room.avatar, 36).then((url) => (avatars = { ...avatars, [room.id]: url }));
    }
  });

  const count = $derived(forwardStore.eventIds.length);
</script>

<!-- A pressed Send button turns disabled and drops focus, so Escape is also read at the window. -->
<svelte:window onkeydown={(e) => forwardStore.open && !contextMenu.isOpen && e.key === 'Escape' && forwardStore.close()} />

<Modal
  open={forwardStore.open}
  title={count > 1 ? t('forward-dialog-forward-messages', { count }) : t('forward-dialog-forward-message')}
  onclose={() => forwardStore.close()}
  width="440px"
>
  <TextField bind:value={query} icon={Search} placeholder={t('forward-dialog-search-rooms')} aria-label={t('forward-dialog-search-rooms')} autocomplete="off" />
  <ul class="rooms" aria-label={t('forward-dialog-rooms')}>
    {#each targets as room (room.id)}
      {@const state = forwardStore.results[room.id]}
      <li class="room">
        <Avatar userId={room.id} displayName={roomTitle(room)} src={avatars[room.id] ?? null} size={36} shape={room.is_direct ? 'circle' : 'rounded'} />
        <span class="name">
          {roomTitle(room)}
          {#if typeof state === 'object'}<span class="err" role="alert">{state.error}</span>{/if}
        </span>
        <Button
          variant={state === 'sent' ? 'ghost' : 'primary'}
          size="sm"
          disabled={state === 'sending' || state === 'sent'}
          onclick={() => void forwardStore.sendTo(room.id)}
        >
          {state === 'sent' ? t('forward-dialog-sent') : state === 'sending' ? t('forward-dialog-sending') : typeof state === 'object' ? t('common-retry') : t('common-send')}
        </Button>
      </li>
    {:else}
      <li class="empty">{t('forward-dialog-no-matching-rooms')}</li>
    {/each}
  </ul>
  <div class="footer">
    <Button variant="ghost" onclick={() => forwardStore.close()}>{t('common-done')}</Button>
  </div>
</Modal>

<style>
  .rooms {
    max-height: 50dvh;
    margin: var(--alloy-spacing-scale-3) 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }
  .room {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-3);
    min-height: 52px;
  }
  .name {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .err {
    color: var(--alloy-color-status-error);
    font-size: var(--alloy-typography-size-xs);
    white-space: normal;
  }
  .empty {
    padding: var(--alloy-spacing-scale-4);
    color: var(--alloy-color-text-muted);
    text-align: center;
  }
  .footer {
    display: flex;
    justify-content: flex-end;
  }
</style>
