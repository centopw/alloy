# Changelog

## 0.8.0 (pre-release)

### Added
- **A navigation rail on desktop.** The left edge now holds your views (All, Unread, Direct, Groups, Archive), your networks and your tags, with Theme and Settings at the bottom. Networks and tags combine with a view, so "Unread" plus "Telegram" shows only unread Telegram chats. Active filters appear as chips above the chat list, and each can be removed on its own. Right-click a tag to rename, recolour, move or delete it.
- **A useful start screen.** With no chat open, Alloy shows the chats waiting for you, unfinished drafts and the state of your connected accounts.
- **Light, Dark or System** is now one switch in Settings > Appearance.

### Changed
- **A new look.** The chat list, conversation, message field and details are separate rounded cards on a quiet background. Copper marks the selected chat, your own messages and unread counts; each screen keeps one filled button. All 12 themes stay and use the new layout.
- **Chat details are grouped into cards** for the chat itself, shared media, files and members.
- **Settings fill the window beside the rail.** Choosing a view or filter in the rail returns you to your chats.
- **Phones** show networks and tags in one row above the chat list, with Chats, Settings and Theme at the bottom.
- **The chat list starts a little wider.** Alloy resets its width once; the width of chat details is kept.

### Fixed
- **The newest message stays in view** when you open chat details or resize the window. When you have scrolled up, your place is kept.
- **Letters are no longer cut off at the bottom** in pinned messages, reply quotes and sender names, including Vietnamese text.
- **Easier to read and to use from the keyboard.** Text on your own messages, unread times and hovered cards is legible in every theme, menus show which item has focus, and Tab no longer reaches controls hidden behind Settings.

### Security
- Update the window library `tao` to 0.37.3, which fixes a crash on Linux when no X11 display can be opened (RUSTSEC-2026-0717).

## 0.7.1 (pre-release)

### Fixed
- Preserve pasted image previews and captions after queued uploads finish, including files without a declared MIME type.
- Keep chat position and unread state consistent when reopening rooms or reading an individual message.
- Render plain links safely and retain accessible names for attachment and reaction controls.

## 0.7.0 (pre-release)

### Added
- **Send stickers on Telegram and Messenger.** The smiley in the message field opens a panel beside the chat, where chat info opens, with Emoji and Stickers tabs. Stickers shows your Telegram sticker packs, Telegram favourites, a Recent row shared by all your accounts, and a Saved pack that lives on this device. Search by emoji. On phones the panel opens as a sheet from the bottom. Opening chat info closes it, and the other way round.
- **Your Telegram packs come with you.** Alloy syncs the packs installed on each Telegram account, with favourites and recents, and checks for changes cheaply when nothing has changed. A sticker from one Telegram account's pack can be sent from another account and keeps its animation.
- **Save a sticker from a message, or import your own.** Right-click a sticker in a chat and choose Save sticker to add it to Saved. The + at the end of the pack strip imports a PNG, WebP or JPEG as a sticker. Saved and imported stickers are your data: they stay in Alloy's data folder even when the media cache is cleared.
- **Animated stickers reach Messenger.** Messenger's encrypted chats accept animated WebP stickers, so Alloy converts a Telegram animated or video sticker once, keeps the result and reuses it. On macOS a video sticker goes as a still image, because the system's web engine loses its transparency; the panel says so the first time.
- **Plain Messenger chats get photos.** Messenger accepts only its own catalogue stickers in unencrypted chats and groups, so other stickers arrive there as photos. The panel tells you before you send.

### Changed
- **The sticker panel stays light with large libraries.** Only the stickers on screen are drawn, and only the one you point at or focus animates. A library of 200 packs opens and searches without slowing the window.
- **A new database migration (0010)** adds sticker packs, the Saved pack and the Recent list, and marks which Messenger chats turn stickers into photos. It runs once on first start and does not change existing data.

### Security
- **Vite 8.4.4** for the development server's remote-code advisory (GHSA-p4f5-76q4-ffq7). It affects only `pnpm dev`, not the app you install.

## 0.6.9 (pre-release)

### Fixed
- **Alloy no longer grows to gigabytes of memory.** The webview kept every video sticker, video and voice note it had played, even after you scrolled past it, at about 7 MB each. A day in sticker-heavy chats reached 5.7 GB. Each player is now released as soon as it leaves the screen, so memory stays near what is on screen. Measured in the same WebKit engine: scrolling past 900 video stickers with a video and a voice note used 4 GB before and 35 MB after.
- **Photos use far less memory.** Messenger photos from encrypted chats had no preview, so a small tile loaded the full photo. Alloy now makes a preview of at most 800 px when the network gives none or a too-large one. Telegram profile pictures load at the small size.
- **Sent messages no longer stay on "Sending".** After you reopened a chat, a message you sent could stay on "Sending" while another message in the list was overwritten with its copy. Reactions, edits and deletes could hit the wrong message too.
- **Line breaks in formatted messages are kept.** A message with a mention, link or bold text was shown on one line.
- **Older encrypted Messenger chats lose their "username" title.** Chats stored before 0.6.8 are named from your contacts when Alloy starts.

## 0.6.8 (pre-release)

### Added
- **An expanded editor for long messages.** The Expand button in the message field opens a large editor over the conversation. It edits the same draft, with the formatting toolbar (lists, indent, outdent, bold, quote and the rest). X or Esc closes it and keeps the text. On phones it is a full-screen sheet.
- **Animated stickers play.** Telegram's animated (.tgs) stickers play through a lazily loaded player, and video (.webm) stickers loop silently. A sticker that cannot play shows its still preview. Reduced motion pauses them.
- **Telegram @username mentions stand out and open the person's card.** A mention of a chat member is highlighted in their name colour, in messages and in reply quotes, and clicking it opens the same profile card as their avatar.

### Changed
- **The message field sits below the chat, at full width.** The rounded chat card now frames only the conversation. The message field sits under it on the window background, exactly as wide as the card, with no box. A thin underline shows while you type. Forum topics work the same way. Phones stay edge to edge.
- **Tab indents any line.** Tab indents the line or selection in the message field, list item or plain text, and Shift+Tab outdents, without leaving the field. Tab still leaves an empty field, and Esc then Tab leaves a filled one.
- **Motion.** The sidebar slides between the full list and the avatar rail, the message field's underline grows in on focus and fades on blur, and the expanded editor opens and closes with a short reveal. Reduced motion turns all of it off.
- **Reply quotes are compact.** A quoted reply is a coloured bar, the sender's name and one line, only as wide as it needs, in messages and above the message field.
- **Messenger uses its own blue.** Messenger's mark and labels change from salmon to Facebook Blue (#0866FF), the colour of Meta's Messenger icon since February 2025, with a text shade that stays readable in every theme. Telegram's colour is unchanged.
- **A quieter focus outline.** The message list and the chat pane show a thin grey outline when focused, instead of a thick copper frame.

### Fixed
- **Encrypted Messenger chats no longer say "username".** Messenger sends "username" as the name of people seen only in encrypted chats, so 0.6.7's fix had no name to use. Alloy now treats it as no name and looks the person up once per session, one lookup at a time, and stops looking if Messenger rate-limits it.
- **Telegram usernames are stored.** A new database migration (0009) adds each member's username, so mentions can be matched to people. It runs once on first start and does not change existing data.

## 0.6.7 (pre-release)

### Fixed
- **Messenger stays connected when a download fails.** A failed download of a file from an encrypted chat made Alloy restart the Messenger connection. The failure is now reported only for that file.
- **Encrypted chats scroll back after a reconnect.** Loading older messages in a Messenger encrypted chat could fail with "unknown message id" after the connection restarted. Alloy now tells Messenger when the oldest message you have was sent.
- **Encrypted direct chats show the person's name.** Some Messenger encrypted chats were titled "username". A one-to-one chat now always shows the other person's name.

## 0.6.6 (pre-release)

### Fixed
- **Reconnecting no longer reloads history.** When an account reconnected, for example after your computer slept, Alloy fetched recent history for many chats at once, and Messenger could limit the account for it. History now loads when you open a chat or scroll up. Repairing old media is tried at most three times.
- **People without a name show their number, not "tg" or "fb".** This affected reaction tooltips, typing notices and search results.
- **Jump to latest works again.** The button that takes you to the newest message was drawn under the message list and could not be clicked.

### Changed
- **Replies look like Telegram's.** The quoted message sits inside the reply bubble as a coloured bar with the sender's name and one line of text. The reply preview above the message field uses the same style and joins the field.
- **Mentions stand out.** Every @name is coloured, and selecting the name of someone in the chat opens their profile.
- **A quieter profile card.** The card shows the picture, name, network and role. The account id is a small copy button, and Mention adds @name to the message field.
- **Search a chat from any tab.** The chat details panel has one search field above its tabs. It finds people, messages, files and links in the chat. The separate Search tab is gone.
- **Failed messages are calmer.** A message that could not be sent keeps its normal bubble, with one line under it: Failed to send, Retry, Discard.
- **Collapse the chat list to a rail.** Collapsing the chat list leaves a narrow column of chat pictures with unread counts instead of hiding it. Pinned chats show a pin.
- **A tidier chat list.** The Telegram and Messenger filters are in the filter menu next to Search, and a small Alloy mark starts the search row.
- **Writing long messages and lists.** The message field grows into a box for long text. Tab and Shift+Tab indent and outdent a list line, and Shift+Enter continues the list.

## 0.6.5 (pre-release)

### Fixed
- **Messenger waits out a temporary ban at startup too.** If encrypted chats are temporarily banned while they are still connecting, Alloy now waits until the ban ends before it tries again, instead of retrying after a second or two and risking a longer ban.
- **Windows reclaims database space.** Free disk space is now measured on Windows, so the background space reclaim runs there like on macOS and Linux instead of always being skipped.

### Security
- Updated DOMPurify to 3.5.1 for GHSA-hrxw-jjj6-2g2j. Alloy does not use the affected option, so it was not exposed.
- Updated undici and ws, which are used only by the test tools.

## 0.6.4 (pre-release)

### Fixed
- **Messenger reconnects on its own.** When the Messenger connection crashes repeatedly, Alloy waits out the cooldown and keeps trying instead of staying offline until you restart the app. Encrypted chats reconnect after keep-alive timeouts and server-side disconnects, and a temporary ban is waited out before the next attempt.
- **The connection banner shows the real state.** It no longer counts down to a retry that will not happen. When a connection stops retrying, the banner says so and offers Retry.
- **Telegram keeps receiving after an outage.** A failed reconnect during a network outage no longer stops new messages until the app restarts, and updates that arrive during a reconnect are no longer dropped.
- **Accounts reconnect when your computer wakes.** An account that was waiting to retry reconnects right after sleep instead of finishing the wait.
- **Sending during a reconnect is safe.** A message sent while a connection restarts waits and is retried. It no longer signs a healthy account out or gets stuck in the queue.

