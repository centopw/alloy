package main

import (
	"context"
	"slices"
	"strings"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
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
