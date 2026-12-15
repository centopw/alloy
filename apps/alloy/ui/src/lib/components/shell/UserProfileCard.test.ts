import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { UserProfileDto } from '$lib/generated/protocol';

const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  members: [] as Array<{ user_id: string; role: string | null; display_name?: string | null }>,
}));

vi.mock('$lib/stores/userProfile.svelte', () => ({ userProfile: { get: mocks.get } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: vi.fn(async () => null) }));
vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { membersOf: () => mocks.members },
}));
vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: { active: null, rooms: [], accounts: [] },
  networkName: (network: string) =>
    ({ telegram: 'Telegram', messenger: 'Messenger', fake: 'Fake' })[network] ?? network,
}));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));

import UserProfileCard from './UserProfileCard.svelte';
import { t } from '$lib/i18n';

const teardown: Array<() => void> = [];
const writeText = vi.fn(async () => {});

function profile(overrides: Partial<UserProfileDto> = {}): UserProfileDto {
  return {
    user_id: 'tg:201884557',
    account_id: 'acc-1',
    display_name: 'Jonas Weber',
    avatar: null,
    is_me: false,
    dm_room_id: 'room-dm',
    ...overrides,
  } as UserProfileDto;
}

/** Mounts the card and lets the profile and avatar promises settle. */
async function render(props: Record<string, unknown> = {}): Promise<HTMLElement> {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(UserProfileCard, {
    target,
    props: { userId: 'tg:201884557', roomId: 'room-1', onclose: () => {}, ...props },
  });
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
  mocks.members = [];
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
});

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
  vi.clearAllMocks();
});

describe('UserProfileCard', () => {
  it('shows the name, the network and a role chip above plain membership', async () => {
    mocks.members = [{ user_id: 'tg:201884557', role: 'admin' }];
    const root = await render();

    expect(root.querySelector('.name')?.textContent?.trim()).toBe('Jonas Weber');
    expect(root.querySelector('.network')?.textContent?.trim()).toBe('Telegram');
    expect(root.querySelector('.chip')?.textContent?.trim()).toBe(t('user-profile-card-role-admin'));
  });

  it('shows no role chip for a plain member and keeps the raw id off the surface', async () => {
    mocks.members = [{ user_id: 'tg:201884557', role: 'member' }];
    const root = await render();

    expect(root.querySelector('.chip')).toBeNull();
    expect(root.textContent).not.toContain('tg:201884557');
  });

  it('shows the localpart instead of the raw id when the profile has no name', async () => {
    mocks.get.mockResolvedValue(profile({ display_name: null }));
    const root = await render();

    expect(root.querySelector('.name')?.textContent?.trim()).toBe('201884557');
    expect(root.textContent).not.toContain('tg:201884557');
  });

  it('falls back to the room member name when the profile has no name', async () => {
    mocks.get.mockResolvedValue(profile({ display_name: '' }));
    mocks.members = [{ user_id: 'tg:201884557', role: 'member', display_name: 'Jonas W.' }];
    const root = await render();

    expect(root.querySelector('.name')?.textContent?.trim()).toBe('Jonas W.');
  });

  it('hides Message for yourself', async () => {
    mocks.get.mockResolvedValue(profile({ is_me: true }));
    const root = await render();

    expect(buttonNamed(root, t('user-profile-card-message'))).toBeUndefined();
  });

  it('sends the direct chat id when Message is pressed', async () => {
    const onmessage = vi.fn();
    const root = await render({ onmessage });

    buttonNamed(root, t('user-profile-card-message'))?.click();

    expect(onmessage).toHaveBeenCalledWith('room-dm');
  });

  it('copies the user id', async () => {
    const root = await render();

    buttonNamed(root, t('user-profile-card-copy-user-id'))?.click();
    await Promise.resolve();

    expect(writeText).toHaveBeenCalledWith('tg:201884557');
  });

  it('offers Mention only when a handler is given', async () => {
    expect(buttonNamed(await render(), t('user-profile-card-mention'))).toBeUndefined();

    const onmention = vi.fn();
    const root = await render({ onmention });
    buttonNamed(root, t('user-profile-card-mention'))?.click();

    expect(onmention).toHaveBeenCalledWith('tg:201884557');
  });
});
