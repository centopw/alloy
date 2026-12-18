import DOMPurify from 'dompurify';
import type { RoomMemberDto } from '../generated/index.js';
import { mentionSegments, telegramMentionUserId } from '../stores/mentions.js';

const ALLOWED_TAGS = [
  'a','b','strong','i','em','u','s','del','code','pre','blockquote','p','br','ul','ol','li',
  'h1','h2','h3','h4','h5','h6','hr','span','sub','sup','table','thead','tbody','tr','th','td','details','summary',
];

/** Matrix spoilers: `<span data-mx-spoiler>` stays hidden until revealed. */
export const SPOILER_SELECTOR = 'span[data-mx-spoiler]';

/** The class a mention carries, in a body and in a quote alike. */
export const PILL_CLASS = 'alloy-pill';

/** Data attribute carrying the resolved member `user_id` on a clickable formatted-body mention. */
export const MENTION_USER_ATTR = 'data-mention-user';

/** Selector for clickable mention pills inside sanitized message HTML. */
export const MENTION_SELECTOR = `[${MENTION_USER_ATTR}]`;

/** Elements whose text must not be scanned for `@mention` tokens. */
const SKIP_MENTION_TAGS = new Set(['CODE', 'PRE', 'A', 'BUTTON']);
const PLAIN_URL = /https?:\/\/[^\s<>"']+/gi;

/**
 * A Matrix mention as the servers send it: the identifier sits in the `matrix.to` fragment, either
 * plain (`#/@user:server`) or percent-encoded (`#/%40user%3Aserver`).
 */
const MATRIX_TO = /^https?:\/\/matrix\.to\/#\/[!#@%]/i;

const tgMentionTargets = new WeakMap<Element, string>();

// `ALLOW_DATA_ATTR: false` drops every data-* attribute; the spoiler marker is the one exception.
// Telegram inline-name mentions (`tg://user?id=N`) are captured here before DOMPurify rejects the
// non-http(s) scheme, so their href is always dropped and no other `tg://` URL is ever allowed.
DOMPurify.addHook('uponSanitizeAttribute', (node, data) => {
  if (data.attrName === 'data-mx-spoiler' && node.nodeName === 'SPAN') {
    data.forceKeepAttr = true;
    return;
  }
  if (data.attrName === 'href' && node.nodeName === 'A') {
    const userId = telegramMentionUserId(data.attrValue);
    if (userId) {
      tgMentionTargets.set(node as Element, userId);
      data.keepAttr = false;
    }
  }
});

// Runs after DOMPurify has stripped untrusted data-* attributes, so author-supplied
// `data-mention-user` can never survive and only links captured above receive it.
// Marking mentions in the sanitizer means the body and a quoted message agree.
DOMPurify.addHook('afterSanitizeAttributes', (node) => {
  if (node.nodeName !== 'A') return;
  const anchor = node as Element;
  const tgUserId = tgMentionTargets.get(anchor);
  if (tgUserId) {
    tgMentionTargets.delete(anchor);
    anchor.setAttribute(MENTION_USER_ATTR, tgUserId);
    return;
  }
  const href = anchor.getAttribute('href');
  if (href && MATRIX_TO.test(href)) anchor.classList.add(PILL_CLASS);
});

const BASE_OPTIONS = {
  ALLOWED_TAGS,
  ALLOWED_ATTR: ['href', 'title', 'class', 'start', 'data-mx-spoiler'],
  ALLOWED_URI_REGEXP: /^(?:https?:|mailto:)/i,
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
  FORBID_ATTR: ['style', 'onerror', 'onclick'],
};

/**
 * Walks text nodes inside `root` (skipping `code`, `pre`, links and existing pills) and wraps
 * `@tokens` using `mentionSegments` and DOM APIs only — never building HTML strings from text.
 */
function wrapMentions(
  root: Element,
  members: readonly RoomMemberDto[],
  interactive: boolean,
): void {
  const textNodes: Text[] = [];
  const collect = (node: Node) => {
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === Node.TEXT_NODE) {
        if (child.nodeValue?.includes('@')) textNodes.push(child as Text);
      } else if (child.nodeType === Node.ELEMENT_NODE) {
        const el = child as Element;
        if (SKIP_MENTION_TAGS.has(el.nodeName) || el.classList.contains(PILL_CLASS)) continue;
        collect(el);
      }
    }
  };
  collect(root);

  for (const textNode of textNodes) {
    const value = textNode.nodeValue ?? '';
    const segments = mentionSegments(value, members);
    if (!segments.some((segment) => segment.kind === 'mention')) continue;
    const fragment = document.createDocumentFragment();
    for (const segment of segments) {
      if (segment.kind === 'text') {
        fragment.appendChild(document.createTextNode(segment.text));
      } else if (interactive && segment.userId) {
        const button = document.createElement('button');
        button.setAttribute('type', 'button');
        button.setAttribute('class', PILL_CLASS);
        button.setAttribute(MENTION_USER_ATTR, segment.userId);
        button.textContent = segment.text;
        fragment.appendChild(button);
      } else {
        const span = document.createElement('span');
        span.setAttribute('class', PILL_CLASS);
        span.textContent = segment.text;
        fragment.appendChild(span);
      }
    }
    textNode.replaceWith(fragment);
  }
}

