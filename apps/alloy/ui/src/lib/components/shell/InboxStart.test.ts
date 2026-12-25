import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { Account, RoomSummary } from '$lib/generated';
import { contrastRatio } from '$lib/identity/userColor';

type CssRgb = [number, number, number];

/**
 * The declarations of the `:root` block in tokens.css that declares `marker`, keyed by custom
 * property. `:root` appears three times, so the marker picks the pastel-tint block.
 */
function themeModeBlock(tokens: string, selector: string, marker: string): Map<string, string> {
  let start = -1;
  for (let at = tokens.indexOf(`\n${selector} {`); at >= 0; at = tokens.indexOf(`\n${selector} {`, at + 1)) {
    const end = tokens.indexOf('\n}', at);
    if (tokens.slice(at, end).includes(marker)) {
      start = at;
      break;
    }
  }
  expect(start, `${selector} block declaring ${marker}`).toBeGreaterThanOrEqual(0);
  const body = tokens.slice(start, tokens.indexOf('\n}', start));
  const vars = new Map<string, string>();
  for (const line of body.split('\n')) {
    const m = /^\s*(--alloy-[a-z0-9-]+)\s*:\s*(.+?);\s*$/.exec(line);
    if (m) vars.set(m[1], m[2]);
  }
  return vars;
}

function hex(value: string): CssRgb {
  const h = value.trim().replace('#', '');
  const full = h.length === 3 ? [...h].map((c) => c + c).join('') : h;
  expect(full, `hex ${value}`).toMatch(/^[0-9a-f]{6}$/i);
  return [
    parseInt(full.slice(0, 2), 16),
    parseInt(full.slice(2, 4), 16),
    parseInt(full.slice(4, 6), 16)
  ];
}

function rgba(value: string): { rgb: CssRgb; alpha: number } {
  const m = /^rgba\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*([\d.]+)\s*\)$/.exec(value.trim());
  expect(m, `rgba ${value}`).not.toBeNull();
  return {
    rgb: [Number(m![1]), Number(m![2]), Number(m![3])],
    alpha: Number(m![4])
  };
}

const mocks = vi.hoisted(() => ({
  rooms: [] as RoomSummary[],
  accounts: [] as Account[],
  draftOf: vi.fn((room: RoomSummary) => room.draft ?? null),
  unreadOf: vi.fn(
    (room: RoomSummary) => room.unread_notifications.notification_count ?? 0
  ),
  resolveAvatar: vi.fn(async (source: { media_id: string } | null | undefined) =>
    source ? `asset://avatar-${source.media_id}` : null
  ),
  onjump: vi.fn(),
  onpick: vi.fn(),
  onmanage: vi.fn(),
}));

vi.mock('$lib/stores/rooms.svelte', () => ({
  roomsStore: {
    get rooms() {
      return mocks.rooms;
    },
    get accounts() {
      return mocks.accounts;
    },
    draftOf: mocks.draftOf,
    unreadOf: mocks.unreadOf,
    isUnread: (room: RoomSummary) =>
      mocks.unreadOf(room) > 0 || room.marked_unread === true,
  },
  roomTitle: (room: RoomSummary) => room.name ?? room.id,
  networkName: (network: string) =>
    network === 'telegram' ? 'Telegram' : network === 'messenger' ? 'Messenger' : network,
}));

vi.mock('$lib/stores/avatars.svelte', () => ({
  resolveAvatar: mocks.resolveAvatar,
}));

import InboxStart from './InboxStart.svelte';

function room(overrides: Partial<RoomSummary> = {}): RoomSummary {
  return {
    id: 'chat-a',
    account_id: 'account-1',
    network: 'telegram',
    name: 'Chat',
    avatar: null,
    kind: 'direct',
    is_direct: true,
    unread_notifications: { highlight_count: 0, notification_count: 0 },
    stickers_as_photos: false,
    latest_event: null,
    pinned: false,
    pin_order: null,
    archived: false,
    muted_until: null,
    tags: [],
    draft: null,
    ...overrides,
  };
}

function unread(id: string, count: number, overrides: Partial<RoomSummary> = {}): RoomSummary {
  return room({
    id,
    name: id,
    unread_notifications: { highlight_count: 0, notification_count: count },
    ...overrides,
  });
}

