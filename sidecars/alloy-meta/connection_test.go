package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waAdv"
	"go.mau.fi/whatsmeow/store"
	"go.mau.fi/whatsmeow/store/sqlstore"
	waTypes "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	waLog "go.mau.fi/whatsmeow/util/log"
)

func newTestMessenger(t *testing.T) *Messenger {
	t.Helper()
	m := newMessenger(zerolog.Nop(), newWriter(io.Discard), defaultSettings())
	m.dataDir = t.TempDir()
	m.ctx = context.Background()
	return m
}

// CONN-8: a failed E2EE start is retried, not logged once.
func TestRetryE2EERetriesUntilSuccess(t *testing.T) {
	calls := 0
	start := func(context.Context) error {
		calls++
		if calls < 3 {
			return errors.New("network unreachable")
		}
		return nil
	}
	var waits []time.Duration
	sleep := func(_ context.Context, d time.Duration) bool {
		waits = append(waits, d)
		return true
	}
	if attempts := retryE2EE(context.Background(), zerolog.Nop(), start, sleep); attempts != 3 || calls != 3 {
		t.Fatalf("retryE2EE made %d attempts (%d calls), want 3", attempts, calls)
	}
	if len(waits) != 2 {
		t.Fatalf("waited %d times, want one wait between the three attempts", len(waits))
	}
}

// CONN-8: the retry loop ends when the run context is cancelled.
func TestRetryE2EEStopsWhenContextEnds(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	calls := 0
	start := func(context.Context) error {
		calls++
		return errors.New("network unreachable")
	}
	sleep := func(context.Context, time.Duration) bool {
		cancel()
		return false
	}
	retryE2EE(ctx, zerolog.Nop(), start, sleep)
	if calls != 1 {
		t.Fatalf("started %d times after cancellation, want 1", calls)
	}
}

// CONN-14: the E2EE backoff carries jitter, bounded to the documented fraction.
func TestJitteredBackoffBounds(t *testing.T) {
	for attempt := 1; attempt <= 10; attempt++ {
		base := e2eeBackoff(attempt)
		if got := jitteredBackoff(base, 0); got != base {
			t.Fatalf("attempt %d: low jitter = %v, want base %v", attempt, got, base)
		}
		high := jitteredBackoff(base, 0.999)
		if high <= base || high > base+base/4 {
			t.Fatalf("attempt %d: high jitter = %v, want (%v, %v]", attempt, high, base, base+base/4)
		}
	}
}

func TestE2EEBackoffVaries(t *testing.T) {
	seen := make(map[time.Duration]bool)
	for range 100 {
		seen[e2eeJitteredBackoff(1)] = true
	}
	if len(seen) < 2 {
		t.Fatalf("100 jittered waits produced %d distinct values; backoff is deterministic", len(seen))
	}
}

// CONN-8: while E2EE is still starting, a data call must be retryable (network), not fatal.
func TestE2EEClientRetryableWhileStarting(t *testing.T) {
	m := newTestMessenger(t)
	m.e2eeClientWait = 5 * time.Millisecond
	m.e2eePending = true
	if _, werr := m.e2eeClient(); werr == nil || werr.Type != "network" {
		t.Fatalf("e2eeClient while starting = %v, want network", werr)
	}
}

func TestE2EEClientNotSupportedWithoutE2EE(t *testing.T) {
	m := newTestMessenger(t)
	m.e2eeClientWait = 5 * time.Millisecond
	if _, werr := m.e2eeClient(); werr == nil || werr.Type != "not_supported" {
		t.Fatalf("e2eeClient without E2EE = %v, want not_supported", werr)
	}
}

// CONN-8: a logged-out E2EE session is reported as needing re-authentication.
func TestE2EELoggedOutReportsNeedsRelogin(t *testing.T) {
	var buf strings.Builder
	m := newMessenger(zerolog.Nop(), newWriter(&buf), defaultSettings())
	m.ctx = context.Background()
	m.handleE2EEEvent(&events.LoggedOut{})
	if !m.e2eeLoggedOut {
		t.Fatal("LoggedOut did not mark the E2EE session logged out")
	}
	if !strings.Contains(buf.String(), "needs_relogin") {
		t.Fatalf("no needs_relogin event emitted: %q", buf.String())
	}
}

