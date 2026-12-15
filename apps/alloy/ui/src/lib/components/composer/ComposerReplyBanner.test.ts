import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

const mocks = vi.hoisted(() => ({
  replyTo: null as unknown,
  editing: null as unknown,
  cancelCompose: vi.fn(),
  memberNames: {} as Record<string, string>,
}));

vi.mock('$lib/ipc', () => ({
  client: { invoke: vi.fn(async () => ({ ok: true })) },
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    get replyTo() {
      return mocks.replyTo;
    },
    get editing() {
      return mocks.editing;
    },
    items: [],
    send: vi.fn(async () => {}),
    sendFile: vi.fn(async () => {}),
    sendVoice: vi.fn(async () => {}),
    setError: vi.fn(),
    setMessage: vi.fn(),
    cancelCompose: mocks.cancelCompose,
    startEdit: vi.fn(),
  },
}));

vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    rooms: [{ id: 'room-1', account_id: 'account-1' }],
    active: { id: 'room-1', account_id: 'account-1' },
    capabilitiesFor: () => ({
      voice: false,
      replies: true,
      edit: true,
      typing: false,
      max_upload_bytes: null,
    }),
  },
  roomTitle: () => 'Room',
}));

vi.mock('$lib/stores/drafts.svelte', () => ({
  draftsStore: {
    load: vi.fn(async () => null),
    save: vi.fn(),
    flush: vi.fn(),
    flushPending: vi.fn(),
    previewOf: vi.fn(() => null),
  },
}));

vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: {
    membersOf: () => [],
    loadMembers: vi.fn(async () => {}),
    displayNameOf: (_roomId: string, userId: string) => mocks.memberNames[userId] ?? null,
  },
  memberLabel: (m: { user_id: string; display_name: string | null }) => m.display_name ?? m.user_id,
}));

vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: { enterToSend: true, sendTyping: false },
}));

vi.mock('$lib/stores/contextmenu.svelte', () => ({
  contextMenu: { open: vi.fn() },
}));

vi.mock('$lib/stores/emojiPicker.svelte', () => ({
  emojiPicker: { isOpen: false, open: vi.fn(), close: vi.fn() },
}));

vi.mock('$lib/platform/contextmenu', () => ({ contextmenu: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/capabilities', () => ({ isVoiceMessagesSupported: () => false }));
vi.mock('$lib/platform/clipboardImage', () => ({
  nativeClipboardHasImage: () => false,
  nativeClipboardImage: () => null,
}));
vi.mock('$lib/platform/files', () => ({
  canPickFiles: () => false,
  importPastedImagePath: vi.fn(async () => null),
  isTauriRuntime: () => false,
  looksLikeFilePath: () => false,
  pastedImageFiles: () => [],
  pastedImageName: (f: { name: string }) => f.name,
  pickFiles: vi.fn(async () => []),
  pickMediaFiles: vi.fn(async () => []),
  savePastedImage: vi.fn(async () => '/cache/pasted.png'),
  takeDroppedAttachments: vi.fn(async () => []),
  attachmentSize: vi.fn(async () => null),
  localFileUrl: async (path: string) => `asset://localhost${path}`,
}));

import Composer, { insertMention } from './Composer.svelte';

const QUOTED_BODY = 'Merged. CI is green on all five targets.';

function item(overrides: Record<string, unknown> = {}) {
  return {
    internal_id: 'item-1',
    event_id: '$item-1',
    sender: '@jonas:example.org',
    sender_display_name: 'Jonas Weber',
    is_own: false,
    send_state: { status: 'Sent' },
    content: { kind: 'TextMessage', data: { body: QUOTED_BODY } },
    ...overrides,
  };
}

const teardowns: (() => void)[] = [];

function render() {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(Composer, { target, props: { roomId: 'room-1' } });
  teardowns.push(() => unmount(component));
  flushSync();
  return { target, component };
}

async function settle() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
    flushSync();
  }
}

afterEach(() => {
  for (const stop of teardowns.splice(0)) stop();
  document.body.replaceChildren();
  vi.clearAllMocks();
  mocks.replyTo = null;
  mocks.editing = null;
  mocks.memberNames = {};
});

describe('composer mention insertion from outside the composer', () => {
  it("adds the room member's mention at the caret and leaves the caret after it", async () => {
    mocks.memberNames['@jonas:example.org'] = 'Jonas Weber';
    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    textarea.value = 'Hi ';
    textarea.setSelectionRange(3, 3);
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    expect(insertMention('@jonas:example.org')).toBe(true);
    await settle();

    expect(textarea.value).toBe('Hi @Jonas Weber ');
    expect(textarea.selectionStart).toBe('Hi @Jonas Weber '.length);
  });

  it('falls back to the local part when the room does not know the member', async () => {
    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    expect(insertMention('@stranger:example.org')).toBe(true);
    await settle();

    expect(textarea.value).toBe('@stranger ');
  });

  it('reports nothing to insert when no composer is mounted', () => {
    expect(insertMention('@jonas:example.org')).toBe(false);
  });
});

describe('composer reply banner', () => {
  it('names the quoted sender and previews the quoted message on reply', () => {
    mocks.replyTo = item();
    const { target } = render();

    const banner = target.querySelector('.banner')!;
    expect(banner).not.toBeNull();
    expect(banner.querySelector('.alloy-quote-sender')?.textContent?.trim()).toBe('Replying to Jonas Weber');
    expect(banner.querySelector('.alloy-quote-excerpt')?.textContent?.trim()).toBe(QUOTED_BODY);
    // The quote uses the shared `.alloy-quote` style with the quoted sender's colour.
    const quote = banner.querySelector<HTMLElement>('.banner-quote');
    expect(quote?.classList.contains('alloy-quote')).toBe(true);
    expect(quote?.getAttribute('style')).toContain(
      '--alloy-quote-color: var(--alloy-color-user-'
    );
    // The banner renders inside the composer row directly above the message field.
    const field = target.querySelector<HTMLElement>('.composer .field');
    expect(field).not.toBeNull();
    expect(banner.compareDocumentPosition(field!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('cancels the reply on Escape', () => {
    mocks.replyTo = item();
    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    flushSync();

    expect(mocks.cancelCompose).toHaveBeenCalled();
  });

  it('cancels the reply from the close button and keeps the caret in the field', async () => {
    mocks.replyTo = item();
    const { target } = render();

    target.querySelector<HTMLButtonElement>('.banner button[data-shortcut="Esc"]')!.click();
    flushSync();
    await settle();

    expect(mocks.cancelCompose).toHaveBeenCalled();
    expect(document.activeElement).toBe(target.querySelector('textarea'));
  });

  it('shows the edit label without a sender colour while editing', () => {
    mocks.editing = item({ is_own: true, sender_display_name: null });
    const { target } = render();

    const banner = target.querySelector('.banner')!;
    expect(banner.classList.contains('editing')).toBe(true);
    expect(banner.querySelector('.alloy-quote-sender')?.textContent?.trim()).toBe('Editing message');
    expect(banner.querySelector('.alloy-quote-excerpt')?.textContent?.trim()).toBe(QUOTED_BODY);
    const quote = banner.querySelector<HTMLElement>('.banner-quote');
    expect(quote?.classList.contains('alloy-quote')).toBe(true);
    expect(quote?.classList.contains('alloy-quote--muted')).toBe(true);
    expect(quote?.getAttribute('style')).toContain(
      'var(--alloy-color-border-prominent)'
    );
  });
});
