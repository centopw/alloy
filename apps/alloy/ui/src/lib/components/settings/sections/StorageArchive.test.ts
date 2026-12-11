import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

const engine = vi.hoisted(() => ({ invoke: vi.fn() }));
const dialog = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock('$lib/ipc', () => ({
  client: { invoke: engine.invoke, subscribe: () => () => {} },
}));

// The folder chooser is a plain Tauri command, not an engine command.
vi.mock('@tauri-apps/api/core', () => ({
  invoke: dialog.invoke,
  convertFileSrc: (path: string) => path,
}));

import StorageArchive from './StorageArchive.svelte';

const FOLDER = '/Users/me/Drive/alloy-archive';
const FIVE_GIB = 5_368_709_120;

interface Command {
  action: string;
  params?: { key?: string; value_json?: string };
}

/** What the engine currently holds; every render starts from this. */
let stored: Record<string, unknown> = {};

function settingsResponse() {
  return { type: 'SettingsRetrieved', payload: { settings_json: JSON.stringify(stored) } };
}

function commands(): Command[] {
  return (engine.invoke.mock.calls as [Command][]).map(([command]) => command);
}

function writes(key?: string): Command[] {
  return commands().filter(
    (command) =>
      command.action === 'SetSetting' && (key === undefined || command.params?.key === key)
  );
}

function written(key: string): unknown[] {
  return writes(key).map((command) => JSON.parse(command.params?.value_json ?? 'null'));
}

function render(initial: Record<string, unknown>) {
  stored = initial;
  const target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(StorageArchive, { target });
  flushSync();
  return { target, component };
}

async function settle() {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
  flushSync();
}

function toggle(target: ParentNode): HTMLButtonElement {
  const found = target.querySelector<HTMLButtonElement>('button[role="switch"]');
  if (!found) throw new Error('the archive toggle is not rendered');
  return found;
}

function capField(target: ParentNode): HTMLInputElement {
  const found = target.querySelector<HTMLInputElement>('input');
  if (!found) throw new Error('the cache size field is not rendered');
  return found;
}

function chooseButton(target: ParentNode): HTMLButtonElement {
  const found = [...target.querySelectorAll('button')].find((button) =>
    button.textContent?.includes('Choose')
  );
  if (!found) throw new Error('the folder button is not rendered');
  return found;
}

function typeCap(target: ParentNode, value: string) {
  const input = capField(target);
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
  input.dispatchEvent(new Event('change', { bubbles: true }));
}

beforeEach(() => {
  stored = {};
  engine.invoke.mockReset();
  dialog.invoke.mockReset();
  engine.invoke.mockImplementation(async (command: Command) => {
    if (command.action === 'GetSettings') return settingsResponse();
    if (command.action === 'SetSetting') {
      return { type: 'SettingSet', payload: { key: command.params?.key } };
    }
    throw new Error(`unexpected command ${command.action}`);
  });
});

afterEach(() => {
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

describe('StorageArchive', () => {
  it('writes the whole archive object when the toggle changes', async () => {
    const { target, component } = render({
      archive: { enabled: false, folder: FOLDER },
      media_cache: { cap_bytes: FIVE_GIB },
    });
    await settle();

    toggle(target).click();
    await settle();

    expect(written('archive')).toEqual([{ enabled: true, folder: FOLDER }]);
    unmount(component);
  });

  it('writes the cache cap in bytes and refuses a value under 100 MiB', async () => {
    const { target, component } = render({});
    await settle();

    typeCap(target, '2048');
    await settle();

    expect(written('media_cache')).toEqual([{ cap_bytes: 2048 * 1_048_576 }]);

    typeCap(target, '50');
    await settle();

    expect(writes('media_cache')).toHaveLength(1);
    expect(target.textContent).toContain('at least 100 MiB');
    unmount(component);
  });

  it('writes the picked folder with the current enabled value, and nothing on cancel', async () => {
    const { target, component } = render({ archive: { enabled: false, folder: null } });
    await settle();

    dialog.invoke.mockResolvedValueOnce(FOLDER);
    chooseButton(target).click();
    await settle();

    expect(dialog.invoke).toHaveBeenCalledWith('pick_archive_folder');
    expect(written('archive')).toEqual([{ enabled: false, folder: FOLDER }]);
    expect(target.textContent).toContain(FOLDER);

    dialog.invoke.mockResolvedValueOnce(null);
    chooseButton(target).click();
    await settle();

    expect(writes('archive')).toHaveLength(1);
    unmount(component);
  });

  it('shows the engine message and puts the toggle back when the write is rejected', async () => {
    const { target, component } = render({
      archive: { enabled: false, folder: FOLDER },
    });
    await settle();

    engine.invoke.mockImplementation(async (command: Command) => {
      if (command.action === 'SetSetting') {
        throw { code: 'invalid_argument', message: 'The folder is not writable.' };
      }
      return settingsResponse();
    });

    toggle(target).click();
    await settle();

    expect(target.textContent).toContain('The folder is not writable.');
    expect(toggle(target).getAttribute('aria-checked')).toBe('false');
    unmount(component);
  });

  it('keeps the toggle disabled until a folder is chosen', async () => {
    const empty = render({ archive: { enabled: false, folder: null } });
    await settle();
    expect(toggle(empty.target).hasAttribute('disabled')).toBe(true);
    unmount(empty.component);

    const chosen = render({ archive: { enabled: false, folder: FOLDER } });
    await settle();
    expect(toggle(chosen.target).hasAttribute('disabled')).toBe(false);
    unmount(chosen.component);
  });
});
