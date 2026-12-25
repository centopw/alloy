package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	waTypes "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
)

// syncBuffer wraps bytes.Buffer with a mutex so tests can inspect event frames concurrently with
// background contact-fetch goroutines under -race.
type syncBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (b *syncBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.Write(p)
}

func (b *syncBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.String()
}

// chatUpsertEvents decodes every chat_upserted event written to out so far.
func chatUpsertEvents(t *testing.T, out *syncBuffer) []RemoteChat {
	t.Helper()
	raw := strings.TrimSpace(out.String())
	if raw == "" {
		return nil
	}
	var chats []RemoteChat
	for _, line := range strings.Split(raw, "\n") {
		if line == "" {
			continue
		}
		var frame struct {
			Type  string `json:"type"`
			Event struct {
				Type string     `json:"type"`
				Chat RemoteChat `json:"chat"`
			} `json:"event"`
		}
		if err := json.Unmarshal([]byte(line), &frame); err != nil {
			t.Fatalf("invalid event frame %q: %v", line, err)
		}
		if frame.Type == "event" && frame.Event.Type == "chat_upserted" {
			chats = append(chats, frame.Event.Chat)
		}
	}
	return chats
}

// waitFor polls cond until it returns true or the deadline expires.
func waitFor(t *testing.T, timeout time.Duration, desc string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", desc)
}

// waitForContactWorkerIdle waits until the single contact-fetch worker has drained and exited.
func waitForContactWorkerIdle(t *testing.T, m *Messenger) {
	t.Helper()
	waitFor(t, 2*time.Second, "contact fetch worker to finish", func() bool {
		m.mu.Lock()
		defer m.mu.Unlock()
		return !m.contactWorker && len(m.contactQueue) == 0
	})
}

func newContactTestMessenger(t *testing.T, out io.Writer) *Messenger {
	t.Helper()
	m := newMessenger(zerolog.Nop(), newWriter(out), defaultSettings())
	m.dataDir = t.TempDir()
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	m.ctx = ctx
	m.cancel = cancel
	m.started = true
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), &cookies.Cookies{Platform: types.MessengerLiteAndroid})
	m.threadsExhausted = true
	return m
}

func TestIsPlaceholderName(t *testing.T) {
	for _, placeholder := range []string{"username", "USERNAME", "Username", "  username ", "\tUserName\n"} {
		if !isPlaceholderName(placeholder) {
			t.Fatalf("isPlaceholderName(%q) = false, want true", placeholder)
		}
	}
	for _, realName := range []string{"", "   ", "Bùi Huỳnh Như", "username1", "my username"} {
		if isPlaceholderName(realName) {
			t.Fatalf("isPlaceholderName(%q) = true, want false", realName)
		}
	}
}