### Changed
- **Faster start and smoother scrolling.** Settings, dialogs and extra languages load when you open them, the chat list renders only the visible rows, and the local database reads in parallel with writes.
- **Easier to use with keyboard and pointer.** Tooltips stay open while you hover them, spoilers can be revealed from the keyboard, and typing to jump to the composer can be turned off in Settings.

### Security
- Messenger media is downloaded only from Meta's own HTTPS hosts.
- Updated Go dependencies of the Messenger connection for GO-2026-7051, GO-2026-6888 and GO-2026-6865.

## 0.6.3 (pre-release)

### Changed
- **Switch between networks from the inbox.** Select the Telegram or Messenger icon to filter chats, or the Alloy icon to see both. Unread, archived and sort options are next to Search. Open More for Settings, Refresh and Add account.
- **Pick up where you left off on desktop.** The start screen shows drafts and pinned chats. When you have neither, it shows up to four recent chats. The inbox and forwarding list also use network activity when a chat has no local history.
- **Files have one download card.** Attachments no longer sit inside a second bubble. Long filenames keep their extensions visible, and replies and download controls fit on narrow screens.

### Fixed
- **Interrupted sends recover when you reconnect.** Alloy retries pending messages for the affected account and preserves confirmed delivery if a failure arrives late.
- **An expired session stops outgoing messages.** After you sign in again, Alloy resumes messages it had not attempted. You can retry the rejected message manually.
- **Sending a message no longer flashes a read receipt error.** Alloy waits for confirmation before marking the message as read.
- **Android handles the background sync time limit.** Alloy stops its connection service when Android requests it and starts it again when you return to the app.

## 0.6.2 (pre-release)

### Fixed
- **The media viewer covers the window instead of its timeline row.** Opening an image used to crop it to a narrow strip the height of its message row because the virtual list's layout containment trapped the viewer inside the row. The viewer now renders on the document body through a portal and fills the window properly.
- **Messenger images and stickers restored from the encrypted backup display again.** Attachments fetched from Meta's encrypted archive were saved still encrypted because their decryption key and hashes were replaced by the archive CDN URL. Restored attachments now keep their key and hashes and are verified and decrypted on download.
- **Opening a chat with no saved messages loads its history.** Chats with no local messages never asked the network for history and appeared empty, so encrypted chats never showed the history PIN prompt. Opening an empty chat now requests its newest page from the network and surfaces the PIN prompt when the archive is not enrolled.
- **Previously saved backup media is repaired automatically once.** A one-time pass on first start (and right after enrolling the history PIN) re-fetches encrypted Messenger chats that still carry plain archive URLs from before the fix so their messages point to decryptable media, without deleting or rewriting existing data.

## 0.6.1 (pre-release)

### Fixed
- **Messenger's encrypted chats can register again.** Meta stopped answering a lookup the Messenger helper made before registering a new device for end-to-end encrypted chats, so registration failed with a 404 on every attempt, for cookie and password logins alike. Encrypted chats and the history PIN stayed unavailable. The helper now registers without that lookup, and a password login registers under its own device id.
- **The encrypted history PIN field accepts a six-digit PIN.** Every PIN was refused with "Match the requested format", because the field's digit pattern was mangled when the page was built.

### Changed
- **The Messenger helper moves to a newer mautrix-meta.** The fix above is not in a tagged release yet, so the helper pins upstream commit 0896a57, which carries 254 upstream commits since v0.2610.0, among them newer Messenger and Chrome user agents.

## 0.6.0 (pre-release)

### Added
- **Voice notes reach Telegram as voice notes.** A clip recorded in Alloy used to arrive as a music track or a plain file, because the voice flag was hard-coded off, the length was dropped and WebM was never converted. A clip now carries its length and the voice flag. WebM recordings are remuxed to Ogg/Opus in memory, with no new dependency and the original file untouched. Ogg, M4A and MP3 go through as voice, and any other format falls back to an ordinary audio file instead of failing.
- **The upload strip follows the real upload.** Both networks now report the bytes sent, at most four updates a second plus a final one. The bar moves while the file uploads and ends when the message is sent or fails, not when it is queued.
- **Timeline tiles load real thumbnails.** Media references carry the network's own preview: Telegram's smallest photo size and Messenger's attachment preview. The preview is cached apart from the full file, and the full file is the fallback when a preview is missing or has expired.
- **An optional encrypted archive keeps downloaded media in a folder you choose.** Files are written as sealed chunks under keyed-hash names, so the folder is safe inside a cloud-synced directory. The archive key is also kept in the system keychain and is re-secured when a device is revoked. A file the cache has dropped is read back from the archive before the network is asked. This is desktop first, with Android later; ADR 0024 records the format.
- **A Storage section in Settings** sets the media cache size (default 5 GiB, 100 MiB to 1 TiB) and the archive folder, and turns the archive on. A folder the engine refuses shows the reason under the folder row.

### Changed
- **The media cache is bounded.** It used to keep every viewed file forever. It now stays under its cap by evicting the least recently viewed files, and startup removes partial downloads and files nothing references.
- **The database stops growing for nothing.** Every change used to write a copy into `event_log`, which nothing read. Those writes are gone. The existing rows are deleted once on first start, which cannot be undone. Free space is reclaimed in the background when it is worth it. Windows skips the reclaim for now, because free disk space is not measured there.
- **Two database migrations run on first start.** 0007 adds the thumbnail columns and 0008 adds one index for the sync copy. Neither changes existing data.
- **The app does less work under load.**
  - A burst of new messages costs one timeline query instead of one per message.
  - The room list reads all last messages in one query and sorts once.
  - Deep scrolling seeks the index: 23.5 ms to 0.25 ms a page at 300k messages.
  - Building the sync copy uses an index: 750 ms to 212 ms at 300k messages.
  - The QR-code library loads only on the two screens that show a QR code.
  - Timeline rows no longer rescan selections and members.
  - The window hands each engine event only to the views it concerns.
- **Alloy wears its production brand.** The three Alloy themes are retuned to flat, opaque surfaces, with Inter and JetBrains Mono bundled. Every desktop, Android and web icon comes from the brand kit (ADR 0023), and scope pills wrap instead of clipping at wide sizes.

### Fixed
- **A network outage no longer logs an account out.** Only a real authorization failure asks for a new login. Network and rate-limit errors keep the account active, show Reconnecting and retry with jittered backoff.
- **Connections recover on their own.**
  - Telegram keeps its update checkpoint across restarts and saves it on stop. It times out stalled requests, catches half-open sockets with a ping watchdog, and reports Online only once the link is verified.
  - The Messenger helper retries its setup and replays with backoff, reports Online only from real connect events, and restarts when a write stalls.
  - The desktop app reconnects after sleep and network changes, and the connection banner shows the real state.
- **Startup and shutdown are dependable.**
  - A startup failure shows a message instead of the app vanishing.
  - A locked keychain no longer blocks launch when the store key is already on disk.
  - Accounts start in parallel, and logout cannot race a restore.
  - A dropped Messenger connector ends its helper process.
  - Quitting stops the engine within 5 seconds.
  - A crashed engine task marks its account disconnected.
  - The room list always loads on first open.
- **Views stay correct after an event burst.** When the event channel overflowed, later updates could land on a list that was missing earlier ones and show the wrong rows. Every open view now resends its full state after an overflow.
- **Size limits hold before anything is sent.**
  - An attachment over the account's limit is refused when it is staged, and voice notes get the same check.
  - Messenger downloads stop at the announced size, or 512 MiB when none is given, and delete their partial file.
  - Messenger uploads stream instead of loading the whole file into memory, and a refused upload is no longer retried.
  - A queued send keeps its picked file past the 24-hour pick cleanup.

### Security
- **Dependency advisories.** The plugin host moves from wasmtime 49 to 51.0.1, which clears its open advisories and accepts zstd 0.14, so the thirteen zstd exceptions are gone. serde_json, url and cookie take their patched releases, and the yanked serde and pin-project-lite releases are replaced. The new zip advisories (through the updater) and the curve25519-dalek AVX-512 advisory are accepted explicitly in `deny.toml` and `.cargo/audit.toml`, each with the reason it does not apply.

## 0.5.1 (pre-release)

### Fixed
- **The Homebrew cask no longer upgrades somebody else's package.** `alloy` is an unrelated cask in Homebrew's own repository — the Alloy modelling language, which is Gatekeeper-disabled — so the `brew upgrade --cask alloy` the app printed for a Homebrew-installed copy sent people to that cask and could never update Alloy. A tap-qualified name alone was not enough either: Homebrew refuses to load a cask from a third-party tap until the tap is trusted, so a machine that had never trusted `centopw/tap` could not load the cask at all. Both are fixed: the token is `alloy-client` at its only source (the template and `bump-cask.sh`), the tap carries `Casks/alloy-client.rb` and its old `alloy.rb` is gone, every command the app or the docs print names `centopw/tap/alloy-client` in full, and the install docs, the cask's caveats and the Homebrew copy's update notice carry the one-time `brew trust` step.

## 0.5.0 (pre-release)

### Added
- **Messenger history now reaches the encrypted archive, not only what the socket still holds.** Enrolling a device follows the network's own sequence — recover the PIN you set in Messenger, register this device against the backup, derive its epochs — and only that registered device is stored, inside the existing session blob, which now reads version 3 while still opening the older two. Paging says why it stopped instead of ending unexplained: the archive has no backup, this device is not enrolled, the PIN is locked, or the chat is not in it. A page the archive cannot decrypt whole is retried per message so one unsupported message does not lose the rest, and a cursor that would not move backwards is dropped rather than looping.
- **A device can be linked from the start screen instead of being configured by hand.** The start screen now offers four same-weight ways in — Telegram, Messenger, restore a configuration bundle, and link this device — and linking is the accepting side of the pairing that already existed: the code field is focused on open, Escape goes back, and the engine's own phases drive the code comparison instead of a second flow. The bundle carries settings, tags, theme and the device roster and never connector session material, so each network still signs in on its own device; when the pairing ends the screen says what arrived and offers the network list.
- **A Messenger account can be added by reading the Chrome session already on this Mac.** Typing cookies out of DevTools was the only way in; the cookie step now offers one action that reads a read-only copy of the Chrome profile and extracts only the cookies messenger.com and facebook.com need. Nothing touches Chrome or the Keychain until the button is pressed, a Telegram-only user never sees the prompt, and the imported cookies take the ordinary cookie-login path: the sidecar owns and renews that session, Chrome is read exactly once per account, and the browser is never a runtime dependency afterwards.
- **Alloy is installable through Homebrew.** The cask is rendered from the tag and the release's own checksums — never a hand-copied hash — and pushed to `centopw/homebrew-tap` by the release itself, so `brew install --cask centopw/tap/alloy-client` follows the published DMGs. The caveats state what an unsigned build needs on first launch, so the tap does not imply Gatekeeper is solved.