// CONN-8: a rejected identity ends the retry loop instead of backing off forever.
func TestPermanentE2EEStartErrorStopsRetry(t *testing.T) {
	if !isPermanentE2EEStartError(dgw.ErrUnauthorized) {
		t.Fatal("an unauthorized start was treated as retryable")
	}
	if !isPermanentE2EEStartError(store.ErrDeviceDeleted) {
		t.Fatal("a deleted device was treated as retryable")
	}
	if isPermanentE2EEStartError(io.EOF) {
		t.Fatal("a dropped socket was treated as permanent")
	}
}

// CONN-15: a failed start reports nothing on the wire. `messagix.Client.Connect` returns after
// starting its own loop instead of dialing, so the failures that reach here (inbox load, a session
// precondition) go back to the caller as start's error and only the caller retries them. Any
// connection state emitted here would be a countdown nobody serves, and it would overwrite the
// attempt count of the retry the caller really runs.
func TestConnectFailureLeavesTheRetryToTheHost(t *testing.T) {
	var buf strings.Builder
	m := newMessenger(zerolog.Nop(), newWriter(&buf), defaultSettings())
	m.ctx = context.Background()

	m.connectFailed()

	if got := buf.String(); got != "" {
		t.Fatalf("a failed start emitted %q, want no connection state", got)
	}
}

// CONN-15: whatsmeow only forces a reconnect after repeated keepalive timeouts when
// EnableAutoReconnect is set, and this connector turns that off so its own retry has a single
// owner. A socket whose peer stopped answering (sleep/wake, wifi flap, NAT timeout) therefore
// never reaches events.Disconnected: the keepalive deadline is the only sign it is dead. Without
// handling it, encrypted chats stay dead for the rest of the session while the account reports
// Online.
func TestE2EEKeepAliveTimeoutRestartsAWedgedSocket(t *testing.T) {
	m := newTestMessenger(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	m.ctx = ctx
	m.e2ee = &whatsmeow.Client{}
	disconnects := 0
	restore := e2eeDisconnectSocket
	e2eeDisconnectSocket = func(*whatsmeow.Client) { disconnects++ }
	defer func() { e2eeDisconnectSocket = restore }()

	m.handleE2EEEvent(&events.KeepAliveTimeout{
		ErrorCount:  4,
		LastSuccess: time.Now().Add(-whatsmeow.KeepAliveMaxFailTime - time.Second),
	})

	if disconnects != 1 {
		t.Fatalf("tore the wedged socket down %d times, want 1", disconnects)
	}
	m.e2eeMu.Lock()
	retry := m.e2eeRetry
	// Drop the client so a timer that fires before Stop cannot dial the zero-value client.
	m.e2ee = nil
	m.e2eeMu.Unlock()
	if retry == nil {
		t.Fatal("no E2EE retry was armed after the socket was torn down")
	}
	retry.Stop()
}

// CONN-15: one dropped keepalive inside what whatsmeow itself tolerates must not tear a session
// down; the socket often recovers, and reconnecting on every lost ping would storm a healthy one.
func TestE2EEKeepAliveTimeoutInsideLibraryDeadlineIsLeftAlone(t *testing.T) {
	m := newTestMessenger(t)
	m.e2ee = &whatsmeow.Client{}
	disconnects := 0
	restore := e2eeDisconnectSocket
	e2eeDisconnectSocket = func(*whatsmeow.Client) { disconnects++ }
	defer func() { e2eeDisconnectSocket = restore }()

	m.handleE2EEEvent(&events.KeepAliveTimeout{
		ErrorCount:  1,
		LastSuccess: time.Now().Add(-time.Second),
	})

	if disconnects != 0 {
		t.Fatalf("tore the socket down %d times inside the library deadline, want 0", disconnects)
	}
	m.e2eeMu.Lock()
	retry := m.e2eeRetry
	m.e2eeMu.Unlock()
	if retry != nil {
		retry.Stop()
		t.Fatal("armed an E2EE retry inside the library deadline")
	}
}

// CONN-15: the permanent-disconnect class whatsmeow will not retry on its own still needs this
// connector's retry: the socket can be replaced by a stale connection of our own or rejected
// before the CAT settles, while the Messenger socket keeps the account looking Online. LoggedOut
// is the only member a retry cannot fix, and it is handled before this class.
func TestE2EEPermanentDisconnectArmsARetry(t *testing.T) {
	cases := []struct {
		name string
		evt  any
	}{
		{"stream replaced", &events.StreamReplaced{}},
		{"client outdated", &events.ClientOutdated{}},
		{"cat refresh failed", &events.CATRefreshError{Error: errors.New("reload the page")}},
		{"temporary ban", &events.TemporaryBan{Code: events.TempBanSentToTooManyPeople, Expire: time.Hour}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			m := newTestMessenger(t)
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			m.ctx = ctx
			m.e2ee = &whatsmeow.Client{}
			disconnects := 0
			restore := e2eeDisconnectSocket
			e2eeDisconnectSocket = func(*whatsmeow.Client) { disconnects++ }
			defer func() { e2eeDisconnectSocket = restore }()

			m.handleE2EEEvent(tc.evt)

			if disconnects != 1 {
				t.Fatalf("disconnects=%d after %T, want 1", disconnects, tc.evt)
			}
			m.e2eeMu.Lock()
			attempts, retry := m.e2eeAttempts, m.e2eeRetry
			// Drop the client so a timer that fires before Stop cannot dial the zero-value client.
			m.e2ee = nil
			m.e2eeMu.Unlock()
			if attempts != 1 || retry == nil {
				t.Fatalf("attempts=%d retry=%v after %T, want one armed retry", attempts, retry != nil, tc.evt)
			}
			retry.Stop()
		})
	}
}