// TestE2EEChatPlaceholderFetchesContactOnce verifies that an encrypted direct chat created with
// Meta's "username" push name falls back to the numeric id, fetches the missing contact once via
// GetContactsFullTask outside m.mu, emits chat_upserted with the real name, and ignores repeats.
func TestE2EEChatPlaceholderFetchesContactOnce(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	const contactID int64 = 100025429052999
	var fetched []int64
	var muUnlockedDuringFetch atomic.Bool
	var callsMu sync.Mutex

	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		if m.mu.TryLock() {
			muUnlockedDuringFetch.Store(true)
			m.mu.Unlock()
		}
		if len(tasks) != 1 {
			t.Errorf("expected 1 task, got %d", len(tasks))
			return nil, errors.New("unexpected task count")
		}
		task, ok := tasks[0].(*socket.GetContactsFullTask)
		if !ok {
			t.Errorf("expected *socket.GetContactsFullTask, got %T", tasks[0])
			return nil, errors.New("unexpected task type")
		}
		callsMu.Lock()
		fetched = append(fetched, task.ContactID)
		callsMu.Unlock()
		return &table.LSTable{
			LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
				{
					Id:                task.ContactID,
					Name:              "Bùi Huỳnh Như",
					ProfilePictureUrl: "https://cdn.example/nhu.jpg",
				},
			},
		}, nil
	}

	chatID := m.ensureE2EEChat(waTypesJID(strconv.FormatInt(contactID, 10)), false, "  UserName ")
	if chatID != "e2ee:100025429052999@msgr" {
		t.Fatalf("chatID = %q, want e2ee:100025429052999@msgr", chatID)
	}

	waitForContactWorkerIdle(t, m)

	// A second request for the same id (either ensureE2EEChat or listChats) must not fetch again.
	m.ensureE2EEChat(waTypesJID(strconv.FormatInt(contactID, 10)), false, "username")
	if _, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`)); werr != nil {
		t.Fatalf("listChats failed: %+v", werr)
	}
	waitForContactWorkerIdle(t, m)

	if !muUnlockedDuringFetch.Load() {
		t.Fatal("executeTasks ran while m.mu was held")
	}
	callsMu.Lock()
	gotFetched := append([]int64(nil), fetched...)
	callsMu.Unlock()
	if len(gotFetched) != 1 || gotFetched[0] != contactID {
		t.Fatalf("fetched contact ids = %v, want [%d]", gotFetched, contactID)
	}

	upserts := chatUpsertEvents(t, &out)
	if len(upserts) != 2 {
		t.Fatalf("got %d chat_upserted events (%+v), want 2", len(upserts), upserts)
	}
	if upserts[0].Title != strconv.FormatInt(contactID, 10) {
		t.Fatalf("initial chat_upserted title = %q, want numeric fallback (never 'username')", upserts[0].Title)
	}
	if upserts[1].RemoteChatID != chatID || upserts[1].Title != "Bùi Huỳnh Như" {
		t.Fatalf("resolved chat_upserted = %+v, want %q / Bùi Huỳnh Như", upserts[1], chatID)
	}
	if upserts[1].Avatar == nil || upserts[1].Avatar.RemoteRef != "https://cdn.example/nhu.jpg" {
		t.Fatalf("resolved chat_upserted avatar = %+v, want https://cdn.example/nhu.jpg", upserts[1].Avatar)
	}
}

// TestContactFetchBurstRunsSequentially verifies that a burst of unknown direct chats is fetched
// strictly one contact at a time, never in parallel.
func TestContactFetchBurstRunsSequentially(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	var inFlight atomic.Int32
	var maxInFlight atomic.Int32
	var callsMu sync.Mutex
	var order []int64

	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		cur := inFlight.Add(1)
		for {
			prev := maxInFlight.Load()
			if cur <= prev || maxInFlight.CompareAndSwap(prev, cur) {
				break
			}
		}
		time.Sleep(15 * time.Millisecond)
		task := tasks[0].(*socket.GetContactsFullTask)
		callsMu.Lock()
		order = append(order, task.ContactID)
		callsMu.Unlock()
		inFlight.Add(-1)
		return &table.LSTable{
			LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
				{Id: task.ContactID, Name: "Person " + strconv.FormatInt(task.ContactID, 10)},
			},
		}, nil
	}

	ids := []int64{101, 102, 103, 104}
	for _, id := range ids {
		m.ensureE2EEChat(waTypesJID(strconv.FormatInt(id, 10)), false, "username")
	}

	waitForContactWorkerIdle(t, m)

	if got := maxInFlight.Load(); got != 1 {
		t.Fatalf("max concurrent contact fetches = %d, want 1", got)
	}
	callsMu.Lock()
	gotOrder := append([]int64(nil), order...)
	callsMu.Unlock()
	if len(gotOrder) != len(ids) {
		t.Fatalf("fetched %v, want %v", gotOrder, ids)
	}
	for i, want := range ids {
		if gotOrder[i] != want {
			t.Fatalf("fetch order[%d] = %d, want %d (full=%v)", i, gotOrder[i], want, gotOrder)
		}
	}
}

// TestContactFetchFailureNotRetriedInSession verifies that a failed fetch is not retried for the
// same id in the current session, while other unknown contacts still get fetched.
func TestContactFetchFailureNotRetriedInSession(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	var callsMu sync.Mutex
	counts := make(map[int64]int)
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		task := tasks[0].(*socket.GetContactsFullTask)
		callsMu.Lock()
		counts[task.ContactID]++
		callsMu.Unlock()
		switch task.ContactID {
		case 201:
			return nil, io.EOF
		case 202:
			return nil, errors.New("server error")
		default:
			return &table.LSTable{
				LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
					{Id: task.ContactID, Name: "Nguyễn Gia Hưng"},
				},
			}, nil
		}
	}

	m.ensureE2EEChat(waTypesJID("201"), false, "username")
	m.ensureE2EEChat(waTypesJID("202"), false, "username")
	m.ensureE2EEChat(waTypesJID("203"), false, "username")
	waitForContactWorkerIdle(t, m)

	// Repeating ensureE2EEChat and listChats must not retry the failed ids.
	m.ensureE2EEChat(waTypesJID("201"), false, "username")
	m.ensureE2EEChat(waTypesJID("202"), false, "username")
	if _, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`)); werr != nil {
		t.Fatalf("listChats failed: %+v", werr)
	}
	waitForContactWorkerIdle(t, m)

	callsMu.Lock()
	defer callsMu.Unlock()
	for _, id := range []int64{201, 202, 203} {
		if counts[id] != 1 {
			t.Fatalf("fetch count for %d = %d, want 1", id, counts[id])
		}
	}

	var got203 string
	for _, chat := range chatUpsertEvents(t, &out) {
		if chat.RemoteChatID == "e2ee:203@msgr" {
			got203 = chat.Title
		}
	}
	if got203 != "Nguyễn Gia Hưng" {
		t.Fatalf("chat 203 final title = %q, want Nguyễn Gia Hưng", got203)
	}
}

