import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { UserProfileDto } from '$lib/generated/protocol';

/**
 * The host is what turns the card's Mention button into a mention in the composer: it passes
 * `onmention` down (a card on its own renders no button without it) and closes the card only once
 * the composer has taken the mention.
 */

const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  insertMention: vi.fn(),
  close: vi.fn(),
  select: vi.fn(),
}));

vi.mock('$lib/stores/profileCard.svelte', () => ({
  profileCard: {
    isOpen: true,
    userId: 'tg:201884557',
    roomId: 'room-1',
    at: { x: 10, y: 10 },
    close: mocks.close,
  },
}));
vi.mock('$lib/stores/userProfile.svelte', () => ({ userProfile: { get: mocks.get } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: vi.fn(async () => null) }));
vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { membersOf: () => [], displayNameOf: () => null },
}));
vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: { active: null, rooms: [], accounts: [], select: mocks.select },
  networkName: (network: string) =>
    ({ telegram: 'Telegram', messenger: 'Messenger', fake: 'Fake' })[network] ?? network,
}));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/platform/portal', () => ({ portal: () => ({ destroy() {} }) }));
vi.mock('../composer/Composer.svelte', () => ({ insertMention: mocks.insertMention }));

import ProfileCardHost from './ProfileCardHost.svelte';
import { t } from '$lib/i18n';

const teardown: Array<() => void> = [];

function profile(): UserProfileDto {
  return {
    user_id: 'tg:201884557',
    account_id: 'acc-1',
    display_name: 'Jonas Weber',
    avatar: null,
    is_me: false,
    dm_room_id: 'room-dm',
  } as UserProfileDto;
}

/** Mounts the host with the card already open on a user, and lets the profile promise settle. */
async function render(): Promise<HTMLElement> {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(ProfileCardHost, { target });
  teardown.push(() => unmount(instance));
  flushSync();
  for (let i = 0; i < 4; i += 1) {
    await Promise.resolve();
    flushSync();
  }
  return target;
}

function buttonNamed(root: HTMLElement, name: string): HTMLButtonElement | undefined {
  return [...root.querySelectorAll('button')].find(
    (b) => b.textContent?.trim() === name || b.getAttribute('aria-label') === name
  );
}

beforeEach(() => {
  mocks.get.mockResolvedValue(profile());
  mocks.insertMention.mockReturnValue(true);
});

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
  vi.clearAllMocks();
});

describe('ProfileCardHost mention', () => {
  it('renders the card’s Mention button and hands the press to the composer', async () => {
    const root = await render();

    const mention = buttonNamed(root, t('user-profile-card-mention'));
    expect(mention).toBeDefined();

    mention!.click();

    expect(mocks.insertMention).toHaveBeenCalledWith('tg:201884557');
    expect(mocks.close).toHaveBeenCalled();
  });

  it('keeps the card open when no composer can take the mention', async () => {
    mocks.insertMention.mockReturnValue(false);
    const root = await render();

    buttonNamed(root, t('user-profile-card-mention'))!.click();

    expect(mocks.close).not.toHaveBeenCalled();
  });
});