// CONN-9: a failed connect resets the run state instead of leaving started set.
func TestConnectFailureResetsStartState(t *testing.T) {
	m := newTestMessenger(t)
	ctx, cancel := context.WithCancel(context.Background())
	m.mu.Lock()
	m.ctx = ctx
	m.cancel = cancel
	m.started = true
	m.online = true
	m.mu.Unlock()

	m.connectFailed()

	m.mu.Lock()
	started, online, runCancel := m.started, m.online, m.cancel
	m.mu.Unlock()
	if started || online {
		t.Fatalf("after a failed connect started=%v online=%v, want false/false", started, online)
	}
	if runCancel != nil {
		t.Fatal("after a failed connect the run cancel is still installed")
	}
	select {
	case <-ctx.Done():
	default:
		t.Fatal("a failed connect left the run context alive")
	}
}

// CONN-12: transport faults are retryable network errors, auth rejections are unauthorized.
func TestMapMetaErrorTransportClassification(t *testing.T) {
	cases := []struct {
		name string
		err  error
		want string
	}{
		{"eof", io.EOF, "network"},
		{"unexpected eof", io.ErrUnexpectedEOF, "network"},
		{"net closed", net.ErrClosed, "network"},
		{"epipe", syscall.EPIPE, "network"},
		{"econnreset", syscall.ECONNRESET, "network"},
		{"wrapped conn reset", &net.OpError{Op: "read", Net: "tcp", Err: syscall.ECONNRESET}, "network"},
		{"dgw pong timeout", dgw.ErrPongTimeout, "network"},
		{"dgw dial", dgw.ErrDial, "network"},
		{"dgw socket not open", dgw.ErrSocketNotOpen, "network"},
		{"dgw unauthorized", dgw.ErrUnauthorized, "unauthorized"},
		{"unknown", errors.New("weird"), "protocol"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := mapMetaError(tc.err); got == nil || got.Type != tc.want {
				t.Fatalf("mapMetaError(%v) = %v, want %s", tc.err, got, tc.want)
			}
		})
	}
}