// TestContactFetchRateLimitDropsSessionLookups verifies that httpclient.ErrRateLimited drops
// the fetch and remaining lookups for the rest of the session instead of retrying in a loop.
func TestContactFetchRateLimitDropsSessionLookups(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	entered := make(chan struct{})
	release := make(chan struct{})
	var callsMu sync.Mutex
	var called []int64

	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		task := tasks[0].(*socket.GetContactsFullTask)
		callsMu.Lock()
		called = append(called, task.ContactID)
		callsMu.Unlock()
		if task.ContactID == 301 {
			close(entered)
			<-release
			return nil, httpclient.ErrRateLimited
		}
		return &table.LSTable{}, nil
	}

	m.ensureE2EEChat(waTypesJID("301"), false, "username")
	<-entered
	// Enqueue 302 while 301 is in flight so it sits in contactQueue when 301 gets rate-limited.
	m.ensureE2EEChat(waTypesJID("302"), false, "username")
	close(release)
	waitForContactWorkerIdle(t, m)

	// Neither 301 nor a brand-new contact 303 should trigger another lookup in this session.
	m.ensureE2EEChat(waTypesJID("301"), false, "username")
	m.ensureE2EEChat(waTypesJID("303"), false, "username")
	if _, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`)); werr != nil {
		t.Fatalf("listChats failed: %+v", werr)
	}
	waitForContactWorkerIdle(t, m)

	callsMu.Lock()
	defer callsMu.Unlock()
	if len(called) != 1 || called[0] != 301 {
		t.Fatalf("contact fetches after rate limit = %v, want only [301]", called)
	}
}

// TestContactFetchHonoursTemporaryBanWait verifies that contact fetches wait out any active
// TemporaryBan cooldown and abort cleanly when stop cancels the session context.
func TestContactFetchHonoursTemporaryBanWait(t *testing.T) {
	t.Run("long ban blocks fetch until stop", func(t *testing.T) {
		var out syncBuffer
		m := newContactTestMessenger(t, &out)
		var calls atomic.Int32
		m.executeTasks = func(_ context.Context, _ ...socket.Task) (*table.LSTable, error) {
			calls.Add(1)
			return &table.LSTable{}, nil
		}

		m.handleE2EEEvent(&events.TemporaryBan{Expire: time.Hour})
		m.ensureE2EEChat(waTypesJID("401"), false, "username")

		time.Sleep(30 * time.Millisecond)
		if got := calls.Load(); got != 0 {
			t.Fatalf("contact fetch ran %d times during an active TemporaryBan", got)
		}

		// Drop the unconnected messagix client before stop() so it does not touch a nil socket.
		m.mu.Lock()
		m.cli = nil
		m.mu.Unlock()
		_ = m.stop()
		waitForContactWorkerIdle(t, m)
		if got := calls.Load(); got != 0 {
			t.Fatalf("contact fetch ran %d times after stop", got)
		}
	})

	t.Run("short ban delays fetch until expiry", func(t *testing.T) {
		var out syncBuffer
		m := newContactTestMessenger(t, &out)
		const banWait = 45 * time.Millisecond
		var fetchedAt atomic.Int64
		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			fetchedAt.Store(time.Now().UnixNano())
			task := tasks[0].(*socket.GetContactsFullTask)
			return &table.LSTable{
				LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
					{Id: task.ContactID, Name: "After Ban"},
				},
			}, nil
		}

		startedAt := time.Now()
		m.handleE2EEEvent(&events.TemporaryBan{Expire: banWait})
		m.ensureE2EEChat(waTypesJID("402"), false, "username")
		waitForContactWorkerIdle(t, m)

		gotTime := fetchedAt.Load()
		if gotTime == 0 {
			t.Fatal("contact fetch did not run after short TemporaryBan expired")
		}
		if elapsed := time.Unix(0, gotTime).Sub(startedAt); elapsed < banWait-5*time.Millisecond {
			t.Fatalf("contact fetch ran after %v, before TemporaryBan (%v) elapsed", elapsed, banWait)
		}
	})
}

// TestContactFetchSkipsGroupsAndKnownContacts verifies that group chats (plain and encrypted) and
// direct chats whose contact is already known never schedule a fetch.
func TestContactFetchSkipsGroupsAndKnownContacts(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	var calls atomic.Int32
	m.executeTasks = func(_ context.Context, _ ...socket.Task) (*table.LSTable, error) {
		calls.Add(1)
		return &table.LSTable{}, nil
	}

	m.mu.Lock()
	m.upsertContactLocked(501, "Known Person", "")
	m.applyThreadTableLocked(&table.LSTable{
		LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{
			{ThreadKey: 501, ThreadType: table.ONE_TO_ONE, ThreadName: "username"},
			{ThreadKey: 502, ThreadType: table.GROUP_THREAD, ThreadName: "Engineering"},
		},
	})
	m.mu.Unlock()

	m.ensureE2EEChat(waTypesJID("501"), false, "username")
	m.ensureE2EEChat(waTypes.NewJID("503", waTypes.GroupServer), true, "username")
	if _, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`)); werr != nil {
		t.Fatalf("listChats failed: %+v", werr)
	}
	waitForContactWorkerIdle(t, m)

	if got := calls.Load(); got != 0 {
		t.Fatalf("expected 0 contact fetches for groups and known contacts, got %d", got)
	}

	for _, chat := range chatUpsertEvents(t, &out) {
		if strings.EqualFold(strings.TrimSpace(chat.Title), "username") {
			t.Fatalf("emitted placeholder title 'username' for chat %+v", chat)
		}
		if chat.RemoteChatID == "e2ee:501@msgr" && chat.Title != "Known Person" {
			t.Fatalf("known-contact e2ee chat title = %q, want Known Person", chat.Title)
		}
		if chat.RemoteChatID == "e2ee:503@g.us" && chat.Title != "503" {
			t.Fatalf("encrypted group with placeholder push name title = %q, want 503", chat.Title)
		}
	}
}

