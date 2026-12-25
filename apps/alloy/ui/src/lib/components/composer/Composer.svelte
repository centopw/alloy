<script lang="ts">
  import { timelineStore } from '$lib/stores/timeline.svelte';
  import { draftsStore } from '$lib/stores/drafts.svelte';
  import { roomsStore, roomTitle } from '$lib/stores/rooms.svelte';
  import { client } from '$lib/ipc';
  import { prefs } from '$lib/stores/prefs.svelte';
  import Icon from '$lib/icons/Icon.svelte';
  import {
    File,
    Image,
    ImagePlus,
    List,
    ListIndentDecrease,
    ListIndentIncrease,
    ListOrdered,
    Maximize2,
    Pencil,
    Play,
    Plus,
    Paperclip,
    Reply,
    Send,
    Smile,
    Type,
    X
  } from '$lib/icons';
  import { pushBack } from '$lib/platform/backstack';
  import { releaseMedia } from '$lib/platform/releaseMedia';
  import { handleModalTabKey } from '$lib/platform/focusTrap';
  import { shortcutLabel } from '$lib/platform/shortcuts';
  import {
    canPickFiles,
    importPastedImagePath,
    isTauriRuntime,
    looksLikeFilePath,
    pastedImageFiles,
    pastedImageName,
    pickFiles,
    pickMediaFiles,
    savePastedImage,
    takeDroppedAttachments
  } from '$lib/platform/files';
  import { nativeClipboardHasImage, nativeClipboardImage } from '$lib/platform/clipboardImage';
  import { splitByUploadCap, stageFile, stagePictureFromPath, type StagedPicture } from './stageHelper';
  import { formatBytes } from '$lib/content/format';
  import { isVoiceMessagesSupported } from '$lib/platform/capabilities';
  import VoiceRecorder from './VoiceRecorder.svelte';
  import { contextmenu } from '$lib/platform/contextmenu';
  import { composerFieldAria } from '$lib/platform/composerA11y';
  import { viewport } from '$lib/stores/viewport.svelte';
  import { contextMenu, type MenuItem } from '$lib/stores/contextmenu.svelte';
  import { emojiPicker } from '$lib/stores/emojiPicker.svelte';
  import { stickerPanel } from '$lib/stores/stickerPanel.svelte';
  import { tick, untrack } from 'svelte';
  import type { RoomMemberDto } from '$lib/generated/index.js';
  import { membersStore, memberLabel } from '$lib/stores/members.svelte';
  import { displayNameFor } from '$lib/platform/names';
  import { getUserColorValue } from '$lib/identity/userColor';
  import {
    activeMention,
    MENTION_LIMIT,
    mentionOptionId,
    rankMembers,
    type ActiveMention
  } from '$lib/stores/mentions';
  import MentionPicker from './MentionPicker.svelte';
  import AttachmentPreview from './AttachmentPreview.svelte';
  import FormatToolbar from './FormatToolbar.svelte';
  import { wrapKindForKey, wrapSelection, type WrapKind, type WrapResult } from '$lib/content/markdownWrap';
  import { continueList, indentLines, toggleListLines, type ListKind } from '$lib/content/listEdit';
  import { Button, Modal, TextField } from '../common';

  import { t } from '$lib/i18n';
  interface Props {
    roomId: string;
  }
  let { roomId }: Props = $props();
  const pickerId = $props.id();

  const capabilities = $derived(
    roomsStore.capabilitiesFor(roomsStore.rooms.find((r) => r.id === roomId)?.account_id ?? '')
  );

  let text = $state('');
  let field: HTMLTextAreaElement | undefined = $state();
  let surface: HTMLDivElement | undefined = $state();
  let multiline = $state(false);
  let expanded = $state(false);
  const expandShortcut = shortcutLabel('Shift+E');
  let mention = $state<ActiveMention | null>(null);
  // Key (`start:query`) of a mention dismissed with Escape; it reopens once the query changes.
  let mentionDismissed = $state<string | null>(null);
  let mentionIndex = $state(0);
  let typing = false;
  let typingTimer: ReturnType<typeof setTimeout> | undefined;

  const replying = $derived(capabilities?.replies === true ? timelineStore.replyTo : null);
  const editing = $derived(capabilities?.edit === true ? timelineStore.editing : null);
  const composing = $derived(!!(replying || editing));
  /** Owner of the message being quoted; empty while editing, which has no sender to name. */
  const quoteUserId = $derived(replying?.sender ?? '');
  const quoteName = $derived(
    quoteUserId
      ? displayNameFor(
          quoteUserId,
          replying?.sender_display_name,
          membersStore.displayNameOf(roomId, quoteUserId)
        )
      : ''
  );
  const quoteColor = $derived(
    quoteUserId ? getUserColorValue(quoteUserId) : 'var(--alloy-color-border-prominent)'
  );

  // Picked, dropped or pasted files wait here until the user sends them, and the composer text
  // becomes their caption. Nothing leaves the device without an explicit Send.
  let staged = $state<StagedPicture[]>([]);
  /** The most this chat's network accepts in one attachment, or null while it is unknown. */
  const maxUploadBytes = $derived(capabilities?.max_upload_bytes ?? null);
  // The preview modal opens on demand when clicking an item in the inline staging strip.
  let previewOpen = $state(false);
  // Staged attachments are sendable on their own.
  const canSend = $derived(text.trim().length > 0 || staged.length > 0);
  /** The microphone stands in for Send while there is nothing to send (not while editing). */
  let recording = $state(false);
  const canRecord = $derived(
    capabilities?.voice === true && !editing && !canSend && isTauriRuntime() && isVoiceMessagesSupported()
  );

  // Formatting: a floating toolbar over a selection on desktop, an "Aa" row on phones, plus shortcuts.
  // The expanded editor already puts FormatToolbar in its top bar, so hide the floating duplicate.
  let selected = $state(false);
  let formatOpen = $state(false);
  let linkOpen = $state(false);
  let linkUrl = $state('');
  let linkRange = { start: 0, end: 0 };
  const showFormat = $derived(!expanded && !recording && (viewport.isPhone ? formatOpen : selected));

  function syncSelection() {
    selected = !!field && field.selectionEnd > field.selectionStart;
  }

  async function applyEdit(r: WrapResult) {
    if (!field) return;
    const prev = text;
    let applied = false;
    if (prev !== r.text && typeof document.execCommand === 'function') {
      // Replace only the changed span via execCommand so native undo (Cmd/Ctrl+Z) stays intact.
      let prefix = 0;
      const minLen = Math.min(prev.length, r.text.length);
      while (prefix < minLen && prev[prefix] === r.text[prefix]) prefix++;
      let suffix = 0;
      while (
        suffix < minLen - prefix &&
        prev[prev.length - 1 - suffix] === r.text[r.text.length - 1 - suffix]
      ) {
        suffix++;
      }
      field.focus();
      field.setSelectionRange(prefix, prev.length - suffix);
      const inserted = r.text.slice(prefix, r.text.length - suffix);
      applied = document.execCommand(inserted ? 'insertText' : 'delete', false, inserted);
      if (applied && field.value !== r.text) applied = false;
    }
    if (!applied || text !== r.text) {
      text = r.text;
    }
    await tick();
    field.focus();
    field.setSelectionRange(r.start, r.end);
    syncSelection();
    syncMention();
    onInput();
  }

  async function applyWrap(kind: WrapKind, url = '', range?: { start: number; end: number }) {
    if (!field) return;
    const r = wrapSelection(text, range?.start ?? field.selectionStart, range?.end ?? field.selectionEnd, kind, url);
    await applyEdit(r);
  }

  function onWrap(kind: WrapKind) {
    if (kind !== 'link') return void applyWrap(kind);
    linkRange = { start: field?.selectionStart ?? 0, end: field?.selectionEnd ?? 0 };
    linkUrl = 'https://';
    linkOpen = true;
  }

  function confirmLink() {
    const url = linkUrl.trim();
    linkOpen = false;
    if (url && url !== 'https://') void applyWrap('link', url, linkRange);
    else field?.focus();
  }

  function onToggleList(kind: ListKind) {
    if (!field) return;
    const r = toggleListLines(text, field.selectionStart, field.selectionEnd, kind);
    void applyEdit(r);
  }

  function onIndent(direction: 'indent' | 'outdent') {
    if (!field) return;
    const r = indentLines(text, field.selectionStart, field.selectionEnd, direction);
    if (r) void applyEdit(r);
    else field.focus();
  }

  let dock: DOMRect | undefined;
  let animations: Animation[] = [];
  let closing = false;
  let collapseSelection = { start: 0, end: 0 };

  function cancelMotion() {
    for (const animation of animations) animation.cancel();
    animations = [];
    closing = false;
  }

  function animateEditor(opening: boolean) {
    if (!surface?.animate || !dock || !field) return;
    const tokens = getComputedStyle(document.documentElement);
    const duration = parseFloat(tokens.getPropertyValue(
      opening ? '--alloy-motion-duration-slow' : '--alloy-motion-duration-normal'
    ));
    if (!duration) return;
    const easing = tokens.getPropertyValue(
      opening ? '--alloy-motion-easing-enter' : '--alloy-motion-easing-ease-in-out'
    ).trim() || 'linear';
    const box = surface.getBoundingClientRect();
    const radius = getComputedStyle(surface).borderBottomLeftRadius || '0px';
    const edges = [dock.top - box.top, box.right - dock.right, box.bottom - dock.bottom, dock.left - box.left];
    const inset = `inset(${edges.join('px ')}px round ${radius})`;
    const full = `inset(0 round ${radius})`;
    const options = { duration, easing };
    const clip = surface.animate({ clipPath: opening ? [inset, full] : [full, inset] }, options);
    animations = [clip];
    for (const child of surface.querySelectorAll('.expanded-toolbar, textarea')) {
      animations.push(child.animate({ opacity: opening ? [0.6, 1] : [1, 0.6] }, options));
    }
    // Interrupted clips and fades reject their finished promises.
    for (const animation of animations) void animation.finished.catch(() => {});
    return clip;
  }

  function openExpanded() {
    if (recording || (expanded && !closing)) return;
    cancelMotion();
    formatOpen = false;
    if (!expanded) dock = field?.parentElement?.getBoundingClientRect();
    const start = field?.selectionStart ?? text.length;
    const end = field?.selectionEnd ?? text.length;
    expanded = true;
    void tick().then(() => {
      if (!field || !expanded || closing) return;
      field.style.height = '';
      field.focus();
      field.setSelectionRange(start, end);
      animateEditor(true);
    });
  }

  function collapseEditor() {
    if (!expanded || closing) return;
    cancelMotion();
    collapseSelection = { start: field?.selectionStart ?? text.length, end: field?.selectionEnd ?? text.length };
    const clip = animateEditor(false);
    if (!clip) return finishCollapse();
    closing = true;
    void clip.finished.then(() => {
      if (animations[0] === clip) finishCollapse();
    }, () => {}); // A new toggle cancelled this collapse.
  }

  function finishCollapse() {
    expanded = false;
    void tick().then(() => {
      if (!field) return;
      resize();
      field.focus();
      field.setSelectionRange(collapseSelection.start, collapseSelection.end);
    });
  }

  $effect(() => {
    if (expanded) return cancelMotion;
  });

  // On phones the expanded editor is a full-screen sheet, so system Back collapses it.
  $effect(() => {
    if (!expanded || !viewport.isPhone) return;
    return pushBack(() => collapseEditor());
  });

  // Voice recording takes over the inline field; leave expanded mode if recording starts.
  $effect(() => {
    if (recording && expanded) expanded = false;
  });
  const roomName = $derived.by(() => {
    const active = roomsStore.active;
    return active && active.id === roomId ? roomTitle(active) : null;
  });
  // Desktop with Enter as newline states the send shortcut; phones have a Send button and need no hint.
  const hintSend = $derived(!viewport.isPhone && !prefs.enterToSend);
  const placeholder = $derived.by(() => {
    // Phones keep the short placeholder: the room hint is wider than the one-line field, wrapped
    // into the rounded rim and its second line was clipped by it. The field's aria-label still
    // says "Message" either way, so nothing is lost to a screen reader.
    const base =
      roomName && !viewport.isPhone
        ? t('chat-composer-placeholder-room', { room: roomName })
        : t('chat-composer-placeholder');
    return hintSend ? t('chat-composer-placeholder-shortcut', { base }) : base;
  });
  const fieldLabel = $derived(hintSend ? t('composer-message-press-ctrl-enter-or-cmd-enter-to-send') : t('composer-message'));
  const mentionKey = (m: ActiveMention) => `${m.start}:${m.query}`;
  const candidates = $derived(
    mention
      ? rankMembers(membersStore.membersOf(roomId), mention.query, MENTION_LIMIT).slice(0, MENTION_LIMIT)
      : []
  );
  const pickerOpen = $derived(
    mention !== null && candidates.length > 0 && mentionKey(mention) !== mentionDismissed
  );
  const highlighted = $derived(Math.min(mentionIndex, Math.max(candidates.length - 1, 0)));
  // A plain multi-line text field until the mention listbox opens; then the full combobox contract.
  const fieldAria = $derived(
    composerFieldAria({
      open: pickerOpen,
      pickerId,
      activeOptionId: pickerOpen ? mentionOptionId(pickerId, highlighted) : null
    })
  );

  let preEditDraft: string | null = null;
  let wasEditing = false;

  // Entering edit mode prefills the field with the original text.
  $effect(() => {
    const e = editing;
    if (e && e.content.kind === 'TextMessage') {
      if (!wasEditing) preEditDraft = untrack(() => text);
      wasEditing = true;
      text = e.content.data.body;
      field?.focus();
      void tickResize();
    } else {
      wasEditing = false;
    }
  });

  // Whether this room's saved draft has been read; typing is only saved after that, so an empty
  // field never overwrites a draft that has not loaded yet.
  let draftReady = $state(false);

  async function restoreDraft(id: string) {
    const draft = await draftsStore.load(id);
    if (roomId !== id) return;
    if (draft && text === '' && !editing) {
      text = draft.text;
      void tickResize();
    }
    draftReady = true;
  }

  // Switching rooms starts with that room's draft (or a clean composer) and loads its members for mentions.
  // Leaving a room saves its draft at once.
  $effect(() => {
    const id = roomId;
    cancelTypingLocal();
    text = '';
    multiline = false;
    expanded = false;
    staged = [];
    draftReady = false;
    preEditDraft = null;
    wasEditing = false;
    untrack(() => emojiPicker.close());
    mention = null;
    mentionDismissed = null;
    untrack(() => void tickResize());
    // Without loaded members the picker stays empty; sending is unaffected.
    // Untracked: the cache read inside must not make members arriving later wipe the draft.
    untrack(() => void membersStore.loadMembers(roomId).catch(() => {}));
    untrack(() => void restoreDraft(id));
    return () => {
      cancelTypingLocal(true);
      if (untrack(() => editing)) return;
      const typed = untrack(() => text);
      const replyTo = untrack(() => replying?.event_id ?? null);
      // Typed before the stored draft finished loading, the debounce never saw a ready draft;
      // flush it directly so leaving the room at once does not lose it. An empty field still
      // leaves an unloaded draft alone.
      if (!untrack(() => draftReady)) {
        if (typed) void draftsStore.flush(id, typed, replyTo);
        return;
      }
      draftsStore.flushPending(id, typed, replyTo);
    };
  });

  // The text of an unsent message is kept per room, shortly after typing stops.
  $effect(() => {
    const current = text;
    const id = roomId;
    if (editing || !draftReady) return;
    untrack(() => draftsStore.save(id, current, replying?.event_id ?? null));
  });

  // Typing notices follow the account's capability and the sendTyping preference. When either is
  // off nothing is sent, and any local typing timer or flag is dropped without a network call.
  const typingEnabled = $derived(capabilities?.typing === true && prefs.sendTyping);

  let typingRoom = '';
  let typingRetryCount = 0;
  function setTyping(on: boolean, targetRoom = roomId) {
    if (!typingEnabled && on) return;
    if (typing === on && on) return;
    typing = on;
    typingRoom = targetRoom;
    if (!on) { typingRetryCount = 0; }
    void client.invoke({ action: 'SetTyping', params: { room_id: targetRoom, typing: on } }).catch(() => {
      if (on && typingRoom === targetRoom && typingRetryCount++ < 2) {
        clearTimeout(typingTimer);
        typingTimer = setTimeout(() => setTyping(true, targetRoom), 500);
      }
    });
  }

  function cancelTypingLocal(send = false) {
    clearTimeout(typingTimer);
    typingTimer = undefined;
    const oldRoom = typingRoom;
    const wasTyping = typing;
    typing = false;
    typingRetryCount = 0;
    if (send && wasTyping) void setTyping(false, oldRoom);
  }

  $effect(() => {
    if (!typingEnabled) cancelTypingLocal();
  });

  function onInput() {
    resize();
    if (!typingEnabled) return;
    if (!text.trim()) return setTyping(false);
    if (!typing) setTyping(true);
    clearTimeout(typingTimer);
    typingTimer = setTimeout(() => setTyping(false, typingRoom), 4000);
  }

  // Opens, moves or closes the suggestion popup for the `@` token ending at the caret.
  function syncMention() {
    const next = field ? activeMention(text, field.selectionStart) : null;
    if (next && (!mention || mentionKey(next) !== mentionKey(mention))) mentionIndex = 0;
    mention = next;
  }

  function onFieldInput() {
    syncMention();
    onInput();
  }

  function onFieldKeyup(e: KeyboardEvent) {
    if (e.key.startsWith('Arrow') || e.key === 'Home' || e.key === 'End') syncMention();
  }

  function dismissMention() {
    if (mention) mentionDismissed = mentionKey(mention);
  }

  /** Writes `@label ` over the given range and leaves the caret just after it, still in the field. */
  function insertMentionText(start: number, end: number, label: string) {
    const insert = `@${label} `;
    text = text.slice(0, start) + insert + text.slice(end);
    void tick().then(() => {
      field?.focus();
      field?.setSelectionRange(start + insert.length, start + insert.length);
      resize();
    });
    onInput();
  }

  // Replaces the `@query` token at the caret with the member's label and records whom it points at.
  function pickMention(member: RoomMemberDto) {
    if (!field) return;
    const caret = field.selectionStart;
    const active = activeMention(text, caret);
    mention = null;
    if (!active) return;
    insertMentionText(active.start, caret, memberLabel(member));
  }

  /**
   * Adds a mention of a user picked outside the composer (the user profile card's Mention button) at
   * the caret. The room's display name wins; an unknown member still gets their localpart.
   */
  function insertMentionAtCaret(userId: string): boolean {
    if (!field) return false;
    const label = membersStore.displayNameOf(roomId, userId)?.trim() || displayNameFor(userId);
    insertMentionText(
      field.selectionStart ?? text.length,
      field.selectionEnd ?? text.length,
      label
    );
    return true;
  }

  // The chrome around the composer reaches it through the module-level `insertMention` below.
  $effect(() => {
    mentionInserter = insertMentionAtCaret;
    return () => {
      if (mentionInserter === insertMentionAtCaret) mentionInserter = null;
    };
  });

  function resize() {
    if (!field || expanded) return;
    field.style.height = 'auto';
    const contentHeight = field.scrollHeight;
    field.style.height = `${Math.min(contentHeight, 160)}px`;
    if (!text) {
      multiline = false;
      return;
    }
    if (text.includes('\n')) {
      multiline = true;
      return;
    }
    const style = getComputedStyle(field);
    const lineHeight = parseFloat(style.lineHeight);
    const padY = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    const borderY = parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth);
    if (Number.isFinite(lineHeight) && lineHeight > 0) {
      const singleLine = Math.max(lineHeight + padY + borderY, parseFloat(style.minHeight) || 0);
      multiline = contentHeight > singleLine + lineHeight * 0.5;
    } else {
      multiline = false;
    }
  }

  // Re-check line wrapping whenever the textarea's width changes (window resize, sidebar drag, rotation).
  $effect(() => {
    const el = field;
    if (!el || typeof ResizeObserver === 'undefined') return;
    let lastWidth = el.clientWidth;
    const ro = new ResizeObserver(() => {
      if (el.clientWidth === lastWidth) return;
      lastWidth = el.clientWidth;
      resize();
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  async function submit() {
    // Attachments waiting in the strip are what this send is about; the text becomes their caption.
    if (staged.length > 0 && !editing) {
      await sendStaged();
      return;
    }
    if (!canSend) return;
    const body = text;
    const wasExpanded = expanded;
    text = '';
    preEditDraft = null;
    mention = null;
    if (wasExpanded) expanded = false;
    clearTimeout(typingTimer);
    setTyping(false);
    await tickResize();
    if (wasExpanded) field?.focus();
    await timelineStore.send(body);
  }

  async function tickResize() {
    await tick();
    resize();
  }

  function dropPreviews(items: StagedPicture[]) {
    for (const item of items) if (item.preview) URL.revokeObjectURL(item.preview);
  }

  /** Says why files were turned away: the chat's cap, and how far over the largest one was. */
  function reportOverUploadLimit(refused: StagedPicture[]) {
    const size = Math.max(...refused.map((item) => item.size ?? 0));
    timelineStore.setMessage(
      t('composer-attachment-over-limit', {
        count: refused.length,
        size: formatBytes(size),
        limit: formatBytes(maxUploadBytes ?? 0),
      }),
      true
    );
  }

  /** Adds the freshly staged files the chat accepts and turns the oversized ones away. */
  async function acceptStaged(items: StagedPicture[]) {
    const { accepted, refused } = splitByUploadCap(items, maxUploadBytes);
    for (const item of refused) dropPreviews([item]);
    staged.push(...accepted);
    if (refused.length > 0) reportOverUploadLimit(refused);
    if (accepted.length > 0) await focusAfterStaging();
  }

  function unstage(path: string) {
    dropPreviews(staged.filter((item) => item.path === path));
    staged = staged.filter((item) => item.path !== path);
  }

  /** Clears the composer draft after an attachment batch consumes it as a caption. */
  function clearCaption() {
    if (!text) return;
    text = '';
    mention = null;
    void tickResize();
  }

  /** Moves focus into the inline composer field once staged items settle in the DOM. */
  async function focusAfterStaging() {
    await tick();
    if (!previewOpen) field?.focus();
  }

  /**
   * Sends the staged attachments. `captionOverride` is what the preview modal typed; without it the
   * composer text rides along, which is what the strip and Enter have always done. The caption goes
   * on the first file only so an album does not repeat it.
   */
  async function sendStaged(captionOverride?: string) {
    // The cap can arrive after a file was staged (capabilities load with the account), so Send
    // re-checks: nothing is queued that the engine would refuse once bytes start moving.
    const { accepted: items, refused } = splitByUploadCap(staged, maxUploadBytes);
    if (refused.length > 0) reportOverUploadLimit(refused);
    if (items.length === 0) return;
    const caption = (captionOverride ?? text).trim();
    const wasExpanded = expanded;
    // The refused files stay staged so the user can remove them; only the accepted batch leaves.
    staged = refused;
    if (wasExpanded) expanded = false;
    if (captionOverride === undefined) clearCaption();
    if (wasExpanded) {
      await tickResize();
      field?.focus();
    }
    for (const [index, item] of items.entries()) {
      await timelineStore.sendFile(item.path, null, index === 0 && caption ? caption : null);
    }
    dropPreviews(items);
  }

  /** Adds picked or dropped files to the inline staging strip; pictures and videos get a thumbnail. */
  async function stagePaths(paths: string[]) {
    const fresh: StagedPicture[] = [];
    for (const path of paths) {
      if (staged.some((item) => item.path === path) || fresh.some((item) => item.path === path)) continue;
      fresh.push(await stageFile(path));
    }
    if (fresh.length > 0) await acceptStaged(fresh);
  }

  /**
   * Stages a desktop drop. The shell registers the files it saw in the real drag-and-drop event and
   * hands their paths back, so a dropped file is sendable instead of failing the engine's allowlist
   * when the user presses Send.
   */
  async function stageDropped(dropped: number) {
    let paths: string[];
    try {
      paths = await takeDroppedAttachments();
    } catch (err) {
      timelineStore.setError(err);
      return;
    }
    if (paths.length === 0 && dropped > 0) {
      timelineStore.setMessage(t('composer-drop-was-not-accepted'), true);
      return;
    }
    await stagePaths(paths);
  }

  $effect(() => () => dropPreviews(staged));

  // An emptied batch has nothing left to preview.
  $effect(() => {
    if (previewOpen && staged.length === 0) previewOpen = false;
  });

  // Desktop drops come through Tauri's own event: the webview hides the dropped files' real paths from
  // the page. They join the same preview strip as picked files, so nothing is sent without a Send.
  let dropActive = $state(false);
  $effect(() => {
    if (!isTauriRuntime()) return;
    let dispose: (() => void) | undefined;
    let cancelled = false;
    void (async () => {
      try {
        const { getCurrentWebview } = await import('@tauri-apps/api/webview');
        const off = await getCurrentWebview().onDragDropEvent((event) => {
          const payload = event.payload;
          if (payload.type === 'enter' || payload.type === 'over') dropActive = true;
          else if (payload.type === 'leave') dropActive = false;
          else if (payload.type === 'drop') {
            dropActive = false;
            void stageDropped(payload.paths?.length ?? 0);
          }
        });
        if (cancelled) off();
        else dispose = off;
      } catch {
        // A shell without the drag-drop event simply never highlights the composer.
      }
    })();
    return () => {
      cancelled = true;
      dispose?.();
    };
  });

  async function stageFromClipboard() {
    const rawPath = nativeClipboardImage();
    if (!rawPath) return;
    try {
      const picture = await stagePictureFromPath(rawPath);
      if (picture) await acceptStaged([picture]);
    } catch (err) {
      timelineStore.setError(err);
    }
  }

  async function onPaste(e: ClipboardEvent) {
    if (!canPickFiles()) return;
    const pictures = pastedImageFiles(e.clipboardData);
    if (pictures.length > 0) {
      e.preventDefault();
      const pasted: StagedPicture[] = [];
      for (const file of pictures) {
        try {
          pasted.push({
            path: await savePastedImage(file),
            name: pastedImageName(file),
            kind: 'image',
            preview: URL.createObjectURL(file),
            size: file.size,
          });
        } catch (err) {
          timelineStore.setError(err);
        }
      }
      if (pasted.length > 0) await acceptStaged(pasted);
      return;
    }
    const pasted = e.clipboardData?.getData('text/plain') ?? '';
    if (pasted === '' || (nativeClipboardHasImage() && pasted.trim() === '')) {
      if (nativeClipboardHasImage()) {
        e.preventDefault();
        await stageFromClipboard();
      }
      return;
    }
    if (!looksLikeFilePath(pasted)) return;
    // The decision to attach needs the shell, which answers after the paste event is over: take the text out
    // of the event now and put it back if it turns out not to be a picture.
    e.preventDefault();
    let path: string | null = null;
    try {
      path = await importPastedImagePath(pasted);
    } catch (err) {
      timelineStore.setError(err);
    }
    if (path) {
      await acceptStaged([await stageFile(path)]);
    } else {
      field?.focus();
      document.execCommand('insertText', false, pasted);
    }
  }

  function cancelActiveCompose() {
    const isEditing = !!editing;
    const saved = isEditing
      ? (roomId ? (draftsStore.previewOf(roomId) ?? preEditDraft ?? '') : (preEditDraft ?? ''))
      : '';
    preEditDraft = null;
    timelineStore.cancelCompose();
    if (isEditing) {
      text = saved;
      void tickResize();
    }
    // The close button is removed with the banner, so the caret returns to where the user types.
    void tick().then(() => field?.focus());
  }

  let leaveOnTab = false;
  function onKeydown(e: KeyboardEvent) {
    const leave = leaveOnTab;
    leaveOnTab = false;
    // Staged attachments take Enter (phones keep Enter for newlines and use the Send button).
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && staged.length > 0 && !pickerOpen && !viewport.isPhone) {
      e.preventDefault();
      void sendStaged();
      return;
    }
    // Ctrl/Cmd+Shift+E toggles the expanded editor.
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && !e.isComposing && e.key.toLowerCase() === 'e') {
      e.preventDefault();
      if (expanded && !closing) collapseEditor();
      else openExpanded();
      return;
    }
    // Ctrl/Cmd shortcuts for formatting the selection.
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.isComposing) {
      const kind = wrapKindForKey(e.key, e.shiftKey);
      if (kind) {
        e.preventDefault();
        onWrap(kind);
        return;
      }
    }
    if (pickerOpen && !e.isComposing) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const step = e.key === 'ArrowDown' ? 1 : -1;
        mentionIndex = (highlighted + step + candidates.length) % candidates.length;
        return;
      }
      if ((e.key === 'Enter' && !e.shiftKey) || e.key === 'Tab') {
        const picked = candidates[highlighted];
        if (picked) {
          e.preventDefault();
          void pickMention(picked);
          return;
        }
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        dismissMention();
        return;
      }
    }
    // Up arrow in an empty field edits your newest message (Telegram, Slack).
    if (
      e.key === 'ArrowUp' &&
      !e.isComposing &&
      !e.shiftKey &&
      !e.altKey &&
      !e.ctrlKey &&
      !e.metaKey &&
      !composing &&
      text === '' &&
      capabilities?.edit === true
    ) {
      const last = timelineStore.items.findLast((i) => i.is_own && i.content.kind === 'TextMessage' && !!i.event_id && i.send_state.status === 'Sent');
      if (last && timelineStore.items.some((i) => i.internal_id === last.internal_id)) {
        e.preventDefault();
        timelineStore.startEdit(last);
        return;
      }
    }
    if (e.key === 'Tab' && text && !leave && !e.ctrlKey && !e.metaKey && !e.altKey && !e.isComposing && field) {
      const edit = indentLines(text, field.selectionStart, field.selectionEnd, e.shiftKey ? 'outdent' : 'indent');
      if (edit) {
        e.preventDefault();
        void applyEdit(edit);
        return;
      }
    }
    // Enter sends on desktop by default. Phones always insert a newline and send with the Send button.
    // Elsewhere with enterToSend off, Enter inserts a newline and Ctrl/Cmd+Enter sends.
    const sendKey = viewport.isPhone
      ? e.ctrlKey || e.metaKey
      : prefs.enterToSend
        ? !e.shiftKey
        : e.ctrlKey || e.metaKey;
    if (e.key === 'Enter' && !e.isComposing && sendKey) {
      e.preventDefault();
      void submit();
    } else if (e.key === 'Enter' && !e.isComposing && !e.ctrlKey && !e.metaKey && !e.altKey && field) {
      const edit = continueList(text, field.selectionStart, field.selectionEnd);
      if (edit) {
        e.preventDefault();
        void applyEdit(edit);
      }
    } else if (e.key === 'Escape') {
      if (emojiPicker.isOpen) emojiPicker.close();
      else if (stickerPanel.isOpen) stickerPanel.close();
      else if (expanded) collapseEditor();
      else if (replying || editing) cancelActiveCompose();
      else if (!e.isComposing && !contextMenu.isOpen && !linkOpen && !previewOpen) leaveOnTab = true;
    }
  }

  function onExpandedKeydown(e: KeyboardEvent) {
    if (!expanded || e.defaultPrevented || e.isComposing) return;
    if (handleModalTabKey(e, surface, document.activeElement)) {
      e.preventDefault();
      return;
    }
    if (e.key === 'Escape') {
      if (emojiPicker.isOpen || stickerPanel.isOpen || contextMenu.isOpen || linkOpen || previewOpen || pickerOpen) return;
      e.preventDefault();
      collapseEditor();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'e') {
      e.preventDefault();
      if (closing) openExpanded();
      else collapseEditor();
    }
  }

  /** Picks files and stages them for review; nothing leaves the device until the user sends. */
  async function attach() {
    await stagePaths(await pickFiles());
  }

  /**
   * Picks pictures or videos and sends them in the order chosen. On Android this opens the system
   * media chooser, so the user lands in the gallery instead of a file browser.
   */
  async function attachMedia() {
    await stagePaths(await pickMediaFiles());
  }

  // The attach menu leads with media: a picture or a video is the main thing to send, a plain file is
  // second, and a clipboard picture joins them when the shell can read one.
  function attachItems(): MenuItem[] {
    const items: MenuItem[] = [];
    if (canPickFiles()) {
      items.push({ id: 'media', label: t('composer-photo-or-video'), icon: ImagePlus, onselect: () => void attachMedia() });
      items.push({ id: 'file', label: t('timeline-preview-file'), icon: File, onselect: () => void attach() });
    }
    if (nativeClipboardHasImage()) {
      items.push({
        id: 'clipboard-image',
        label: t('composer-picture-from-clipboard'),
        icon: Image,
        onselect: () => void stageFromClipboard(),
      });
    }
    return items;
  }

  function openAttachMenu(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    contextMenu.open(attachItems(), { x: r.left, y: r.top }, {
      anchor: { x: r.left, y: r.top, width: r.width, height: r.height },
      ariaLabel: t('composer-add-attachment'),
    });
  }

  // Keep the docked Emoji/Stickers panel wired to the active composer across room switches.
  $effect(() => {
    stickerPanel.setOnEmoji(addEmoji);
    return () => {
      stickerPanel.setOnEmoji(null);
    };
  });

  function toggleEmoji() {
    stickerPanel.toggle({ tab: 'emoji', onEmoji: addEmoji });
  }

  function emojiMenu(): MenuItem[] {
    return [
      {
        id: 'emoji',
        label: stickerPanel.isOpen ? t('composer-hide-emoji-picker') : t('composer-show-emoji-picker'),
        icon: Smile,
        onselect: toggleEmoji,
      },
    ];
  }

  function sendMenu(): MenuItem[] {
    return [{ id: 'send', label: t('composer-send-message'), icon: Send, disabled: !canSend, onselect: () => void submit() }];
  }

  /** Insert at the caret (replacing a selection), then put the caret after the emoji. */
  function addEmoji(e: string) {
    const start = field?.selectionStart ?? text.length;
    const end = field?.selectionEnd ?? text.length;
    text = text.slice(0, start) + e + text.slice(end);
    onInput();
    void tick().then(() => {
      field?.focus();
      field?.setSelectionRange(start + e.length, start + e.length);
    });
  }

  function banner(): string {
    const it = replying ?? editing;
    if (!it) return '';
    const c = it.content;
    return c.kind === 'TextMessage' ? c.data.body : c.kind === 'Media' ? c.data.body : '';
  }