function account(overrides: Partial<Account> = {}): Account {
  return {
    id: 'account-1',
    network: 'telegram',
    remote_user_id: 'maravogel',
    display_name: 'Mara Vogel',
    avatar: null,
    state: 'active',
    capabilities: {
      edit: true,
      edit_window_secs: null,
      delete_for_everyone: true,
      reactions: true,
      max_reactions_per_user: 1,
      replies: true,
      threads: true,
      typing: true,
      read_receipts: true,
      delivered_receipts: true,
      voice: true,
      polls: true,
      location: true,
      max_upload_bytes: null,
      formatted_text: true,
      history: { pin_backup: false, enrolled: false },
    },
    ...overrides,
  };
}

function activity(at: number) {
  return { sender: 'me', timestamp_millis: at, body: 'last message' };
}

let target: HTMLElement | null = null;
let teardown: (() => void) | null = null;

function render(props: Record<string, unknown> = {}) {
  target = document.createElement('div');
  document.body.appendChild(target);
  const component = mount(InboxStart, {
    target,
    props: { onjump: mocks.onjump, onpick: mocks.onpick, ...props },
  });
  teardown = () => unmount(component);
  flushSync();
  return target;
}

function pickIds(root: HTMLElement): string[] {
  return [...root.querySelectorAll<HTMLElement>('.pick')].map((el) => el.dataset.roomId ?? '');
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.rooms.length = 0;
  mocks.accounts.length = 0;
  teardown?.();
  teardown = null;
  target?.remove();
  target = null;
});