// TestListChatsSchedulesOneTimeContactFetch verifies that listChats schedules one-time fetches for
// unknown plain and encrypted one-to-one threads, emits chat_upserted with the real names, never
// exposes "username", and does not refetch on a second listChats call.
func TestListChatsSchedulesOneTimeContactFetch(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	var callsMu sync.Mutex
	counts := make(map[int64]int)
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		task := tasks[0].(*socket.GetContactsFullTask)
		callsMu.Lock()
		counts[task.ContactID]++
		callsMu.Unlock()
		names := map[int64]string{
			601: "Bùi Huỳnh Như",
			602: "Nguyễn Gia Hưng",
		}
		return &table.LSTable{
			LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
				{Id: task.ContactID, Name: names[task.ContactID]},
			},
		}, nil
	}

	m.mu.Lock()
	m.upsertContactLocked(604, "Already Known", "")
	m.applyThreadTableLocked(&table.LSTable{
		LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{
			{ThreadKey: 601, ThreadType: table.ONE_TO_ONE, ThreadName: "username", LastActivityTimestampMs: 400},
			{ThreadKey: 602, ThreadType: table.ENCRYPTED_OVER_WA_ONE_TO_ONE, ThreadName: "username", LastActivityTimestampMs: 300},
			{ThreadKey: 603, ThreadType: table.GROUP_THREAD, ThreadName: "Design", LastActivityTimestampMs: 200},
			{ThreadKey: 604, ThreadType: table.ONE_TO_ONE, ThreadName: "username", LastActivityTimestampMs: 100},
		},
	})
	m.mu.Unlock()

	rawPage, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`))
	if werr != nil {
		t.Fatalf("first listChats failed: %+v", werr)
	}
	page := rawPage.(ChatPage)
	titlesByID := make(map[string]string, len(page.Items))
	for _, chat := range page.Items {
		titlesByID[chat.RemoteChatID] = chat.Title
	}
	if titlesByID["601"] != "601" {
		t.Fatalf("initial plain direct chat title = %q, want 601", titlesByID["601"])
	}
	if titlesByID["e2ee:602@msgr"] != "602" {
		t.Fatalf("initial encrypted direct chat title = %q, want 602", titlesByID["e2ee:602@msgr"])
	}
	if titlesByID["603"] != "Design" {
		t.Fatalf("group chat title = %q, want Design", titlesByID["603"])
	}
	if titlesByID["604"] != "Already Known" {
		t.Fatalf("known direct chat title = %q, want Already Known", titlesByID["604"])
	}

	waitForContactWorkerIdle(t, m)

	// Second listChats must return the resolved names and schedule no new fetches.
	rawPage2, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`))
	if werr != nil {
		t.Fatalf("second listChats failed: %+v", werr)
	}
	waitForContactWorkerIdle(t, m)

	page2 := rawPage2.(ChatPage)
	titles2 := make(map[string]string, len(page2.Items))
	for _, chat := range page2.Items {
		titles2[chat.RemoteChatID] = chat.Title
	}
	if titles2["601"] != "Bùi Huỳnh Như" || titles2["e2ee:602@msgr"] != "Nguyễn Gia Hưng" {
		t.Fatalf("second listChats titles = %v, want resolved names", titles2)
	}

	callsMu.Lock()
	defer callsMu.Unlock()
	if len(counts) != 2 || counts[601] != 1 || counts[602] != 1 {
		t.Fatalf("fetch counts = %v, want {601:1 602:1}", counts)
	}

	upserted := make(map[string]string)
	for _, chat := range chatUpsertEvents(t, &out) {
		upserted[chat.RemoteChatID] = chat.Title
	}
	if upserted["601"] != "Bùi Huỳnh Như" || upserted["e2ee:602@msgr"] != "Nguyễn Gia Hưng" {
		t.Fatalf("chat_upserted events = %v, want resolved names for 601 and e2ee:602@msgr", upserted)
	}
}

