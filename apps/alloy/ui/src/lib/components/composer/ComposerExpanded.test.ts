import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { toggleListLines } from '$lib/content/listEdit';

const mocks = vi.hoisted(() => ({
  send: vi.fn(async () => {}),
  sendFile: vi.fn(async () => {}),
  replyTo: null as unknown,
  editing: null as unknown,
  cancelCompose: vi.fn(),
  members: [] as { user_id: string; display_name: string | null }[],
  enterToSend: true,
  pickFiles: vi.fn(async () => [] as string[]),
  contextMenuOpen: vi.fn(),
  emojiOpen: vi.fn(),
  emojiClose: vi.fn(),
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
    send: mocks.send,
    sendFile: mocks.sendFile,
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
  contextMenu: { isOpen: false, open: mocks.contextMenuOpen },
}));

vi.mock('$lib/stores/emojiPicker.svelte', () => ({
  emojiPicker: { isOpen: false, open: mocks.emojiOpen, close: mocks.emojiClose },
}));

vi.mock('$lib/platform/contextmenu', () => ({ contextmenu: () => ({ destroy() {} }) }));
vi.mock('$lib/platform/capabilities', () => ({ isVoiceMessagesSupported: () => false }));
vi.mock('$lib/platform/clipboardImage', () => ({
  nativeClipboardHasImage: () => false,
  nativeClipboardImage: () => null,
}));
vi.mock('$lib/platform/files', () => ({
  canPickFiles: () => true,
  importPastedImagePath: vi.fn(async () => null),
  isTauriRuntime: () => false,
  looksLikeFilePath: () => false,
  pastedImageFiles: () => [],
  pastedImageName: (f: { name: string }) => f.name,
  pickFiles: mocks.pickFiles,
  pickMediaFiles: vi.fn(async () => []),
  savePastedImage: vi.fn(async () => '/cache/pasted.png'),
  takeDroppedAttachments: vi.fn(async () => []),
  attachmentSize: vi.fn(async () => null),
  localFileUrl: async (path: string) => `asset://localhost${path}`,
}));

import Composer from './Composer.svelte';

const teardowns: (() => void)[] = [];

function render() {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(Composer, { target, props: { roomId: 'room-1' } });
  teardowns.push(() => unmount(component));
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

function pressKey(el: HTMLElement, key: string, opts: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...opts });
  el.dispatchEvent(event);
  flushSync();
  return event;
}

async function settle() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
    flushSync();
  }
}

function buttonByLabel(root: ParentNode, label: string): HTMLButtonElement {
  const btn = root.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
  if (!btn) throw new Error(`Button not found: ${label}`);
  return btn;
}

afterEach(() => {
  for (const stop of teardowns.splice(0)) stop();
  document.body.replaceChildren();
  vi.clearAllMocks();
  mocks.replyTo = null;
  mocks.editing = null;
  mocks.members = [];
  mocks.enterToSend = true;
  setViewport(1280);
});

describe('toggleListLines', () => {
  it('starts a list on an empty line and places the caret after the marker', () => {
    expect(toggleListLines('', 0, 0, 'bullet')).toEqual({ text: '- ', start: 2, end: 2 });
    expect(toggleListLines('', 0, 0, 'ordered')).toEqual({ text: '1. ', start: 3, end: 3 });
  });

  it('toggles bulleted and numbered prefixes on and off and converts between them', () => {
    expect(toggleListLines('hello', 5, 5, 'bullet')).toEqual({ text: '- hello', start: 7, end: 7 });
    expect(toggleListLines('- hello', 7, 7, 'bullet')).toEqual({ text: 'hello', start: 5, end: 5 });
    expect(toggleListLines('- hello', 7, 7, 'ordered')).toEqual({ text: '1. hello', start: 8, end: 8 });
    expect(toggleListLines('1. hello', 8, 8, 'bullet')).toEqual({ text: '- hello', start: 7, end: 7 });
    expect(toggleListLines('1. hello', 8, 8, 'ordered')).toEqual({ text: 'hello', start: 5, end: 5 });
  });

  it('numbers non-empty lines sequentially and leaves blank lines untouched in multi-line selections', () => {
    const res = toggleListLines('alpha\n\nbeta\ngamma', 0, 17, 'ordered');
    expect(res.text).toBe('1. alpha\n\n2. beta\n3. gamma');
    expect(toggleListLines(res.text, res.start, res.end, 'ordered').text).toBe('alpha\n\nbeta\ngamma');
  });
});