### Changed
- **A copy installed through Homebrew updates through Homebrew, and never over itself.** The install method is detected once from the bundle path — a translocated copy first, then a cask's `Caskroom`, otherwise manual — with no `brew` subprocess and no guess on Windows or Linux. Only a manual copy may download and install in place; a cask copy is shown `brew upgrade --cask centopw/tap/alloy-client` with a copy button instead, and a translocated copy is told to move to Applications first.

### Fixed
- **A pairing that expires or is declined no longer warns, and its code leaves the screen.** Expiry is the normal end of an offer, not a failure, so only a genuinely failed pairing logs a warning; the offer surface drops the ticket, code and countdown once the pairing reaches a terminal phase, instead of leaving a dead code and QR on screen until the engine retires them. A loopback test pairs two engines with empty stores and asserts both the absent warning and the code never appearing in a log field.
- **The pairing alphabet is the same on both sides.** The UI accepted `U` in a code while the engine could never emit it, because each side carried its own copy of the alphabet. One value now lives in the protocol crate, storage draws codes from it, and the UI imports a generated declaration of it, so a code validated by the UI is a code the engine could actually have produced.
- **One undecryptable message is one line of Alloy's own log, not four raw library dumps.** Every third-party logger in the Messenger sidecar now stamps its line with its origin, and anything from a dependency is capped at debug; Alloy's own failed-decrypt report keeps its level, so the line names the message, chat and sender, and the raw JSON is still reachable with a debug filter. Nothing is dropped.
- **Logging out no longer warns about a remote unlink that cannot happen.** A Messenger client refuses `Logout` by design and changes nothing when asked, so the refused call was a guaranteed warning on a path that only meant "forget this device". Logout is local teardown now — stop the process, close the device store — and data calls answer as signed out rather than as a network failure.

## 0.4.18 (pre-release)

### Added
- **Settings → Devices & Sync enrols a second device without retyping the account.** One device shows a QR ticket and an eight-character code; the other types the code or scans the ticket, both sides compare a six-digit code, and the configuration bundle — settings, tagged chats, catalogue, backgrounds and theme — crosses only after both accept. A device that cannot be paired recovers from a 24-word phrase instead, which seals the master key under argon2id and is never stored.
- **An optional sync server holds that configuration in one place without being able to read it.** The layers are published as sealed blobs under opaque ids, signed by the device over a chain of heads, and the client pins the server's certificate key when it is configured and refuses a different one afterwards. Local-only stays the default and is fully functional: the server is storage, never an identity or a sign-in. A device configured before this release must be configured again — the signed head gained a byte (`CHAIN_VERSION` is now 2) and there is no downgrade path.
- **Revoking a device now makes the revocation mean something.** Removing a peer used to drop a roster entry and bump an epoch that the same master key still derived, so the revoked device could open everything. Revocation rotates the master key, re-seals the layers to each surviving device, and only then deletes the previous epochs' ciphertext; the page reports what the server actually kept instead of claiming a clean sweep, and marks a recovery phrase from before the rotation as stale. It is not retroactive: ciphertext the server already held before the revoke is old data.
- **Message bodies can be mirrored, opt-in and never by accident.** Sync mode is Off, Settings and personal data, or Configuration and messages, and the last one opens a confirmation that states what it means: chat metadata, bodies and per-participant read markers sealed to the server, media never mirrored (`has_media` only), the newest window rather than all history, and losing every device plus the phrase losing the mirror.

### Fixed
- **A history backfill the network refuses logs as a debug line, not a warning.** Messenger's encrypted threads answer `NotSupported` for backfill on every launch, which surfaced as a WARN per chat; that is a capability the network lacks, not a failure. Only `NotSupported` moves to debug — a real transport failure still warns, and a regression test captures both levels.

## 0.4.17 (pre-release)

### Fixed
- **Scrolling up in a chat the network keeps encrypted no longer logs a warning.** Messenger's encrypted groups have no history the socket can page, so every scroll up asked for older messages, was refused with `unsupported feature: backfill`, and logged `history backfill failed`. The timeline already stopped there; the refusal is the end of the reachable conversation, so it is now a debug line. A real backfill failure is still a warning.
- **One more library status line is out of the log.** "Syncing initial data via graphql" is the Messenger library narrating its own sync at warning level; it is now filtered with the other library-internal sync messages.

## 0.4.16 (pre-release)

### Fixed
- **The Messenger library's sync warnings are actually gone now.** 0.4.15 filtered the logger the library is handed, but its table decoder logs through Go's zerolog *global* logger instead, which no one had claimed — it wrote its own trace-level JSON straight to stderr: a line per sync dependency and per table column, with whole payloads. The sidecar now claims that global logger and routes it through the same filter, so those lines stop and real errors from the same code still appear.
- **A refused action on a message that is still sending reads like a person wrote it.** Reacting to, editing, deleting or marking read a message whose network acknowledgement has not arrived answered "the message has not reached the network yet" in red. It now says "That message is still being sent. Try again once it has gone through." and shows as an amber warning: the action is refused for now, nothing is broken. The same tone now covers every "cannot do that right now" refusal from the engine (`unavailable`, `not_supported`), such as editing a message the network no longer allows to be edited.

## 0.4.15 (pre-release)

### Fixed
- **A message sent while the app is still connecting now waits for the connection instead of failing.** The network's socket opens a few seconds after launch (and again after a reconnect), and a send attempted during that window came back as `protocol error: dgw: socket is not open`. The send was retried, but every attempt waited 15 seconds and then tried anyway, so it produced that error each time and a warning in the log. The sidecar now reports "the connection is still opening" as a retryable transport error and the queue retries it once the socket is up; a retry is logged at debug level, not as a warning.
- **The log is no longer flooded with the Messenger library's per-row sync warnings.** During the initial sync the library warns once for every dependency and table column its model does not implement — "Skipping dependency with unrecognized type", "Failed to set int64" and similar, thousands of lines a minute. Those warnings are now dropped at the library boundary; its errors still reach the log.

## 0.4.14 (pre-release)

### Fixed
- **Username/password sign-in no longer dead-ends at "this network does not offer that sign-in method".** After the password, Meta often asks how the login should be confirmed (a text message, an authenticator app, a password again). That question was treated as a sign-in method Alloy does not implement and ended the attempt. It is now its own step: the network's options are listed as buttons in its own wording, and the choice is submitted back under the field the network asked about. The same step covers which phone number or email should receive a code, and which account to sign in as.
- **Messages that arrive while the app is connecting decrypt again.** A reconnect could leave the previous encrypted (WhatsApp-style) client running next to the new one, both holding the same device identity; the two then broke each other's ratchets, and every message either side received ended in "mismatching MAC in signal message" or "no valid sessions". Replacing a session now tears down the old client and its encrypted store first, and only one bring-up runs at a time. The Signal library's own warnings also went to stdout, where they corrupted protocol frames; they now go to stderr with the rest of the diagnostics.
- **A message the network accepted is no longer marked failed while a duplicate copy sits beside it.** When the network echoed a just-sent message before the send acknowledgement was processed, the echo was stored as its own row, and attaching the same network id to the queued row hit the `(chat_id, remote_msg_id)` uniqueness and parked the row as "failed permanently". The acknowledgement now folds the earlier echo into the queued row: one message, the id it really has on the network, and the state "sent".

## 0.4.13 (pre-release)

### Fixed
- **Signing in again to an account you had already added no longer fails with a database error.** A second Messenger sign-in for the same account tried to create a second account row, which the store's `(network, remote_user_id)` uniqueness held back with "UNIQUE constraint failed"; the login looked broken even though the credentials were fine. The existing account is now refreshed in place — same chats and encryption store, new session, connector restarted — and browser-cookie and username/password sign-ins for one account no longer fight over the row.
- **A sign-in that Facebook asks you to approve on your phone now waits for that approval.** That screen carries no code, but the app rendered it as a code prompt, so whatever was typed went nowhere and the session check failed afterwards. It is now its own waiting screen with Facebook's own instruction, checks back on its own until the approval lands, and offers Cancel and the browser-cookie route while it waits. A late answer from an attempt you cancelled no longer brings it back.

## 0.4.12 (pre-release)

### Added
- **Twelve themes with a visual swatch picker.** Settings → Appearance grows from four themes to twelve WCAG-AA verified palettes — adding Nord Frost, Dracula, Catppuccin Mocha, Rosé Pine, Solarized Light, Catppuccin Latte, OLED Abyss, and Tokyo Night alongside Obsidian Dark, Midnight Blue, Warm Paper, and High Contrast — presented as a live colour-swatch grid instead of a plain dropdown.
- **A network switcher at the top of the sidebar and a four-tab room inspector.** Switch between All, Telegram, Messenger, or individual accounts directly from the sidebar pill bar (with a one-tap `+` button to add an account), and browse room details through dedicated Info, Members, Media, and Files tabs.

### Changed
- **Settings consolidated from twelve sections into six, with rem-scaled typography and motion tokens.** Related settings are grouped into Account, Appearance, Chat & Composer, Notifications, Privacy & Data, and System & Debug, backed by unified `--alloy-motion-*` easing curves, semantic status tokens, and `rem`-based typography that scales cleanly with user font preferences.

### Fixed
- **Adding an account on a phone or tablet scrolls cleanly end to end.** The onboarding and add-account sheet previously clipped tall login steps inside a fixed grid cell and a nested settings container, leaving touch users unable to scroll down to submit buttons. The overlay now mounts at the shell root over a flex scroll column with `100dvh` mobile sizing, sticky close controls, safe-area bottom clearance, `touch-action` axis locks, `@media (hover: hover)` guards, and 44px coarse-pointer targets across modals, settings, and panels.

## 0.4.11 (pre-release)

### Added
- **A sign-in that needs a passkey or a Google account now says so instead of failing.** Meta finishes some sign-ins only with a method an app cannot drive: the door closed as "invalid input" with the network's own English in the log, and no way forward. Facebook's refusal is now recognised by its error code and shown as a step that names the method it demands, opens the security settings where a password or an authenticator can be added, and keeps the browser-cookie route one tap away. The attempt stays open rather than ending.
- **The browser sign-in reads the clipboard in one click.** That step asks you to sign in to Messenger in your own browser and copy a request from the Network tab; you then had to paste it by hand. "Paste from clipboard" now does that, fills the cookies it recognises, and names the ones still missing when the copy is incomplete. A platform that refuses the clipboard says so and leaves the box as the way through.

### Changed
- **Settings → Debug no longer fills with the network libraries' own chatter.** "Connecting", a stale salt being re-sent — those are not diagnostics a user can act on, and they crowded out the lines that are. The capture now keeps only warnings and errors from third-party libraries, while Alloy's own logs keep their configured level; naming a crate in `RUST_LOG` brings the rest back, and the terminal view is unchanged.

## 0.4.10 (pre-release)

