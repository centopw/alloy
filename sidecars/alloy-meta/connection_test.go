package main

import (
	"context"
	"errors"
	"io"
	"net"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/store"
	"go.mau.fi/whatsmeow/types/events"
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

	m.connectFailed(errors.New("dial tcp: connection refused"))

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
