import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

const mocks = vi.hoisted(() => ({
  send: vi.fn(async () => {}),
  members: [] as { user_id: string; display_name: string | null }[],
  enterToSend: true,
}));

vi.mock('$lib/ipc', () => ({
  client: { invoke: vi.fn(async () => ({ ok: true })) },
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    replyTo: null,
    editing: null,
    items: [],
    send: mocks.send,
    sendFile: vi.fn(async () => {}),
    sendVoice: vi.fn(async () => {}),
    setError: vi.fn(),
    setMessage: vi.fn(),
    cancelCompose: vi.fn(),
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
    membersOf: () => mocks.members,
    loadMembers: vi.fn(async () => {}),
    displayNameOf: () => null,
  },
  memberLabel: (m: { user_id: string; display_name: string | null }) => m.display_name ?? m.user_id,
}));

vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: {
    get enterToSend() {
      return mocks.enterToSend;
    },
    sendTyping: false,
  },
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

import Composer from './Composer.svelte';

function render() {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(Composer, { target, props: { roomId: 'room-1' } });
  flushSync();
  return { target, component };
}

function setViewport(width: number) {
  window.innerWidth = width;
  window.dispatchEvent(new Event('resize'));
  flushSync();
}

function typeText(textarea: HTMLTextAreaElement, value: string, start = value.length, end = start) {
  textarea.value = value;
  textarea.setSelectionRange(start, end);
  textarea.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}

function pressKey(textarea: HTMLTextAreaElement, key: string, opts: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...opts });
  textarea.dispatchEvent(event);
  flushSync();
  return event;
}

async function settle() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
    flushSync();
  }
}

afterEach(() => {
  document.body.replaceChildren();
  vi.clearAllMocks();
  mocks.members = [];
  mocks.enterToSend = true;
  setViewport(1280);
});

describe('composer multiline layout state', () => {
  it('stays single-line on empty or one-line input and flips to multiline on newline or wrap', async () => {
    const { target, component } = render();
    const field = target.querySelector<HTMLDivElement>('.field')!;
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    expect(field.classList.contains('multiline')).toBe(false);

    typeText(textarea, 'short message');
    expect(field.classList.contains('multiline')).toBe(false);

    typeText(textarea, 'line 1\nline 2');
    expect(field.classList.contains('multiline')).toBe(true);

    typeText(textarea, 'single line again');
    expect(field.classList.contains('multiline')).toBe(false);

    // Wrapped single paragraph (no explicit newline) detected from scrollHeight vs lineHeight.
    textarea.style.lineHeight = '21px';
    textarea.style.paddingTop = '5px';
    textarea.style.paddingBottom = '5px';
    Object.defineProperty(textarea, 'scrollHeight', { configurable: true, value: 52 });
    typeText(textarea, 'a very long line that wraps onto a second line in the composer');
    expect(field.classList.contains('multiline')).toBe(true);

    Object.defineProperty(textarea, 'scrollHeight', { configurable: true, value: 31 });
    typeText(textarea, '');
    await settle();
    expect(field.classList.contains('multiline')).toBe(false);

    unmount(component);
  });
});

describe('composer list editing', () => {
  it('indents with Tab and outdents with Shift+Tab on list lines', async () => {
    const { target, component } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    typeText(textarea, '- item', 6, 6);
    const tab = pressKey(textarea, 'Tab');
    expect(tab.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('  - item');
    expect(textarea.selectionStart).toBe(8);
    expect(textarea.selectionEnd).toBe(8);

    const shiftTab = pressKey(textarea, 'Tab', { shiftKey: true });
    expect(shiftTab.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('- item');
    expect(textarea.selectionStart).toBe(6);

    unmount(component);
  });

  it('lets Shift+Tab fall through at level 0 on a list line so focus is never trapped', () => {
    const { target, component } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    typeText(textarea, '- item', 6, 6);
    const atZero = pressKey(textarea, 'Tab', { shiftKey: true });
    expect(atZero.defaultPrevented).toBe(false);
    expect(textarea.value).toBe('- item');

    unmount(component);
  });

  it('lets Tab leave an empty field or a draft once after Escape', async () => {
    const { target, component } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;
    textarea.focus();
    expect(pressKey(textarea, 'Tab').defaultPrevented).toBe(false);
    typeText(textarea, 'hello world', 5, 5);
    pressKey(textarea, 'Escape');
    expect(pressKey(textarea, 'Tab').defaultPrevented).toBe(false);
    expect(pressKey(textarea, 'Tab').defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('  hello world');
    expect(textarea.selectionStart).toBe(7);
    expect(document.activeElement).toBe(textarea);
    pressKey(textarea, 'Escape');
    pressKey(textarea, 'ArrowRight');
    expect(pressKey(textarea, 'Tab').defaultPrevented).toBe(true);
    await settle();
    unmount(component);
  });

  it('keeps mention picker Tab selection working even on a list line', async () => {
    mocks.members = [{ user_id: '@ada:example', display_name: 'Ada' }];
    const { target, component } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    typeText(textarea, '- @ad', 5, 5);
    const tab = pressKey(textarea, 'Tab');
    expect(tab.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('- @Ada ');

    unmount(component);
  });

  it('continues and ends lists on Shift+Enter while keeping Enter as send when enterToSend is on', async () => {
    const { target, component } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    typeText(textarea, '- first', 7, 7);
    const cont = pressKey(textarea, 'Enter', { shiftKey: true });
    expect(cont.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('- first\n- ');
    expect(mocks.send).not.toHaveBeenCalled();

    // Newline on the empty list item removes the marker to end the list.
    const end = pressKey(textarea, 'Enter', { shiftKey: true });
    expect(end.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('- first\n');

    // Plain Enter still sends when enterToSend is enabled.
    const send = pressKey(textarea, 'Enter');
    expect(send.defaultPrevented).toBe(true);
    await settle();
    expect(mocks.send).toHaveBeenCalledWith('- first\n');

    unmount(component);
  });

  it('continues ordered lists on plain Enter when enterToSend is off or on a phone', async () => {
    mocks.enterToSend = false;
    const { target, component } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    typeText(textarea, '1. one', 6, 6);
    const next = pressKey(textarea, 'Enter');
    expect(next.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('1. one\n2. ');
    expect(mocks.send).not.toHaveBeenCalled();

    // Phone mode with enterToSend=true also continues lists on Enter instead of sending.
    mocks.enterToSend = true;
    setViewport(390);
    typeText(textarea, '- mobile', 8, 8);
    const phoneNext = pressKey(textarea, 'Enter');
    expect(phoneNext.defaultPrevented).toBe(true);
    await settle();
    expect(textarea.value).toBe('- mobile\n- ');
    expect(mocks.send).not.toHaveBeenCalled();

    unmount(component);
  });
});