describe('expanded composer editor', () => {
  it('handles interrupted animations and returns focus after the collapse finishes', async () => {
    const { target } = render();
    const textarea = target.querySelector('textarea')!;
    const hint = () => document.getElementById(textarea.getAttribute('aria-describedby')!)?.textContent;
    const style = document.documentElement.style;
    const animate = vi.fn(() => {
      let finish!: () => void;
      let cancel!: () => void;
      const finished = new Promise<void>((resolve, reject) => {
        finish = resolve;
        cancel = () => reject(new DOMException('Cancelled', 'AbortError'));
      });
      return { finished, finish, cancel: vi.fn(cancel) };
    });
    const original = Object.getOwnPropertyDescriptor(Element.prototype, 'animate');
    Object.defineProperty(Element.prototype, 'animate', { value: animate, configurable: true });
    style.setProperty('--alloy-motion-duration-slow', '35ms');
    style.setProperty('--alloy-motion-duration-normal', '25ms');
    try {
      buttonByLabel(target, 'Expand editor').click();
      await settle();
      expect(hint()).toContain('collapse');
      expect(document.activeElement).toBe(textarea);
      expect(animate).toHaveBeenCalledTimes(3);
      pressKey(textarea, 'Escape');
      await settle();
      expect(target.querySelector('.expanded')).toBeTruthy();
      for (const animation of animate.mock.results.slice(0, 3)) expect(animation.value.cancel).toHaveBeenCalled();
      for (const animation of animate.mock.results.slice(3)) animation.value.finish();
      await settle();
      expect(target.querySelector('.expanded')).toBeNull();
      expect(hint()).toContain('Esc, then Tab');
      expect(document.activeElement).toBe(textarea);
    } finally {
      style.removeProperty('--alloy-motion-duration-slow');
      style.removeProperty('--alloy-motion-duration-normal');
      if (original) Object.defineProperty(Element.prototype, 'animate', original);
      else Reflect.deleteProperty(Element.prototype, 'animate');
    }
  });

  it('opens with the same draft, textarea, caret, reply banner and mention picker, and keeps edits on collapse', async () => {
    mocks.replyTo = {
      internal_id: 'item-1',
      event_id: '$item-1',
      sender: '@ada:example.org',
      sender_display_name: 'Ada',
      is_own: false,
      send_state: { status: 'Sent' },
      content: { kind: 'TextMessage', data: { body: 'Original message' } },
    };
    mocks.members = [{ user_id: '@ada:example.org', display_name: 'Ada' }];

    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea[data-composer-field]')!;
    typeText(textarea, 'Draft text', 5, 5);

    const expandBtn = buttonByLabel(target, 'Expand editor');
    expect(expandBtn.dataset.tooltip).toBe('Expand editor');
    expect(expandBtn.dataset.shortcut).toMatch(/^(Cmd|Ctrl) Shift\+E$/);

    expandBtn.click();
    flushSync();
    await settle();

    // Still the exact same textarea element, with text, caret, focus, and reply banner kept.
    const expandedTextarea = target.querySelector<HTMLTextAreaElement>('textarea[data-composer-field]')!;
    expect(expandedTextarea).toBe(textarea);
    expect(target.querySelector('.composer')?.classList.contains('expanded')).toBe(true);
    expect(expandedTextarea.value).toBe('Draft text');
    expect(expandedTextarea.selectionStart).toBe(5);
    expect(document.activeElement).toBe(textarea);
    expect(target.querySelector('.banner .alloy-quote-sender')?.textContent?.trim()).toBe('Replying to Ada');

    // Typing and @mentions work inside the expanded editor.
    typeText(textarea, 'Draft text @ad', 14, 14);
    expect(target.querySelector('[role="listbox"]')).not.toBeNull();
    pressKey(textarea, 'Tab');
    await settle();
    expect(textarea.value).toBe('Draft text @Ada ');

    // Clicking Close collapses back to the normal composer, keeping draft and returning focus.
    buttonByLabel(target, 'Collapse editor').click();
    flushSync();
    await settle();

    expect(target.querySelector('.composer')?.classList.contains('expanded')).toBe(false);
    expect(textarea.value).toBe('Draft text @Ada ');
    expect(document.activeElement).toBe(textarea);
  });

  it('toggles via shortcut and collapses on Escape without canceling an active reply', async () => {
    mocks.replyTo = {
      internal_id: 'item-1',
      event_id: '$item-1',
      sender: '@ada:example.org',
      sender_display_name: 'Ada',
      is_own: false,
      send_state: { status: 'Sent' },
      content: { kind: 'TextMessage', data: { body: 'Quoted' } },
    };

    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;
    typeText(textarea, 'Keep me');

    const openEvt = pressKey(textarea, 'e', { ctrlKey: true, shiftKey: true });
    expect(openEvt.defaultPrevented).toBe(true);
    await settle();
    expect(target.querySelector('.composer')?.classList.contains('expanded')).toBe(true);
    expect(document.activeElement).toBe(textarea);

    // Escape closes the expanded editor while keeping text and reply target intact.
    pressKey(textarea, 'Escape');
    await settle();
    expect(target.querySelector('.composer')?.classList.contains('expanded')).toBe(false);
    expect(textarea.value).toBe('Keep me');
    expect(mocks.cancelCompose).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(textarea);
  });

  it('applies list tools and FormatToolbar actions to the draft and preserves Tab/Shift+Tab', async () => {
    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;
    typeText(textarea, 'alpha', 0, 5);

    buttonByLabel(target, 'Expand editor').click();
    flushSync();
    await settle();

    // FormatToolbar (Bold) applies via markdownWrap.
    textarea.setSelectionRange(0, 5);
    buttonByLabel(target, 'Bold').click();
    flushSync();
    await settle();
    expect(textarea.value).toBe('**alpha**');

    // Bulleted list applies via listEdit.
    buttonByLabel(target, 'Bulleted list').click();
    flushSync();
    await settle();
    expect(textarea.value).toBe('- **alpha**');

    // Indent button and Outdent button apply via listEdit.
    buttonByLabel(target, 'Indent').click();
    flushSync();
    await settle();
    expect(textarea.value).toBe('  - **alpha**');

    buttonByLabel(target, 'Outdent').click();
    flushSync();
    await settle();
    expect(textarea.value).toBe('- **alpha**');

    // Numbered list converts the bullet item.
    buttonByLabel(target, 'Numbered list').click();
    flushSync();
    await settle();
    expect(textarea.value).toBe('1. **alpha**');

    // Tab / Shift+Tab keep working inside the expanded textarea.
    pressKey(textarea, 'Tab');
    await settle();
    expect(textarea.value).toBe('  1. **alpha**');

    pressKey(textarea, 'Tab', { shiftKey: true });
    await settle();
    expect(textarea.value).toBe('1. **alpha**');
  });

  it('exposes all toolbar controls in natural Tab order', async () => {
    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;
    typeText(textarea, 'ready');

    buttonByLabel(target, 'Expand editor').click();
    flushSync();
    await settle();

    const toolbar = target.querySelector<HTMLElement>('.expanded-toolbar')!;
    const buttons = [...toolbar.querySelectorAll<HTMLButtonElement>('button')];
    const labels = buttons.map((b) => b.getAttribute('aria-label'));

    expect(labels).toEqual([
      'Collapse editor',
      'Add attachment',
      'Bulleted list',
      'Numbered list',
      'Indent',
      'Outdent',
      'Bold',
      'Italic',
      'Strikethrough',
      'Code',
      'Spoiler',
      'Quote',
      'Link',
      'Emoji and stickers',
      'Send message',
    ]);
    // Every button is keyboard reachable in DOM order (no negative tabindex or disabled state).
    for (const btn of buttons) {
      expect(btn.disabled).toBe(false);
      expect(btn.tabIndex).toBe(0);
    }
  });

  it('sends and collapses from both the Send button and the keyboard send shortcut', async () => {
    const { target } = render();
    const textarea = target.querySelector<HTMLTextAreaElement>('textarea')!;

    buttonByLabel(target, 'Expand editor').click();
    flushSync();
    await settle();

    typeText(textarea, 'Sent via button');
    buttonByLabel(target, 'Send message').click();
    flushSync();
    await settle();

    expect(mocks.send).toHaveBeenCalledWith('Sent via button');
    expect(target.querySelector('.composer')?.classList.contains('expanded')).toBe(false);
    expect(textarea.value).toBe('');
    expect(document.activeElement).toBe(textarea);

    // Re-expand and send with Enter (enterToSend = true) or Ctrl+Enter (enterToSend = false).
    mocks.enterToSend = false;
    buttonByLabel(target, 'Expand editor').click();
    flushSync();
    await settle();

    typeText(textarea, 'Sent via shortcut');
    pressKey(textarea, 'Enter', { ctrlKey: true });
    await settle();

    expect(mocks.send).toHaveBeenCalledWith('Sent via shortcut');
    expect(target.querySelector('.composer')?.classList.contains('expanded')).toBe(false);
    expect(document.activeElement).toBe(textarea);
  });

  it('opens as a modal full-screen sheet on phones', async () => {
    setViewport(390);
    const { target } = render();
    buttonByLabel(target, 'Expand editor').click();
    flushSync();
    await settle();

    const dialog = target.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.getAttribute('aria-modal')).toBe('true');
  });
});
