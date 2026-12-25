package main

import (
	"bytes"
	"context"
	"encoding/json"
	"math"
	"slices"
	"strings"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	waTypes "go.mau.fi/whatsmeow/types"
)

// isPlaceholderName reports whether name is Meta's literal "username" placeholder.
// Messenger over the WhatsApp protocol sets PushName (and sometimes encrypted thread names) to
// "username" instead of the contact's real name; treating it as absent lets chat naming fall back
// to the numeric id until the contact row arrives.
func isPlaceholderName(name string) bool {
	return strings.EqualFold(strings.TrimSpace(name), "username")
}

// runTasks runs messagix tasks through the test seam when installed, or through the live client.
func runTasks(ctx context.Context, seam func(context.Context, ...socket.Task) (*table.LSTable, error), cli *messagix.Client, tasks ...socket.Task) (*table.LSTable, error) {
	if seam != nil {
		return seam(ctx, tasks...)
	}
	return cli.ExecuteTasks(ctx, tasks...)
}

// canFetchContactsLocked reports whether this session is allowed to dispatch background contact
// lookups. Production requires a started session with a live client; tests may inject executeTasks
// directly without starting a socket. mu must be held.
func (m *Messenger) canFetchContactsLocked() bool {
	if m.loggedOut || m.contactRateLimited {
		return false
	}
	if m.ctx != nil && m.ctx.Err() != nil {
		return false
	}
	return m.executeTasks != nil || (m.started && m.cli != nil)
}

// missingContactIDLocked returns t's contact id when t is a one-to-one chat whose contact has no
// name yet and has not already been scheduled in this session. mu must be held.
func (m *Messenger) missingContactIDLocked(t *threadInfo) (int64, bool) {
	if t == nil || !t.Type.IsOneToOne() || t.Key <= 0 {
		return 0, false
	}
	if !m.canFetchContactsLocked() {
		return 0, false
	}
	if m.contacts[t.Key].Name != "" || m.contactFetchSeen[t.Key] {
		return 0, false
	}
	return t.Key, true
}

// resetContactFetchLocked clears per-session contact fetch state on stop, connect failure, or
// logout and advances the session generation so any unwinding worker ignores the new session.
// mu must be held.
func (m *Messenger) resetContactFetchLocked() {
	m.contactSession++
	m.contactFetchSeen = make(map[int64]bool)
	m.contactQueue = nil
	m.contactWorker = false
	m.contactRateLimited = false
	m.pendingRepairs = make(map[string]*pendingChatRepair)
}

// pendingChatRepair tracks a host-stored direct encrypted chat whose title is still Meta's
// "username" placeholder. Kept out of e2eeThreads so list_chats never overwrites the stored chat
// with a numeric fallback before the real contact name arrives.
type pendingChatRepair struct {
	thread   *threadInfo
	isPinned bool
	pinOrder *uint32
}

// parseStartParams decodes optional start RPC parameters; empty, null, or "{}" inputs produce an
// empty StartParams so older hosts keep working unchanged.
func parseStartParams(params json.RawMessage) (StartParams, *WireError) {
	trimmed := bytes.TrimSpace(params)
	if len(trimmed) == 0 || bytes.Equal(trimmed, []byte("null")) {
		return StartParams{}, nil
	}
	var p StartParams
	if err := json.Unmarshal(trimmed, &p); err != nil {
		return StartParams{}, errInvalidInput("start params: " + err.Error())
	}
	return p, nil
}

// isDirectE2EEJID reports whether jid names a one-to-one encrypted peer (never a group, broadcast,
// or newsletter) with a positive numeric user id.
func isDirectE2EEJID(jid waTypes.JID) (int64, bool) {
	if jid.Server == "" ||
		jid.Server == waTypes.GroupServer ||
		jid.Server == waTypes.BroadcastServer ||
		jid.Server == waTypes.NewsletterServer ||
		jid.Device != 0 {
		return 0, false
	}
	u := jid.UserInt()
	if u == 0 || u > math.MaxInt64 {
		return 0, false
	}
	return int64(u), true
}

// chatForPendingRepairLocked builds the chat_upserted payload for a repaired placeholder chat,
// preserving its host-reported pin state when pins.json does not already list it. mu must be held.
func (m *Messenger) chatForPendingRepairLocked(repair *pendingChatRepair) RemoteChat {
	chat := m.chatForThreadLocked(repair.thread)
	if !chat.IsPinned && repair.isPinned {
		chat.IsPinned = true
		if repair.pinOrder != nil {
			order := *repair.pinOrder
			chat.PinOrder = &order
		}
	}
	return chat
}