func TestMapE2EEErrorClassification(t *testing.T) {
	cases := []struct {
		name string
		err  error
		want string
	}{
		{"client nil", whatsmeow.ErrClientIsNil, "not_supported"},
		{"device deleted", store.ErrDeviceDeleted, "unauthorized"},
		{"not logged in", whatsmeow.ErrNotLoggedIn, "unauthorized"},
		{"eof", io.EOF, "network"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := mapE2EEError(tc.err); got == nil || got.Type != tc.want {
				t.Fatalf("mapE2EEError(%v) = %v, want %s", tc.err, got, tc.want)
			}
		})
	}
}

// CONN-11: the sidecar must answer before the host's 60 s timeout.
func TestRequestTimeoutBelowHostTimeout(t *testing.T) {
	if requestTimeout >= 60*time.Second {
		t.Fatalf("requestTimeout = %v, must stay below the host's 60 s", requestTimeout)
	}
	if requestTimeout < 30*time.Second {
		t.Fatalf("requestTimeout = %v, too short for a normal send", requestTimeout)
	}
}

type fakeUser struct{}

func (fakeUser) GetUsername() string  { return "tester" }
func (fakeUser) GetName() string      { return "Tester" }
func (fakeUser) GetAvatarURL() string { return "" }
func (fakeUser) GetFBID() int64       { return 42 }

