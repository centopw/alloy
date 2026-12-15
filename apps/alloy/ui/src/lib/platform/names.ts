/** Shown when a Matrix ID has no usable localpart (for example `@:example.org`). */
const UNKNOWN_NAME = 'Unknown user';

/**
 * The name part of a user id, never the network's abbreviation.
 *
 * Two id shapes reach the UI. A Matrix ID starts with `@` and separates the localpart with a
 * colon (`@alice:matrix.org`). A direct-account id carries its network as a prefix instead
 * (`tg:201884557`, `fb:100048821337`, `fake:12`), so the part after the prefix is the name: a
 * colon split alone would return `tg` and show the network as the person.
 *
 * Tolerates a missing sigil (`alice:example.org`) and a missing domain (`@alice`). Returns `''`
 * when no name can be found.
 */
export function localpart(userId: string): string {
  let body = userId.trim();
  // Only a sigil-less id can carry a network prefix: a Matrix localpart may itself be `tg`, and
  // `@tg:matrix.org` must still resolve to `tg`.
  if (!body.startsWith('@')) body = body.replace(/^(?:tg|fb|fake):/i, '');
  if (body.startsWith('@')) body = body.slice(1);
  const colon = body.indexOf(':');
  return (colon === -1 ? body : body.slice(0, colon)).trim();
}

/**
 * Name to show for a user, in priority order: the explicit display name, the member's
 * display name in the room, then the localpart. The full Matrix ID is never returned.
 */
export function displayNameFor(
  userId: string,
  explicit?: string | null,
  memberName?: string | null
): string {
  return explicit?.trim() || memberName?.trim() || localpart(userId) || UNKNOWN_NAME;
}
