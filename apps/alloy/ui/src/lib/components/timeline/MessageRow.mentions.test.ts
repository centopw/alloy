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
  interceptLinks: vi.fn(),
  invoke: vi.fn(),
  roomId: 'room-1' as string | null,
  rooms: [
    { id: 'room-1', kind: 'group' as const, is_direct: false },
    { id: 'dm-1', kind: 'direct' as const, is_direct: true },
  ] as Array<{ id: string; kind: 'direct' | 'group' | 'channel'; is_direct: boolean }>,
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    get roomId() {
      return mocks.roomId;
    },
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

vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    get active() {
      return mocks.rooms.find((r) => r.id === mocks.roomId) ?? null;
    },
    get rooms() {
      return mocks.rooms;
    },
  },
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
vi.mock('$lib/platform/links', () => ({ interceptLinks: mocks.interceptLinks }));
vi.mock('$lib/platform/files', () => ({ localFileUrl: async () => '' }));
vi.mock('$lib/platform/clipboard', () => ({ canCopyImage: () => false, copyImageFromUrl: vi.fn() }));
vi.mock('$lib/platform/saveFile', () => ({
  canDownloadMedia: () => false,
  fetchMediaPath: vi.fn(),
  saveMediaFile: vi.fn(),
}));
vi.mock('$lib/ipc', () => ({ client: { invoke: mocks.invoke } }));
vi.mock('$lib/ipc/index.js', () => ({ client: { invoke: mocks.invoke } }));

import { membersStore } from '$lib/stores/members.svelte';
import MessageRow from './MessageRow.svelte';

