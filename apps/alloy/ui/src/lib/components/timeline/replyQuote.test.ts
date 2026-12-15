import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { TimelineItemDto } from '$lib/generated';

/**
 * The reply block: Telegram draws the quoted message as the bubble's own first band — the quoted
 * sender's name, then one line of their text — and the block is the control that jumps to the
 * original. The anatomy (a first band rather than a second surface) is asserted on the mounted row
 * in `MessageRow.mentions.test.ts`; here the behaviour and the accessible name are pinned.
 */

const mocks = vi.hoisted(() => ({ jumpTo: vi.fn() }));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: { roomId: 'room-1', hasEvent: () => true, jumpTo: mocks.jumpTo },
}));
vi.mock('$lib/stores/members.svelte', () => ({
  membersStore: { displayNameOf: () => null, membersOf: () => [] },
}));
vi.mock('$lib/platform/names', () => ({ displayNameFor: () => 'Priya Nair' }));

import ReplyQuote from './ReplyQuote.svelte';
import { t } from '$lib/i18n';

function quoted(overrides: Partial<TimelineItemDto> = {}): TimelineItemDto {
  return {
    internal_id: 'item-0',
    event_id: '$ev-0',
    sender: 'priya',
    sender_display_name: 'Priya Nair',
    sender_avatar: null,
    timestamp_millis: 1_700_000_000_000,
    content: {
      kind: 'TextMessage',
      data: { body: 'The rooms are tagged and the invite is out', formatted_body: null },
    },
    send_state: { status: 'Sent', data: { event_id: '$ev-0' } },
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

function render(props: {
  replyTo: TimelineItemDto | null | undefined;
  inOwnBubble?: boolean;
  roomId?: string | null;
}): HTMLElement {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const instance = mount(ReplyQuote, { target, props });
  teardown.push(() => unmount(instance));
  flushSync();
  return target;
}

afterEach(() => {
  for (const destroy of teardown.splice(0)) destroy();
  document.body.replaceChildren();
  vi.clearAllMocks();
});

describe('reply quote inside the bubble', () => {
  it('names the quoted sender, then jumps to the original when activated', () => {
    const target = render({ replyTo: quoted() });

    const text = target.querySelector('.reply-quote');
    expect(text?.textContent).toContain('Priya Nair');
    expect(text?.textContent).toContain('The rooms are tagged');
    // The accessible name says what activating it does and whose message it lands on, so several
    // quotes in a thread are not several identically named buttons.
    expect(text?.textContent).toContain(t('reply-quote-jump-to-message', { name: 'Priya Nair' }));

    target.querySelector<HTMLElement>('button.reply-quote')!.click();
    expect(mocks.jumpTo).toHaveBeenCalledWith('$ev-0');
  });

  it('keeps the quote readable when the original is gone', () => {
    const target = render({ replyTo: quoted({ content: { kind: 'Deleted' } }) });
    const excerpt = target.querySelector('.excerpt');
    expect(excerpt?.textContent?.trim()).toBe(t('reply-quote-unavailable'));
    expect(excerpt?.className).toContain('unavailable');
  });
});