// revisitStoredPlaceholderChats inspects host-stored chats supplied on start and schedules repair
// for encrypted direct chats whose stored title is still Meta's "username" placeholder. Group
// chats, non-E2EE chats, and chats that already carry a real title are ignored.
//
// When the contact's real name is already known in m.contacts (for example from the initial inbox
// table), chat_upserted is emitted immediately with no network request. Otherwise the chat is
// queued on the existing per-session, one-at-a-time contact fetch worker.
func (m *Messenger) revisitStoredPlaceholderChats(storedChats []StoredChat) {
	if len(storedChats) == 0 {
		return
	}
	var events []any
	var missing []int64

	m.mu.Lock()
	if !m.started || m.loggedOut || (m.ctx != nil && m.ctx.Err() != nil) {
		m.mu.Unlock()
		return
	}
	if m.pendingRepairs == nil {
		m.pendingRepairs = make(map[string]*pendingChatRepair)
	}
	seenChat := make(map[string]bool, len(storedChats))
	for _, sc := range storedChats {
		if sc.Kind != "direct" || !isPlaceholderName(sc.Title) {
			continue
		}
		_, jid, isE2EE, err := parseChatID(sc.RemoteChatID)
		if err != nil || !isE2EE {
			continue
		}
		contactID, ok := isDirectE2EEJID(jid)
		if !ok {
			continue
		}
		chatID := "e2ee:" + jid.String()
		if seenChat[chatID] {
			continue
		}
		seenChat[chatID] = true

		existing := m.e2eeThreads[chatID]
		if existing == nil {
			if t := m.threads[contactID]; t != nil && t.chatID() == chatID {
				existing = t
			}
		}
		if existing != nil {
			if !existing.Type.IsOneToOne() {
				continue
			}
			if m.contacts[contactID].Name != "" {
				events = append(events, NewChatUpsertedEvent(m.chatForThreadLocked(existing)))
				continue
			}
			if id, need := m.missingContactIDLocked(existing); need {
				missing = append(missing, id)
			}
			continue
		}

		folder := ""
		if sc.IsArchived {
			folder = "archived"
		}
		var muteExpireMs int64
		if sc.IsMuted {
			muteExpireMs = math.MaxInt64
		}
		var pinOrder *uint32
		if sc.PinOrder != nil {
			order := *sc.PinOrder
			pinOrder = &order
		}
		repair := &pendingChatRepair{
			thread: &threadInfo{
				Key:            contactID,
				JID:            jid,
				Type:           table.ENCRYPTED_OVER_WA_ONE_TO_ONE,
				Name:           "",
				Folder:         folder,
				LastActivityMs: sc.LastActivityAt,
				UnreadCount:    int64(sc.UnreadCount),
				MuteExpireMs:   muteExpireMs,
			},
			isPinned: sc.IsPinned,
			pinOrder: pinOrder,
		}
		if m.contacts[contactID].Name != "" {
			events = append(events, NewChatUpsertedEvent(m.chatForPendingRepairLocked(repair)))
			continue
		}
		m.pendingRepairs[chatID] = repair
		if id, need := m.missingContactIDLocked(repair.thread); need {
			missing = append(missing, id)
		}
	}
	m.mu.Unlock()

	for _, evt := range events {
		m.emit(evt)
	}
	m.scheduleContactFetches(missing)
}