### Fixed
- **The Messenger connection no longer drops over a stray line.** The sidecar's output is read line by line, and one line that was not a frame used to close the transport, fail every request in flight and restart the process; a whole session could be lost that way. Such a line is now logged (with the line itself, so the writer is identifiable) and skipped, and only a genuinely broken stream replaces the process.
- **An account no longer ends up with two sidecars.** Nothing stopped a restart and a manual reconnect from both launching a process, and the replaced one was left running: two clients on one account and one encryption store, which is how the prekey counts drifted apart and messages stopped decrypting. Launches are serialised and the process being replaced is terminated.
- **A message sent while the transport restarts is no longer failed for good.** A transport error ("socket is not open", "not connected", a stopped sidecar) came back as a contract error and the local message was marked failed; it now retries with the existing backoff and only permanent errors stop a row.
- **A forum topic lists its members again.** The member list asked the network for the topic's own id, which names no chat, so every topic's members were missing. A topic now asks for its forum, and the Telegram connector strips a topic suffix so no caller can trip over it.
- **Messenger chats stop losing messages to missing encryption sessions.** The sidecar keeps the device's prekey stock matched to the server (it only refilled below five, and everything under fifty was ignored), persists the plaintext a retry request needs, and logs a message it cannot decrypt instead of dropping the sync batch.
- **The chat list waits for the connection instead of answering with half of it.** Asking for chats before the socket was up was reported as "no more threads", so the list looked complete when it was not; it now waits briefly and reports an incomplete list as an error.

### Changed
- **The debug log is quiet unless asked.** The sidecar's diagnostics are forwarded at their own level instead of all as info, and the Messenger sidecar now logs at `warn` by default; `ALLOY_META_LOG_LEVEL=trace` turns the payload dumps back on when a report needs them.

## 0.4.9 (pre-release)

### Added
- **Sign-in now handles Facebook's checkpoints and code prompts.** When Meta wants the sign-in confirmed on its own site, or a two-factor code, the flow no longer dead-ends on "account locked": the step names what is being asked, offers Open Facebook, keeps a code field for a two-factor challenge, and keeps the attempt open so the answer is accepted, with the browser-cookie route one click away.
- **Reconnect an account from the connection banner.** A connector that has given up now comes back with a button instead of waiting for a restart of the app; the banner also says that messages sent while offline will go out when the connection returns, and shows when a retry is running.
- **Pictures open at full size in the app.** Clicking one used to hand a file path to the operating system, which did nothing on some builds. A picture now opens in a lightbox with its download action, closes on Escape or a backdrop click, and gives keyboard focus back to the message.

### Changed
- **A forum's topics are ordered by the conversation that moved last.** The rail used to sort on the newest message stored on this device, so a forum whose history had not been fetched looked like a list of its first topics. Topics now carry the network's own "last message" time, so the topic that moved last is at the top even before it is opened, and the forum's row in the chat list previews that topic's message instead of only its topic count.
- **The keychain no longer asks for your password on every launch.** Desktop builds kept the database key in the OS keychain, and macOS ties a keychain item to the exact binary that created it, so every local build and every release prompted again. Secrets now live in an owner-only file (0600) inside the app's private data folder; the OS keychain stays available with `ALLOY_SECRET_BACKEND=keychain`, keys an older build sealed there are copied over once on first start, and the startup write-probe is gone. A keychain read now happens at most once per process (ADR 0019).

### Fixed
- **Pictures and files inside a forum topic never loaded.** Their media reference named the topic, and every download resolved that id with the strict peer parser, which rejects a topic suffix: every image in a topic showed "Couldn't load this image". References now name the forum, and the download path also strips the suffix so stored rows work too.
- **The update bar hid its own action.** At the list's usual width it dropped the button that restarts the app, leaving "Update ready" with nothing to press; it now shows the action itself ("Restart to apply").
- **The settings gear could be pushed out of view.** Once the traffic lights took their inset, the chat list header could no longer fit the unread chip beside its actions, and the chip won. The chip now yields first, so refresh and settings stay reachable at every width.

## 0.4.8 (pre-release)

### Changed
- **Timestamps sit on the message's last line, like Telegram.** A short message used to give a whole line to its time; now the time shares the last line when it fits, and the bubble grows by its width to keep it there. It drops to its own line when the text fills the line, when the message ends in a block, or when reaction chips own the bottom edge — in which case it sits below the chips. The placement is measured from the rendered text, so it holds for rich text, emoji and every language.
- **A chat can have its own background.** Set a picture for every conversation in Settings → Appearance and override it for a single contact or group from the chat's menu, the way Messenger works. The file is copied into Alloy's own folder, so it survives the original moving. The conversation draws it behind the messages with a scrim that keeps muted text above 4.5:1 even over a fully white or black photograph, and bubbles stay opaque.

### Fixed
- **Message actions appeared without a hover.** The reply/edit/delete bar and the quick-reaction bar revealed on any focus inside a message, so after clicking a reaction they stayed on screen for every message you had touched. They now reveal on pointer hover or visible keyboard focus only, and the quick bar moves below the message when there is no room above it.

### Added
- **Settings → Debug: copy the logs to report a problem.** The app kept no log of its own, so a report could not say what happened. It now keeps the recent log in memory and offers Copy, Clear and Save from Settings → Debug. Everything sensitive is redacted before a line is stored: cookies and authorization headers, bearer tokens, session material, credentials, message text after body/text/title keys, long hex secrets, email addresses, phone numbers and home-folder paths.

## 0.4.7 (pre-release)

### Changed
- **The interface has one rhythm.** Chat-list rows now read as a real list: 14px titles, 13px previews, 11px timestamps, one status mark per row in a single meta column, and a single 56px row height. Unread chats are told apart by weight and contrast instead of a colour flip.
- **Conversations have room to breathe.** The header is one 56px row with the title and subtitle on a shared left edge, the pinned-message bar is a compact 36px bar with a pin glyph and its own close control, timestamps are 11px tabular figures, date dividers sit between rules, and a quoted message inside a bubble is a flat card with an accent edge instead of a bubble inside a bubble.
- **The composer is one field.** Attachment, text, formatting, emoji and send sit in a single 44px field, the send control shows when it will send, and the formatting toggle shows its state. On a phone every control keeps a 44px touch target.
- **A forum's topic rail has room for its labels.** 88px wide, two readable label lines, unread counts as ringed pills that cannot collide with the avatar, and a phone strip whose badges sit inside the chip.
- **Settings and onboarding look like the rest of the app.** One 24px gutter, one 36px control height (44px on phones), a 15/13/12 type scale, and rows separated by hairlines instead of boxes inside boxes. The permissions list follows the same rules.
- **Settings is reachable from the chat list header**, not only from the tag menu.

### Fixed
- **The empty state's hint broke a word.** "…pick one from the chat list." no longer wraps "list." onto a line of its own.
- **A hovered link stayed readable.** Link hover used a fill colour as text, which dropped to about 2.5:1 against the panel in every dark theme; hover now uses the link colour and keeps its underline.
- **Phone touch targets that had shrunk are back to 44px**: the pinned bar's close control and the composer's text field, where a thumb used to land on the container instead of the input.
- **The room subtitle is announced again.** The second header line (a topic's forum, or a forum's topic count) moved inside a button whose label replaced the whole subtree, so screen readers only heard the room name.

## 0.4.6 (pre-release)

### Fixed
- **The reconnecting countdown is the connector's own.** The banner guessed how long the next attempt would take, using one formula that fitted Messenger and was wrong for Telegram, which reported no attempt number at all. Each connector now states the delay it will actually wait and counts its own attempts, so both networks show honest progress.
- **A forum counted as four unread chats.** A forum's topics are separate rooms, so the Chats header and the dock badge counted every topic as well as the forum row, which already showed their sum. A forum now counts once, and a topic counts on its own only when its forum is not in the list.

## 0.4.5 (pre-release)

### Changed
- **The update bar under the chat list is a compact line.** It sat flush against the bottom of the window with its last line clipped, and at the list's usual width it could not finish its own title — "Update a…" — because a second line and a button competed for the space. It is now one inset line that always reads in full: on a narrow list the bar itself applies the update, and on a wide one the second line, the labelled button and the what's-new view stay. On a phone it keeps its full-size target and both lines.

### Fixed
- **The chat list could scroll sideways.** One row wider than the list painted a horizontal scrollbar along its bottom edge, which took a row's worth of height and left the list looking cut off.

## 0.4.4 (pre-release)

### Changed
- **A Telegram forum opens as a list of its topics.** Reaching a conversation inside a forum took two clicks through a folded tree and showed one topic at a time. Clicking the forum now shows every topic at once in the conversation pane, with its last message, time and unread count; one more click enters the topic. The chat header names the topic over the forum and takes you back to the list. The sidebar's chevron still folds the same topics inline for anyone who prefers that.

### Fixed
- **Messenger's reconnect looked like constant retrying.** Messenger retries on its own and reports each failed attempt; Alloy raised a warning for every one of them and always claimed it was on attempt one with no wait. One dropped connection now warns once, and the banner reports the attempt it is on and when the next one is due, matching Messenger's own backoff (two seconds, doubling to five minutes).
- **Encrypted Messenger chats stopped syncing after a disconnect.** The encrypted socket only wrote a log line and never reconnected, so those chats stayed silent until the app restarted. It now retries on its own with a bounded backoff and stops only when the session is logged out.
- **Pictures sent together sat off to one side of their bubble.** A run of sent pictures drew a 400px bubble around a narrower grid, pushing the pictures to one edge and the timestamp to the other. The grid now takes the bubble's width, like a single picture does.

## 0.4.3 (pre-release)

### Changed
- **On macOS the window uses its title bar for the app.** The native bar was a 36px strip holding only the traffic lights and the word Alloy above a second header. The lights now sit inside the chat list's header, so the app starts at the top edge of the window. Drag the window by the chat list header, the conversation header or the empty state, and double-click one to maximize. With the chat list hidden the conversation header moves clear of the lights, the settings panel starts below them, and full screen gives the space back. Windows, Linux and the browser are unchanged.

### Fixed
- **Forum topics lost deletes, pins and read marks.** Telegram reports these for a forum without naming the topic, so they were applied to the forum and never reached the message. Alloy now finds the topic that holds the message and applies them there.
- **Attachments sent into a forum topic landed outside it.** A photo, file or audio clip is now sent into the topic you are in.
- **Hiding the chat list left the conversation in a zero-width column.** The conversation now takes the freed width.

## 0.4.2 (pre-release)

### Added
- **Telegram forums show their topics the way Telegram does.** A forum supergroup used to be one chat that mixed every topic together. It is now a container row with a chevron: open it and each topic is its own conversation, indented beneath it, with its own messages, unread count and last-message preview. The forum row shows the topics' unread total and the number of topics, search lists a matching topic under its forum, and the chat header shows the topic's name over the forum's. Sending, replying, reacting, editing, reading and typing all reach the topic you are in.