// TestContactFetchSessionResetAndStaleDrop verifies that a fetch in flight across stop() drops
// its stale response and that a subsequent session gets a fresh per-session dedupe table.
func TestContactFetchSessionResetAndStaleDrop(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	entered := make(chan struct{})
	release := make(chan struct{})
	var attempt atomic.Int32
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		task := tasks[0].(*socket.GetContactsFullTask)
		if attempt.Add(1) == 1 {
			close(entered)
			<-release
			return &table.LSTable{
				LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
					{Id: task.ContactID, Name: "Stale Name"},
				},
			}, nil
		}
		return &table.LSTable{
			LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
				{Id: task.ContactID, Name: "Fresh Session Name"},
			},
		}, nil
	}

	m.ensureE2EEChat(waTypesJID("701"), false, "username")
	<-entered

	// Tear down the first session while its fetch is in flight.
	m.mu.Lock()
	m.cli = nil
	m.mu.Unlock()
	_ = m.stop()
	close(release)

	// Start a new session: the stale response must not overwrite contacts, and 701 may fetch again.
	ctx2, cancel2 := context.WithCancel(context.Background())
	defer cancel2()
	m.mu.Lock()
	m.ctx = ctx2
	m.cancel = cancel2
	m.started = true
	m.mu.Unlock()

	m.ensureE2EEChat(waTypesJID("701"), false, "username")
	waitForContactWorkerIdle(t, m)

	m.mu.Lock()
	gotName := m.contacts[701].Name
	m.mu.Unlock()
	if gotName != "Fresh Session Name" {
		t.Fatalf("contact 701 name after restart = %q, want Fresh Session Name", gotName)
	}
	if got := attempt.Load(); got != 2 {
		t.Fatalf("executeTasks calls across two sessions = %d, want 2", got)
	}
}

