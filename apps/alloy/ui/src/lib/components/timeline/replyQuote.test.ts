import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import type { TimelineItemDto } from '$lib/generated';

/**
 * The reply block: Telegram draws the quoted message as the bubble's own first band — the quoted
 * sender's name, then one line of their text — and the block is the control that jumps to the
 * original. The anatomy (a first band rather than a second surface) is asserted on the mounted row
 * in `MessageRow.mentions.test.ts`; here the behaviour and the accessible name are pinned.
 */

const mocks = vi.hoisted(() => ({ jumpTo: vi.fn(), hasEvent: vi.fn((_id: string) => true) }));

vi.mock('$lib/stores/timeline.svelte', () => ({
  timelineStore: {
    roomId: 'room-1',
    hasEvent: (id: string) => mocks.hasEvent(id),
    jumpTo: mocks.jumpTo,
  },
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
  mocks.hasEvent.mockReturnValue(true);
  vi.clearAllMocks();
});

describe('reply quote inside the bubble', () => {
  it('names the quoted sender, uses the shared quote contract, and jumps to the original when activated', () => {
    const target = render({ replyTo: quoted() });

    const button = target.querySelector<HTMLButtonElement>('button.reply-quote');
    expect(button).not.toBeNull();
    expect(button!.type).toBe('button');
    expect(button!.classList.contains('alloy-quote')).toBe(true);
    expect(button!.classList.contains('alloy-quote--own')).toBe(false);
    expect(button!.style.getPropertyValue('--alloy-quote-color')).toBeTruthy();

    const sender = button!.querySelector<HTMLElement>('.alloy-quote-sender.sender');
    const excerpt = button!.querySelector<HTMLElement>('.alloy-quote-excerpt.excerpt');
    expect(sender?.textContent).toBe('Priya Nair');
    // Sender colour flows from `--alloy-quote-color` rather than an inline `color` override.
    expect(sender?.style.color).toBe('');
    expect(excerpt?.textContent).toContain('The rooms are tagged');
    // The accessible name says what activating it does and whose message it lands on, so several
    // quotes in a thread are not several identically named buttons.
    expect(button!.textContent).toContain(t('reply-quote-jump-to-message', { name: 'Priya Nair' }));

    button!.click();
    expect(mocks.jumpTo).toHaveBeenCalledWith('$ev-0');
  });

  it('applies the own-bubble quote modifier without an inline sender colour override', () => {
    const target = render({ replyTo: quoted(), inOwnBubble: true });

    const quote = target.querySelector<HTMLElement>('.reply-quote');
    const sender = quote?.querySelector<HTMLElement>('.sender');
    expect(quote?.classList.contains('alloy-quote')).toBe(true);
    expect(quote?.classList.contains('alloy-quote--own')).toBe(true);
    expect(sender?.style.color).toBe('');
  });

  it('renders a non-interactive container when the original event is not loaded in the timeline', () => {
    mocks.hasEvent.mockReturnValue(false);
    const target = render({ replyTo: quoted() });

    expect(target.querySelector('button.reply-quote')).toBeNull();
    const container = target.querySelector<HTMLElement>('div.reply-quote.alloy-quote');
    expect(container).not.toBeNull();
    expect(container?.textContent).toContain('Priya Nair');
  });

  it('colours mentions inside quoted text without nesting a button inside the quote control', () => {
    const target = render({
      replyTo: quoted({
        content: {
          kind: 'TextMessage',
          data: { body: 'Ping @alex about the release', formatted_body: null, html_sanitized: false },
        },
      }),
    });

    const quote = target.querySelector('.reply-quote');
    expect(quote?.querySelector('span.alloy-pill')?.textContent).toBe('@alex');
    expect(quote?.querySelector('button.alloy-pill')).toBeNull();
  });

  it('keeps the quote readable when the original is gone', () => {
    const target = render({ replyTo: quoted({ content: { kind: 'Deleted' } }) });
    const excerpt = target.querySelector('.excerpt');
    expect(excerpt?.textContent?.trim()).toBe(t('reply-quote-unavailable'));
    expect(excerpt?.className).toContain('unavailable');
  });
});