### Fixed
- **A picture sat off to one side of its bubble.** The bubble came out wider than the picture and the timestamp sat far to the right of it. A picture now takes its own width, so the bubble fits it, for landscape, portrait and pictures of unknown size.

## 0.4.1 (pre-release)

### Added
- **Pin chats and messages.** Pin a chat from its menu and it goes to the top of the list; drag a pinned chat, or use Alt+Arrow, to reorder the block. Pins made in the official Telegram app and Messenger's saved pins follow in, in the order the network gives them. A pinned bar above a conversation lists its pinned messages and jumps to them. Telegram pins messages on the network; Messenger's message pins stay on this device.
- **A country dropdown for phone sign-in.** A number typed with a leading 0, spaces or its own `+` code is turned into international format, and the dropdown follows a code you type.
- **Browser sign-in for Messenger reads one pasted request.** The cookie step lists the browser steps and takes every cookie it needs from a request copied as cURL.
- **A network icon beside each chat** in the sidebar.

### Changed
- **Telegram shows a readable device.** Settings → Devices and the "new login" notice name the device and system and carry the app's own version instead of the crate's.
- **The room list is no longer grouped into sections.** The "Group chats into sections" and "direct messages as a separate section" preferences are removed; pinned chats lead the list.

### Fixed
- **Cached images and avatars did not load.** The webview's asset scope and the save and download bridges named `media_cache` while the engine caches under `media`; the scope now matches, and `https://asset.localhost` is allowed for Windows and Android.
- **A media download could be cut short or mistyped.** Files are written to a temporary name and renamed, so two requests for the same file cannot truncate one the webview is reading, and a file takes the network's own type rather than the one the caller asked for.
- **Archived Telegram chats broke pin reordering.** Pinned dialogs in the archive are no longer pinned or numbered, so a reorder is not refused and a reorder from Telegram does not unpin them.

## 0.4.0 (pre-release)

Alloy no longer talks to a homeserver: Telegram and Messenger are connected straight from the device. Both networks may restrict accounts that use unofficial clients, so read https://core.telegram.org/api/terms and https://github.com/mautrix/meta/issues/44 before you connect an account you cannot afford to lose.

### Added
- **Accounts connect straight from the device.** Telegram signs in in-process on `grammers` — phone number, login code, two-step password, or a QR code — and Messenger goes through a separately shipped Go sidecar that takes the account's email, phone number or username with its password, and browser cookies when the account cannot sign in with a password at all. No homeserver sits between the app and either network.
- **A send that fails is not lost.** Outgoing operations are written to an outbox row with their attempt count and next attempt time, and retried on a backoff that starts at one second and caps at five minutes; typing and read markers ride the same queue.
- **Android keeps the connections open while you are elsewhere.** A `dataSync` foreground service holds the process — and with it the Telegram socket and the Messenger sidecar, which is its child — alive when the app is backgrounded, under a low-importance ongoing notification. Upload progress, notifications and the mobile shell work as before, and Android's own data-sync time limit still ends the service; there is no homeserver to register a pusher with.

### Changed
- **Storage is local-first.** Accounts, chats, participants, messages, reactions, read markers, media and the outbox live in an on-device SQLite database whose migrations are append-only and checksummed, so an upgrade adds schema instead of rewriting what an earlier build wrote.
- **No network credential is compiled into a release.** The Telegram application pair (API id and hash) and the Messenger proxy and platform variant are entered in Settings → Networks and sealed in the OS keyring; a network without them reads as needing setup instead of failing at login.

### Removed
- **The Matrix core.** `alloy-core`, `alloy-push` and `alloy-ffi` are gone, and with them the engine that drove them: the app has no homeserver, no session discovery and no end-to-end encryption or verification of its own, because encryption, where a network has it, is the network's own.
- **The Matrix surfaces in the interface.** Device verification, the Devices and Encryption panels, spaces, the room directory, polls, threads, live location sharing, link previews and the dialogs behind room creation and renaming are removed from the UI and from the protocol; the shell now shows what the two connectors can answer.
- **UnifiedPush and the Synapse fixtures.** The push registration path and `tests/synapse` — compose file, user registration, start script and the engine shards that ran against it — are deleted: there is no homeserver to register a pusher with, and nothing left to run locally.

### Fixed
- **The i18n gate read engine actions as copy.** Three stores passed an engine action to the IPC client as a string literal, which `pnpm check` treats as a hardcoded English string; they now call `client.logout` and `client.unsubscribe`.
- **The Android release job copied the sidecar into a directory it had not created.** The job changed directory before `mkdir`, so the triple-named binary landed under `sidecars/alloy-meta/apps/...` and `cp` failed; the `mkdir` now runs from the repository root and the copy finds its destination.

## 0.3.3 (pre-release)

### Fixed
- **Leaving a room opened a clipped, half-visible confirmation.** The leave-room card was rendered inside the room list, whose scroll container clips fixed-position content; only the left part of the card showed and the Leave button was cut off. Delete and report confirmations opened from a message had the same problem in the conversation. Dialogs now live in the document body and stay centred over the window wherever they are opened from.

## 0.3.2 (pre-release)

### Added
- **A conversation a screen reader can follow.** The message list is a named feed: incoming messages produce one announcement per settled burst (which can be muted from the conversation menu), every message is reachable with a keyboard cursor (Enter, Space or Shift+F10 open its actions; PageUp/PageDown and Home/End move through history), and the conversation itself scrolls from the keyboard. Focus follows the phone layout between the room list and the chat, and the window title names the open room.
- **Keyboard navigation for the shell and overlays.** Skip links jump straight to the conversation or the room list, the desktop room list is one tab stop with arrow-key movement and Shift+F10 for the full room menu, the quick switcher restores focus when it closes, the aria-modal sheets keep Tab inside them, and tabs, radio answers and the emoji and reaction pickers follow their keyboard patterns.
- **A complete Vietnamese translation.** All 822 user-visible messages now ship in Vietnamese instead of falling back to English, the locale switches live, and a right-to-left verification locale stays available.
- **A gate that keeps chrome translatable.** `pnpm check` fails on a hardcoded English string in a template, an attribute, a menu table or a TypeScript module, and on an `en`/`vi` bundle mismatch.

### Changed
- **Contrast now meets WCAG AA everywhere it is measured.** Error text, links, muted meta, unread badges, own-bubble timestamps and the destructive button fill are retuned across all four themes; avatar initials pick white or ink from the fill colour. The theme generator checks 70 pairs per theme instead of 32, including the worst-case translucent chrome and glass backdrops, so a new theme cannot regress silently.
- **Pinch zoom is back on Android.** The viewport no longer disables user scaling, and the phone header grows instead of clipping when the system text size is raised.

### Fixed
- **Accessibility blocker: white initials on pastel avatars.** In the dark, AMOLED and midnight themes the initials measured as low as 1.67:1; they now clear 4.5:1 for every palette entry.
- **The conversation could not be scrolled with the keyboard.** The timeline is now a focusable, named scroll region with a message cursor.
- **Cached day dividers appeared as unsent messages.** A day divider restored from the timeline cache was carried into the send queue; only real local echoes are queued now.
- **The ignore list was changed before the server state was known.** A failed request could leave the local list wrong; the engine now reads the block list first.

### Security
- **Dependency advisories.** `pulldown-cmark` is updated past the quadratic wikilink parse, `async-executor` moves off its yanked release, and the new `zip` symlink-abort advisory is accepted explicitly in `deny.toml` and `.cargo/audit.toml` with the same signed-package reasoning as the other zip advisories.

## 0.3.1 (pre-release)

### Added
- **A look before an attachment goes out.** Picking, dropping or pasting a file now opens a preview: the picture or video itself, or the file's name and size, with a caption field, an emoji button and send. A batch pages through one file at a time, a caption rides on the first file only so an album does not repeat it, and closing the preview leaves the files waiting in the composer instead of losing them.
- **Mentions read as people.** A name in a message that stands for a person is drawn as a chip rather than an underlined link — in the message itself and inside a quoted one.

### Fixed
- **Files dropped into the composer never sent.** Dragging a file in and pressing Send failed with "not registered for sending" and nothing left the device. Attaching from the picker or by paste worked; drag-and-drop failed for every file type, pictures and videos included. Dropped files now send.
- **A quoted message lost its formatting.** The reply card showed the plain text of the message it quoted, so a mention or a link appeared as bare words instead of as the chip the original message has.
- **The reply card lost the quoted sender's colour.** Their colour stays on the card's spine and on the name in the header above it.

### Security
- **A dropped file is admitted because the drop really happened.** The engine reads an attachment only if the shell registered it first; drag-and-drop now registers from the operating system's own drop event, which Rust sees, instead of from a path the page names. A page cannot offer an arbitrary file on disk and have it sent.

## 0.3.0 (pre-release)

### Added
- **Find people from the quick switcher.** Typing a name now offers a People group filled from your server's user directory; Enter opens the conversation you already have with that person, or starts a new one. It searches only what the server indexes, so a server with the directory turned off returns no people.
- **A reopened room comes back where you left it.** The timeline and your scroll position are kept for the rooms you were just in, instead of reloading from the newest message.

### Changed
- **Message actions stay reachable on a long message.** The hover bar keeps the reactions that fit and collapses the rest behind an overflow that opens the full menu; it fades in rather than appearing instantly, and does not animate when reduced motion is asked for.
- **The phone's Chats and Settings tabs are centred**, and "browse public rooms" moved into the room list's "+" menu where the other add actions live.
- **Light mode has layers.** The conversation pane and the chrome no longer read as a single sheet.

### Fixed
- **Closing a dialog while a tooltip is open no longer shakes the interface.** Tooltips hide from a microtask instead of writing state while the dialog is being torn down.
- **Shared media appears while the panel is open.** A picture sent to the room shows up in Room info → Shared → Media without reopening the panel.
- **Replies read as separate surfaces.** The header, the quote card and the reply bubble are distinct, the quote card keeps its inset under the phone's tap-target rule, and a grouped run keeps the same corner treatment as an ungrouped one.
- **No notification permission error at startup.** The capability granted only the one notification command the app queries, so the console no longer logs a denial on launch.

### API-level changes
- **The tag catalogue is changed one command at a time.** `SaveTagCatalog` is gone: the engine can no longer clear or replace the whole catalogue in one call, and a future "reset my tags" has to be built deliberately from `CreateRoomTag` / `RenameRoomTag` / `ReorderRoomTags` / `DeleteRoomTag`. Nothing the user sees today changes.

## 0.2.11 (pre-release)

### Changed
- **Updating from 0.2.9 or earlier still needs a clean install.** These builds are `vn.hce.alloy`, so a device still on 0.2.9 or older updates into a fresh profile (desktop) or must reinstall (Android), as described under 0.2.10; the old `chat.alloy` data is left in place, not migrated. From 0.2.10 this is a normal in-place update.