function textMessage(
  body: string,
  overrides: Partial<TimelineItemDto> = {},
  formatted_body: string | null = null
): TimelineItemDto {
  return {
    internal_id: 'item-1',
    event_id: '$ev-1',
    sender: 'u-lena',
    sender_display_name: 'Lena Fischer',
    sender_avatar: null,
    timestamp_millis: 1_700_000_000_000,
    content: { kind: 'TextMessage', data: { body, formatted_body } },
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

function member(
  user_id: string,
  display_name: string | null,
  username: string | null = null
): RoomMemberDto {
  return { user_id, display_name, username, avatar: null, role: null };
}

async function seedMembers(members: RoomMemberDto[], roomId = 'room-1'): Promise<void> {
  mocks.invoke.mockResolvedValueOnce({ type: 'RoomMembers', payload: { members } });
  await membersStore.loadMembers(roomId, true);
  mocks.invoke.mockClear();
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
  membersStore.reset();
  mocks.roomId = 'room-1';
  mocks.invoke.mockReset();
  mocks.invoke.mockResolvedValue({ type: 'RoomMembers', payload: { members: [] } });
  vi.clearAllMocks();
});

describe('mentions in a message body', () => {
  it('renders a member mention as a chip button and opens their profile card', async () => {
    await seedMembers([member('u-lena', 'Lena Fischer')]);
    const target = render(textMessage('hey @Lena Fischer, look'));

    const chip = target.querySelector<HTMLButtonElement>('.body button.alloy-pill');
    expect(chip).not.toBeNull();
    expect(chip!.textContent).toBe('@Lena Fischer');
    // A real button: Enter and Space activate it through the browser, no key handling of our own.
    expect(chip!.type).toBe('button');

    chip!.click();
    expect(mocks.openProfile).toHaveBeenCalledWith('u-lena', 'room-1', { x: 0, y: 0 });
  });

  it('colours a token that names nobody without making it a control', async () => {
    await seedMembers([member('u-lena', 'Lena Fischer')]);
    const target = render(textMessage('hey @ghost, look'));

    expect(target.querySelector('.body span.alloy-pill')?.textContent).toBe('@ghost');
    expect(target.querySelector('.body button.alloy-pill')).toBeNull();
  });

  it('colours @mentions before the roster has loaded without making them clickable', () => {
    mocks.invoke.mockReturnValue(new Promise(() => {}));
    const plain = render(textMessage('đúng không @hodtien'));
    expect(plain.querySelector('.body span.alloy-pill')?.textContent).toBe('@hodtien');
    expect(plain.querySelector('.body button.alloy-pill')).toBeNull();

    const formatted = render(textMessage('đúng không @hodtien', {}, '<b>đúng không @hodtien</b>'));
    expect(formatted.querySelector('.body.html b > span.alloy-pill')?.textContent).toBe('@hodtien');
    expect(formatted.querySelector('.body.html button.alloy-pill')).toBeNull();
  });

  it('matches across the whole name, not just its first word', async () => {
    await seedMembers([member('u-mara', 'Mara Vogel')]);
    const target = render(textMessage('@Mara Vogel hi'));

    const chips = [...target.querySelectorAll('.body .alloy-pill')];
    expect(chips).toHaveLength(1);
    expect(chips[0].textContent).toBe('@Mara Vogel');
  });

  it('links a plain URL without interpreting surrounding markup', () => {
    const body = '<b>literal</b> https://example.org/?x=1&y=2';
    const row = render(textMessage(body)).querySelector('.body');
    expect(row?.textContent?.startsWith(body)).toBe(true);
    expect(row?.querySelector('a')?.href).toBe('https://example.org/?x=1&y=2');
  });

  it('keeps an email address and any markup in the body as plain text', async () => {
    await seedMembers([member('u-lena', 'Lena Fischer')]);
    const body = 'mail a@b.com about <b>@Lena Fischer</b>';
    const target = render(textMessage(body));

    const rendered = target.querySelector('.body');
    expect(rendered?.querySelector('b')).toBeNull();
    // The bubble's own inline timestamp follows the body; everything before it is the message verbatim.
    expect(rendered?.textContent?.startsWith(body)).toBe(true);
    // Only the real `@Lena Fischer` after the tag text is a chip, never the one inside an address.
    expect(rendered?.querySelectorAll('.alloy-pill')).toHaveLength(1);
  });

  it('chips a mention in a picture caption', async () => {
    await seedMembers([member('u-lena', 'Lena Fischer')]);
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

  it('chips a mention in the quoted text without nesting a control inside the quote', async () => {
    await seedMembers([member('u-lena', 'Lena Fischer', 'lenaf')]);
    const target = render(
      textMessage('agreed', { reply_to: textMessage('ask @Lena Fischer', { event_id: '$ev-0' }) })
    );

    const quote = target.querySelector('.reply-quote');
    expect(quote?.querySelector('span.alloy-pill')?.textContent).toBe('@Lena Fischer');
    // The quote is itself a button when the original is loaded; a button inside it would be invalid.
    expect(quote?.querySelector('button.alloy-pill')).toBeNull();

    const formattedReply = render(
      textMessage('agreed', {
        reply_to: textMessage(
          'alo Khánh Tuấn ơi @lenaf',
          { event_id: '$ev-0' },
          'alo <a href="tg://user?id=55">Khánh Tuấn</a> ơi <b>@lenaf</b>'
        ),
      })
    );
    const pills = [...formattedReply.querySelectorAll('.reply-quote span.alloy-pill')];
    expect(pills.map((el) => el.textContent)).toEqual(['Khánh Tuấn', '@lenaf']);
    expect(formattedReply.querySelector('.reply-quote button.alloy-pill')).toBeNull();
  });

  it('draws the quote as the bubble’s first band, not as a second surface above it', async () => {
    await seedMembers([member('u-lena', 'Lena Fischer')]);
    const target = render(
      textMessage('agreed', { reply_to: textMessage('ask @Lena Fischer', { event_id: '$ev-0' }) })
    );

    const quote = target.querySelector<HTMLElement>('.bubble .reply-slot .reply-quote');
    expect(quote).not.toBeNull();
    // One quoted band for one message: no card stacked above the bubble, no separate header line.
    expect(target.querySelectorAll('.reply-quote')).toHaveLength(1);
    expect(target.querySelector('.reply-header')).toBeNull();
  });

  it('opens profileCard on click, Enter and Space for formatted-body username and tg://user mentions', async () => {
    await seedMembers([member('u101', 'Hồ Tiến', 'hodtien')]);
    const target = render(
      textMessage(
        'alo Khánh Tuấn ơi @hodtien',
        {},
        'alo <a href="tg://user?id=12345">Khánh Tuấn</a> ơi <b>@hodtien</b> <code>@hodtien</code>'
      )
    );

    const buttons = [...target.querySelectorAll<HTMLButtonElement>('.body.html button.alloy-pill')];
    expect(buttons.map((b) => b.textContent)).toEqual(['Khánh Tuấn', '@hodtien']);
    // `@hodtien` inside <code> stays plain code text.
    expect(target.querySelector('.body.html code .alloy-pill')).toBeNull();
    expect(target.querySelector('.body.html code')?.textContent).toBe('@hodtien');

    buttons[1].click();
    expect(mocks.openProfile).toHaveBeenLastCalledWith('u101', 'room-1', { x: 0, y: 0 });
    expect(mocks.interceptLinks).not.toHaveBeenCalled();

    buttons[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    expect(mocks.openProfile).toHaveBeenLastCalledWith('u12345', 'room-1', { x: 0, y: 0 });

    buttons[1].dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }));
    expect(mocks.openProfile).toHaveBeenLastCalledWith('u101', 'room-1', { x: 0, y: 0 });
    expect(mocks.openProfile).toHaveBeenCalledTimes(3);
  });

  it('loads the group roster once per chat only when an @ is present and upgrades pills on arrival', async () => {
    // Messages without `@` do not touch the network.
    render(textMessage('hello world without mentions'));
    expect(mocks.invoke).not.toHaveBeenCalled();

    // Direct chats never trigger a group roster load even when an `@` is present.
    mocks.roomId = 'dm-1';
    render(textMessage('hi @hodtien'));
    expect(mocks.invoke).not.toHaveBeenCalled();

    // First `@` message in a group chat loads the roster once; a second `@` row reuses it.
    mocks.roomId = 'room-1';
    let resolveMembers!: (value: unknown) => void;
    mocks.invoke.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveMembers = resolve;
      })
    );

    const formattedRow = render(
      textMessage('đúng không @hodtien', { internal_id: 'item-a' }, '<b>đúng không @hodtien</b>')
    );
    const plainRow = render(textMessage('@hodtien ơi', { internal_id: 'item-b' }));

    expect(mocks.invoke).toHaveBeenCalledTimes(1);
    expect(mocks.invoke).toHaveBeenCalledWith({
      action: 'GetRoomMembers',
      params: { room_id: 'room-1' },
    });
    expect(formattedRow.querySelector('.body.html span.alloy-pill')?.textContent).toBe('@hodtien');
    expect(formattedRow.querySelector('.body.html button.alloy-pill')).toBeNull();
    expect(plainRow.querySelector('.body span.alloy-pill')?.textContent).toBe('@hodtien');
    expect(plainRow.querySelector('.body button.alloy-pill')).toBeNull();

    // Once the roster resolves, both rows reactively upgrade to clickable mention buttons.
    resolveMembers({
      type: 'RoomMembers',
      payload: { members: [member('u101', 'Hồ Tiến', 'hodtien')] },
    });
    await Promise.resolve();
    await Promise.resolve();
    flushSync();

    const upgraded = formattedRow.querySelector<HTMLButtonElement>('.body.html button.alloy-pill');
    expect(upgraded?.textContent).toBe('@hodtien');
    expect(plainRow.querySelector<HTMLButtonElement>('.body button.alloy-pill')?.textContent).toBe(
      '@hodtien'
    );

    upgraded!.click();
    expect(mocks.openProfile).toHaveBeenCalledWith('u101', 'room-1', { x: 0, y: 0 });
  });

  it('keeps literal newlines in a multi-line formatted body inside .body.html alongside mention pills', async () => {
    await seedMembers([member('u-jonas', 'Jonas Weber', 'jonas')]);
    const body =
      'Release checklist:\n' +
      '- Timeline rendering\n' +
      '  - Keep line breaks\n' +
      '\n' +
      '- Review ( @Jonas Weber )\n' +
      'Branch: fix/formatted-newlines#1612';
    const target = render(textMessage(body, {}, body));

    const el = target.querySelector<HTMLElement>('.body.html');
    expect(el).not.toBeNull();
    // jsdom does not evaluate component stylesheets, so assert both the `.body.html` container and
    // verbatim `\n` / indentation preservation (CSS inherits `white-space: pre-wrap` from `.body`).
    const renderedText = el!.textContent ?? '';
    expect(renderedText.startsWith(body)).toBe(true);
    expect(renderedText.match(/\n/g)).toHaveLength(5);

    const pill = el!.querySelector<HTMLButtonElement>('button.alloy-pill');
    expect(pill?.textContent).toBe('@Jonas Weber');
    pill!.click();
    expect(mocks.openProfile).toHaveBeenCalledWith('u-jonas', 'room-1', { x: 0, y: 0 });
  });
});