/** Turn plain network text URLs into safe external links without touching code or existing links. */
function linkifyPlainUrls(root: Element): void {
  const nodes: Text[] = [];
  const walk = (node: Node) => {
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === Node.TEXT_NODE) nodes.push(child as Text);
      else if (child.nodeType === Node.ELEMENT_NODE && !SKIP_MENTION_TAGS.has((child as Element).nodeName)) walk(child);
    }
  };
  walk(root);
  for (const text of nodes) {
    const value = text.nodeValue ?? '';
    PLAIN_URL.lastIndex = 0;
    if (!PLAIN_URL.test(value)) continue;
    PLAIN_URL.lastIndex = 0;
    const fragment = document.createDocumentFragment();
    let end = 0;
    for (const match of value.matchAll(PLAIN_URL)) {
      const start = match.index ?? 0;
      const raw = match[0];
      const url = raw.replace(/[),.;:!?]+$/g, '');
      if (start > end) fragment.appendChild(document.createTextNode(value.slice(end, start)));
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.textContent = url;
      fragment.appendChild(anchor);
      if (url.length < raw.length) fragment.appendChild(document.createTextNode(raw.slice(url.length)));
      end = start + raw.length;
    }
    if (end < value.length) fragment.appendChild(document.createTextNode(value.slice(end)));
    text.replaceWith(fragment);
  }
}

/**
 * Sanitize server-provided `formatted_body`. Links are forced to open externally.
 *
 * Telegram `tg://user?id=N` links become clickable mention pills (dropping `href`), and `@tokens`
 * in text nodes outside `code`, `pre` and existing links are wrapped via `mentionSegments`.
 *
 * Matrix spoilers (`span[data-mx-spoiler]`) are post-processed after DOMPurify runs with
 * `ALLOW_ARIA_ATTR: false`, so untrusted HTML cannot inject ARIA attributes while spoilers still
 * expose button semantics, an accessible name, and keyboard focusability. Nested interactive
 * controls stay out of the tab order until the spoiler is revealed.
 */