### Fixed
- **Verification is not offered twice.** The Encryption panel reads the device's verification state the way Settings → Devices does, so a device that is already verified no longer shows a verify prompt.
- **A tag catalogue is not emptied by a failed or empty read.** A catalogue read that comes back empty no longer replaces the tags you already have; the previous list is kept and the occurrence is logged. Renaming, recolouring or moving a tag is refused when the catalogue has not been read or when the tag is not in it, and an empty catalogue is never written back.

## 0.2.10 (pre-release)

### Changed
- **The app is now `vn.hce.alloy`.** The desktop bundle identifier and the Android application id both change, so this release is a clean install: Android must uninstall the old app, and desktop starts a fresh profile. On desktop that also means a new device on the account (verify it again, or restore history from key backup); the previous `chat.alloy` data directory is left untouched, not migrated.

### Added
- **Read receipts are published, not just displayed.** Opening a room, returning to the window and sending your own message all publish a receipt for the newest message, a failed attempt is shown instead of swallowed and can be retried, and "Send and show read receipts" governs publishing as well as the ticks.
- **The phone can group rooms by tag.** A Group chip sits beside the tag chips on every layout, backed by the same sort preference as Sort → By tag.

### Fixed
- **Message actions sit with their message.** The hover toolbar is anchored to the message it acts on in all three layouts and collapses to the actions that matter instead of covering the text; file and audio tiles now carry a download control.
- **Shared media shows the picture.** When the server cannot thumbnail an image (HEIC, SVG, or no pre-generated thumbnail), Alloy shows the full file instead of a placeholder.
- **Room tags come back.** The room tags and the tag catalogue both reload from the server after a restart or a clean install, and grouping no longer renders the same tag under a second heading.
- **Live updates survive a slow interface.** Engine events keep flowing when the webview falls behind instead of stopping until the next restart.
- **One corner scale.** Message surfaces, the sender-side tail, nested cards and the composer use one documented radius scale, and own bubbles sit flush to their side of the conversation.
- **The room-list toggle stays put.** The control keeps one position whether the list is open or closed, and the closed edge still resizes it open.
- **Settings and attachments read as one surface.** The settings panel is a bounded window again, the quick switcher shows search and keyboard hints, and attachment cards no longer collapse or overflow their bubble.

## 0.2.9 (pre-release)

### Added
- **Sign in through the browser on servers with a login service.** When your homeserver delegates sign-in to a service such as MAS, onboarding now offers browser sign-in first: Alloy opens the server's own page, waits while you approve there, and enters your rooms when it completes. Your password never passes through Alloy, the wait can be cancelled, and the password form stays one click away. A failed attempt says what went wrong and offers Try again or a different server.
- **A restored session that ended says so.** If a saved session can no longer be restored, the welcome step names the server and keeps it filled in, so only the sign-in has to be repeated.

### Changed
- **The density setting changes the conversation.** Compact, Normal and Cozy now set the message rhythm and the size of avatars in the timeline instead of only being saved. Normal keeps the previous message spacing.
- **Muted text is readable in every theme.** Timestamps, the room note and secondary labels were raised to the contrast floor, and the room pane is labelled Chats at every window width.

### Fixed
- **Attachments keep a real name, type and size.** A picture picked on Android is named after its content and uploaded as the picture it is; any other file becomes `attachment.<ext>` instead of an opaque provider id. Every attachment now carries its size, so a file tile reads `2.0 KB` rather than `0 B`.
- **The tags sheet keeps its search field open on phones.** Opening the keyboard no longer closes the sheet, so a tag can be created and assigned on mobile.
- **Notes, tags and preferences stay with the account that set them.** Signing into another account on the same device no longer carries the previous account's note, tags or display preferences over.
- **Tags still show when the server cannot be reached.** The last known tag list is kept locally, so rooms keep their tags while offline.
- **A build without a reachable engine says so.** Instead of sample conversations, the app explains that it cannot reach its engine and offers a retry.
- **A crash while saving settings no longer corrupts them.** Settings are written to a temporary file and swapped in, so an interrupted write leaves the previous settings intact.

## 0.2.8 (pre-release)

### Added
- **A welcome step before sign-in.** Onboarding now opens with a short welcome — what Alloy is, that your rooms live on your own homeserver, and the two steps that follow — instead of dropping straight into fields, with a step indicator that fills as you go.
- **The room list resizes and collapses.** Drag the grip on the list's edge to set its width, or collapse it from the header to give the conversation the whole window. Both choices survive a restart, and the collapsed list keeps its scroll position while it is hidden.
- **The update dialog says what it is doing.** "What's new" now shows the update's state — available, downloading with a percentage, installing, failed, or up to date — above the release notes, with Skip offered only while the update is still a choice.

### Changed
- **One flat material replaces the frosted glass.** Window chrome is lightly transparent, the conversation is near-opaque, and glass remains only on floating layers such as dialogs, sheets and menus. The white specular sheen, the top-edge highlight, the coloured halo around your own messages and the send button's glow are gone; depth now comes from the fill, a thin rim and one soft shadow.
- **The dark theme is a slate night, not a black hole.** Surfaces moved from near-black to a slate lift, secondary text gained contrast, and the glow behind the window was cut from four bright blooms to two restrained ones. Pure black remains an option.
- **A reply reads as one message.** The quote card and the bubble beneath it share a square junction, so a reply stacks instead of looking like two round cards touching.
- **Bubbles are the default layout on every device.** Your own message is one solid colour with a rim rather than a gradient with a glow, and reaction pills sit on it with enough contrast to read at a glance.
- **The shell gives the conversation more room.** Less padding around the panes, a narrower rail and quieter headers, so the chat keeps the width.
- **Room details are read-first.** Name and topic are text until you hover the pencil, and the sections for members and shared media read as information rather than as a form to fill in.
- **The room filters are a control plus a menu.** The extra-filters chevron is a quiet icon button beside the filter switch instead of an empty fourth segment, and on phones the filters are 44 px pills on a transparent bar.
- **The Shared media switch fits its labels.** Media, Links and Files no longer stretch across a dead track.
- **Choosing a display option by hand turns Follow system appearance off**, so the switch never claims to govern a choice you just made.
- **Scrollbars are quiet and consistent** in every pane and list.
- **The keyboard shortcuts table has even row padding**, so keys and their descriptions line up.

### Fixed
- **Pictures and videos that cannot be loaded no longer leave a broken-image icon.** A thumbnail falls back to a media glyph, and a timeline picture or the viewer says it could not be loaded and offers Retry.
- **A forwarded message shows up once.** Forwarding now sends straight to the target room instead of through its send queue, so the message no longer leaves a copy stuck on "sending" beside the delivered one.
- **A draft survives leaving the room at once.** Text typed before the room's saved draft finished loading is now saved when you switch away instead of being dropped.

## 0.2.7 (pre-release)

### Added
- **Staged pictures and videos show real thumbnails.** Every picture in the composer's preview strip now shows its own image and every video its poster frame, so the strip reads at a glance instead of as a row of blank tiles. A file that cannot be previewed shows a muted file-type glyph (play, image or file) rather than an empty box. Sending is unchanged: nothing leaves the device until Send.
- **A vendored primitive layer under the Alloy theme.** Interaction-heavy controls now come from shadcn-svelte (Bits UI behaviour), vendored into `src/lib/components/ui` and kept byte-for-byte close to upstream. The settings switch and the update-download bar are the first two. The design language stays alloy-theme's: shadcn's CSS variable contract is aliased onto the generated `--alloy-*` tokens in `src/app.css`, dark mode keys off the `data-theme` attribute rather than a `.dark` class, and Tailwind's Preflight reset is deliberately not imported so `tokens.css` remains the authoritative reset. Business surfaces — shell, timeline, composer, upload strip, media view and settings — stay hand-written. See decision 0012.

### Changed
- **The settings switch and the update bar now run on those primitives.** `Toggle.svelte` and the update-download bar keep their call-site API but delegate interaction and ARIA to the vendored switch and progress components. The visible switch track and the 2 px download bar are unchanged.

### Fixed
- **The quick switcher is a real combobox for screen readers.** The highlighted room is announced through `aria-activedescendant` while focus stays in the search field, and Tab is trapped inside the palette instead of escaping to the page behind the backdrop.
- **The settings switch keeps its semantics and its touch target.** It now carries the primitive's `role="switch"` and `aria-checked` handling, and its 44 px phone hit area moved into the mobile stylesheet so the visible track stays the primitive's size.
- **The update-download bar is a real progressbar.** It exposes `aria-valuenow`, and its indeterminate state pulses instead of sitting as an empty track.
- **The upload bar stays indeterminate until the engine reports a size.** The engine emits a `0 of 0` event as soon as an upload starts; treating that as real progress froze the bar at 0% with no sweep. It now stays indeterminate until `total > 0`, so an upload never looks stuck.

## 0.2.6 (pre-release)

### Added
- **Attachments wait for Send, with a caption.** Picked, dropped or pasted files now sit in a preview strip above the message box until you send them. The text in the field becomes their caption (the first file of an album carries it), and each file can be removed first. On desktop you can drag a file onto the window to stage it — the composer lights up while a drop is in range. Nothing leaves the device without an explicit Send.

### Changed
- **The sidebar reads as one designed surface.** The search field is a full pill with its shortcut hint, the open room carries a 3 px accent bar, and the room filters sit in a bordered segmented toggle instead of loose links.
- **Global search hits are richer.** Matching messages in the sidebar now show the sender's avatar and highlight the matched words, so a hit is easy to scan before jumping to it.
- **The thread drawer opens wider.** The default width is 380 px (still resizable) so the original message and its replies have room.
- **Theme settings show their hierarchy.** Dark mode and Pure black background are indented under Follow system appearance and dimmed while the system setting governs them; a selected message-layout card now carries a check mark.

### Fixed
- **Attaching a picture no longer sends it immediately.** Files wait for your Send, so you can review them, remove one, or add a caption first.
- **Security:** the `zstd` advisories reported in wasmtime's module-cache dependency are accepted in the audit configuration with their reason. Alloy never enables that cache, so the affected compression code is never reached; the entries are dropped once wasmtime accepts `zstd` 0.14.

## 0.2.5 (pre-release)

### Added
- **Media first in the composer.** The attach menu now leads with **Photo or video** and **File**, with polls and locations one level down under **More**. On Android and iOS, **Photo or video** opens the system media chooser, so pictures and videos land in the gallery instead of a file browser; desktop gets the same action with a pictures-and-videos filter. The separate File, Poll and Location buttons on desktop are gone — one `+` button opens the tiered menu on every platform.
- **A failed picture or video offers Retry.** When a timeline picture or video cannot be loaded, its frame says so and offers a Retry button that fetches the same source again.