// TestContactFetchWaitsForSocketReadiness verifies that a contact queued before the DGW socket is
// open stays pending across expired readiness windows instead of being permanently dropped, runs
// GetContactsFullTask exactly once once the socket comes up, and aborts cleanly on stop().
func TestContactFetchWaitsForSocketReadiness(t *testing.T) {
	t.Run("retries readiness wait until socket opens", func(t *testing.T) {
		var out syncBuffer
		m := newContactTestMessenger(t, &out)

		var waitCalls atomic.Int32
		secondExpiry := make(chan struct{})
		socketReady := make(chan struct{})
		m.waitSocket = func(ctx context.Context, _ *messagix.Client) bool {
			n := waitCalls.Add(1)
			switch n {
			case 1:
				return false
			case 2:
				close(secondExpiry)
				select {
				case <-socketReady:
					return false
				case <-ctx.Done():
					return false
				}
			default:
				return true
			}
		}

		var execCalls atomic.Int32
		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			execCalls.Add(1)
			task := tasks[0].(*socket.GetContactsFullTask)
			return &table.LSTable{
				LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
					{Id: task.ContactID, Name: "Bùi Huỳnh Như"},
				},
			}, nil
		}

		// Simulate initial applyTable queuing an unknown direct chat before cli.Connect completes.
		m.applyTable(m.ctx, &table.LSTable{
			LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{
				{ThreadKey: 801, ThreadType: table.ENCRYPTED_OVER_WA_ONE_TO_ONE, ThreadName: "username"},
			},
		})

		<-secondExpiry
		if got := execCalls.Load(); got != 0 {
			t.Fatalf("executeTasks called %d times while socket was not ready, want 0", got)
		}

		// Repeated listChats and ensureE2EEChat while waiting must not trigger duplicate fetches.
		m.ensureE2EEChat(waTypesJID("801"), false, "username")
		if _, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`)); werr != nil {
			t.Fatalf("listChats while offline failed: %+v", werr)
		}

		close(socketReady)
		waitForContactWorkerIdle(t, m)

		if got := waitCalls.Load(); got < 3 {
			t.Fatalf("waitSocket called %d times, want at least 3 across expired windows", got)
		}
		if got := execCalls.Load(); got != 1 {
			t.Fatalf("executeTasks called %d times after socket became ready, want 1", got)
		}
		upserts := chatUpsertEvents(t, &out)
		if len(upserts) != 2 || upserts[0].Title != "801" || upserts[1].Title != "Bùi Huỳnh Như" {
			t.Fatalf("chat_upserted events = %+v, want [801, Bùi Huỳnh Như]", upserts)
		}
	})

	t.Run("stop cancels pending readiness wait without executing tasks", func(t *testing.T) {
		var out syncBuffer
		m := newContactTestMessenger(t, &out)

		waiting := make(chan struct{})
		m.waitSocket = func(ctx context.Context, _ *messagix.Client) bool {
			select {
			case <-waiting:
			default:
				close(waiting)
			}
			<-ctx.Done()
			return false
		}

		var execCalls atomic.Int32
		m.executeTasks = func(_ context.Context, _ ...socket.Task) (*table.LSTable, error) {
			execCalls.Add(1)
			return &table.LSTable{}, nil
		}

		m.ensureE2EEChat(waTypesJID("802"), false, "username")
		<-waiting

		m.mu.Lock()
		m.cli = nil
		m.mu.Unlock()
		_ = m.stop()
		waitForContactWorkerIdle(t, m)

		if got := execCalls.Load(); got != 0 {
			t.Fatalf("executeTasks called %d times after stop, want 0", got)
		}
	})
}

// TestStartupRepairRevisitsStoredPlaceholderDirectChat verifies that a stored direct encrypted
// chat titled "username" is repaired at startup with no new message: listChats never leaks a
// numeric fallback while the lookup is pending, GetContactsFullTask runs once outside m.mu, and
// chat_upserted carries the real name, avatar, and preserved chat metadata.
func TestStartupRepairRevisitsStoredPlaceholderDirectChat(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	const contactID int64 = 100025429052999
	const chatID = "e2ee:100025429052999@msgr"
	const lastActivity int64 = 1765742880000

	entered := make(chan struct{})
	release := make(chan struct{})
	var fetched []int64
	var callsMu sync.Mutex
	var unlockedDuringFetch atomic.Bool

	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		if m.mu.TryLock() {
			unlockedDuringFetch.Store(true)
			m.mu.Unlock()
		}
		task := tasks[0].(*socket.GetContactsFullTask)
		callsMu.Lock()
		fetched = append(fetched, task.ContactID)
		callsMu.Unlock()
		close(entered)
		<-release
		return &table.LSTable{
			LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
				{
					Id:                task.ContactID,
					Name:              "Bùi Huỳnh Như",
					ProfilePictureUrl: "https://cdn.example/nhu.jpg",
				},
			},
		}, nil
	}

	pinOrder := uint32(1)
	m.revisitStoredPlaceholderChats([]StoredChat{
		{
			RemoteChatID:   chatID,
			Kind:           "direct",
			Title:          "  UserName ",
			LastActivityAt: lastActivity,
			UnreadCount:    3,
			IsPinned:       true,
			PinOrder:       &pinOrder,
			IsArchived:     true,
			IsMuted:        true,
		},
	})

	<-entered
	// While the contact lookup is in flight, listChats must not surface a numeric fallback for
	// the pending repair chat.
	rawPage, werr := m.listChats(context.Background(), json.RawMessage(`{"limit":20}`))
	if werr != nil {
		t.Fatalf("listChats during pending repair failed: %+v", werr)
	}
	for _, chat := range rawPage.(ChatPage).Items {
		if chat.RemoteChatID == chatID {
			t.Fatalf("listChats exposed pending repair chat before contact arrived: %+v", chat)
		}
	}
	if upserts := chatUpsertEvents(t, &out); len(upserts) != 0 {
		t.Fatalf("emitted %d chat_upserted events before real name arrived: %+v", len(upserts), upserts)
	}

	close(release)
	waitForContactWorkerIdle(t, m)

	// Repeating the hint in the same session must not issue a second lookup.
	m.revisitStoredPlaceholderChats([]StoredChat{
		{RemoteChatID: chatID, Kind: "direct", Title: "username"},
	})
	waitForContactWorkerIdle(t, m)

	if !unlockedDuringFetch.Load() {
		t.Fatal("executeTasks ran while m.mu was held")
	}
	callsMu.Lock()
	gotFetched := append([]int64(nil), fetched...)
	callsMu.Unlock()
	if len(gotFetched) != 1 || gotFetched[0] != contactID {
		t.Fatalf("fetched contact ids = %v, want [%d]", gotFetched, contactID)
	}

	upserts := chatUpsertEvents(t, &out)
	if len(upserts) < 1 {
		t.Fatalf("expected chat_upserted with real name, got none")
	}
	repaired := upserts[0]
	if repaired.RemoteChatID != chatID || repaired.Kind != "direct" || repaired.Title != "Bùi Huỳnh Như" {
		t.Fatalf("repaired chat = %+v, want %q / direct / Bùi Huỳnh Như", repaired, chatID)
	}
	if repaired.Avatar == nil || repaired.Avatar.RemoteRef != "https://cdn.example/nhu.jpg" {
		t.Fatalf("repaired avatar = %+v, want https://cdn.example/nhu.jpg", repaired.Avatar)
	}
	if repaired.LastActivityAt != lastActivity || repaired.UnreadCount != 3 ||
		!repaired.IsPinned || repaired.PinOrder == nil || *repaired.PinOrder != 1 ||
		!repaired.IsArchived || !repaired.IsMuted {
		t.Fatalf("repaired chat metadata was not preserved: %+v", repaired)
	}
}

// TestStartupRepairUsesKnownContactWithoutLookup verifies that when the initial inbox table
// already populated m.contacts for the person (including when a plain thread also exists for
// that user key), startup repair emits chat_upserted immediately with zero network lookups.
func TestStartupRepairUsesKnownContactWithoutLookup(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	var calls atomic.Int32
	m.executeTasks = func(_ context.Context, _ ...socket.Task) (*table.LSTable, error) {
		calls.Add(1)
		return &table.LSTable{}, nil
	}

	m.mu.Lock()
	m.applyThreadTableLocked(&table.LSTable{
		LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
			{Id: 901, Name: "Nguyễn Gia Hưng", ProfilePictureUrl: "https://cdn.example/hung.jpg"},
			{Id: 902, Name: "Trần Minh Anh"},
		},
		LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{
			// Plain thread sharing contact id 901: e2ee:901@msgr must still be repaired.
			{ThreadKey: 901, ThreadType: table.ONE_TO_ONE, LastActivityTimestampMs: 500},
			// Encrypted thread already in m.threads from restore(): still repaired at start.
			{ThreadKey: 902, ThreadType: table.ENCRYPTED_OVER_WA_ONE_TO_ONE, ThreadName: "username", LastActivityTimestampMs: 600},
		},
	})
	m.mu.Unlock()

	m.revisitStoredPlaceholderChats([]StoredChat{
		{RemoteChatID: "e2ee:901@msgr", Kind: "direct", Title: "username", LastActivityAt: 400},
		{RemoteChatID: "e2ee:902@msgr", Kind: "direct", Title: "username", LastActivityAt: 600},
	})
	waitForContactWorkerIdle(t, m)

	if got := calls.Load(); got != 0 {
		t.Fatalf("expected 0 contact lookups when contacts are already known, got %d", got)
	}
	upserts := chatUpsertEvents(t, &out)
	if len(upserts) != 2 {
		t.Fatalf("got %d chat_upserted events (%+v), want 2", len(upserts), upserts)
	}
	if upserts[0].RemoteChatID != "e2ee:901@msgr" || upserts[0].Title != "Nguyễn Gia Hưng" || upserts[0].LastActivityAt != 400 {
		t.Fatalf("first upsert = %+v, want e2ee:901@msgr / Nguyễn Gia Hưng / ts=400", upserts[0])
	}
	if upserts[1].RemoteChatID != "e2ee:902@msgr" || upserts[1].Title != "Trần Minh Anh" {
		t.Fatalf("second upsert = %+v, want e2ee:902@msgr / Trần Minh Anh", upserts[1])
	}
}

// TestStartupRepairLeavesRealTitlesGroupsAndPlainChatsAlone verifies that chats with real titles,
// group chats (by kind or by JID), and non-E2EE chats are never fetched or renamed at startup.
func TestStartupRepairLeavesRealTitlesGroupsAndPlainChatsAlone(t *testing.T) {
	var out syncBuffer
	m := newContactTestMessenger(t, &out)

	var calls atomic.Int32
	m.executeTasks = func(_ context.Context, _ ...socket.Task) (*table.LSTable, error) {
		calls.Add(1)
		return &table.LSTable{}, nil
	}

	m.mu.Lock()
	m.upsertContactLocked(910, "Real Person", "")
	m.upsertContactLocked(914, "Group Key Collision", "")
	m.applyThreadTableLocked(&table.LSTable{
		LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{
			{ThreadKey: 914, ThreadType: table.ENCRYPTED_OVER_WA_GROUP, ThreadName: "username"},
		},
	})
	m.mu.Unlock()

	m.revisitStoredPlaceholderChats([]StoredChat{
		// Real title on an encrypted direct chat: must be left alone.
		{RemoteChatID: "e2ee:910@msgr", Kind: "direct", Title: "Bùi Huỳnh Như"},
		{RemoteChatID: "e2ee:911@msgr", Kind: "direct", Title: "Real Name"},
		// Group chats with placeholder title: must be left alone regardless of kind or JID.
		{RemoteChatID: "e2ee:912@g.us", Kind: "group", Title: "username"},
		{RemoteChatID: "e2ee:913@g.us", Kind: "direct", Title: "username"},
		{RemoteChatID: "e2ee:914@msgr", Kind: "direct", Title: "username"},
		{RemoteChatID: "e2ee:915@msgr", Kind: "group", Title: "username"},
		// Non-E2EE chat and malformed ids: must be left alone.
		{RemoteChatID: "916", Kind: "direct", Title: "username"},
		{RemoteChatID: "e2ee:not-a-number@msgr", Kind: "direct", Title: "username"},
		{RemoteChatID: "e2ee:917:2@msgr", Kind: "direct", Title: "username"},
	})
	waitForContactWorkerIdle(t, m)

	if got := calls.Load(); got != 0 {
		t.Fatalf("expected 0 contact lookups for real titles/groups/plain chats, got %d", got)
	}
	if upserts := chatUpsertEvents(t, &out); len(upserts) != 0 {
		t.Fatalf("expected 0 chat_upserted events, got %+v", upserts)
	}
}

// TestStartupRepairRateLimitStopsFurtherLookups verifies that startup repairs run strictly one
// contact at a time, deduplicate per person per session, honour TemporaryBan waits, and stop all
// remaining lookups when Meta returns a rate limit without replacing titles with numeric fallbacks.
func TestStartupRepairRateLimitStopsFurtherLookups(t *testing.T) {
	t.Run("rate limit drops remaining lookups", func(t *testing.T) {
		var out syncBuffer
		m := newContactTestMessenger(t, &out)

		var inFlight atomic.Int32
		var maxInFlight atomic.Int32
		var callsMu sync.Mutex
		var called []int64

		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			cur := inFlight.Add(1)
			for {
				prev := maxInFlight.Load()
				if cur <= prev || maxInFlight.CompareAndSwap(prev, cur) {
					break
				}
			}
			time.Sleep(10 * time.Millisecond)
			task := tasks[0].(*socket.GetContactsFullTask)
			callsMu.Lock()
			called = append(called, task.ContactID)
			callsMu.Unlock()
			inFlight.Add(-1)
			if task.ContactID == 921 {
				return nil, httpclient.ErrRateLimited
			}
			return &table.LSTable{
				LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
					{Id: task.ContactID, Name: "Person " + strconv.FormatInt(task.ContactID, 10)},
				},
			}, nil
		}

		// Supply unsorted + duplicate entries; scheduleContactFetches sorts so 920 runs first,
		// 921 hits rate_limited, and 922 is never attempted.
		m.revisitStoredPlaceholderChats([]StoredChat{
			{RemoteChatID: "e2ee:922@msgr", Kind: "direct", Title: "username"},
			{RemoteChatID: "e2ee:920@msgr", Kind: "direct", Title: "username"},
			{RemoteChatID: "e2ee:921@msgr", Kind: "direct", Title: "username"},
			{RemoteChatID: "e2ee:920@msgr", Kind: "direct", Title: "USERNAME"},
		})
		waitForContactWorkerIdle(t, m)

		if got := maxInFlight.Load(); got != 1 {
			t.Fatalf("max concurrent startup lookups = %d, want 1", got)
		}
		callsMu.Lock()
		gotCalled := append([]int64(nil), called...)
		callsMu.Unlock()
		if len(gotCalled) != 2 || gotCalled[0] != 920 || gotCalled[1] != 921 {
			t.Fatalf("lookup sequence = %v, want [920 921] (922 must be dropped after rate limit)", gotCalled)
		}

		upserts := chatUpsertEvents(t, &out)
		if len(upserts) != 1 || upserts[0].RemoteChatID != "e2ee:920@msgr" || upserts[0].Title != "Person 920" {
			t.Fatalf("chat_upserted events = %+v, want only e2ee:920@msgr / Person 920", upserts)
		}
	})

	t.Run("honours temporary ban floor before startup lookup", func(t *testing.T) {
		var out syncBuffer
		m := newContactTestMessenger(t, &out)

		const banWait = 45 * time.Millisecond
		var fetchedAt atomic.Int64
		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			fetchedAt.Store(time.Now().UnixNano())
			task := tasks[0].(*socket.GetContactsFullTask)
			return &table.LSTable{
				LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{
					{Id: task.ContactID, Name: "After Startup Ban"},
				},
			}, nil
		}

		startedAt := time.Now()
		m.handleE2EEEvent(&events.TemporaryBan{Expire: banWait})
		m.revisitStoredPlaceholderChats([]StoredChat{
			{RemoteChatID: "e2ee:930@msgr", Kind: "direct", Title: "username"},
		})
		waitForContactWorkerIdle(t, m)

		gotTime := fetchedAt.Load()
		if gotTime == 0 {
			t.Fatal("startup repair lookup did not run after TemporaryBan expired")
		}
		if elapsed := time.Unix(0, gotTime).Sub(startedAt); elapsed < banWait-5*time.Millisecond {
			t.Fatalf("startup repair lookup ran after %v, before TemporaryBan (%v) elapsed", elapsed, banWait)
		}
	})
}

// TestParseStartParamsAndWireCompat verifies that start accepts empty, null, "{}", and
// stored_chats payloads, and rejects malformed JSON with invalid_input.
func TestParseStartParamsAndWireCompat(t *testing.T) {
	for _, empty := range []json.RawMessage{nil, json.RawMessage(``), json.RawMessage(`null`), json.RawMessage(`{}`)} {
		p, werr := parseStartParams(empty)
		if werr != nil || len(p.StoredChats) != 0 {
			t.Fatalf("parseStartParams(%q) = (%+v, %+v), want empty with nil error", string(empty), p, werr)
		}
	}

	raw := json.RawMessage(`{"stored_chats":[{"remote_chat_id":"e2ee:42@msgr","kind":"direct","title":"username","last_activity_at":1234,"unread_count":2,"is_pinned":true,"pin_order":0,"is_archived":false,"is_muted":true}]}`)
	p, werr := parseStartParams(raw)
	if werr != nil {
		t.Fatalf("parseStartParams valid payload failed: %+v", werr)
	}
	if len(p.StoredChats) != 1 || p.StoredChats[0].RemoteChatID != "e2ee:42@msgr" ||
		p.StoredChats[0].Kind != "direct" || p.StoredChats[0].Title != "username" ||
		p.StoredChats[0].LastActivityAt != 1234 || p.StoredChats[0].UnreadCount != 2 ||
		!p.StoredChats[0].IsPinned || p.StoredChats[0].PinOrder == nil || *p.StoredChats[0].PinOrder != 0 ||
		!p.StoredChats[0].IsMuted {
		t.Fatalf("decoded StartParams = %+v, unexpected fields", p)
	}

	m := newContactTestMessenger(t, io.Discard)
	if _, err := m.handle("start", json.RawMessage(`{not-json`)); err == nil || err.Type != "invalid_input" {
		t.Fatalf("handle(start, invalid) = %+v, want invalid_input", err)
	}
}