</script>

<script lang="ts" module>
  /** The mounted composer's inserter; the room shows one composer, so the last one wins. */
  let mentionInserter: ((userId: string) => boolean) | null = null;

  /**
   * Adds a mention of a user picked outside the composer — the user profile card's Mention button —
   * at that composer's caret. Returns false when no composer is mounted to take it.
   */
  export function insertMention(userId: string): boolean {
    return mentionInserter?.(userId) ?? false;
  }
</script>

<svelte:window
  ondragover={(e) => e.preventDefault()}
  ondrop={(e) => e.preventDefault()}
/>

<div
  class="composer"
  class:expanded
  class:dropped={dropActive}
>
  {#if expanded}
    <!-- Holds the composer row height in flow so the timeline above does not jump while expanded. -->
    <div class="dock-spacer" aria-hidden="true"></div>
    <div class="expanded-scrim" role="presentation" onclick={collapseEditor}></div>
  {/if}

  <div
    bind:this={surface}
    class="composer-surface"
    role={expanded ? 'dialog' : undefined}
    aria-modal={expanded && viewport.isPhone ? 'true' : undefined}
    aria-label={expanded ? t('composer-expanded-editor') : undefined}
    onkeydown={onExpandedKeydown}
  >
    {#if expanded}
      <div class="expanded-toolbar" role="toolbar" aria-label={t('composer-editor-toolbar')}>
        <button
          type="button"
          class="toolbar-circle"
          aria-label={t('composer-collapse-editor')}
          data-tooltip={t('composer-collapse-editor')}
          data-shortcut="Esc"
          onclick={collapseEditor}
        >
          <Icon icon={X} size={20} />
        </button>

        <div class="tool-pill">
          <button
            type="button"
            class="tool-btn"
            aria-label={t('composer-add-attachment')}
            data-tooltip={t('common-add')}
            aria-haspopup="menu"
            onpointerdown={(e) => e.preventDefault()}
            onclick={openAttachMenu}
            use:contextmenu={attachItems}
          >
            <Icon icon={Plus} size={16} />
          </button>

          <span class="tool-sep" aria-hidden="true"></span>

          <button
            type="button"
            class="tool-btn"
            aria-label={t('composer-list-bulleted')}
            data-tooltip={t('composer-list-bulleted')}
            onpointerdown={(e) => e.preventDefault()}
            onclick={() => onToggleList('bullet')}
          >
            <Icon icon={List} size={16} />
          </button>
          <button
            type="button"
            class="tool-btn"
            aria-label={t('composer-list-numbered')}
            data-tooltip={t('composer-list-numbered')}
            onpointerdown={(e) => e.preventDefault()}
            onclick={() => onToggleList('ordered')}
          >
            <Icon icon={ListOrdered} size={16} />
          </button>
          <button
            type="button"
            class="tool-btn"
            aria-label={t('composer-list-indent')}
            data-tooltip={t('composer-list-indent')}
            data-shortcut="Tab"
            onpointerdown={(e) => e.preventDefault()}
            onclick={() => onIndent('indent')}
          >
            <Icon icon={ListIndentIncrease} size={16} />
          </button>
          <button
            type="button"
            class="tool-btn"
            aria-label={t('composer-list-outdent')}
            data-tooltip={t('composer-list-outdent')}
            data-shortcut="Shift+Tab"
            onpointerdown={(e) => e.preventDefault()}
            onclick={() => onIndent('outdent')}
          >
            <Icon icon={ListIndentDecrease} size={16} />
          </button>

          <span class="tool-sep" aria-hidden="true"></span>

          <FormatToolbar embedded onwrap={onWrap} />

          <span class="tool-sep" aria-hidden="true"></span>

          <button
            type="button"
            class="tool-btn"
            aria-label={t('composer-emoji-and-stickers')}
            aria-expanded={stickerPanel.isOpen}
            data-tooltip={t('composer-emoji-and-stickers')}
            onpointerdown={(e) => e.preventDefault()}
            use:contextmenu={emojiMenu}
            onclick={toggleEmoji}
          >
            <Icon icon={Smile} size={16} />
          </button>
        </div>

        <button
          type="button"
          class="send expanded-send"
          aria-label={t('composer-send-message')}
          data-tooltip={t('common-send')}
          use:contextmenu={sendMenu}
          disabled={!canSend}
          onpointerdown={(e) => e.preventDefault()}
          onclick={() => void submit()}
        >
          <Icon icon={Send} size={20} />
        </button>
      </div>
    {/if}

    {#if showFormat}
      <div class="format" class:floating={!viewport.isPhone}>
        <FormatToolbar onwrap={onWrap} />
      </div>
    {/if}
    {#if composing}
      <div class="banner" class:editing={!!editing}>
        <span class="banner-icon">
          <Icon icon={editing ? Pencil : Reply} size={16} />
        </span>
        <div
          class="alloy-quote banner-quote"
          class:alloy-quote--muted={!!editing}
          style="--alloy-quote-color: {quoteColor};"
        >
          <span class="alloy-quote-sender">
            {editing ? t('composer-editing-message') : t('composer-replying-to', { name: quoteName })}
          </span>
          <span class="alloy-quote-excerpt">{banner()}</span>
        </div>
        <button
          type="button"
          class="round"
          aria-label={editing ? t('composer-cancel-edit') : t('composer-cancel-reply')}
          data-shortcut="Esc"
          onclick={cancelActiveCompose}
        >
          <Icon icon={X} size={16} />
        </button>
      </div>
    {/if}

    {#if staged.length > 0}
      <div class="staged" role="group" aria-label={t('composer-attachments-ready-to-send')}>
        {#each staged as item (item.path)}
          <div class="picture">
            <button
              type="button"
              class="picture-preview"
              onclick={() => (previewOpen = true)}
            >
              {#if item.preview && item.kind === 'video'}
                <!-- svelte-ignore a11y_media_has_caption -->
                <video
                  use:releaseMedia
                  src={`${item.preview}#t=0.1`}
                  muted
                  playsinline
                  preload="metadata"
                  aria-label={item.name}
                  onloadedmetadata={(e) => {
                    const v = e.currentTarget;
                    if (Number.isFinite(v.duration) && v.duration > 0) v.currentTime = Math.min(0.1, v.duration / 2);
                  }}
                  onerror={() => (item.preview = null)}
                ></video>
              {:else if item.preview}
                <img src={item.preview} alt="" onerror={() => (item.preview = null)} />
              {:else}
                <span class="picture-icon" aria-hidden="true">
                  <Icon icon={item.kind === 'video' ? Play : item.kind === 'image' ? Image : File} size={20} />
                </span>
              {/if}
              <span class="picture-name">{item.name}</span>
            </button>
            <button type="button" class="round" aria-label={t('composer-remove-attachment', { name: item.name })} data-tooltip={t('common-remove')} onclick={() => unstage(item.path)}>
              <Icon icon={X} size={16} />
            </button>
          </div>
        {/each}
        <span class="staged-hint">{text.trim() ? t('composer-your-text-becomes-the-caption') : t('composer-press-enter-to-send')}</span>
        <Button size="sm" onclick={() => void sendStaged()}>
          {staged.length === 1 ? t('composer-send-attachment') : t('composer-send-attachments-count', { count: staged.length })}
        </Button>
      </div>
    {/if}

    <div class="field" class:recording class:multiline={multiline && !recording && !expanded}>
      {#if !expanded}
        <button
          type="button"
          class="round"
          aria-label={t('composer-add-attachment')}
          data-tooltip={t('common-add')}
          aria-haspopup="menu"
          onclick={openAttachMenu}
          use:contextmenu={attachItems}
        >
          <Icon icon={Paperclip} size={20} />
        </button>
      {/if}

      <span hidden id="{pickerId}-tab">{expanded ? t('composer-expanded-tab-hint') : t('composer-tab-hint')}</span>
      <textarea
        aria-describedby="{pickerId}-tab"
        bind:this={field}
        bind:value={text}
        rows="1"
        data-composer-field
        {placeholder}
        aria-label={fieldLabel}
        data-shortcut="Enter"
        {...fieldAria}
        oninput={onFieldInput}
        onkeydown={onKeydown}
        onpaste={onPaste}
        onkeyup={onFieldKeyup}
        onclick={syncMention}
        onselect={syncSelection}
        onpointerup={syncSelection}
        onblur={() => {
          leaveOnTab = false;
          mention = null;
          selected = false;
        }}
      ></textarea>

      {#if !expanded}
        {#if viewport.isPhone}
          <!-- `mousedown` (not `pointerdown`) keeps the field's selection without suppressing the
               touch-generated click that opens the row. -->
          <button
            type="button"
            class="round"
            aria-label={t('composer-text-formatting')}
            aria-pressed={formatOpen}
            data-tooltip={t('composer-formatting')}
            onmousedown={(e) => e.preventDefault()}
            onclick={() => (formatOpen = !formatOpen)}
          >
            <Icon icon={Type} size={20} />
          </button>
        {/if}
        <button
          type="button"
          class="round"
          aria-label={t('composer-expand-editor')}
          data-tooltip={t('composer-expand-editor')}
          data-shortcut={expandShortcut}
          onpointerdown={(e) => e.preventDefault()}
          onclick={openExpanded}
        >
          <Icon icon={Maximize2} size={16} />
        </button>
        <button
          type="button"
          class="round"
          aria-label={t('composer-emoji-and-stickers')}
          aria-expanded={stickerPanel.isOpen}
          title={t('composer-emoji-and-stickers')}
          use:contextmenu={emojiMenu}
          onclick={toggleEmoji}
        >
          <Icon icon={Smile} size={20} />
        </button>
        {#if !viewport.isPhone || canSend || !canRecord}
          <!-- The visible Send text names the button on desktop; on phones the icon keeps its
               name through an sr-only span, so the accessible name never overrides visible text
               (WCAG 2.5.3 label in name). -->
          <button
            type="button"
            class="send"
            title={t('common-send')}
            use:contextmenu={sendMenu}
            disabled={!canSend}
            onpointerdown={(e) => e.preventDefault()}
            onclick={() => void submit()}
          >
            <Icon icon={Send} size={20} />
            {#if viewport.isPhone}
              <span class="sr-only">{t('composer-send-message')}</span>
            {:else}
              <span class="send-label">{t('common-send')}</span>
            {/if}
          </button>
        {/if}
        {#if canRecord || recording}
          <div class="voice-slot" class:recording>
            <VoiceRecorder bind:recording onsend={(clip) => timelineStore.sendVoice(clip)} onerror={(m) => timelineStore.setMessage(m)} />
          </div>
        {/if}
      {/if}

      {#if pickerOpen}
        <MentionPicker
          id={pickerId}
          {candidates}
          {highlighted}
          onpick={(m) => void pickMention(m)}
          onhover={(i) => (mentionIndex = i)}
        />
      {/if}
    </div>
  </div>
</div>

<AttachmentPreview
  open={previewOpen}
  items={staged}
  bind:caption={text}
  onclose={() => {
    previewOpen = false;
    void tickResize();
  }}
  onsend={(caption) => {
    previewOpen = false;
    // The caption box is bound to the composer draft, so that draft is spent by this send rather
    // than left behind to look like a second, unsent message.
    clearCaption();
    void sendStaged(caption);
  }}
  onremove={(path) => unstage(path)}
/>

<Modal open={linkOpen} title={t('composer-add-link')} onclose={() => (linkOpen = false)} width="420px">
  <form
    class="link-form"
    onsubmit={(e) => {
      e.preventDefault();
      confirmLink();
    }}
  >
    <TextField bind:value={linkUrl} type="url" aria-label={t('composer-link-address')} placeholder={t('composer-https')} autocomplete="off" />
    <div class="link-actions">
      <Button variant="ghost" type="button" onclick={() => (linkOpen = false)}>{t('common-cancel')}</Button>
      <Button type="submit">{t('composer-add-link')}</Button>
    </div>
  </form>
</Modal>

<style>
  /* The composer is its own card, outside and below the conversation card, exactly as wide as it:
     it takes the dock's width and the conversation card's surface, radius and rim so the two read as
     one column. */
  .composer {
    position: relative;
    flex: none;
    padding: 0;
    background: transparent;
    transition:
      background-color var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease),
      box-shadow var(--alloy-motion-duration-fast) var(--alloy-motion-easing-ease);
  }
  /* Card, not a panel: the same 20px radius and surface as the conversation above it, with no rim
     and no shadow (ADR 0025 §1). Depth comes from the surface alone; only the keyboard focus ring
     draws, and that is a ring, never elevation. */
  .composer:not(.expanded) {
    border: 0;
    border-radius: var(--alloy-card-radius);
    background: var(--alloy-card-surface);
    box-shadow: none;
  }
  .composer:not(.expanded):focus-within {
    box-shadow: 0 0 0 2px var(--alloy-focus-ring-quiet);
  }
  .composer.expanded {
    position: static;
  }
  .composer-surface {
    display: contents;
  }
  .dock-spacer {
    min-height: 44px;
  }
  .expanded-scrim {
    position: absolute;
    top: var(--alloy-composer-expand-top, 0px);
    right: var(--alloy-composer-expand-right, 0px);
    bottom: var(--alloy-composer-expand-bottom, 0px);
    left: var(--alloy-composer-expand-left, 0px);
    z-index: var(--alloy-z-drawer, 30);
    border-radius: 0 0 var(--alloy-card-radius) var(--alloy-card-radius);
    background: color-mix(in srgb, var(--alloy-color-scrim) 36%, transparent);
  }
  .composer.expanded .composer-surface {
    position: absolute;
    top: var(--alloy-composer-expand-top, 0px);
    left: var(--alloy-composer-expand-left, 0px);
    right: var(--alloy-composer-expand-right, 0px);
    bottom: var(--alloy-composer-expand-bottom, 0px);
    z-index: var(--alloy-z-drawer, 30);
    display: flex;
    flex-direction: column;
    background: var(--alloy-color-surface-panel);
    border: 1px solid var(--alloy-chat-rim);
    border-top: 0;
    border-radius: 0 0 var(--alloy-card-radius) var(--alloy-card-radius);
    box-shadow: var(--alloy-elevation-lg);
    overflow: hidden;
  }
  .expanded-toolbar {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    flex: none;
    padding: var(--alloy-spacing-scale-3) var(--alloy-spacing-scale-4);
    border-bottom: 1px solid var(--alloy-chat-rim);
    background: var(--alloy-color-surface-panel);
  }
  .toolbar-circle {
    border: 1px solid var(--alloy-color-border-floating);
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
    border-radius: var(--alloy-radii-full);
    width: 36px;
    height: 36px;
    display: inline-grid;
    place-items: center;
    cursor: pointer;
    flex: none;
  }
  .tool-pill {
    display: flex;
    align-items: center;
    gap: 2px;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 2px var(--alloy-spacing-scale-1);
    border: 1px solid var(--alloy-color-border-floating);
    border-radius: var(--alloy-radii-full);
    background: var(--alloy-color-surface-subtle);
  }
  .tool-btn {
    display: grid;
    place-items: center;
    flex: none;
    width: 32px;
    height: 32px;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: transparent;
    color: var(--alloy-color-text-secondary);
    cursor: pointer;
  }
  .tool-sep {
    flex: none;
    width: 1px;
    height: 18px;
    margin: 0 2px;
    background: var(--alloy-chat-rim);
  }
  .expanded-send {
    margin-left: auto;
    width: 36px;
    height: 36px;
    padding: 0;
  }
  @media (hover: hover) {
    .toolbar-circle:hover,
    .tool-btn:hover {
      background: var(--alloy-glass-control-hover);
      color: var(--alloy-color-text-primary);
    }
  }
  .toolbar-circle:focus-visible,
  .tool-btn:focus-visible,
  .send:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  .tool-btn:focus-visible {
    outline-offset: 1px;
  }
  .format.floating {
    position: absolute;
    right: var(--alloy-layout-gutter);
    bottom: calc(100% + var(--alloy-spacing-scale-2));
    z-index: calc(var(--alloy-z-sticky) - 5);
  }
  .format:not(.floating) {
    margin-bottom: var(--alloy-spacing-scale-2);
  }
  .link-form {
    display: flex;
    flex-direction: column;
    gap: var(--alloy-spacing-scale-3);
  }
  .link-actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--alloy-spacing-scale-2);
  }
  /* Dropping a file lights the composer row so the destination is obvious before the drop lands. */
  .composer.dropped {
    background: var(--alloy-color-surface-hover);
  }
  .staged-hint {
    color: var(--alloy-color-text-muted);
    font-size: var(--alloy-typography-size-xs);
  }
  .staged {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    margin: 0 0 var(--alloy-spacing-scale-2);
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    background: var(--alloy-glass-fill-strong);
    border: 1px solid var(--alloy-glass-rim);
    border-radius: var(--alloy-radii-2xl);
  }
  .composer.expanded .staged {
    margin: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-4) 0;
  }
  .picture {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    min-width: 0;
    color: var(--alloy-color-text-secondary);
    font-size: var(--alloy-typography-size-sm);
  }
  .picture-preview {
    display: inline-flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-2);
    min-width: 0;
    padding: 0;
    border: 0;
    border-radius: var(--alloy-radii-lg);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: start;
    cursor: pointer;
  }
  .picture-preview:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  @media (hover: hover) {
    .picture-preview:hover {
      opacity: 0.85;
    }
  }
  .picture img,
  .picture video {
    width: 40px;
    height: 40px;
    object-fit: cover;
    border-radius: var(--alloy-radii-lg);
    flex: none;
    background: var(--alloy-color-surface-hover);
  }
  .picture-icon {
    width: 40px;
    height: 40px;
    flex: none;
    display: inline-grid;
    place-items: center;
    border-radius: var(--alloy-radii-lg);
    background: var(--alloy-color-surface-hover);
    color: var(--alloy-color-text-secondary);
  }
  .picture-name {
    min-width: 0;
    max-width: 16rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* Flat strip above the field on the conversation surface: shared `.alloy-quote` look, no own box. */
  .banner {
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    padding: 0 0 var(--alloy-spacing-scale-1);
  }
  .composer.expanded .banner {
    margin: 0;
    gap: var(--alloy-spacing-scale-2);
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-4);
    border: 0;
    border-bottom: 1px solid var(--alloy-chat-rim);
    border-radius: 0;
    background: var(--alloy-color-surface-subtle);
  }
  .banner-icon {
    display: inline-grid;
    place-items: center;
    width: 32px;
    flex: none;
    color: var(--alloy-color-accent-primary);
  }
  .composer.expanded .banner-icon {
    width: auto;
  }
  /* Shares `.alloy-quote` from `layout.css` with in-bubble quotes; only fills the banner flex row. */
  .banner-quote {
    flex: 1 1 auto;
    width: auto;
  }
  /* The card's one row: attachment on the left, a borderless field, then the trailing actions.
     The 44px minimum height and 32px desktop / 44px phone targets sit inside the card's 8px inset. */
  .field {
    position: relative;
    display: flex;
    align-items: center;
    gap: var(--alloy-spacing-scale-1);
    min-height: 44px;
    padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-2)
      var(--alloy-spacing-scale-3);
  }
  /* Multi-line text pins controls to the bottom line without shifting the row's padding. */
  .field.multiline {
    align-items: flex-end;
  }
  .composer.expanded .field {
    flex: 1 1 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    padding: 0;
    border: 0;
    border-radius: 0;
    background: transparent;
    box-shadow: none;
    overflow: hidden;
  }
  .composer.expanded .field :global(.picker) {
    bottom: var(--alloy-spacing-scale-2);
    left: var(--alloy-spacing-scale-4);
    right: var(--alloy-spacing-scale-4);
  }
  /* While a voice message is recorded its bar takes over the whole field. */
  .voice-slot {
    display: contents;
  }
  .voice-slot.recording {
    display: flex;
    flex: 1;
    align-items: center;
    min-width: 0;
  }
  .field.recording > :not(.voice-slot) {
    display: none;
  }
  textarea {
    flex: 1;
    resize: none;
    border: 0;
    outline: 0;
    background: transparent;
    color: var(--alloy-color-text-primary);
    font: inherit;
    padding: 5px var(--alloy-spacing-scale-1); /* token-audit: centres the last text line on the 32px action buttons */
    max-height: 160px;
    line-height: var(--alloy-typography-line-height-normal);
  }
  .composer.expanded textarea {
    flex: 1 1 0;
    width: 100%;
    height: 100%;
    max-height: none;
    min-height: 0;
    overflow-y: auto;
    padding-block: var(--alloy-spacing-scale-4);
    /* Align text with the toolbar's close button and use the full editor width. */
    padding-inline: var(--alloy-spacing-scale-4);
    font-size: var(--alloy-typography-size-base);
    line-height: var(--alloy-typography-line-height-relaxed);
  }
  /* Empty field: keep the placeholder on one line, so a long room hint cannot wrap under the
     field's rounded rim and clip. Real text still wraps, so growth is unchanged. */
  .composer:not(.expanded) textarea:placeholder-shown {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .round {
    border: 0;
    background: transparent;
    color: var(--alloy-color-text-secondary);
    border-radius: var(--alloy-radii-full);
    width: 32px;
    height: 32px;
    display: inline-grid;
    place-items: center;
    cursor: pointer;
    flex: none;
  }
  /* The formatting toggle shows its state: the row it controls is open. */
  .round[aria-pressed='true'] {
    background: var(--alloy-color-accent-subtle);
    color: var(--alloy-color-accent-primary);
  }
  /* The one filled primary action: labelled on desktop, icon-only on phones. */
  .send {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--alloy-spacing-scale-2);
    flex: none;
    height: 40px;
    padding: 0 var(--alloy-spacing-scale-4);
    border: 0;
    border-radius: var(--alloy-radii-md);
    background: var(--alloy-primary-fill);
    color: var(--alloy-primary-text);
    font: inherit;
    font-size: var(--alloy-typography-size-sm);
    font-weight: var(--alloy-typography-weight-semibold);
    cursor: pointer;
  }
  .send-label {
    line-height: 1;
  }
  .round, .tool-btn, .toolbar-circle, .send {
    transition-property: color, background-color, transform;
    transition-duration: var(--alloy-motion-duration-fast);
    transition-timing-function: var(--alloy-motion-easing-ease-in-out);
  }
  .send:hover:not(:disabled) {
    filter: brightness(1.08);
  }
  .send:active:not(:disabled) {
    transform: scale(0.94);
  }
  .send:disabled {
    background: var(--alloy-color-surface-subtle);
    color: var(--alloy-color-text-secondary);
    cursor: default;
  }
  @media (hover: hover) {
    .round:hover {
      background: var(--alloy-color-surface-hover);
      color: var(--alloy-color-text-primary);
    }
  }
  .round:focus-visible {
    outline: 2px solid var(--alloy-color-accent-primary);
    outline-offset: 2px;
  }
  @media (max-width: 899px) {
    /* The card keeps the same rail as the conversation card above it, plus safe-area room. */
    .composer {
      padding: 0 var(--conversation-rail, var(--alloy-layout-gutter)) var(--alloy-safe-area-bottom);
    }
    .composer:not(.expanded) .banner {
      padding: var(--alloy-spacing-scale-2) 0 0;
    }
    .composer:not(.expanded) .staged {
      margin: var(--alloy-spacing-scale-2) 0 0;
    }

    .composer:not(.expanded) .banner-icon {
      width: 44px;
    }
    .composer.expanded {
      padding: 0;
    }
    /* The phone card is edge to edge and carries five 44px targets, so the field takes the first
       row on its own and the actions sit in one row under it: the text keeps the full width
       instead of shrinking to a few characters between the controls. */
    .composer:not(.expanded) .field {
      flex-wrap: wrap;
      row-gap: var(--alloy-spacing-scale-1);
      padding: var(--alloy-spacing-scale-1) var(--alloy-spacing-scale-2);
    }
    .composer:not(.expanded) .field textarea {
      order: 1;
      flex: 1 1 100%;
      min-height: 32px;
      padding: var(--alloy-spacing-scale-1) 0;
    }
    .composer:not(.expanded) .field > .round:first-of-type {
      order: 2;
    }
    .composer:not(.expanded) .field > .round {
      order: 3;
    }
    .composer:not(.expanded) .field > .voice-slot,
    .composer:not(.expanded) .field > .send {
      order: 4;
      margin-left: auto;
    }
    .composer.expanded .expanded-scrim {
      display: none;
    }
    .composer.expanded .composer-surface {
      position: fixed;
      inset: 0;
      height: 100%;
      max-height: none;
      min-height: 0;
      border: 0;
      border-radius: 0;
      box-shadow: none;
      padding-top: max(var(--alloy-safe-area-top), calc(var(--alloy-titlebar-lights-inset) / 2));
      padding-bottom: var(--alloy-safe-area-bottom);
    }
    .expanded-toolbar {
      padding: var(--alloy-spacing-scale-2) var(--alloy-spacing-scale-3);
    }
    .toolbar-circle,
    .tool-btn,
    .expanded-send {
      width: 44px;
      height: 44px;
    }
    .composer.expanded textarea {
      font-size: var(--alloy-typography-size-lg);
      padding-block: var(--alloy-spacing-scale-4);
      padding-inline: var(--alloy-spacing-scale-4);
    }
    /* Phones keep the 44px touch target the mobile guardrail requires; the 44px field grows to
       hold them and the text keeps its 16px token. */
    .round,
    .send {
      width: 44px;
      height: 44px;
    }
    .picture-preview {
      min-height: 44px;
    }
    .composer:not(.expanded) textarea {
      box-sizing: border-box;
      flex: 1 1 0;
      width: 100%;
      min-width: 0;
      /* The field is centred, so the textarea no longer stretches: without this the tap target is
         one 24px text line and a thumb lands on the container instead of the input. */
      min-height: var(--alloy-layout-control-height);
      font-size: var(--alloy-typography-size-lg);
      padding: var(--alloy-spacing-scale-1);
      /* Centre the single line inside that 44px target: the padding above and below the line box
         sum to exactly the field height, so an empty field and one line of text are the same
         height and clearing it does not jump. */
      padding-block: calc(
        (var(--alloy-layout-control-height) - var(--alloy-typography-size-lg) * var(--alloy-typography-line-height-normal)) /
          2
      );
    }
  }
</style>
