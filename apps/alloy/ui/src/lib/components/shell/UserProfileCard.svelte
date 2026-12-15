<script lang="ts">
  import { X, Copy, Check } from '$lib/icons';
  import NetworkIcon from '$lib/icons/NetworkIcon.svelte';
  import { getUserColorValue } from '$lib/identity/userColor';
  import { userProfile } from '$lib/stores/userProfile.svelte';
  import { resolveAvatar } from '$lib/stores/avatars.svelte';
  import { errorMessage } from '$lib/stores/errors';
  import { membersStore } from '$lib/stores/members.svelte';
  import { networkName, roomsStore } from '$lib/stores/rooms.svelte';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { displayNameFor } from '$lib/platform/names';
  import type { Network, UserProfileDto } from '$lib/generated/protocol';
  import { Avatar, Button, IconButton } from '../common';

  import { t } from '$lib/i18n';
  interface Props {
    userId: string;
    /** The account that knows this user; profiles are account-scoped. Defaults to the open chat's. */
    accountId?: string;
    roomId: string | null;
    onclose: () => void;
    /** Called with the direct-chat room id when the user already has one with this person. */
    onmessage?: (roomId: string) => void;
    /** Called with the user id when Mention is pressed. Mention is hidden when omitted. */
    onmention?: (userId: string) => void;
  }

  let { userId, accountId, roomId, onclose, onmessage, onmention }: Props = $props();

  const account = $derived(accountId ?? roomsStore.active?.account_id ?? '');

  let profile = $state<UserProfileDto | null>(null);
  let avatarSrc = $state<string | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let actionError = $state<string | null>(null);
  let copied = $state(false);

  // Roles are a property of the member row, not of the profile: read them from the room's roster.
  const role = $derived(
    roomId ? (membersStore.membersOf(roomId).find((m) => m.user_id === userId)?.role ?? null) : null
  );

  /** User ids carry their network as a prefix (`tg:`, `fb:`); fall back to the room's network. */
  function networkOfUser(id: string): Network | null {
    const prefix = id.slice(0, Math.max(0, id.indexOf(':'))).toLowerCase();
    switch (prefix) {
      case 'tg':
        return 'telegram';
      case 'fb':
        return 'messenger';
      case 'fake':
        return 'fake';
      default:
        return null;
    }
  }

  const network = $derived.by<Network | null>(() => {
    const fromId = networkOfUser(userId);
    if (fromId) return fromId;
    const room = roomId ? roomsStore.rooms.find((r) => r.id === roomId) : null;
    if (room) return room.network;
    return roomsStore.accounts.find((a) => a.id === account)?.network ?? null;
  });

  /** A role chip only for roles above plain membership; the network's own role name otherwise. */
  const roleLabel = $derived.by(() => {
    const name = role?.trim();
    if (!name) return null;
    switch (name.toLowerCase()) {
      case 'member':
        return null;
      case 'owner':
        return t('user-profile-card-role-owner');
      case 'admin':
        return t('user-profile-card-role-admin');
      case 'moderator':
        return t('user-profile-card-role-moderator');
      default:
        return name.charAt(0).toUpperCase() + name.slice(1);
    }
  });

  $effect(() => {
    const id = userId;
    const owner = account;
    let cancelled = false;
    loading = true;
    error = null;
    profile = null;
    avatarSrc = null;
    actionError = null;
    userProfile
      .get(owner, id)
      .then((p) => {
        if (!cancelled) profile = p;
      })
      .catch((e: unknown) => {
        if (!cancelled) error = errorMessage(e);
      })
      .finally(() => {
        if (!cancelled) loading = false;
      });
    return () => {
      cancelled = true;
    };
  });

  $effect(() => {
    const source = profile?.avatar ?? null;
    let cancelled = false;
    avatarSrc = null;
    void resolveAvatar(source, 64).then((url) => {
      if (!cancelled) avatarSrc = url;
    });
    return () => {
      cancelled = true;
    };
  });

  const memberName = $derived(
    roomId
      ? (membersStore.membersOf(roomId).find((m) => m.user_id === userId)?.display_name ?? null)
      : null
  );

  /** User ids carry their network as a prefix (`tg:`, `fb:`); the name never shows it. */
  const bareUserId = $derived(userId.replace(/^(?:tg|fb|fake):/i, ''));

  /** Falls back to the member name and then the localpart, so the raw id never surfaces. */
  const displayName = $derived(displayNameFor(bareUserId, profile?.display_name, memberName));

  async function copyUserId() {
    try {
      await navigator.clipboard.writeText(userId);
      copied = true;
      setTimeout(() => (copied = false), 1500);
    } catch (e) {
      actionError = errorMessage(e);
    }
  }

  function message() {
    const dm = profile?.dm_room_id;
    if (dm) onmessage?.(dm);
  }