// CONN-14: the inbox HTTP request runs without m.mu, so other RPCs keep working during it.
func TestLoadInboxReleasesMutexDuringRequest(t *testing.T) {
	m := newTestMessenger(t)
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	entered := make(chan struct{})
	release := make(chan struct{})
	m.loadPage = func(context.Context) (types.UserInfo, *table.LSTable, error) {
		close(entered)
		<-release
		return fakeUser{}, &table.LSTable{}, nil
	}
	done := make(chan *WireError, 1)
	go func() { done <- m.loadInbox(context.Background()) }()
	<-entered

	if !m.mu.TryLock() {
		t.Fatal("loadInbox holds m.mu across the inbox request")
	}
	m.mu.Unlock()

	close(release)
	if werr := <-done; werr != nil {
		t.Fatalf("loadInbox failed: %v", werr)
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.remoteUser != "42" {
		t.Fatalf("remoteUser = %q, want 42", m.remoteUser)
	}
}

type failingWriter struct{ calls int }

func (w *failingWriter) Write([]byte) (int, error) {
	w.calls++
	return 0, errors.New("broken pipe")
}

// CONN-11: a dead stdout is latched, and emitting on it stops the process instead of logging
// the same error for the rest of the session.
func TestWriterLatchesWriteFailure(t *testing.T) {
	under := &failingWriter{}
	out := newWriter(under)
	if err := out.write(NewHello()); err == nil {
		t.Fatal("first write to a broken pipe returned no error")
	}
	if err := out.write(NewHello()); err == nil {
		t.Fatal("second write returned no error")
	}
	if under.calls != 1 {
		t.Fatalf("encoder ran %d times after the pipe broke, want 1", under.calls)
	}
}

func TestEmitExitsWhenStdoutFails(t *testing.T) {
	original := exitProcess
	defer func() { exitProcess = original }()
	exited := make(chan int, 1)
	exitProcess = func(code int) { exited <- code }

	m := newMessenger(zerolog.Nop(), newWriter(&failingWriter{}), defaultSettings())
	m.ctx = context.Background()
	m.emit(NewConnectionEvent(stateOnline()))

	select {
	case code := <-exited:
		if code != 1 {
			t.Fatalf("exit code = %d, want 1", code)
		}
	default:
		t.Fatal("emit on a broken stdout did not exit")
	}
}

// Finding 3: a transient E2EE Connect failure must leave e2eePending set throughout supervisor
// backoff so encrypted sends get retryable network errors instead of fatal NotSupported.
func TestE2EEClientRetryableAfterTransientConnectFailure(t *testing.T) {
	m := newTestMessenger(t)
	m.remoteUser = "42"
	m.e2eeClientWait = 10 * time.Millisecond
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)

	// Seed a saved device row so startE2EE skips RegisterE2EE and reaches e2eeConnectSocket.
	dir := m.e2eeStoreDir()
	if err := os.MkdirAll(dir, 0o700); err != nil {
		t.Fatalf("mkdir e2ee store: %v", err)
	}
	dbPath := filepath.ToSlash(filepath.Join(dir, "e2ee.db"))
	container, err := sqlstore.New(context.Background(), "sqlite",
		"file:"+dbPath+"?_pragma=foreign_keys(1)&_pragma=busy_timeout(5000)", waLog.Noop)
	if err != nil {
		t.Fatalf("open seed store: %v", err)
	}
	dev := container.NewDevice()
	dev.ID = &waTypes.JID{User: "42", Server: waTypes.MessengerServer}
	dev.Account = &waAdv.ADVSignedDeviceIdentity{
		Details:             []byte{1},
		AccountSignature:    make([]byte, 64),
		AccountSignatureKey: make([]byte, 32),
		DeviceSignature:     make([]byte, 64),
	}
	if err := dev.Save(context.Background()); err != nil {
		_ = container.Close()
		t.Fatalf("save seed device: %v", err)
	}
	_ = container.Close()

	origConnect := e2eeConnectSocket
	defer func() { e2eeConnectSocket = origConnect }()
	e2eeConnectSocket = func(*whatsmeow.Client) error { return io.EOF }

	m.e2eeMu.Lock()
	m.e2eePending = true
	m.e2eeMu.Unlock()

	if err := m.startE2EE(context.Background()); err == nil {
		t.Fatal("expected startE2EE to fail on transient dial error")
	}

	// While supervisor is in retry backoff (client == nil), e2eeClient must return retryable
	// network, never fatal not_supported.
	if _, werr := m.e2eeClient(); werr == nil || werr.Type != "network" {
		t.Fatalf("e2eeClient during transient E2EE retry = %v, want network", werr)
	}

	// Once a subsequent Connect succeeds, e2eePending clears.
	e2eeConnectSocket = func(*whatsmeow.Client) error { return nil }
	if err := m.startE2EE(context.Background()); err != nil {
		t.Fatalf("second startE2EE failed: %v", err)
	}
	m.e2eeMu.Lock()
	pendingAfterSuccess := m.e2eePending
	m.e2eeMu.Unlock()
	if pendingAfterSuccess {
		t.Fatal("e2eePending stayed true after Connect succeeded")
	}
	_ = m.stop()

	// After stop (or on a fresh account without E2EE), genuinely unsupported is preserved.
	if _, werr := m.e2eeClient(); werr == nil || werr.Type != "not_supported" {
		t.Fatalf("e2eeClient after stop = %v, want not_supported", werr)
	}
}

