import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

const MESSENGER_CAP = 26_214_400; // 25 MiB, the Messenger cap the audit cites.

const mocks = vi.hoisted(() => ({
  sendFile: vi.fn(async () => {}),
  setMessage: vi.fn(),
  setError: vi.fn(),
  menuOpen: vi.fn(),
  pickFiles: vi.fn(async () => [] as string[]),
  attachmentSize: vi.fn(async (_path: string) => null as number | null),
  maxUploadBytes: 26_214_400 as number | null,
}));

vi.mock('$lib/ipc', () => ({
  client: { invoke: vi.fn(async () => ({ ok: true })) },
}));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    replyTo: null,
    editing: null,
    items: [],
    send: vi.fn(async () => {}),
    sendFile: mocks.sendFile,
    sendVoice: vi.fn(async () => {}),
    setError: mocks.setError,
    setMessage: mocks.setMessage,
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
      max_upload_bytes: mocks.maxUploadBytes,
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
  membersStore: { membersOf: () => [], loadMembers: vi.fn(async () => {}) },
  memberLabel: () => 'member',
}));

vi.mock('$lib/stores/prefs.svelte', () => ({
  prefs: { enterToSend: true, sendTyping: false },
}));

vi.mock('$lib/stores/contextmenu.svelte', () => ({
  contextMenu: { open: mocks.menuOpen },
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
  canPickFiles: () => true,
  importPastedImagePath: vi.fn(async () => null),
  isTauriRuntime: () => true,
  looksLikeFilePath: () => false,
  pastedImageFiles: () => [],
  pastedImageName: (f: { name: string }) => f.name,
  pickFiles: mocks.pickFiles,
  pickMediaFiles: async () => [],
  savePastedImage: vi.fn(async () => '/cache/picks/pasted.png'),
  takeDroppedAttachments: async () => [],
  attachmentSize: mocks.attachmentSize,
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

/** Opens the attach menu and picks its File row, which is what a real attach click does. */
function attachFile(target: HTMLElement) {
  const add = target.querySelector<HTMLButtonElement>('button[aria-label="Add attachment"]');
  expect(add).not.toBeNull();
  add!.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  flushSync();
  const items = mocks.menuOpen.mock.calls.at(-1)![0] as { id: string; onselect: () => void }[];
  items.find((item) => item.id === 'file')!.onselect();
  flushSync();
}

async function settle() {
  for (let i = 0; i < 8; i++) {
    await Promise.resolve();
    flushSync();
  }
}

afterEach(() => {
  document.body.replaceChildren();
  vi.clearAllMocks();
  mocks.maxUploadBytes = MESSENGER_CAP;
  mocks.pickFiles.mockResolvedValue([]);
  mocks.attachmentSize.mockResolvedValue(null);
  setViewport(1024);
});

/** Drives the shared viewport store the way a window resize does. */
function setViewport(width: number) {
  window.innerWidth = width;
  window.dispatchEvent(new Event('resize'));
  flushSync();
}

describe('composer placeholder', () => {
  it('names the room on a desktop field', () => {
    setViewport(1280);
    const { target, component } = render();

    expect(target.querySelector<HTMLTextAreaElement>('textarea')!.placeholder).toBe('Message Room');
    unmount(component);
  });

  it('uses the short placeholder on a phone field so it cannot wrap and clip', () => {
    setViewport(390);
    const { target, component } = render();

    // The room hint is wider than a phone field's one line: it wrapped under the rounded rim and
    // the second line was cut off. Phones get "Message"; the field keeps its aria-label.
    expect(target.querySelector<HTMLTextAreaElement>('textarea')!.placeholder).toBe('Message');
    expect(target.querySelector<HTMLTextAreaElement>('textarea')!.getAttribute('aria-label')).toBe('Message');
    unmount(component);
  });
});

describe('composer upload cap', () => {
  it('refuses an oversized file at staging and never queues an upload', async () => {
    mocks.pickFiles.mockResolvedValue(['/cache/picks/big.mov']);
    mocks.attachmentSize.mockResolvedValue(MESSENGER_CAP + 1);

    const { target, component } = render();
    attachFile(target);
    await settle();

    // The strip stayed empty and the reason names the limit before anything is sent.
    expect(target.querySelector('[aria-label="Attachments ready to send"]')).toBeNull();
    expect(mocks.setMessage).toHaveBeenCalledTimes(1);
    const [message, warning] = mocks.setMessage.mock.calls[0];
    expect(warning).toBe(true);
    expect(String(message)).toContain('25.0 MB');
    expect(mocks.sendFile).not.toHaveBeenCalled();
    unmount(component);
  });

  it('stages a file exactly at the cap', async () => {
    mocks.pickFiles.mockResolvedValue(['/cache/picks/fit.mov']);
    mocks.attachmentSize.mockResolvedValue(MESSENGER_CAP);

    const { target, component } = render();
    await settle();
    attachFile(target);
    await settle();

    expect(target.querySelector('[aria-label="Attachments ready to send"]')).not.toBeNull();
    expect(mocks.setMessage).not.toHaveBeenCalled();
    unmount(component);
  });

  it('stages a file when the network reports no cap', async () => {
    mocks.maxUploadBytes = null;
    mocks.pickFiles.mockResolvedValue(['/cache/picks/any.bin']);
    mocks.attachmentSize.mockResolvedValue(4_000_000_000);

    const { target, component } = render();
    attachFile(target);
    await settle();

    expect(target.querySelector('[aria-label="Attachments ready to send"]')).not.toBeNull();
    expect(mocks.setMessage).not.toHaveBeenCalled();
    unmount(component);
  });
});