export function sanitizeHtml(html: string, members: readonly RoomMemberDto[] = []): string {
  const clean = DOMPurify.sanitize(html, BASE_OPTIONS);
  if (
    !clean.includes('data-mx-spoiler') &&
    !clean.includes(MENTION_USER_ATTR) &&
    !clean.includes('@') &&
    !PLAIN_URL.test(clean)
  ) {
    PLAIN_URL.lastIndex = 0;
    return clean;
  }
  PLAIN_URL.lastIndex = 0;
  const host = document.createElement('div');
  host.innerHTML = clean;

  for (const anchor of Array.from(host.querySelectorAll(`a[${MENTION_USER_ATTR}]`))) {
    const userId = anchor.getAttribute(MENTION_USER_ATTR);
    if (!userId) continue;
    const button = document.createElement('button');
    button.setAttribute('type', 'button');
    button.setAttribute('class', PILL_CLASS);
    button.setAttribute(MENTION_USER_ATTR, userId);
    while (anchor.firstChild) button.appendChild(anchor.firstChild);
    anchor.replaceWith(button);
  }

  wrapMentions(host, members, true);
  linkifyPlainUrls(host);

  for (const spoiler of Array.from(host.querySelectorAll(SPOILER_SELECTOR))) {
    spoiler.setAttribute('tabindex', '0');
    spoiler.setAttribute('role', 'button');
    spoiler.setAttribute('aria-expanded', 'false');
    const reason = spoiler.getAttribute('data-mx-spoiler')?.trim();
    spoiler.setAttribute('aria-label', reason ? `Reveal spoiler: ${reason}` : 'Reveal spoiler');
    for (const control of Array.from(
      spoiler.querySelectorAll(`a[href], button[${MENTION_USER_ATTR}]`),
    )) {
      control.setAttribute('tabindex', '-1');
    }
  }
  return host.innerHTML;
}

/**
 * Reveals a hidden Matrix spoiler in place while keeping `tabindex="0"` so keyboard focus does not
 * drop to `document.body`. Returns true if the spoiler transitioned from hidden to revealed.
 */
export function revealSpoiler(spoiler: HTMLElement): boolean {
  if (spoiler.hasAttribute('data-revealed')) return false;
  spoiler.setAttribute('data-revealed', '');
  spoiler.setAttribute('aria-expanded', 'true');
  spoiler.removeAttribute('aria-label');
  for (const control of Array.from(
    spoiler.querySelectorAll<HTMLElement>(
      `a[tabindex="-1"], button[${MENTION_USER_ATTR}][tabindex="-1"]`,
    ),
  )) {
    if (!control.closest(`${SPOILER_SELECTOR}:not([data-revealed])`)) {
      control.removeAttribute('tabindex');
    }
  }
  return true;
}

/**
 * Inline tags only. An excerpt is clamped to two or three lines inside one text box, so a paragraph,
 * list or table from the original message would break both the markup and the clamp.
 */
const QUOTE_TAGS = [
  'a','b','strong','i','em','u','s','del','code','span','br','sub','sup',
];

/**
 * Sanitized HTML for a quoted message.
 *
 * A quote sits inside a button, and a link inside a button is an interactive control inside an
 * interactive control — unreachable by a keyboard and illegal HTML. So anchors keep their text and
 * their look but lose their target; a mention still reads as a pill. Block tags are dropped for the
 * same reason: the excerpt has to stay a run of inline text.
 */
export function sanitizeQuoteHtml(html: string, members: readonly RoomMemberDto[] = []): string {
  // Sanitize to a string first, then re-read it as DOM: what is walked here is already inert.
  const clean = DOMPurify.sanitize(html, { ...BASE_OPTIONS, ALLOWED_TAGS: QUOTE_TAGS });
  const host = document.createElement('div');
  host.innerHTML = clean;
  for (const anchor of Array.from(host.querySelectorAll('a'))) {
    const span = document.createElement('span');
    const isTgMention = anchor.hasAttribute(MENTION_USER_ATTR);
    for (const attr of Array.from(anchor.attributes)) {
      if (attr.name !== 'href' && attr.name !== MENTION_USER_ATTR) {
        span.setAttribute(attr.name, attr.value);
      }
    }
    if (isTgMention) span.classList.add(PILL_CLASS);
    while (anchor.firstChild) span.appendChild(anchor.firstChild);
    anchor.replaceWith(span);
  }
  wrapMentions(host, members, false);
  return host.innerHTML;
}
