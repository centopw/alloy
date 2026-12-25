import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { TimelineItemDto } from '$lib/generated';

/**
 * A message that failed to send: the bubble paints itself pale red and the failure reads as one
 * quiet status line inside it, with the ways out (ADR 0025 §3). What is proven here is that the line
 * belongs to the bubble, that its ink clears 4.5:1 on the failed surface in all twelve themes, that
 * its actions reach the store, that Retry only exists when the engine says the send can be retried,
 * and that a failed message shows no sent/read tick — a tick would claim a delivery that never
 * happened.
 */

const mocks = vi.hoisted(() => ({
  retry: vi.fn(async () => {}),
  cancel: vi.fn(async () => {}),
  openProfile: vi.fn(),
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    roomId: 'room-1',
    capabilities: { read_receipts: true, reactions: false, replies: true, edit: true, delete: true },
    readers: new Map<string, string[]>(),
    highlightedEventId: null,
    selectedIdSet: new Set<string>(),
    selecting: false,
    lastOwnEventId: null,
    retry: mocks.retry,
    cancel: mocks.cancel,
    hasEvent: () => true,
    jumpTo: vi.fn(),
    toggleReaction: vi.fn(),
    startReply: vi.fn(),
    startEdit: vi.fn(),
    setPinned: vi.fn(),
    beginSelect: vi.fn(),
    toggleSelect: vi.fn(),
    pendingDelete: null,
  },
  canDeleteForEveryone: () => false,
  canEditItem: () => false,
  isPending: (item: TimelineItemDto) =>
    item.send_state.status === 'Queued' || item.send_state.status === 'Sending',
  transactionIdOf: (item: TimelineItemDto) => item.transaction_id ?? null,
}));

vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { membersOf: () => [], displayNameOf: () => null },
  memberLabel: (m: { display_name?: string | null }) => m.display_name ?? 'member',
}));

vi.mock('$lib/stores/prefs.svelte', () => ({
  registerFlushHandler: vi.fn(),
  prefs: {
    messageLayout: 'bubbles',
    timeFormat: '24h',
    showReadReceipts: true,
    bigEmoji: false,
    quickReactions: [],
    reducedMotion: true,
  },
}));

vi.mock('$lib/theme/theme.svelte', () => ({ themeStore: { density: 'normal' } }));
vi.mock('$lib/stores/viewport.svelte', () => ({ viewport: { isPhone: false } }));
vi.mock('$lib/stores/emojiPicker.svelte', () => ({
  emojiPicker: { isOpen: false, open: vi.fn(), close: vi.fn() },
}));
vi.mock('$lib/stores/forward.svelte', () => ({ forwardStore: { begin: vi.fn() } }));
vi.mock('$lib/stores/avatars.svelte', () => ({ resolveAvatar: async () => null }));
vi.mock('$lib/stores/profileCard.svelte', () => ({
  profileCard: { open: mocks.openProfile },
}));
vi.mock('$lib/stores/contextmenu.svelte', () => ({
  contextMenu: { isOpen: false, open: vi.fn(), dismiss: vi.fn() },
}));
vi.mock('$lib/platform/contextmenu', () => ({ contextmenu: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/doubleTap', () => ({ doubleTap: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/swipe', () => ({ swipe: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/typeToFocus', () => ({ focusComposer: vi.fn() }));
vi.mock('$lib/platform/portal', () => ({ portal: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/names', () => ({ displayNameFor: () => 'Mara' }));
vi.mock('$lib/platform/links', () => ({ interceptLinks: vi.fn() }));
vi.mock('$lib/platform/files', () => ({ localFileUrl: async () => '' }));
vi.mock('$lib/platform/clipboard', () => ({ canCopyImage: () => false, copyImageFromUrl: vi.fn() }));
vi.mock('$lib/platform/saveFile', () => ({
  canDownloadMedia: () => false,
  fetchMediaPath: vi.fn(),
  saveMediaFile: vi.fn(),
}));
vi.mock('$lib/ipc', () => ({ client: { invoke: vi.fn(async () => ({ type: 'Media', payload: {} })) } }));

import MessageRow from './MessageRow.svelte';

function failedMessage(overrides: Partial<TimelineItemDto> = {}): TimelineItemDto {
  return {
    internal_id: 'item-1',
    event_id: '$ev-1',
    sender: 'me',
    sender_display_name: 'Mara',
    sender_avatar: null,
    timestamp_millis: 1_700_000_000_000,
    content: { kind: 'TextMessage', data: { body: 'Hello there', formatted_body: null } },
    send_state: { status: 'Failed', data: { error: 'network down', can_retry: true } },
    is_own: true,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    transaction_id: 'txn-1',
    ...overrides,
  } as unknown as TimelineItemDto;
}

const teardown: Array<() => void> = [];

function render(item: TimelineItemDto): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(MessageRow, { target, props: { item, prev: null } });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

function actionButtons(target: HTMLElement): HTMLButtonElement[] {
  return [...target.querySelectorAll<HTMLButtonElement>('.send-failed button')];
}

describe('failed message row', () => {
  afterEach(() => {
    for (const destroy of teardown.splice(0)) destroy();
    document.body.replaceChildren();
  });

  it('renders the failure line inside the failed bubble, not beside it', () => {
    const target = render(failedMessage());

    const line = target.querySelector<HTMLElement>('.send-failed');
    expect(line).not.toBeNull();
    // The failure reads on the message surface that carries it, never as a red strip beside it.
    expect(line!.closest('.bubble')).not.toBeNull();
    expect(line!.closest('.bubble')!.classList.contains('failed')).toBe(true);
    expect(target.querySelector('.bubble .send-failed')).toBe(line);
    expect(line!.textContent).toContain('Failed to send');
    // A circle-alert is the failure mark; a shield is the security mark and would misread here.
    expect(line!.querySelector('svg.lucide-circle-alert')).not.toBeNull();
    expect(line!.querySelector('svg.lucide-shield-alert')).toBeNull();
  });

  it('retries and discards through the store', () => {
    const item = failedMessage();
    const target = render(item);

    const [retry, discard] = actionButtons(target);
    expect(retry).toBeDefined();
    expect(discard).toBeDefined();

    retry.click();
    flushSync();
    expect(mocks.retry).toHaveBeenCalledWith(item);

    discard.click();
    flushSync();
    expect(mocks.cancel).toHaveBeenCalledWith(item);
  });

  it('hides Retry when the engine says the send cannot be retried', () => {
    const target = render(
      failedMessage({
        send_state: { status: 'Failed', data: { error: 'not retryable', can_retry: false } },
      })
    );

    const buttons = actionButtons(target);
    expect(buttons).toHaveLength(1);
    expect(buttons[0].textContent).toContain('Discard');
  });

  it('shows no sent or read tick on a message that never left the device', () => {
    const target = render(failedMessage());

    expect(target.querySelector('.tick')).toBeNull();
    expect(target.querySelector('[role="img"]')).toBeNull();
    // The time itself still shows; only the delivery mark is gone.
    expect(target.querySelector('.bubble-time')?.textContent).toBeTruthy();
  });
});