</script>

<div class="card">
  <div class="head">
    <span class="avatar-slot">
      <Avatar userId={userId} displayName={displayName} src={avatarSrc} size={56} shape="circle" />
      {#if network}
        <!-- The network's name is written beside the name, so its glyph is decorative. -->
        <span class="net" data-network={network} aria-hidden="true">
          <NetworkIcon network={network} label={networkName(network)} />
        </span>
      {/if}
    </span>

    <div class="identity">
      <p class="name" style="color: {getUserColorValue(userId)};">{displayName}</p>
      <div class="sub">
        {#if network}<span class="network">{networkName(network)}</span>{/if}
        {#if roleLabel}<span class="chip">{roleLabel}</span>{/if}
      </div>
    </div>

    <div class="head-actions">
      <IconButton
        icon={copied ? Check : Copy}
        size="sm"
        variant="ghost"
        iconSize={viewport.isPhone ? 20 : 16}
        ariaLabel={t('user-profile-card-copy-user-id')}
        tooltip={copied ? t('user-profile-card-copied') : t('user-profile-card-copy-user-id')}
        onclick={copyUserId}
      />
      <IconButton
        icon={X}
        size="sm"
        variant="ghost"
        iconSize={viewport.isPhone ? 20 : 16}
        ariaLabel={t('user-profile-card-close-profile')}
        tooltip={t('user-profile-card-close-profile')}
        onclick={onclose}
      />
    </div>
  </div>

  {#if loading}
    <p class="status" role="status">{t('user-profile-card-loading-profile')}</p>
  {:else if error}
    <p class="notice" role="alert">{error}</p>
  {:else if profile}
    {#if actionError}
      <p class="notice" role="alert">{actionError}</p>
    {/if}
    {#if !profile.is_me && ((profile.dm_room_id && onmessage) || onmention)}
      <div class="actions">
        {#if profile.dm_room_id && onmessage}
          <Button variant="primary" size="md" onclick={message}>
            {#snippet children()}{t('user-profile-card-message')}{/snippet}
          </Button>
        {/if}
        {#if onmention}
          <Button variant="ghost" size="md" onclick={() => onmention?.(userId)}>
            {#snippet children()}{t('user-profile-card-mention')}{/snippet}
          </Button>
        {/if}
      </div>
    {/if}
  {/if}
</div>

<style>
  .card {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-4);
    padding: var(--alloy-layout-gutter);
    color: var(--alloy-color-text-primary);
    font-family: var(--alloy-typography-font-family-sans);
    font-size: var(--alloy-typography-size-sm);
  }

  .head {
    display: flex;
    align-items: flex-start;
    gap: var(--alloy-spacing-scale-3);
  }

  .avatar-slot {
    position: relative;
    flex: none;
    display: inline-flex;
  }

  /* The network badge sits on the avatar's corner, as on chat rows; the ring hides the avatar edge. */
  .net {
    position: absolute;
    right: -3px;
    bottom: -3px;
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-surface-subtle);
    box-shadow: 0 0 0 2px var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
  }

  .net[data-network='telegram'] {
    color: var(--alloy-color-source-telegram);
  }

  .net[data-network='messenger'] {
    color: var(--alloy-color-source-messenger);
  }

  .identity {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-1);
    flex: 1 1 auto;
    min-width: 0;
    padding-top: var(--alloy-spacing-scale-1);
  }

  .name {
    margin: 0;
    font-size: var(--alloy-typography-size-lg);
    font-weight: var(--alloy-typography-weight-semibold);
    line-height: var(--alloy-typography-line-height-tight);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sub {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-xs);
  }

  .chip {
    padding: 0 var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
    font-weight: var(--alloy-typography-weight-medium);
    line-height: var(--alloy-typography-line-height-relaxed);
  }

  .head-actions {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    flex: none;
  }

  .actions {
    display: flex;
    gap: var(--alloy-spacing-scale-2);
  }

  .actions :global(button) {
    flex: 1 1 auto;
    justify-content: center;
  }

  .status {
    margin: 0;
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-xs);
  }

  .notice {
    margin: 0;
    padding: var(--alloy-spacing-scale-2);
    border-radius: var(--alloy-radii-sm);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-status-error);
    font-size: var(--alloy-typography-size-xs);
  }

  /* Phone: the card is the body of a bottom sheet; controls are touch-sized and actions stack. */
  @media (max-width: 899px) {
    .card {
      padding: var(--alloy-layout-section-gap) var(--alloy-layout-gutter);
      font-size: var(--alloy-typography-size-lg);
    }
    .status,
    .notice {
      font-size: var(--alloy-typography-size-sm);
    }
    .actions {
      flex-direction: column;
    }
  }
</style>