// scheduleContactFetch enqueues one-time contact lookups for any listed ids whose contact still
// has no name in this session. Callers invoke it outside m.mu and after emitting any initial
// chat_upserted event so a fast response cannot land ahead of the initial chat frame.
func (m *Messenger) scheduleContactFetch(ids ...int64) {
	if len(ids) == 0 {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if !m.canFetchContactsLocked() {
		return
	}
	runCtx := m.ctx
	if runCtx == nil {
		runCtx = context.Background()
	}
	if m.contactFetchSeen == nil {
		m.contactFetchSeen = make(map[int64]bool)
	}
	enqueued := false
	for _, id := range ids {
		if id <= 0 || m.contacts[id].Name != "" || m.contactFetchSeen[id] {
			continue
		}
		m.contactFetchSeen[id] = true
		m.contactQueue = append(m.contactQueue, id)
		enqueued = true
	}
	if enqueued && !m.contactWorker {
		m.contactWorker = true
		session := m.contactSession
		go m.runContactFetchWorker(runCtx, session)
	}
}

// scheduleContactFetches sorts a batch of missing ids before queueing so map-backed callers
// (applyTable, listChats) issue lookups in deterministic order.
func (m *Messenger) scheduleContactFetches(ids []int64) {
	if len(ids) == 0 {
		return
	}
	slices.Sort(ids)
	m.scheduleContactFetch(ids...)
}

// runContactFetchWorker drains contactQueue one contact at a time, never in parallel, until the
// queue is empty or the session ends.
func (m *Messenger) runContactFetchWorker(runCtx context.Context, session uint64) {
	for {
		m.mu.Lock()
		if m.contactSession != session {
			// Superseded by stop/restart/logout; leave the new session's queue untouched.
			m.mu.Unlock()
			return
		}
		if len(m.contactQueue) == 0 || m.loggedOut || m.contactRateLimited || runCtx.Err() != nil {
			m.contactQueue = nil
			m.contactWorker = false
			m.mu.Unlock()
			return
		}
		id := m.contactQueue[0]
		m.contactQueue = m.contactQueue[1:]
		alreadyNamed := m.contacts[id].Name != ""
		cli := m.cli
		seam := m.executeTasks
		waitSocket := m.waitSocket
		m.mu.Unlock()

		if alreadyNamed {
			continue
		}
		m.fetchMissingContact(runCtx, session, cli, seam, waitSocket, id)
	}
}

// waitContactSocket repeats the bounded DGW socket readiness wait until the socket is open or the
// session ends (or the contact is named by another table). Repeating only the local readiness
// check keeps initial-table lookups pending across slow startup or offline periods without
// burning the per-session entry or retrying any network request.
func (m *Messenger) waitContactSocket(runCtx context.Context, session uint64, cli *messagix.Client, waitSocket func(context.Context, *messagix.Client) bool, id int64) bool {
	for {
		if runCtx.Err() != nil {
			return false
		}
		m.mu.Lock()
		done := m.contactSession != session || m.loggedOut || m.contactRateLimited || m.contacts[id].Name != ""
		m.mu.Unlock()
		if done {
			return false
		}
		if waitSocket != nil {
			if waitSocket(runCtx, cli) {
				return true
			}
			continue
		}
		if cli == nil {
			return false
		}
		if waitThreadSocket(runCtx, cli) {
			return true
		}
	}
}

// fetchMissingContact loads one unknown contact via GetContactsFullTask and folds any returned
// contact rows through applyTable so the host receives chat_upserted with the real name.
func (m *Messenger) fetchMissingContact(runCtx context.Context, session uint64, cli *messagix.Client, seam func(context.Context, ...socket.Task) (*table.LSTable, error), waitSocket func(context.Context, *messagix.Client) bool, id int64) {
	if m.contactFetchSem != nil {
		select {
		case m.contactFetchSem <- struct{}{}:
			defer func() { <-m.contactFetchSem }()
		case <-runCtx.Done():
			return
		}
	}
	if !m.waitE2EEBanFloor(runCtx) {
		return
	}
	if waitSocket != nil || seam == nil {
		if !m.waitContactSocket(runCtx, session, cli, waitSocket, id) {
			return
		}
		// Re-check in case a TemporaryBan arrived while waiting for the socket to open.
		if !m.waitE2EEBanFloor(runCtx) {
			return
		}
	}

	m.mu.Lock()
	aborted := m.contactSession != session || m.loggedOut || m.contactRateLimited || m.contacts[id].Name != ""
	m.mu.Unlock()
	if aborted || runCtx.Err() != nil {
		return
	}

	fetchCtx, cancel := context.WithTimeout(runCtx, requestTimeout)
	defer cancel()
	resp, err := runTasks(fetchCtx, seam, cli, &socket.GetContactsFullTask{ContactID: id})
	if err != nil {
		if runCtx.Err() != nil {
			return
		}
		werr := mapMetaError(err)
		switch werr.Type {
		case "rate_limited":
			m.mu.Lock()
			if m.contactSession == session {
				m.contactRateLimited = true
				m.contactQueue = nil
			}
			m.mu.Unlock()
			m.log.Warn().Err(err).Int64("contact_id", id).
				Msg("Contact lookup rate-limited; skipping remaining contact lookups for this session")
		case "unauthorized":
			m.mu.Lock()
			if m.contactSession == session {
				m.contactRateLimited = true
				m.contactQueue = nil
			}
			m.mu.Unlock()
			m.log.Warn().Err(err).Int64("contact_id", id).
				Msg("Contact lookup rejected as unauthorized; skipping remaining contact lookups for this session")
		default:
			m.log.Debug().Err(err).Str("error_type", werr.Type).Int64("contact_id", id).
				Msg("Contact lookup failed; not retrying in this session")
		}
		return
	}
	if resp == nil {
		return
	}

	m.mu.Lock()
	stale := m.contactSession != session || m.loggedOut
	m.mu.Unlock()
	if stale || runCtx.Err() != nil {
		return
	}
	m.applyTable(runCtx, resp)
}