// Finding 5: messagix emits TransientDisconnectEvent before resetting attempts=0/delay=0 after a
// >2 min connection, so dropping from Online must report attempt=1 with no seconds (no bogus 256s),
// and subsequent post-reset failures numbered 0/1/2 must count consecutive actual failures and
// report the real 2s/4s/8s delays.
func TestTransientDisconnectAfterOnlineAndPostResetFailures(t *testing.T) {
	var buf strings.Builder
	m := newMessenger(zerolog.Nop(), newWriter(&buf), defaultSettings())
	m.ctx = context.Background()

	type wireFrame struct {
		Event struct {
			Type  string          `json:"type"`
			State ConnectionState `json:"state"`
		} `json:"event"`
	}
	parseEvents := func() []ConnectionState {
		var out []ConnectionState
		for _, line := range strings.Split(strings.TrimSpace(buf.String()), "\n") {
			if line == "" {
				continue
			}
			var f wireFrame
			if err := json.Unmarshal([]byte(line), &f); err != nil {
				t.Fatalf("decode frame %q: %v", line, err)
			}
			if f.Event.Type == "connection" {
				out = append(out, f.Event.State)
			}
		}
		buf.Reset()
		return out
	}

	// Several failures before connecting (1-based initial messagix attempts: 1->2s, 2->4s).
	m.handleMessagixEvent(context.Background(), &messagix.TransientDisconnectEvent{Err: io.EOF, ConnectionAttempts: 1})
	m.handleMessagixEvent(context.Background(), &messagix.TransientDisconnectEvent{Err: io.EOF, ConnectionAttempts: 2})
	m.handleMessagixEvent(context.Background(), &messagix.ConnectedEvent{})
	// Drop after a long-lived session that previously reached attempt 8.
	m.handleMessagixEvent(context.Background(), &messagix.TransientDisconnectEvent{Err: io.EOF, ConnectionAttempts: 8})
	// Immediate redial fails -> messagix emits 0 (sleeps 2s), then 1 (sleeps 4s), then 2 (sleeps 8s).
	m.handleMessagixEvent(context.Background(), &messagix.TransientDisconnectEvent{Err: io.EOF, ConnectionAttempts: 0})
	m.handleMessagixEvent(context.Background(), &messagix.TransientDisconnectEvent{Err: io.EOF, ConnectionAttempts: 1})
	m.handleMessagixEvent(context.Background(), &messagix.TransientDisconnectEvent{Err: io.EOF, ConnectionAttempts: 2})

	states := parseEvents()
	if len(states) != 7 {
		t.Fatalf("got %d connection states, want 7: %+v", len(states), states)
	}
	checkOffline := func(idx int, wantAttempt uint32, wantMs *uint64) {
		t.Helper()
		s := states[idx]
		if s.Type != "offline" {
			t.Fatalf("state[%d].Type = %q, want offline", idx, s.Type)
		}
		if s.Attempt != wantAttempt {
			t.Fatalf("state[%d].Attempt = %d, want %d", idx, s.Attempt, wantAttempt)
		}
		if wantMs == nil {
			if s.NextRetryMillis != nil {
				t.Fatalf("state[%d].NextRetryMillis = %d, want nil", idx, *s.NextRetryMillis)
			}
		} else if s.NextRetryMillis == nil || *s.NextRetryMillis != *wantMs {
			t.Fatalf("state[%d].NextRetryMillis = %v, want %d", idx, s.NextRetryMillis, *wantMs)
		}
	}
	ms := func(v uint64) *uint64 { return &v }

	checkOffline(0, 1, ms(2000))
	checkOffline(1, 2, ms(4000))
	if states[2].Type != "online" {
		t.Fatalf("state[2].Type = %q, want online", states[2].Type)
	}
	// Drop from online: attempt 1, no guessed countdown.
	checkOffline(3, 1, nil)
	// Consecutive actual failures after reset (0 -> 2s, 1 -> 4s, 2 -> 8s).
	checkOffline(4, 1, ms(2000))
	checkOffline(5, 2, ms(4000))
	checkOffline(6, 3, ms(8000))
}