### Changed
- **Uploads no longer look stuck.** While the engine is still encrypting or buffering an attachment there is no byte count yet, so the upload bar now sweeps instead of sitting at 0% labelled "Starting"; a message waiting to send breathes instead of sitting still, and a media thumbnail shows a sweeping skeleton instead of a flat grey block. All three animations respect `prefers-reduced-motion`.
- **Android and Windows move to a secure webview origin.** The webview is now served over `https://tauri.localhost`, so entering credentials no longer shows the "not secure" autofill warning and password managers offer to fill the sign-in form. Because the origin changes, device-only settings kept in `localStorage` (theme choice, layout, font size, notification toggles, Enter-to-send, autostart and update toggles) reset once on upgrade; the synced preferences reload from the engine on sign-in. Only packaged builds are affected — `tauri android dev` still serves the Vite dev server over http.

### Fixed
- **The attach menu no longer looks like a stuck spinner.** The upload strip reports indeterminate progress while a send is starting, and pictures or videos that fail to load say so and offer Retry instead of an empty frame.

## 0.2.4 (pre-release)

### Added
- **Permissions screen and first-run guidance**: A dedicated Settings > Permissions screen shows what Alloy asks the system for (notifications, microphone, location, push distributor, battery optimization), what each permission is used for, and its live status. A first-run prompt helps grant required permissions before using the app, and Settings > Notifications links directly to Permissions when notifications are blocked.
- **Reaction overlay in bubbles layout**: Reaction pills now sit directly on the bottom edge of message bubbles as an overlay instead of an inline block, matching modern messenger bubble design.

### Fixed
- **Desktop: clicking a message notification opens its chat.** Notifications now carry their room. Not yet verified on desktop or Android.
- **Android: the 0.2.2 and 0.2.3 APKs had version 1 (1.0) instead of 0.2.x.** Android does not install a lower version code over an installed app, so these two could not update 0.2.1 (version code 2001). The Android build now takes the app version from `Cargo.toml`, and the release workflow stops when the signed APK's version does not match the tag. Not yet tested on a device.

## 0.2.3 (pre-release)

### Added
- **Groundwork for F-Droid.** Store listing text, icon and screenshots (`fastlane/`), and a draft build recipe with the open points in `docs/FDROID.md`. A build made with `ALLOY_DISTRIBUTION=fdroid` leaves updates to the store and skips the release-page update check. Alloy is not on F-Droid yet.

### Fixed
- **Scrolling up through a chat no longer jumps around.** Loading older messages put the view back at the top of what had just loaded, and a freshly opened chat could sit at its oldest loaded message instead of the newest. Older messages from the same day are now added without moving the message you are reading.
- **The down-arrow count no longer includes messages you already read.** Loading history while scrolled up raised the "new messages" number; it now counts only messages that arrive after the newest one you have seen.
- **Security:** the plugin sandbox (wasmtime) is updated to 49.0.4, which fixes two advisories (RUSTSEC-2026-0378 and RUSTSEC-2026-0379).

## 0.2.2 (pre-release)

### Added
- **Refresh.** A Refresh button in the chat list header (Ctrl/Cmd+R or F5 on desktop, pull the chat list down on a phone, or "Refresh" in the timeline menu) restarts the connection to your server and reloads the open chat. Your open chat, reply and half-written edit stay as they were.

### Changed
- **Messenger-style long-press on phones**: pressing and holding a message dims the conversation with a spotlight keeping the pressed message bright, floats the emoji pill directly above the bubble, and shows a bottom action bar with large Reply, Copy (or Pin/Download), Forward, and More buttons.
- **Telegram-style desktop right-click**: the reaction strip floats as a separate pill directly above the rounded menu card, with message actions reordered to match Telegram (Reply, Edit, Copy text or picture, Pin/Unpin, Download, Forward, Select, Delete).
- **Copy picture**: copying an image, sticker, or GIF from the context menu or phone action bar converts it to PNG and places it on the system clipboard.

### Fixed
- **Latest messages sometimes missing until you restart.** Alloy's sync service stayed stopped after a network or server error. It now restarts itself, with a growing pause between attempts.
- **Reactions from the long-press pill and the right-click strip did nothing.** Tapping an emoji closed the menu without reacting.
- **Android long-press tap**: lifting your finger after pressing and holding a message no longer triggers the dimmed backdrop or a menu action.
- **Android emoji search**: the results no longer vanish when the keyboard opens.
- **Android picture paste**: pictures on the clipboard are read through the app, and the attach menu offers "Picture from clipboard" when there is one.
- Reaction chips are 44 px tall on phones.

## 0.2.1 (pre-release)

### Added
- **Notifications on Android while Alloy is closed**, without Google services (ADR 0009). Works with a UnifiedPush app such as ntfy. Turn it on in Settings > Notifications > "When Alloy is closed". New messages, including ones in encrypted rooms, show who wrote and what they said (or only "New message" when Show message preview is off); tapping one opens that chat. Nothing is shown while the app is open, and turning it off removes the registration from your server.
- **An offline notice.** When the connection drops, a bar says so and Alloy checks again every few seconds; settings and tags that failed to load come back by themselves when the connection returns.
- **Paste a picture into the message box** on desktop and Android: a screenshot copied as an image, or a picture file copied in your file manager or screenshot tool (which used to paste its path as text). The picture waits above the box with a preview; press Enter or Send picture to send it, or remove it.

### Fixed
- A lost connection no longer prints the raw request address and error in the sidebar; failures to reach the server read as one plain sentence.

## 0.2.0 (pre-release)

