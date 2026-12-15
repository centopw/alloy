import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { RoomMemberDto, TimelineItemDto } from '$lib/generated';

/**
 * Mentions are plain text on every network this client speaks, so the row has to find them itself.
 * What is proven here: a `@Name` run is a chip that opens the same profile card as the avatar, a
 * token that names nobody is still a chip but not a control, the caption and the quoted text get
 * the same treatment, and nothing in a body is ever interpreted as markup.
 */

const mocks = vi.hoisted(() => ({
  openProfile: vi.fn(),
  members: [] as RoomMemberDto[],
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
    retry: vi.fn(),
    cancel: vi.fn(),
    toggleReaction: vi.fn(),
    startReply: vi.fn(),
    startEdit: vi.fn(),
    setPinned: vi.fn(),
    beginSelect: vi.fn(),
    toggleSelect: vi.fn(),
    hasEvent: () => true,
    jumpTo: vi.fn(),
    pendingDelete: null,
  },
  canDeleteForEveryone: () => false,
  canEditItem: () => false,
  isPending: () => false,
  transactionIdOf: () => null,
}));

vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { membersOf: () => mocks.members, displayNameOf: () => null },
  memberLabel: (member: { display_name?: string | null }) => member.display_name ?? 'member',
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
vi.mock('$lib/platform/names', () => ({ displayNameFor: () => 'Lena Fischer' }));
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

function textMessage(body: string, overrides: Partial<TimelineItemDto> = {}): TimelineItemDto {
  return {
    internal_id: 'item-1',
    event_id: '$ev-1',
    sender: 'u-lena',
    sender_display_name: 'Lena Fischer',
    sender_avatar: null,
    timestamp_millis: 1_700_000_000_000,
    content: { kind: 'TextMessage', data: { body, formatted_body: null } },
    send_state: { status: 'Sent', data: { event_id: '$ev-1' } },
    is_own: false,
    reply_to: null,
    read_by: [],
    edited: false,
    reactions: [],
    transaction_id: null,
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

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
  mocks.members = [];
  vi.clearAllMocks();
});

describe('mentions in a message body', () => {
  it('renders a member mention as a chip button and opens their profile card', () => {
    mocks.members = [{ user_id: 'u-lena', display_name: 'Lena Fischer', avatar: null, role: null }];
    const target = render(textMessage('hey @Lena Fischer, look'));

    const chip = target.querySelector<HTMLButtonElement>('.body button.alloy-pill');
    expect(chip).not.toBeNull();
    expect(chip!.textContent).toBe('@Lena Fischer');
    // A real button: Enter and Space activate it through the browser, no key handling of our own.
    expect(chip!.type).toBe('button');

    chip!.click();
    expect(mocks.openProfile).toHaveBeenCalledWith('u-lena', 'room-1', { x: 0, y: 0 });
  });

  it('colours a token that names nobody without making it a control', () => {
    mocks.members = [{ user_id: 'u-lena', display_name: 'Lena Fischer', avatar: null, role: null }];
    const target = render(textMessage('hey @ghost, look'));

    expect(target.querySelector('.body span.alloy-pill')?.textContent).toBe('@ghost');
    expect(target.querySelector('.body button.alloy-pill')).toBeNull();
  });

  it('matches across the whole name, not just its first word', () => {
    mocks.members = [{ user_id: 'u-mara', display_name: 'Mara Vogel', avatar: null, role: null }];
    const target = render(textMessage('@Mara Vogel hi'));

    const chips = [...target.querySelectorAll('.body .alloy-pill')];
    expect(chips).toHaveLength(1);
    expect(chips[0].textContent).toBe('@Mara Vogel');
  });

  it('keeps an email address and any markup in the body as plain text', () => {
    mocks.members = [{ user_id: 'u-lena', display_name: 'Lena Fischer', avatar: null, role: null }];
    const body = 'mail a@b.com about <b>@Lena Fischer</b>';
    const target = render(textMessage(body));

    const rendered = target.querySelector('.body');
    expect(rendered?.querySelector('b')).toBeNull();
    // The bubble's own inline timestamp follows the body; everything before it is the message verbatim.
    expect(rendered?.textContent?.startsWith(body)).toBe(true);
    // Only the real `@Lena Fischer` after the tag text is a chip, never the one inside an address.
    expect(rendered?.querySelectorAll('.alloy-pill')).toHaveLength(1);
  });

  it('chips a mention in a picture caption', () => {
    mocks.members = [{ user_id: 'u-lena', display_name: 'Lena Fischer', avatar: null, role: null }];
    const target = render(
      textMessage('', {
        content: {
          kind: 'Media',
          data: {
            source: { media_id: 'm-1' },
            mime_type: 'image/png',
            size_bytes: 1024,
            body: 'look @Lena Fischer',
            media_kind: 'image',
            width: 100,
            height: 100,
            duration_ms: null,
            voice: false,
          },
        },
      })
    );

    const caption = target.querySelector('.body.caption');
    expect(caption?.querySelector('button.alloy-pill')?.textContent).toBe('@Lena Fischer');
  });

  it('chips a mention in the quoted text without nesting a control inside the quote', () => {
    mocks.members = [{ user_id: 'u-lena', display_name: 'Lena Fischer', avatar: null, role: null }];
    const target = render(
      textMessage('agreed', { reply_to: textMessage('ask @Lena Fischer', { event_id: '$ev-0' }) })
    );

    const quote = target.querySelector('.reply-quote');
    expect(quote?.querySelector('span.alloy-pill')?.textContent).toBe('@Lena Fischer');
    // The quote is itself a button when the original is loaded; a button inside it would be invalid.
    expect(quote?.querySelector('button.alloy-pill')).toBeNull();
  });

  it('draws the quote as the bubble’s first band, not as a second surface above it', () => {
    mocks.members = [{ user_id: 'u-lena', display_name: 'Lena Fischer', avatar: null, role: null }];
    const target = render(
      textMessage('agreed', { reply_to: textMessage('ask @Lena Fischer', { event_id: '$ev-0' }) })
    );

    const quote = target.querySelector<HTMLElement>('.bubble .reply-slot .reply-quote');
    expect(quote).not.toBeNull();
    // One quoted band for one message: no card stacked above the bubble, no separate header line.
    expect(target.querySelectorAll('.reply-quote')).toHaveLength(1);
    expect(target.querySelector('.reply-header')).toBeNull();
  });
});