// Finding 6a: PermanentDisconnect fires before the peer closes the websocket, and whatsmeow calls
// expectDisconnect() so no Disconnected event follows. If the peer delays closing past the retry
// timer, reconnectE2EE must not see IsConnected()==true and drop the only retry timer.
func TestE2EEPermanentDisconnectWithDelayedCloseForcesTeardownAndReconnects(t *testing.T) {
	m := newTestMessenger(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	m.ctx = ctx
	m.e2ee = &whatsmeow.Client{}

	connected := true
	disconnects := 0
	connects := 0
	var scheduledFn func()

	origDisconnect := e2eeDisconnectSocket
	origConnect := e2eeConnectSocket
	origIsConnected := e2eeIsConnected
	origAfterFunc := e2eeAfterFunc
	defer func() {
		e2eeDisconnectSocket = origDisconnect
		e2eeConnectSocket = origConnect
		e2eeIsConnected = origIsConnected
		e2eeAfterFunc = origAfterFunc
	}()

	e2eeDisconnectSocket = func(*whatsmeow.Client) {
		disconnects++
		connected = false
	}
	e2eeIsConnected = func(*whatsmeow.Client) bool { return connected }
	e2eeConnectSocket = func(*whatsmeow.Client) error {
		connects++
		connected = true
		return nil
	}
	e2eeAfterFunc = func(_ time.Duration, f func()) *time.Timer {
		scheduledFn = f
		timer := time.NewTimer(time.Hour)
		timer.Stop()
		return timer
	}

	m.handleE2EEEvent(&events.StreamReplaced{})
	if scheduledFn == nil {
		t.Fatal("PermanentDisconnect did not schedule a reconnect")
	}
	// Fire the scheduled retry while peer would otherwise still hold the old socket open.
	scheduledFn()

	if disconnects != 1 {
		t.Fatalf("disconnects = %d, want 1 (must force teardown on PermanentDisconnect)", disconnects)
	}
	if connects != 1 {
		t.Fatalf("connects = %d, want 1 (delayed peer close consumed the only timer without dialing)", connects)
	}
}

// Finding 6b: TemporaryBan carries an Expire duration that must be honored as a minimum retry delay.
func TestE2EETemporaryBanRespectsExpireMinimum(t *testing.T) {
	m := newTestMessenger(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	m.ctx = ctx
	m.e2ee = &whatsmeow.Client{}

	var scheduledWait time.Duration
	origDisconnect := e2eeDisconnectSocket
	origAfterFunc := e2eeAfterFunc
	defer func() {
		e2eeDisconnectSocket = origDisconnect
		e2eeAfterFunc = origAfterFunc
	}()
	e2eeDisconnectSocket = func(*whatsmeow.Client) {}
	e2eeAfterFunc = func(d time.Duration, _ func()) *time.Timer {
		scheduledWait = d
		timer := time.NewTimer(time.Hour)
		timer.Stop()
		return timer
	}

	m.handleE2EEEvent(&events.TemporaryBan{
		Code:   events.TempBanSentToTooManyPeople,
		Expire: time.Hour,
	})

	if scheduledWait < time.Hour {
		t.Fatalf("TemporaryBan scheduled retry in %v, want at least %v", scheduledWait, time.Hour)
	}
}

func TestE2EEConnectFailureTearsDownSocket(t *testing.T) {
	m := newTestMessenger(t)
	m.e2ee = &whatsmeow.Client{}
	defer m.cancelE2EERetry()
	old := e2eeDisconnectSocket
	defer func() { e2eeDisconnectSocket = old }()
	closed := false
	e2eeDisconnectSocket = func(*whatsmeow.Client) { closed = true }
	m.handleE2EEEvent(&events.ConnectFailure{Reason: events.ConnectFailureGeneric})
	if !closed {
		t.Error("ConnectFailure bypasses teardown")
	}
}

func TestE2EEConnectFailureLoggedOutNeedsRelogin(t *testing.T) {
	reasons := []events.ConnectFailureReason{
		events.ConnectFailureLoggedOut,
		events.ConnectFailureMainDeviceGone,
		events.ConnectFailureUnknownLogout,
	}
	for _, reason := range reasons {
		t.Run(reason.NumberString(), func(t *testing.T) {
			var buf strings.Builder
			m := newMessenger(zerolog.Nop(), newWriter(&buf), defaultSettings())
			m.ctx = context.Background()
			m.e2ee = &whatsmeow.Client{}
			defer m.cancelE2EERetry()
			old := e2eeDisconnectSocket
			defer func() { e2eeDisconnectSocket = old }()
			closed := false
			e2eeDisconnectSocket = func(*whatsmeow.Client) { closed = true }

			m.handleE2EEEvent(&events.ConnectFailure{Reason: reason})

			if closed {
				t.Fatalf("LoggedOut-class ConnectFailure(%v) tore down socket for retry", reason)
			}
			m.e2eeMu.Lock()
			loggedOut, retry := m.e2eeLoggedOut, m.e2eeRetry
			m.e2eeMu.Unlock()
			if !loggedOut {
				t.Fatalf("ConnectFailure(%v) did not mark e2eeLoggedOut", reason)
			}
			if retry != nil {
				t.Fatalf("ConnectFailure(%v) scheduled a reconnect", reason)
			}
			if !strings.Contains(buf.String(), "needs_relogin") {
				t.Fatalf("ConnectFailure(%v) emitted %q, want needs_relogin", reason, buf.String())
			}
		})
	}
}

func TestE2EETemporaryBanDuringReconnectNotOverriddenByBackoff(t *testing.T) {
	m := newTestMessenger(t)
	m.e2ee = &whatsmeow.Client{}
	defer m.cancelE2EERetry()
	disc, dial, sched := e2eeDisconnectSocket, e2eeConnectSocket, e2eeAfterFunc
	defer func() { e2eeDisconnectSocket, e2eeConnectSocket, e2eeAfterFunc = disc, dial, sched }()
	e2eeDisconnectSocket = func(*whatsmeow.Client) {}
	e2eeConnectSocket = func(*whatsmeow.Client) error {
		m.handleE2EEEvent(&events.TemporaryBan{Expire: time.Hour})
		return nil
	}
	var waits []time.Duration
	e2eeAfterFunc = func(d time.Duration, _ func()) *time.Timer {
		waits = append(waits, d)
		return time.NewTimer(time.Hour)
	}
	m.reconnectE2EE(context.Background(), 1)
	if len(waits) == 0 || waits[len(waits)-1] < time.Hour {
		t.Errorf("ban overridden, waits=%v", waits)
	}
}

func TestE2EEPreAdmittedSendOvertakenByStopFailsAsNetwork(t *testing.T) {
	m := newTestMessenger(t)
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	m.ctx, m.cancel = context.WithCancel(context.Background())
	m.started = true
	m.e2eePending = true
	m.e2eeClientWait = time.Second
	client, werr := m.requireClient()
	if werr != nil {
		t.Fatalf("unexpected %v", werr)
	}
	m.stop()
	_, werr = m.sendE2EE(context.Background(), client, OutgoingMessage{}, waTypes.JID{})
	if werr == nil || werr.Type != "network" {
		t.Errorf("pre-admitted encrypted send failed as %v", werr)
	}
}

func TestE2EESupervisorSleepHonorsBanWithNilClient(t *testing.T) {
	m := newTestMessenger(t)
	m.handleE2EEEvent(&events.TemporaryBan{Expire: time.Hour})

	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if m.e2eeSupervisorSleep(ctx, time.Millisecond) {
		t.Fatal("e2eeSupervisorSleep returned true during an active TemporaryBan with nil client")
	}
}

func TestE2EESupervisorSleepExtendsWaitOnMidSleepBan(t *testing.T) {
	m := newTestMessenger(t)
	ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
	defer cancel()

	done := make(chan struct{})
	go func() {
		defer close(done)
		time.Sleep(5 * time.Millisecond)
		m.handleE2EEEvent(&events.TemporaryBan{Expire: time.Hour})
	}()

	ok := m.e2eeSupervisorSleep(ctx, 20*time.Millisecond)
	<-done
	if ok {
		t.Fatal("e2eeSupervisorSleep returned true after a TemporaryBan arrived mid-backoff")
	}
}

func TestE2EESupervisorSleepWithoutBanReturnsPromptly(t *testing.T) {
	m := newTestMessenger(t)
	ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
	defer cancel()
	if !m.e2eeSupervisorSleep(ctx, time.Millisecond) {
		t.Fatal("e2eeSupervisorSleep returned false with no ban")
	}
}

func TestE2EETemporaryBanIgnoredAfterStop(t *testing.T) {
	m := newTestMessenger(t)
	stoppedCtx, cancel := context.WithCancel(context.Background())
	cancel()
	m.ctx = stoppedCtx

	m.handleE2EEEvent(&events.TemporaryBan{Expire: time.Hour})

	m.e2eeMu.Lock()
	floor := m.e2eeMinRetryAt
	m.e2eeMu.Unlock()
	if !floor.IsZero() {
		t.Fatalf("late TemporaryBan after stop recorded floor %v, want zero", floor)
	}
}