describe('InboxStart', () => {
  it('opens a chat from its row and the command palette from the search control', () => {
    mocks.rooms.push(unread('alpha', 2), unread('beta', 1));

    const root = render();
    const jump = root.querySelector<HTMLButtonElement>('button.jump');
    expect(jump).not.toBeNull();

    jump!.click();
    flushSync();
    expect(mocks.onjump).toHaveBeenCalledTimes(1);
    expect(mocks.onpick).not.toHaveBeenCalled();

    root.querySelector<HTMLButtonElement>('[data-room-id="beta"]')!.click();
    flushSync();
    expect(mocks.onpick).toHaveBeenCalledWith('beta');
  });

  it('counts every non-archived chat, whatever the list filter shows', () => {
    mocks.rooms.push(
      unread('one', 1),
      unread('two', 1),
      unread('three', 1),
      unread('four', 1),
      unread('five', 1),
      unread('old', 1, { archived: true })
    );

    const root = render();

    expect(root.querySelector('.card--hero .display')?.textContent?.trim()).toBe(
      '5 chats waiting for you'
    );
    // Only four rows are a nudge; the count still tells the whole story.
    expect(pickIds(root)).toHaveLength(4);
    expect(root.textContent).not.toContain('old');
  });

  it('says one chat waiting in the singular and opens the newest from the primary button', () => {
    mocks.rooms.push(unread('newest', 3, { latest_event: activity(4000) }));

    const root = render();

    expect(root.querySelector('.card--hero .display')?.textContent?.trim()).toBe(
      '1 chat waiting for you'
    );
    const primary = root.querySelector<HTMLButtonElement>('.hero-open');
    expect(primary?.textContent?.trim()).toBe('Open newest');
    primary!.click();
    flushSync();
    expect(mocks.onpick).toHaveBeenCalledWith('newest');
  });

  it('folds a forum’s unread topics into one waiting chat, like the unread total', () => {
    const forum = room({
      id: 'forum',
      name: 'Rust Forum',
      kind: 'group',
      is_direct: false,
      unread_notifications: { highlight_count: 0, notification_count: 0 },
    });
    mocks.rooms.push(
      forum,
      unread('topic-a', 2, { parent_id: 'forum', name: 'async' }),
      unread('topic-b', 1, { parent_id: 'forum', name: 'macros' })
    );

    const root = render();

    expect(root.querySelector('.card--hero .display')?.textContent?.trim()).toBe(
      '1 chat waiting for you'
    );
    expect(root.textContent).toContain('Rust Forum');
    expect(root.textContent).not.toContain('async');
  });

  it('counts a muted chat the way the unread total does, and lists it', () => {
    mocks.rooms.push(unread('quiet', 2, { muted_until: 9_999_999_999 }));

    const root = render();

    expect(root.querySelector('.card--hero .display')?.textContent?.trim()).toBe(
      '1 chat waiting for you'
    );
    expect(pickIds(root)).toEqual(['quiet']);
  });

  it('treats a hand-marked unread chat as waiting even at zero messages', () => {
    mocks.rooms.push(room({ id: 'flagged', marked_unread: true }));

    const root = render();

    expect(root.querySelector('.card--hero .display')?.textContent?.trim()).toBe(
      '1 chat waiting for you'
    );
    expect(pickIds(root)).toEqual(['flagged']);
  });

  it('says it plainly when nothing is unread and offers the recent chats instead', () => {
    mocks.rooms.push(
      room({ id: 'oldest', latest_event: activity(1000) }),
      room({ id: 'newest', latest_event: activity(4000) }),
      room({ id: 'middle', latest_event: activity(3000) }),
      room({ id: 'quiet' }),
      room({ id: 'second', latest_event: activity(2000) })
    );

    const root = render();

    expect(root.querySelector('.card--hero .display')?.textContent?.trim()).toBe(
      'You are all caught up'
    );
    expect(root.querySelector('.hero-open')).toBeNull();
    expect(root.textContent).toContain('Recent chats');
    expect(pickIds(root)).toEqual(['newest', 'middle', 'second', 'oldest']);
  });

  it('ranks a chat by its network clock when this device holds no history', () => {
    mocks.rooms.push(
      room({ id: 'quiet-local', latest_event: activity(2000) }),
      room({ id: 'fresh-network', last_activity_millis: 5000 }),
      room({ id: 'stale', latest_event: activity(3000) })
    );

    const root = render();

    expect(pickIds(root)).toEqual(['fresh-network', 'stale', 'quiet-local']);
  });

  it('shows unfinished drafts, hides an archived one, and opens the chat from the draft', () => {
    mocks.rooms.push(
      room({ id: 'live', name: 'Jonas', draft: '  half a thought  ' }),
      room({ id: 'archived', draft: 'old draft', archived: true })
    );

    const root = render();

    const card = root.querySelector('.card--drafts');
    expect(card).not.toBeNull();
    expect(card!.textContent).toContain('Unfinished drafts');
    expect(card!.textContent).toContain('half a thought');
    expect(card!.textContent).not.toContain('old draft');

    root.querySelector<HTMLButtonElement>('.card--drafts [data-room-id="live"]')!.click();
    flushSync();
    expect(mocks.onpick).toHaveBeenCalledWith('live');
  });

  it('hides the drafts card when no chat holds sendable text', () => {
    mocks.rooms.push(unread('one', 1), room({ id: 'cleared', draft: '   ' }));

    const root = render();

    expect(root.querySelector('.card--drafts')).toBeNull();
  });

  it('shows each account’s real connection state', () => {
    mocks.accounts.push(
      account({ id: 'tg', network: 'telegram', state: 'active' }),
      account({
        id: 'fb',
        network: 'messenger',
        display_name: 'Mara V.',
        state: 'needs_relogin',
      })
    );

    const root = render();

    const rows = [...root.querySelectorAll('.account-row')];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain('Telegram · Mara Vogel');
    expect(rows[0].textContent).toContain('Connected');
    expect(rows[1].textContent).toContain('Messenger · Mara V.');
    expect(rows[1].textContent).toContain('Not connected');
  });

  it('renders Manage only when the shell passes onmanage', () => {
    mocks.accounts.push(account());

    const withHandler = render({ onmanage: mocks.onmanage });
    const manage = withHandler.querySelector<HTMLButtonElement>('.manage');
    expect(manage?.textContent?.trim()).toBe('Manage');
    manage!.click();
    flushSync();
    expect(mocks.onmanage).toHaveBeenCalledTimes(1);

    teardown?.();
    teardown = null;
    target?.remove();

    const withoutHandler = render();
    expect(withoutHandler.querySelector('.manage')).toBeNull();
  });

  it('names each chat’s network with its glyph, and keeps unknown networks named', () => {
    mocks.rooms.push(
      unread('tg', 1, { network: 'telegram', name: 'Telegram chat' }),
      unread('fb', 1, { network: 'messenger', name: 'Messenger chat' }),
      unread('other', 1, { network: 'fake' as RoomSummary['network'], name: 'Other chat' })
    );

    const root = render();

    expect(root.querySelector('[data-room-id="tg"] .pick-network')?.textContent?.trim()).toBe(
      'Telegram'
    );
    // The source tokens are selected by this attribute, the same way the sidebar's list dot is.
    expect(
      root.querySelector('[data-room-id="tg"] .pick-source')?.getAttribute('data-network')
    ).toBe('telegram');
    expect(root.querySelector('[data-room-id="tg"] .pick-source svg')).not.toBeNull();
    expect(root.querySelector('[data-room-id="fb"] .pick-source svg')).not.toBeNull();
    // No glyph exists for this network, but its identity never disappears.
    expect(root.querySelector('[data-room-id="other"] .pick-network')?.textContent?.trim()).toBe(
      'fake'
    );
    expect(root.querySelector('[data-room-id="other"] .pick-source svg')).toBeNull();
  });

  it('renders the picture a chat’s avatar media id resolves to, and initials when it fails', async () => {
    mocks.rooms.push(
      unread('chat', 1, { avatar: { media_id: 'pic-1' } }),
      unread('broken', 1, { avatar: { media_id: 'bad' } })
    );
    mocks.resolveAvatar.mockImplementation(async (source) =>
      source?.media_id === 'bad' ? null : `asset://avatar-${source?.media_id}`
    );

    const root = render();
    await Promise.resolve();
    flushSync();

    expect(mocks.resolveAvatar).toHaveBeenCalledWith({ media_id: 'pic-1' }, 36);
    expect(
      root.querySelector<HTMLImageElement>('[data-room-id="chat"] img')?.getAttribute('src')
    ).toBe('asset://avatar-pic-1');
    expect(root.querySelector('[data-room-id="broken"] img')).toBeNull();
  });

  it('renders a 300-character name and RTL text without breaking the row', () => {
    const longName = 'nhóm gia đình và những người bạn thân thiết '.repeat(7).slice(0, 300);
    mocks.rooms.push(
      unread('long', 1, { name: longName, latest_event: activity(1000) }),
      unread('rtl', 1, { name: 'שלום עולם', is_direct: true, latest_event: activity(2000) }),
      unread('large', 1, {
        name: 'Big group',
        kind: 'group',
        is_direct: false,
        latest_event: activity(3000),
      })
    );

    const root = render();

    expect(pickIds(root)).toEqual(['large', 'rtl', 'long']);
    expect(root.querySelector('[data-room-id="long"] .pick-name')?.textContent).toBe(longName);
    expect(root.querySelector('[data-room-id="rtl"] .pick-name')?.textContent).toBe('שלום עולם');
  });

  it('draws every waiting chat as a circle, groups included, like the chat header', () => {
    mocks.rooms.push(
      unread('group', 2, { kind: 'group', is_direct: false }),
      unread('direct', 1)
    );

    const root = render();

    const shapes = [...root.querySelectorAll<HTMLElement>('.unread-list .alloy-avatar')].map(
      (avatar) => avatar.dataset.shape
    );
    expect(shapes).toHaveLength(2);
    expect(shapes.every((shape) => shape === 'circle')).toBe(true);
  });

  it('draws a recent chat as a circle too, groups included, once nothing is unread', () => {
    mocks.rooms.push(
      room({ id: 'group', kind: 'group', is_direct: false, latest_event: activity(2000) }),
      room({ id: 'direct', latest_event: activity(1000) })
    );

    const root = render();

    const shapes = [...root.querySelectorAll<HTMLElement>('.recent-list .alloy-avatar')].map(
      (avatar) => avatar.dataset.shape
    );
    expect(shapes).toHaveLength(2);
    expect(shapes.every((shape) => shape === 'circle')).toBe(true);
  });

  it('keeps draft and Manage hover text at 4.5:1 or better in all twelve themes', () => {
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/InboxStart.svelte'),
      'utf8'
    );
    const tokens = readFileSync(resolve(process.cwd(), 'src/lib/tokens.css'), 'utf8');
    const themes = JSON.parse(
      readFileSync(resolve(process.cwd(), 'src/lib/theme/generated/themes.json'), 'utf8')
    ) as Array<{ id: string; mode: string }>;

    const light = themeModeBlock(
      tokens,
      ':root[data-theme-mode="light"]',
      '--alloy-tint-mint-control'
    );
    const dark = themeModeBlock(tokens, ':root', '--alloy-tint-mint-control');

    function hoverMix(selector: string): number {
      const rule = new RegExp(
        `\\${selector} \\{[^}]*background: color-mix\\(in srgb, currentColor ([\\d.]+)%, var\\(--alloy-tint-[a-z]+-control\\)\\);`
      ).exec(source);
      expect(rule, `${selector} neutral currentColor hover`).not.toBeNull();
      return Number(rule![1]) / 100;
    }

    function tint(vars: Map<string, string>, name: string) {
      const control = rgba(vars.get(`--alloy-tint-${name}-control`)!);
      return {
        tint: hex(vars.get(`--alloy-tint-${name}`)!),
        text: hex(vars.get(`--alloy-tint-${name}-text`)!),
        secondary: hex(vars.get(`--alloy-tint-${name}-text-secondary`)!),
        control
      };
    }
    /** `color-mix(in srgb, currentColor N%, control)` painted over the pastel card tint. */
    function hoverBackground(t: ReturnType<typeof tint>, currentColor: number[], n: number): number[] {
      const alpha = n + (1 - n) * t.control.alpha;
      return [0, 1, 2].map(
        (i) =>
          n * currentColor[i] +
          (1 - n) * t.control.alpha * t.control.rgb[i] +
          (1 - alpha) * t.tint[i]
      );
    }
    const rgb = (c: number[]) => ({ r: c[0], g: c[1], b: c[2] });

    const failures: string[] = [];
    for (const theme of themes) {
      const vars = theme.mode === 'light' ? light : dark;
      for (const [name, selector] of [
        ['coral', '.draft:hover'],
        ['sky', '.manage:hover']
      ] as const) {
        const t = tint(vars, name);
        const n = hoverMix(selector);
        for (const [label, fg] of [
          ['text', t.text],
          ['secondary', t.secondary]
        ] as const) {
          const ratio = contrastRatio(rgb(fg), rgb(hoverBackground(t, fg, n)));
          if (ratio < 4.5) failures.push(`${theme.id} ${selector} ${label}: ${ratio.toFixed(2)}`);
        }
      }
    }
    expect(failures, failures.join('\n')).toEqual([]);
  });

  it('keeps recent chats on the mint secondary text instead of a neutral grey override', () => {
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/InboxStart.svelte'),
      'utf8'
    );
    expect(source).not.toMatch(/\.recent-list \.pick-network\s*\{[^}]*--alloy-color-text-muted/);
    expect(source).toMatch(
      /\.pick-network\s*\{[^}]*color: var\(--alloy-tint-mint-text-secondary\)/
    );
  });
  it('keeps the lower cards level and lays four waiting chats out two or four across', () => {
    const source = readFileSync(
      resolve(process.cwd(), 'src/lib/components/shell/InboxStart.svelte'),
      'utf8'
    );

    // Side-by-side cards share one height instead of stopping at their own content.
    expect(source).toMatch(/\.lower \{[^}]*align-items: stretch;/);
    // One, two or four columns by the card's own width, never the three-plus-one orphan.
    expect(source).toMatch(/\.card--hero \{[^}]*container-type: inline-size;/);
    expect(source).toMatch(
      /\.unread-list,\s*\.recent-list \{\s*[^}]*grid-template-columns: minmax\(0, 1fr\)/
    );
    expect(source).toMatch(
      /@container \(min-width: 520px\) \{\s*\.unread-list,\s*\.recent-list \{\s*grid-template-columns: repeat\(2, minmax\(0, 1fr\)\)/
    );
    expect(source).toMatch(
      /@container \(min-width: 880px\) \{\s*\.unread-list,\s*\.recent-list \{\s*grid-template-columns: repeat\(4, minmax\(0, 1fr\)\)/
    );
  });

  it('keeps the wordmark and the search control when there is nothing to show', () => {
    const root = render();

    expect(root.querySelector('h1')?.textContent?.trim()).toBe('Alloy');
    expect(root.querySelector('button.jump')).not.toBeNull();
    expect(root.querySelector('.card--drafts')).toBeNull();
    expect(root.querySelector('.card--accounts')).toBeNull();
  });
});