### Added
- **Messenger and Telegram style conversations** (ADR 0008):
  - **Reactions:** hover bar on desktop; on a phone press and hold a message for a pill of your emoji beside it, or double tap to react with your first emoji. Tap or right-click a reaction to see who reacted.
  - **Reply:** swipe a message to the right on a phone; the Up arrow in an empty message box edits your last message on desktop.
  - **Seen:** one check when sent, two when someone has read it, and avatars of readers under your newest message in small rooms (setting: Show who has read your messages).
  - **Pinned messages** with a bar under the header, **Forward** to several rooms, **Select** several messages to copy, forward or delete, and **Delete for everyone** with a confirmation (moderators can delete others' messages).
  - **Jump to latest** shows how many new messages arrived, and an `@` button jumps to messages that mention you.
- **Chat list:** pin chats to the top, archive them, mark as unread, mute for 1 hour, 8 hours, 24 hours or until you turn it back on, a "more" button on hover, swipe a chat left for Mute and Archive on a phone, and unsent text shows as "Draft:" in the list and comes back when you return.
- **Search all chats:** the sidebar search also finds message text across your unencrypted rooms.
- **Media:** pictures sent together appear as one album; the viewer is a gallery (swipe or arrow keys, pinch or double tap to zoom, swipe down to close, sender and time); audio plays inline with a waveform and 1x / 1.5x / 2x speed; Android can now download media to the Downloads folder; the attach button takes several files at once.
- **Voice messages:** hold the microphone on a phone (slide left to cancel, up to lock) or click it on desktop. Voice notes from other Matrix clients play too.
- **Writing:** a formatting toolbar on selected text (and an "Aa" row on phones) with Bold, Italic, Strikethrough, Code, Spoiler, Quote and Link, plus Ctrl/Cmd shortcuts; `||spoilers||` stay blurred until clicked; `@room` pings everyone when you are allowed to.
- **Location:** send your location or share it live for 15 minutes, 1 hour or 8 hours, with a banner and Stop button; received locations show a card that opens a map in your browser. No map is loaded inside the app.
- **Safety:** sign out one or all other sessions, change a member's role, remove or ban members, report a message, and block people (Settings > Security and privacy lists and unblocks them).

### Changed
- The update prompt is a small, quiet notice above your account card instead of a bright button in an extra top bar. It never interrupts: dismiss it with the X (it returns next launch), skip a version from its menu, or keep chatting and restart whenever you like.
- Opening a picture or video fills the whole window on every platform, with the picture on the plain background.
- Pictures, videos and stickers sent without a caption sit straight on the timeline: no bubble or panel behind them, and a bare file name is no longer shown as a caption.
- Phones: tapping the message box no longer jumps the conversation to older messages when the keyboard opens.
- **Quick reactions** are yours to choose in Settings > Preferences > Reactions (synced across your devices).
- Start typing anywhere in a conversation and the text goes into the message box, no click needed.
- Read receipts are now tracked in every conversation (needed for the seen marks).
- Deleting a message asks first.

## 0.1.9 (pre-release)

### Added
- **Link previews:** messages with a link show a card (site, title, description, picture) built by your homeserver. Setting in Preferences: Off, Unencrypted rooms only (default), or All rooms. Right-click a card to open or copy the link, or hide it.
- **Download media:** a Download button in the image/video viewer and a Download entry in the message menu save the file through the system Save dialog (desktop). Android hides the action until saving to the public Downloads folder is verified.
- README rewritten for people, with a banner, screenshots, live project stats and an activity section; `scripts/readme-shots.mjs` regenerates the screenshots from the built-in demo data.

### Fixed
- The full-size image/video viewer fits the window instead of overflowing.
- Android: the web layer no longer adds the status-bar inset on top of the native one (an empty band at the top on newer WebViews); the update button sits in the Chats header on phones instead of a separate strip.
- The demo mode no longer errors when loading older messages and shows a believable conversation.

### Added
- **Search inside a chat:** the header Search button, the Details Search button and Ctrl/Cmd+F open a message search for the current room: by text and by sender (`from:name` or the From menu), filtered by All / Media / Links / Files, with highlighted matches; clicking a result jumps to the message, loading older history if needed. Encrypted rooms (which the server cannot search) are searched on this device, with a button to search older messages. The sidebar search and Ctrl/Cmd+K remain the room switcher ("Search rooms").
- **Settings sync across devices:** preferences that describe how you like the app (time format, room list options, sort, typing and event toggles, autoplay, ...) are stored in your Matrix account data and follow you to other devices; changes from another device apply live. Settings that depend on the device (message layout, font size, notifications, Enter to send, open at login, update toggles) stay on the device.
- Details panel: a bell button for the room's notification level (full labels, current level checked); **Copy ID** copies the other person's Matrix ID in a DM (the room ID otherwise); one **Shared** section with Media / Links / Files tabs.
- The room picture changes only by pressing the picture (header or Details): Replace or Remove.

### Changed
- All matrix.to "Copy link" actions (rooms, spaces, messages) are removed.
- Buttons and inputs share one control height (36px, 44px on phones), so a field and its button line up.

### Fixed
- Choosing a tag for a room from its menu now shows at once (check mark, dots, chip counts) and rolls back on failure.

## 0.1.8 (pre-release)

### Added
- **Redesign (ADR 0007):** the workspace follows the new design spec: flat docked panes with hairline borders, 68px rail, 240px list pane with All / Direct / Channels / Unread chips, a single scrolling Details panel (About, Private note, Shared media, Files, Links, Members with "View all"), 6px-radius inputs and composer, one blue accent.
- **Tiered room menu:** Mark as read, Notifications, Tags, Room settings, Copy, Leave. Hovering Notifications, Tags, Room settings or Copy opens a small menu beside it. The Tags menu is scrollable, has a search field, and typing a new name offers "Create tag" (Enter). There is no "Open" entry any more.
- **No native right-click menus anywhere.** Every surface has our own quick menu: tag chips (rename, colour, move, delete), filter chips, sort button, space rail, chat header, composer buttons, timeline background, and text fields (Cut/Copy/Paste/Select all), links and selections.
- **Emoji picker:** category tabs, search, recently used, skin tones, keyboard navigation; used by the composer and by reactions.
- **Updates:** automatic check every 6 hours (toggle), automatic download (toggle, desktop), native changelog dialog with the release notes ("View on GitHub" stays available), an "Update" button in a slim title strip that becomes "Restart to apply update" after the download.

### Fixed
- A room you read stays read after a restart (read marks are stored on the device).
- Manage tags opens Settings directly on the Tags page.
- Buttons and filter chips are full-size touch targets on phones.

## 0.1.7 (pre-release)

### Added
- **Custom room tags** (ADR 0006): define your own tags (name, colour, order) in Settings > Tags, toggle them from a room's menu, filter the room list by a tag and sort it by activity, name, unread or tag. Tags are standard Matrix room tags (`u.<id>`), so other clients see them; the catalogue syncs through account data. New commands `GetTagCatalog`, `SaveTagCatalog`, `SetRoomTag`, `DeleteRoomTag`.
- Replies show a proper quote (sender name, two-line excerpt) above the text in every layout; clicking it jumps to the original message when it is loaded.
- GitHub release pages now list highlights, the commits since the previous version grouped by type, and a compare link (`scripts/release-notes.sh`).

### Changed
- One members UI: the separate members sidebar is gone; the header people button opens Room info > Members.
- Dropdowns and text boxes use our own controls instead of the browser's (`Select`, `TextField`, `TextArea`); enforced by a test.
- Settings are platform-aware: phones no longer show the Keyboard page or Enter-to-send, Android no longer shows "open at login", the Sidebar page becomes "Chat list" on phones.

### Fixed
- Hovering a message in the bubbles layout no longer makes it grow and push the messages below it.
- The unread badge no longer stays on after you have read a room (a stale server counter is ignored once you have read the room, until something newer arrives).
- Text areas no longer show the browser's resize grip.

## 0.1.6 (pre-release)

### Fixed
- Help & About: the Updates row no longer scatters its status text and buttons across the card. Status and actions share one column aligned to the same right edge as the other values, with the label on the first line; the "Check for updates" button is outlined, and the source link is a 44 px target on phones.
- Buttons use the app font instead of the browser's default button font.
- The phone E2E audit now covers Help & About.

## 0.1.5 (pre-release)

### Documentation
- README rewritten for the current state (what works, roadmap, install, development, architecture, doc index); `apps/alloy/README.md` replaces the template text.
- `docs/PLAN.md`: decisions D11 to D14 (layout, functional settings, mobile shell, advisory and release policy), P1 marked complete with the shipped v0.1.x, P2 status, and a roadmap section (what changed against the plan, now, next, later).

### Security / CI
- GitHub Actions moved off the deprecated Node 20 runtime: `actions/checkout` v7, `setup-node` v7, `setup-java` v6, `pnpm/action-setup` v6, `upload-artifact` v7.
- The daily audit runs `cargo audit` and `cargo deny` directly instead of `rustsec/audit-check`, which opened one GitHub issue per advisory (including ones deliberately accepted in `deny.toml` / `.cargo/audit.toml`). A new or unaccepted advisory now fails the job instead.

### Fixed
- Rooms now load their older history by themselves when the newest messages do not fill the screen (and when the window grows), instead of showing only the latest few messages until you could scroll.
- The unread badge clears once a room is read: the newest message counts as read as soon as it is on screen (opening the room, a message arriving while you are at the bottom, returning to the window), and the room list uses the client-computed unread counts, which drop the moment the read receipt is sent, instead of homeserver counters that can stay stale.

## 0.1.4 (pre-release)

### Changed
- Phones get a real mobile UI (ADR 0005): bottom tab bar, one screen at a time, full-screen room info/members/thread/settings pages, bottom sheets for dialogs and menus, long-press message actions, a Send button, 44px touch targets, bubbles by default.

### Fixed
- The page no longer scrolls or bounces on phones; only lists scroll.
- Long room names no longer run under the header buttons; the composer placeholder stays on one line.

## 0.1.3 (pre-release)

### Added
- Settings that configure behaviour (ADR 0004): Account (display name, avatar), Devices, Security & Privacy (typing notifications, clear media cache), Encryption (session keys, recovery), Appearance (message layout Modern/Bubbles/IRC, font size, time format, big emoji, theme), Notifications (server push rules, desktop notifications, per-room levels), Preferences (Enter to send, typing, join/leave and profile events, autoplay, open at login), Keyboard reference, Sidebar (previews, sections, People, Home scope).
- Desktop and Android notifications when a room that notifies gets new messages.
- Typing indicator, readable state events ("alice joined", "bob renamed the room").
- Room notification level in the room menu (default, all, mentions, mute).
- Room info panel (click the room title): name, topic and picture editing when permitted, a private per-room note, and Media, Files, Links and Members tabs (#28).
- Profile card for any user: from names, avatars, members and `matrix.to` mention links, with Message and Copy ID.
- Right-click menus on rooms (open, mark read, details, rename, picture, note, copy link/ID, leave), messages and members; long-press and the Menu key also open them.
- Resizable sidebar and side panels (drag, arrow keys, double-click to reset); widths are remembered.
- Tooltips for every labelled control, shown on hover and keyboard focus, enforced by a static audit test.
- Engine commands: `SetRoomName/Topic/Avatar`, `GetRoomNote/SetRoomNote`, `MarkRoomRead`, `GetUserProfile`, `StartDirectMessage`, `GetRoomMedia`.

### Changed
- Settings pages are reorganised after Element's: User settings, App settings, Info.

### Fixed
- Android: entering a server and pressing Continue no longer closes the app. The HTTP stack's platform certificate verifier aborted the process on Android; Alloy now trusts the system certificate store directly (also used by the update check).
- Senders no longer show as raw Matrix IDs: room members are fetched for every timeline and names fall back to the ID's local part.
- One layout rhythm (16px gutters, 48px headers) across chat, sidebar, panels, composer and settings; settings title rows line up.
- Public room directory rows keep the Join button aligned when a room name is long; the rail's Home entry is an icon; the search hint shows Cmd K on macOS.

## 0.1.2 (pre-release)

### Fixed
- macOS: the app bundle is now ad-hoc signed as a whole. 0.1.1 only had the linker's signature on the binary, so Gatekeeper reported "Alloy.app is damaged" on downloaded builds. It now shows the normal unidentified-developer prompt; notarization still needs an Apple Developer ID (#51).

## 0.1.1 (pre-release)

First build with in-app updates: installs of 0.1.0 have no updater and need a manual install of this version.

### Added
- In-app updates: desktop apps download, verify (minisign) and install new releases from Settings > About or the startup banner; Android tells you a newer release exists and opens its page (#51).
- Threads: thread panel with a thread-scoped composer, summary chips on thread roots, `SubscribeThread` and `in_thread_root` in the engine protocol (#27).
- Public room directory: browse and join rooms through `SearchPublicRooms` (#28).

- Polls (MSC3381): create, vote, end and live results in the timeline (#30).

### Security
- Dependency advisories: `cargo update` cleared the yanked `inout`; `deny.toml` and `.cargo/audit.toml` now check unmaintained and unsound crates too, with every accepted exception listed with its reason (transitive crates from tauri, matrix-sdk, keyring and tauri-plugin-updater), so any new advisory fails CI.
Findings from the threat-model review (#37):
- Desktop secrets were never persisted: the `keyring` crate had no backend enabled and used an in-memory mock. macOS, Windows and Linux backends are now enabled and the store fails closed; Linux falls back to an owner-only file when no Secret Service is running.
- A transient keychain error no longer overwrites the store passphrase; secrets are removed on logout, failed login and account replacement; the secrets file is created 0600 from the start.
- `SendAttachment` only accepts files the user picked (path allowlist); the unused local `GetMedia` source is gone.
- The dev bridge requires a token and a loopback Origin.
- Plain-http homeservers are refused except loopback and the Android emulator host.
- Decrypted media cache is cleared on logout and created owner-only.
- CSP gains `base-uri`/`form-action`/`object-src`; opener permissions are minimal; Android backups are disabled; release builds no longer read themes from the working directory; the HTML sanitizer drops `data-*`/`aria-*` and has tests.

### Fixed
- Android: attachments picked from content:// URIs are copied to the app cache before upload (#72); the device behaviour is unverified.
- Android: sessions are kept across restarts (secrets file in app-private storage; the keyring has no Android backend).
- Android: content respects status/gesture bars and the soft keyboard; Back closes dialogs, settings sections and chats before leaving the app.
- Phones: settings is a section list that drills into one section; the members panel starts closed on narrow screens and can be closed.

### Changed
- Android nightly and release builds ship a stripped, signed release APK (72 MB) instead of a debug APK (453 MB).

## 0.1.0 (pre-release)

First functioning desktop build. Installers are unsigned; the Android APK is debug-signed arm64 until a release keystore is configured.

### Added
- Rust engine (`alloy-engine`) over matrix-sdk 0.19 with sliding sync: server discovery, password login, session restore, multi-account index, logout.
- Rooms and timeline: room list with filters and search, invites, create/join, local echo, reply, edit, delete, reactions, read receipts, typing, back-pagination.
- End-to-end encryption: encrypted rooms, recovery key, cross-signing, emoji (SAS) device verification, encrypted media.
- Authenticated media download with cache, attachments, thumbnails.
- Svelte 5 UI in a Discord-style layout (ADR 0002): space rail, room sidebar with a user panel, flat message rows with avatars and per-user name colours, members panel, rounded composer with markdown, emoji, `@mention` autocomplete and upload progress, media lightbox, command palette (Ctrl+K). Theme, security and advanced options live in a settings menu.
- Room members, room details, attachment upload progress and space membership commands in the engine protocol.
- JSON theme packages compiled to CSS tokens (`gen-css`).
- Loopback WebSocket bridge (`alloy-bridge`) and full-stack E2E against Synapse.
- Tauri 2 desktop shell (macOS, Windows, Linux) and Android arm64 build.

### Known gaps
- OIDC login (#65).
- Release-build budgets (#69): idle memory 205 MB vs the 150 MB budget and a slow first cold start (3.4 s p95 vs 2.0 s) were measured on macOS arm64; time-to-first-room-list is not measured yet.
- Accessibility audit (#36) and real low-end Android measurements (#26) pending.
- No code signing or notarization; the updater signature key is not configured.
