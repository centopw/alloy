package main

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"io"
	"math"
	"math/rand"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/store"
	"go.mau.fi/whatsmeow/store/sqlstore"
	waTypes "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"go.mau.fi/whatsmeow/util/cbcutil"
	"go.mau.fi/whatsmeow/util/hkdfutil"
	waLog "go.mau.fi/whatsmeow/util/log"
)

// e2eeMediaRef is the opaque MediaRef.remote_ref used for encrypted attachments. It carries
// exactly what fetch_media needs to decrypt and download, and nothing the host should read.
//
// When IsArchive is false, DirectPath is a relative WhatsApp media path starting with "/" for a
// live download. When IsArchive is true, DirectPath is the archive's own HTTPS CDN URL restored
// from Meta's encrypted archive: both serve the same encrypted blob, encrypted and authenticated
// with MediaKey, FileSHA256 and FileEncSHA256.
type e2eeMediaRef struct {
	E2EE          bool   `json:"e2ee"`
	IsArchive     bool   `json:"is_archive,omitempty"`
	MediaType     string `json:"media_type"`
	DirectPath    string `json:"direct_path"`
	MediaKey      []byte `json:"media_key"`
	FileSHA256    []byte `json:"file_sha256"`
	FileEncSHA256 []byte `json:"file_enc_sha256"`
}

const e2eeRefPrefix = "e2ee:"

func encodeE2EEMediaRef(mediaType whatsmeow.MediaType, path string, key, fileHash, encHash []byte) string {
	return encodeE2EEMediaRefWithArchive(mediaType, path, key, fileHash, encHash, false)
}

func encodeArchiveE2EEMediaRef(mediaType whatsmeow.MediaType, archiveURL string, key, fileHash, encHash []byte) string {
	return encodeE2EEMediaRefWithArchive(mediaType, archiveURL, key, fileHash, encHash, true)
}

func encodeE2EEMediaRefWithArchive(mediaType whatsmeow.MediaType, path string, key, fileHash, encHash []byte, isArchive bool) string {
	raw, _ := json.Marshal(e2eeMediaRef{
		E2EE:          true,
		IsArchive:     isArchive,
		MediaType:     string(mediaType),
		DirectPath:    path,
		MediaKey:      key,
		FileSHA256:    fileHash,
		FileEncSHA256: encHash,
	})
	return e2eeRefPrefix + base64.RawURLEncoding.EncodeToString(raw)
}

// isValidLiveDirectPath reports whether path is a host-relative WhatsApp media path (starts with
// a single "/" and carries no scheme, host or userinfo).
func isValidLiveDirectPath(path string) bool {
	if !strings.HasPrefix(path, "/") || strings.HasPrefix(path, "//") {
		return false
	}
	if strings.Contains(path, "://") || strings.ContainsAny(path, "\\\r\n") {
		return false
	}
	u, err := url.Parse(path)
	if err != nil {
		return false
	}
	return u.Scheme == "" && u.Host == "" && u.User == nil && strings.HasPrefix(u.Path, "/")
}

func decodeE2EEMediaRef(ref string) (*e2eeMediaRef, error) {
	if len(ref) <= len(e2eeRefPrefix) || ref[:len(e2eeRefPrefix)] != e2eeRefPrefix {
		return nil, fmt.Errorf("not an e2ee media reference")
	}
	raw, err := base64.RawURLEncoding.DecodeString(ref[len(e2eeRefPrefix):])
	if err != nil {
		return nil, fmt.Errorf("malformed e2ee media reference: %w", err)
	}
	var decoded e2eeMediaRef
	if err := json.Unmarshal(raw, &decoded); err != nil {
		return nil, fmt.Errorf("malformed e2ee media reference: %w", err)
	}
	if !decoded.E2EE || decoded.DirectPath == "" || len(decoded.MediaKey) == 0 {
		return nil, fmt.Errorf("incomplete e2ee media reference")
	}
	return &decoded, nil
}

// e2eeClientWait bounds how long a data call waits for the E2EE socket before failing.
const e2eeClientWait = 10 * time.Second

// e2eeClient returns the connected WhatsApp client. A socket that is still starting, reconnecting,
// or being torn down by stop() is a retryable network error, not NotSupported: NotSupported is
// fatal for the host's outbox row, so a startup outage or reconnect teardown would otherwise fail
// encrypted sends for good.
func (m *Messenger) e2eeClient() (*whatsmeow.Client, *WireError) {
	wait := m.e2eeClientWait
	if wait <= 0 {
		wait = e2eeClientWait
	}
	deadline := time.Now().Add(wait)
	for {
		m.e2eeMu.Lock()
		client := m.e2ee
		pending := m.e2eePending
		e2eeLoggedOut := m.e2eeLoggedOut
		m.e2eeMu.Unlock()
		if e2eeLoggedOut {
			return nil, errUnauthorized()
		}
		if client != nil && client.IsConnected() {
			return client, nil
		}
		m.mu.Lock()
		runCtx := m.ctx
		started := m.started
		loggedOut := m.loggedOut
		m.mu.Unlock()
		if loggedOut {
			return nil, errUnauthorized()
		}
		if runCtx != nil && runCtx.Err() != nil {
			return nil, errNetwork("the e2ee client is not connected")
		}
		if !pending && !started && client == nil {
			return nil, errNotSupported("e2ee")
		}
		if time.Now().After(deadline) {
			return nil, errNetwork("the e2ee client is not connected yet")
		}
		if runCtx != nil {
			timer := time.NewTimer(100 * time.Millisecond)
			select {
			case <-runCtx.Done():
				timer.Stop()
				return nil, errNetwork("the e2ee client is not connected")
			case <-timer.C:
			}
		} else {
			time.Sleep(100 * time.Millisecond)
		}
	}
}

func (m *Messenger) e2eeStoreDir() string {
	m.mu.Lock()
	user := m.remoteUser
	m.mu.Unlock()
	return filepath.Join(m.dataDir, user)
}

// startE2EE opens the per-account WhatsApp device store and connects the E2EE socket. A fresh
// account registers a device with the ARMADILLO/ICDC endpoint first.
func (m *Messenger) startE2EE(ctx context.Context) error {
	m.e2eeMu.Lock()
	already := m.e2ee != nil
	busy := m.e2eeBusy
	if !already && !busy {
		if m.deviceStore != nil {
			// A previous session's store outlived its client; opening a second connection on the
			// same file would keep two Signal states for one device identity.
			stale := m.deviceStore
			m.deviceStore = nil
			m.device = nil
			_ = stale.Close()
		}
		m.e2eeBusy = true
	}
	m.e2eeMu.Unlock()
	if already || busy {
		return nil
	}
	defer func() {
		m.e2eeMu.Lock()
		m.e2eeBusy = false
		m.e2eeMu.Unlock()
	}()
	m.mu.Lock()
	user := m.remoteUser
	ownID := m.ownID
	cli := m.cli
	m.mu.Unlock()
	if user == "" || cli == nil {
		return fmt.Errorf("no session to attach the E2EE client to")
	}

	dir := m.e2eeStoreDir()
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return fmt.Errorf("create e2ee store directory: %w", err)
	}
	dbPath := filepath.ToSlash(filepath.Join(dir, "e2ee.db"))
	waLogger := waLog.Zerolog(dependencyLogger(m.log.With().Str("component", "whatsmeow").Logger()))
	container, err := sqlstore.New(ctx, "sqlite",
		"file:"+dbPath+"?_pragma=foreign_keys(1)&_pragma=busy_timeout(5000)", waLogger)
	if err != nil {
		return fmt.Errorf("open e2ee store: %w", err)
	}
	device, err := container.GetFirstDevice(ctx)
	if err != nil {
		_ = container.Close()
		return fmt.Errorf("read e2ee device: %w", err)
	}
	// GetFirstDevice returns an unsaved device when the store is empty.
	isNew := device.ID == nil
	cli.SetDevice(device)
	if isNew {
		// Register under the device id the Messenger Lite login created, as mautrix-meta's own
		// connector does (connectE2EE). A cookie session has none (uuid.Nil), and the library then
		// picks a random one.
		device.FacebookUUID = cli.MessengerLite.GetSuggestedDeviceID()
		if err := cli.RegisterE2EE(ctx, ownID); err != nil {
			_ = container.Close()
			return fmt.Errorf("register e2ee device: %w", err)
		}
		if err := device.Save(ctx); err != nil {
			_ = container.Close()
			return fmt.Errorf("save e2ee device: %w", err)
		}
	}

	e2ee, err := cli.PrepareE2EEClient()
	if err != nil {
		_ = container.Close()
		return fmt.Errorf("prepare e2ee client: %w", err)
	}
	configureE2EEClient(e2ee, m.handleE2EEEvent)
	// Retry receipts for outgoing messages are answered by whatsmeow itself: it looks the original
	// plaintext up, re-encrypts it for the device that failed to decrypt and re-sends the frame
	// (retry.go handleRetryReceipt). The in-memory ring buffer only covers the current process, so
	// persist the payloads in the device store as well: this sidecar reconnects constantly, and a
	// retry for a frame sent before the last restart still has to be answerable.
	if e2ee.Store != nil && e2ee.Store.EventBuffer != nil {
		e2ee.UseRetryMessageStore = true
	}

	m.e2eeMu.Lock()
	m.e2ee = e2ee
	m.e2eeLoggedOut = false
	m.deviceStore = container
	m.device = device
	m.e2eeMu.Unlock()

	if err := e2eeConnectSocket(e2ee); err != nil {
		// Drop the half-built client so the supervisor's next attempt builds a fresh one; leaving
		// it in place would make startE2EE report success on its own leftovers. Keep e2eePending
		// set across transient Connect failures so encrypted sends stay retryable (network) while
		// the supervisor backs off.
		m.e2eeMu.Lock()
		if m.e2ee == e2ee {
			m.e2ee = nil
			m.deviceStore = nil
			m.device = nil
		}
		m.e2eeMu.Unlock()
		e2eeDisconnectSocket(e2ee)
		_ = container.Close()
		return fmt.Errorf("connect e2ee socket: %w", err)
	}
	m.e2eeMu.Lock()
	if m.e2ee == e2ee {
		m.e2eePending = false
	}
	m.e2eeMu.Unlock()
	return nil
}

// e2eeDisconnectSocket, e2eeConnectSocket, e2eeIsConnected, and e2eeAfterFunc wrap the
// whatsmeow socket and timer operations so unit tests can exercise disconnect/reconnect paths
// without opening a live WhatsApp socket.
var (
	e2eeDisconnectSocket = func(client *whatsmeow.Client) { client.Disconnect() }
	e2eeConnectSocket    = func(client *whatsmeow.Client) error { return client.Connect() }
	e2eeIsConnected      = func(client *whatsmeow.Client) bool { return client.IsConnected() }
	e2eeAfterFunc        = time.AfterFunc
)

// configureE2EEClient wires a prepared client to this connector. scheduleE2EEReconnect is the
// only reconnect owner: whatsmeow's own auto-reconnect would race it with a second Connect() and
// two Signal loops over one device identity.
func configureE2EEClient(client *whatsmeow.Client, handler func(any) bool) {
	client.EnableAutoReconnect = false
	client.InitialAutoReconnect = false
	client.AddEventHandlerWithSuccessStatus(handler)
}

func (m *Messenger) handleE2EEEvent(raw any) bool {
	ctx := m.backgroundCtx()
	switch evt := raw.(type) {
	case *events.FBMessage:
		m.handleFBMessage(ctx, evt)
	case *events.Receipt:
		m.handleE2EEReceipt(ctx, evt)
	case *events.ChatPresence:
		m.handleE2EETyping(evt)
	case *events.UndecryptableMessage:
		m.handleE2EEUndecryptable(evt)
	case *events.Connected:
		m.log.Debug().Msg("E2EE socket connected")
		m.e2eeMu.Lock()
		m.e2eeAttempts = 0
		m.e2eeMinRetryAt = time.Time{}
		client := m.e2ee
		m.e2eeMu.Unlock()
		if client != nil {
			if err := client.SendPresence(ctx, waTypes.PresenceAvailable); err != nil {
				m.log.Debug().Err(err).Msg("Failed to mark the E2EE client available")
			}
			m.topUpE2EEPreKeys(ctx, client)
		}
	case *events.Disconnected:
		m.scheduleE2EEReconnect("socket closed")
	case *events.LoggedOut:
		m.handleE2EELoggedOut()
	case *events.ConnectFailure:
		if evt.Reason.IsLoggedOut() {
			m.handleE2EELoggedOut()
			return true
		}
		// ConnectFailure is a PermanentDisconnect: whatsmeow calls expectDisconnect() before
		// dispatching it and the peer may not have closed the socket yet, so tear it down before
		// arming the retry just like the other retryable PermanentDisconnect events.
		m.recoverStalledE2EE(evt.Reason.String())
	case *events.KeepAliveTimeout:
		// whatsmeow forces its own reconnect once keepalives have failed for KeepAliveMaxFailTime,
		// but only while EnableAutoReconnect is set, and this connector turns that off so its one
		// retry owner never races the library. A peer that stops answering without closing the
		// socket (sleep/wake, a wifi flap, a NAT timeout) then emits no Disconnected at all, so
		// this deadline is the only sign the socket is dead; give up on it here.
		if time.Since(evt.LastSuccess) >= whatsmeow.KeepAliveMaxFailTime {
			m.log.Warn().Int("errors", evt.ErrorCount).
				Dur("since_last_pong", time.Since(evt.LastSuccess)).
				Msg("E2EE socket stopped answering keepalives; reconnecting")
			m.recoverStalledE2EE("keepalive timed out")
		}
	case events.PermanentDisconnect:
		// whatsmeow does not retry this class on its own, and it calls expectDisconnect() before
		// emitting it, so no Disconnected event follows either — and the event fires BEFORE the
		// peer closes the socket. Tear the socket down immediately just like a wedged keepalive so
		// a delayed peer close cannot leave IsConnected()==true when the retry timer fires and
		// consume the only timer. LoggedOut was handled above; it is the one member a retry cannot
		// fix. TemporaryBan carries an Expire duration that must act as a minimum retry delay.
		minWait := time.Duration(0)
		if ban, ok := evt.(*events.TemporaryBan); ok && ban.Expire > 0 {
			minWait = ban.Expire
		}
		m.log.Warn().Str("reason", evt.PermanentDisconnectDescription()).
			Dur("min_wait", minWait).
			Msg("E2EE socket hit a permanent disconnect; tearing down and retrying")
		m.recoverStalledE2EEWithMinWait(evt.PermanentDisconnectDescription(), minWait)
	default:
		_ = evt
	}
	return true
}

// handleE2EELoggedOut marks the E2EE session logged out, cancels retries, and notifies the host.
func (m *Messenger) handleE2EELoggedOut() {
	m.log.Warn().Msg("E2EE session logged out; encrypted chats need a fresh login")
	m.e2eeMu.Lock()
	m.e2eeLoggedOut = true
	m.e2eeMu.Unlock()
	m.cancelE2EERetry()
	// Without this the host never learns that the encrypted side needs re-authentication:
	// every later E2EE send would just retry against a dead identity.
	m.emit(NewConnectionEvent(stateNeedsRelogin()))
}

// recoverStalledE2EE tears down an E2EE socket the server stopped answering and arms the retry.
// Disconnecting first marks the teardown expected, so whatsmeow emits no second event and the armed
// retry is the only reconnect in flight.
func (m *Messenger) recoverStalledE2EE(reason string) {
	m.recoverStalledE2EEWithMinWait(reason, 0)
}

func (m *Messenger) recoverStalledE2EEWithMinWait(reason string, minWait time.Duration) {
	m.e2eeMu.Lock()
	client := m.e2ee
	m.e2eeMu.Unlock()
	if client != nil {
		e2eeDisconnectSocket(client)
	}
	m.scheduleE2EEReconnectWithMinWait(reason, minWait)
}

// e2eeBackoffLimit caps the wait between E2EE reconnect attempts. A socket that stays down is
// retried every minute, not in a tight loop.
const e2eeBackoffLimit = 60 * time.Second

// e2eeBackoff is the wait before the given 1-based reconnect attempt: one second, doubling, capped
// at e2eeBackoffLimit.
func e2eeBackoff(attempt int) time.Duration {
	wait := time.Second
	for i := 1; i < attempt && wait < e2eeBackoffLimit; i++ {
		wait *= 2
	}
	if wait > e2eeBackoffLimit {
		return e2eeBackoffLimit
	}
	return wait
}

// e2eeJitterFraction is the share of a backoff wait added as random jitter, so several accounts
// that went down together do not reconnect in lockstep.
const e2eeJitterFraction = 1.0 / 4

// jitteredBackoff spreads base by up to e2eeJitterFraction; rnd is a fraction in [0,1).
func jitteredBackoff(base time.Duration, rnd float64) time.Duration {
	if base <= 0 {
		return base
	}
	return base + time.Duration(float64(base)*e2eeJitterFraction*rnd)
}

// e2eeJitteredBackoff is the capped exponential E2EE schedule plus jitter.
func e2eeJitteredBackoff(attempt int) time.Duration {
	return jitteredBackoff(e2eeBackoff(attempt), rand.Float64())
}

// e2eeSupervisor keeps bringing the E2EE client up until runCtx ends. A start that fails (for
// example a network outage at launch) must not cost encrypted chats for the rest of the session.
func (m *Messenger) e2eeSupervisor(ctx context.Context) {
	m.e2eeMu.Lock()
	m.e2eePending = true
	m.e2eeMu.Unlock()
	start := func(ctx context.Context) error {
		err := m.startE2EE(ctx)
		if err == nil || !isPermanentE2EEStartError(err) {
			return err
		}
		// A rejected device identity never starts however often it is retried: report the relogin
		// and stop the loop instead of backing off forever.
		m.e2eeMu.Lock()
		m.e2eePending = false
		m.e2eeLoggedOut = true
		m.e2eeMu.Unlock()
		m.markNeedsRelogin()
		return nil
	}
	retryE2EE(ctx, m.log, start, m.e2eeSupervisorSleep)
}

// isPermanentE2EEStartError says whether a failed start can never succeed without a new login.
func isPermanentE2EEStartError(err error) bool {
	return dgw.IsUnauthorized(err) || errors.Is(err, store.ErrDeviceDeleted)
}

// retryE2EE runs start until it succeeds or ctx ends, waiting a jittered capped backoff between
// failed attempts, and returns the number of attempts it made.
func retryE2EE(ctx context.Context, log zerolog.Logger, start func(context.Context) error, sleep func(context.Context, time.Duration) bool) int {
	for attempt := 1; ; attempt++ {
		err := start(ctx)
		if err == nil || ctx.Err() != nil {
			return attempt
		}
		wait := e2eeJitteredBackoff(attempt)
		log.Warn().Err(err).Int("attempt", attempt).Dur("retry_in", wait).
			Msg("E2EE client unavailable; encrypted chats will retry")
		if !sleep(ctx, wait) {
			return attempt
		}
	}
}

// sleepCtx waits for d or until ctx ends; it reports whether the wait completed.
func sleepCtx(ctx context.Context, d time.Duration) bool {
	timer := time.NewTimer(d)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	}
}

// e2eeSupervisorSleep waits out the backoff d and any active TemporaryBan floor before the
// supervisor's next start attempt, re-reading e2eeMinRetryAt after each wake so a ban raised
// mid-sleep extends the wait. It returns false as soon as ctx ends.
func (m *Messenger) e2eeSupervisorSleep(ctx context.Context, d time.Duration) bool {
	if ctx.Err() != nil {
		return false
	}
	if !sleepCtx(ctx, d) {
		return false
	}
	return m.waitE2EEBanFloor(ctx)
}

// waitE2EEBanFloor blocks until any active TemporaryBan cooldown (e2eeMinRetryAt) has elapsed,
// re-reading the floor after each wake so a ban raised mid-sleep extends the wait. It returns
// false as soon as ctx ends.
func (m *Messenger) waitE2EEBanFloor(ctx context.Context) bool {
	if ctx.Err() != nil {
		return false
	}
	for {
		m.e2eeMu.Lock()
		floor := m.e2eeMinRetryAt
		m.e2eeMu.Unlock()
		if floor.IsZero() {
			return ctx.Err() == nil
		}
		remaining := time.Until(floor)
		if remaining <= 0 {
			return ctx.Err() == nil
		}
		if !sleepCtx(ctx, remaining) {
			return false
		}
	}
}

// scheduleE2EEReconnect arms the next E2EE reconnect, replacing any pending one, so one outage
// keeps exactly one timer and a socket that keeps failing backs off instead of spinning. It warns
// once per outage and drops to debug for the repeats.
func (m *Messenger) scheduleE2EEReconnect(reason string) {
	m.scheduleE2EEReconnectWithMinWait(reason, 0)
}

func (m *Messenger) scheduleE2EEReconnectWithMinWait(reason string, minWait time.Duration) {
	ctx := m.backgroundCtx()
	if ctx == nil || ctx.Err() != nil {
		return
	}
	m.e2eeMu.Lock()
	if ctx.Err() != nil || m.e2eeLoggedOut {
		// Stopped or logged out: only a fresh login can bring the E2EE client back.
		m.e2eeMu.Unlock()
		return
	}
	now := time.Now()
	if minWait > 0 {
		if floor := now.Add(minWait); floor.After(m.e2eeMinRetryAt) {
			m.e2eeMinRetryAt = floor
		}
	}
	if m.e2ee == nil {
		// Torn down or still starting: keep the recorded floor for the startup supervisor.
		m.e2eeMu.Unlock()
		return
	}
	attempt := m.e2eeAttempts + 1
	wait := e2eeJitteredBackoff(attempt)
	target := now.Add(wait)
	if m.e2eeMinRetryAt.After(target) {
		target = m.e2eeMinRetryAt
		wait = target.Sub(now)
	}
	if m.e2eeRetry != nil && !target.After(m.e2eeRetryAt) {
		// An already-armed retry fires at or after this schedule (for example a TemporaryBan
		// cooldown); keep it so ordinary backoff never retries earlier than the ban floor.
		m.e2eeMu.Unlock()
		return
	}
	m.e2eeAttempts = attempt
	if m.e2eeRetry != nil {
		m.e2eeRetry.Stop()
	}
	var timer *time.Timer
	timer = e2eeAfterFunc(wait, func() {
		m.e2eeMu.Lock()
		current := m.e2eeRetry == timer
		if current {
			m.e2eeRetry = nil
			m.e2eeRetryAt = time.Time{}
		}
		m.e2eeMu.Unlock()
		if !current {
			// Superseded by a newer schedule or cancelled by a logout.
			return
		}
		m.reconnectE2EE(ctx, attempt)
	})
	m.e2eeRetry = timer
	m.e2eeRetryAt = target
	m.e2eeMu.Unlock()

	event := m.log.Debug()
	if attempt == 1 {
		event = m.log.Warn()
	}
	event.Str("reason", reason).Int("attempt", attempt).Dur("retry_in", wait).
		Msg("Reconnecting the E2EE socket")
}

// cancelE2EERetry drops the pending reconnect and resets the attempt count; called on logout and on
// teardown, where the session needs a fresh login rather than another attempt.
func (m *Messenger) cancelE2EERetry() {
	m.e2eeMu.Lock()
	defer m.e2eeMu.Unlock()
	m.cancelE2EERetryLocked()
}

func (m *Messenger) cancelE2EERetryLocked() {
	if m.e2eeRetry != nil {
		m.e2eeRetry.Stop()
		m.e2eeRetry = nil
	}
	m.e2eeRetryAt = time.Time{}
	m.e2eeMinRetryAt = time.Time{}
	m.e2eeAttempts = 0
}

// reconnectE2EE opens the E2EE socket again through the same call startE2EE uses. A failed attempt
// schedules the next one; a socket that is already up counts as success.
func (m *Messenger) reconnectE2EE(ctx context.Context, attempt int) {
	if ctx.Err() != nil {
		return
	}
	m.e2eeMu.Lock()
	client := m.e2ee
	if client == nil || m.e2eeBusy {
		// Torn down or an attempt is already in flight; the pending timer covers the retry.
		m.e2eeMu.Unlock()
		return
	}
	m.e2eeBusy = true
	m.e2eeMu.Unlock()

	if e2eeIsConnected(client) {
		// whatsmeow reconnected on its own while the timer ran.
		m.e2eeMu.Lock()
		m.e2eeBusy = false
		m.e2eeAttempts = 0
		m.e2eeMinRetryAt = time.Time{}
		m.e2eeMu.Unlock()
		return
	}

	err := e2eeConnectSocket(client)

	m.e2eeMu.Lock()
	m.e2eeBusy = false
	m.e2eeMu.Unlock()

	switch {
	case err == nil && e2eeIsConnected(client):
		return
	case errors.Is(err, whatsmeow.ErrAlreadyConnected):
		return
	case err != nil:
		m.log.Debug().Err(err).Int("attempt", attempt).Msg("E2EE reconnect attempt failed")
		m.scheduleE2EEReconnect(err.Error())
	default:
		// Connect accepted the attempt but handed the reconnect to its own background loop, and the
		// socket is not up yet: keep this connector's retry armed so encrypted chats come back even
		// if that loop stops (it does nothing when the device has no saved WhatsApp id).
		m.scheduleE2EEReconnect("socket still down")
	}
}

// e2eePreKeyTarget is the number of prekeys kept on the WhatsApp server. whatsmeow only uploads a
// batch of its own when the server count drops under MinPreKeyCount, so a server that is merely
// running low is never refilled; senders starting new sessions read one of those keys each time.
const e2eePreKeyTarget = whatsmeow.WantedPreKeyCount

// e2eePreKeyTimeout bounds the prekey reconciliation IQs so a stalled server never holds up the
// connect event handler.
const e2eePreKeyTimeout = 15 * time.Second

// needsE2EEPreKeyTopUp reports whether the server holds fewer prekeys than e2eePreKeyTarget.
func needsE2EEPreKeyTopUp(serverCount int) bool {
	return serverCount < e2eePreKeyTarget
}

// topUpE2EEPreKeys reconciles the device prekey store with the server after a connect: it reports
// the drift between the uploaded keys and the keys the server still holds, and uploads a fresh
// batch while the server is below e2eePreKeyTarget. The upload itself reuses the run context; a
// timeout keeps the two IQs bounded.
func (m *Messenger) topUpE2EEPreKeys(ctx context.Context, client *whatsmeow.Client) {
	if ctx == nil || client == nil || client.Store == nil || client.Store.PreKeys == nil || !client.IsConnected() {
		return
	}
	uploadCtx, cancel := context.WithTimeout(ctx, e2eePreKeyTimeout)
	defer cancel()

	localCount, err := client.Store.PreKeys.UploadedPreKeyCount(uploadCtx)
	if err != nil {
		m.log.Warn().Err(err).Msg("Failed to read the local WhatsApp prekey count")
		return
	}
	internals := client.DangerousInternals()
	serverCount, err := internals.GetServerPreKeyCount(uploadCtx)
	if err != nil {
		m.log.Warn().Err(err).Msg("Failed to read the WhatsApp prekey count on the server")
		return
	}
	m.log.Debug().Int("uploaded", localCount).Int("server", serverCount).
		Msg("E2EE prekey counts")
	if !needsE2EEPreKeyTopUp(serverCount) {
		return
	}

	internals.UploadPreKeys(uploadCtx, false)
	// UploadPreKeys reports a failed IQ only through its own logger, so read the count back: a
	// server count that did not move means the batch never landed and new sessions will fail.
	after, err := internals.GetServerPreKeyCount(uploadCtx)
	if err != nil {
		m.log.Warn().Err(err).Msg("Failed to read the WhatsApp prekey count after an upload")
		return
	}
	if after <= serverCount {
		m.log.Warn().Int("before", serverCount).Int("after", after).Int("uploaded", localCount).
			Msg("WhatsApp prekey upload did not increase the server count")
		return
	}
	m.log.Info().Int("before", serverCount).Int("after", after).Msg("Topped up WhatsApp prekeys")
}

// ensureE2EEChat makes sure the host knows the chat an encrypted event belongs to.
func (m *Messenger) ensureE2EEChat(jid waTypes.JID, isGroup bool, titleHint string) string {
	chatID := "e2ee:" + jid.String()
	m.mu.Lock()
	delete(m.pendingRepairs, chatID)
	if t, ok := m.e2eeThreads[chatID]; ok {
		fetchID, _ := m.missingContactIDLocked(t)
		m.mu.Unlock()
		if fetchID > 0 {
			m.scheduleContactFetch(fetchID)
		}
		return chatID
	}
	if t := m.threads[int64(jid.UserInt())]; t != nil {
		if t.chatID() == chatID {
			fetchID, _ := m.missingContactIDLocked(t)
			m.mu.Unlock()
			if fetchID > 0 {
				m.scheduleContactFetch(fetchID)
			}
			return chatID
		}
		// Table rows for encrypted chats carry only the numeric thread key; adopt the real JID
		// once a message reveals it so the chat id matches the network.
		if t.Type.IsWhatsApp() {
			oldID := t.chatID()
			t.JID = jid
			fetchID, _ := m.missingContactIDLocked(t)
			if oldID != chatID {
				chat := m.chatForThreadLocked(t)
				m.mu.Unlock()
				m.emit(NewChatRemovedEvent(oldID))
				m.emit(NewChatUpsertedEvent(chat))
				if fetchID > 0 {
					m.scheduleContactFetch(fetchID)
				}
				return chatID
			}
			m.mu.Unlock()
			if fetchID > 0 {
				m.scheduleContactFetch(fetchID)
			}
			return chatID
		}
	}
	threadType := table.ENCRYPTED_OVER_WA_ONE_TO_ONE
	if isGroup || jid.Server == waTypes.GroupServer {
		threadType = table.ENCRYPTED_OVER_WA_GROUP
	}
	title := titleHint
	if isPlaceholderName(title) {
		title = ""
	}
	if title == "" {
		title = jid.User
	}
	t := &threadInfo{
		Key:            int64(jid.UserInt()),
		JID:            jid,
		Type:           threadType,
		Name:           title,
		LastActivityMs: time.Now().UnixMilli(),
	}
	m.e2eeThreads[chatID] = t
	chat := m.chatForThreadLocked(t)
	fetchID, _ := m.missingContactIDLocked(t)
	m.mu.Unlock()
	m.emit(NewChatUpsertedEvent(chat))
	if fetchID > 0 {
		m.scheduleContactFetch(fetchID)
	}
	return chatID
}

func (m *Messenger) handleFBMessage(ctx context.Context, evt *events.FBMessage) {
	consumer := evt.GetConsumerApplication()
	if consumer == nil {
		return
	}
	chatJID := evt.Info.Chat
	title := evt.Info.PushName
	chatID := m.ensureE2EEChat(chatJID, evt.Info.IsGroup, title)
	payload := consumer.GetPayload()
	if payload == nil {
		return
	}
	if content := payload.GetContent(); content != nil {
		var replyTo *string
		if quoted := evt.FBApplication.GetMetadata().GetQuotedMessage(); quoted.GetStanzaID() != "" {
			replyTo = new(quoted.GetStanzaID())
		}
		m.handleE2EEContent(ctx, chatID, chatJID, evt, content, replyTo)
	}
	if appData := payload.GetApplicationData(); appData != nil {
		if revoke := appData.GetRevoke(); revoke != nil && revoke.GetKey() != nil {
			msgID := revoke.GetKey().GetID()
			m.mu.Lock()
			m.forgetMessageLocked(msgID)
			m.mu.Unlock()
			m.emit(NewMessageDeletedEvent(chatID, msgID))
		}
	}
}

func (m *Messenger) handleE2EEContent(ctx context.Context, chatID string, chatJID waTypes.JID, evt *events.FBMessage, content *waConsumerApplication.ConsumerApplication_Content, replyTo *string) {
	senderJID := evt.Info.Sender.ToNonAD()
	senderID := strconv.FormatUint(senderJID.UserInt(), 10)
	sentAt := evt.Info.Timestamp.UnixMilli()
	var txn *string
	m.mu.Lock()
	if txnID, ok := m.txns[string(evt.Info.ID)]; ok {
		txn = &txnID
	}
	m.mu.Unlock()

	emit := func(msg RemoteMessage, sender waTypes.JID) {
		if msg.ReplyToRemoteMsgID == nil {
			msg.ReplyToRemoteMsgID = replyTo
		}
		m.mu.Lock()
		if previous := m.messages[msg.RemoteMsgID]; previous != nil && previous.emitted {
			m.mu.Unlock()
			return
		}
		m.forgetTxnLocked(string(evt.Info.ID))
		msg.Sender = m.profileLocked(int64(sender.UserInt()))
		m.rememberMessageLocked(msg.RemoteMsgID, &msgMeta{
			ThreadKey:   -1,
			ChatID:      msg.RemoteChatID,
			SenderID:    int64(sender.UserInt()),
			SenderJID:   sender,
			IsOwn:       msg.IsOwn,
			TimestampMs: msg.SentAt,
			Text:        deref(msg.Body),
			emitted:     true,
		})
		m.mu.Unlock()
		m.emit(NewMessageEvent(msg))
	}

	switch {
	case content.GetMessageText() != nil:
		text := content.GetMessageText().GetText()
		emit(RemoteMessage{
			RemoteChatID:   chatID,
			RemoteMsgID:    string(evt.Info.ID),
			TxnID:          txn,
			SenderRemoteID: senderID,
			IsOwn:          evt.Info.IsFromMe,
			SentAt:         sentAt,
			Kind:           "text",
			Body:           &text,
		}, senderJID)
	case content.GetExtendedTextMessage() != nil:
		text := content.GetExtendedTextMessage().GetText().GetText()
		emit(RemoteMessage{
			RemoteChatID:   chatID,
			RemoteMsgID:    string(evt.Info.ID),
			TxnID:          txn,
			SenderRemoteID: senderID,
			IsOwn:          evt.Info.IsFromMe,
			SentAt:         sentAt,
			Kind:           "text",
			Body:           &text,
		}, senderJID)
	case content.GetImageMessage() != nil:
		msg := content.GetImageMessage()
		kind, ref, caption := "image", m.imageRef(msg), msg.GetCaption().GetText()
		m.emitE2EEMedia(chatID, chatJID, evt, senderID, senderJID, sentAt, txn, kind, ref, caption, replyTo)
	case content.GetVideoMessage() != nil:
		msg := content.GetVideoMessage()
		kind, ref, caption := "video", m.videoRef(msg), msg.GetCaption().GetText()
		m.emitE2EEMedia(chatID, chatJID, evt, senderID, senderJID, sentAt, txn, kind, ref, caption, replyTo)
	case content.GetAudioMessage() != nil:
		msg := content.GetAudioMessage()
		kind := "audio"
		if msg.GetPTT() {
			kind = "voice"
		}
		m.emitE2EEMedia(chatID, chatJID, evt, senderID, senderJID, sentAt, txn, kind, m.audioRef(msg), "", replyTo)
	case content.GetDocumentMessage() != nil:
		msg := content.GetDocumentMessage()
		m.emitE2EEMedia(chatID, chatJID, evt, senderID, senderJID, sentAt, txn, "file", m.documentRef(msg), "", replyTo)
	case content.GetStickerMessage() != nil:
		m.emitE2EEMedia(chatID, chatJID, evt, senderID, senderJID, sentAt, txn, "sticker", m.stickerRef(content.GetStickerMessage()), "", replyTo)
	case content.GetEditMessage() != nil:
		edit := content.GetEditMessage()
		if edit.GetKey() == nil {
			return
		}
		editedAt := edit.GetTimestampMS()
		if editedAt == 0 {
			editedAt = sentAt
		}
		body := edit.GetMessage().GetText()
		m.mu.Lock()
		if meta := m.messages[edit.GetKey().GetID()]; meta != nil {
			meta.Text = body
		}
		m.mu.Unlock()
		m.emit(NewMessageEditedEvent(chatID, edit.GetKey().GetID(), &body, editedAt))
	case content.GetReactionMessage() != nil:
		reaction := content.GetReactionMessage()
		if reaction.GetKey() == nil {
			return
		}
		emoji := reaction.GetText()
		m.emit(NewReactionEvent(chatID, reaction.GetKey().GetID(), senderID, emoji, emoji != ""))
	}
}

func (m *Messenger) emitE2EEMedia(chatID string, chatJID waTypes.JID, evt *events.FBMessage, senderID string, senderJID waTypes.JID, sentAt int64, txn *string, kind string, ref *MediaRef, caption string, replyTo *string) {
	msg := RemoteMessage{
		RemoteChatID:       chatID,
		RemoteMsgID:        string(evt.Info.ID),
		TxnID:              txn,
		SenderRemoteID:     senderID,
		IsOwn:              evt.Info.IsFromMe,
		SentAt:             sentAt,
		Kind:               kind,
		ReplyToRemoteMsgID: replyTo,
		Media:              ref,
	}
	if caption != "" {
		msg.Body = &caption
	}
	m.mu.Lock()
	if previous := m.messages[msg.RemoteMsgID]; previous != nil && previous.emitted {
		m.mu.Unlock()
		return
	}
	m.forgetTxnLocked(string(evt.Info.ID))
	msg.Sender = m.profileLocked(int64(senderJID.UserInt()))
	m.rememberMessageLocked(msg.RemoteMsgID, &msgMeta{
		ThreadKey:   -1,
		ChatID:      chatID,
		SenderID:    int64(senderJID.UserInt()),
		SenderJID:   senderJID,
		IsOwn:       msg.IsOwn,
		TimestampMs: sentAt,
		Text:        caption,
		emitted:     true,
	})
	m.mu.Unlock()
	m.emit(NewMessageEvent(msg))
	_ = chatJID
}

func (m *Messenger) imageRef(msg *waConsumerApplication.ConsumerApplication_ImageMessage) *MediaRef {
	transport, err := msg.Decode()
	if err != nil {
		return nil
	}
	return transportRef(whatsmeow.MediaImage, transport.Integral.GetTransport(), transport.Ancillary.GetWidth(), transport.Ancillary.GetHeight())
}

func (m *Messenger) videoRef(msg *waConsumerApplication.ConsumerApplication_VideoMessage) *MediaRef {
	transport, err := msg.Decode()
	if err != nil {
		return nil
	}
	return transportRef(whatsmeow.MediaVideo, transport.Integral.GetTransport(), transport.Ancillary.GetWidth(), transport.Ancillary.GetHeight())
}

func (m *Messenger) audioRef(msg *waConsumerApplication.ConsumerApplication_AudioMessage) *MediaRef {
	transport, err := msg.Decode()
	if err != nil {
		return nil
	}
	return transportRef(whatsmeow.MediaAudio, transport.Integral.GetTransport(), 0, 0)
}

func (m *Messenger) documentRef(msg *waConsumerApplication.ConsumerApplication_DocumentMessage) *MediaRef {
	transport, err := msg.Decode()
	if err != nil {
		return nil
	}
	return transportRef(whatsmeow.MediaDocument, transport.Integral.GetTransport(), 0, 0)
}

func (m *Messenger) stickerRef(msg *waConsumerApplication.ConsumerApplication_StickerMessage) *MediaRef {
	transport, err := msg.Decode()
	if err != nil {
		return nil
	}
	ref := transportRef(whatsmeow.MediaImage, transport.Integral.GetTransport(), transport.Ancillary.GetWidth(), transport.Ancillary.GetHeight())
	if ref != nil {
		ref.Mime = "image/webp"
	}
	return ref
}

func transportRef(mediaType whatsmeow.MediaType, transport *waMediaTransport.WAMediaTransport, width, height uint32) *MediaRef {
	if transport == nil || transport.Integral == nil {
		return nil
	}
	integral := transport.Integral
	if !isValidLiveDirectPath(integral.GetDirectPath()) {
		return nil
	}
	remoteRef := encodeE2EEMediaRef(mediaType, integral.GetDirectPath(), integral.GetMediaKey(),
		integral.GetFileSHA256(), integral.GetFileEncSHA256())
	return buildE2EEMediaRef(transport, remoteRef, width, height)
}

func buildE2EEMediaRef(transport *waMediaTransport.WAMediaTransport, remoteRef string, width, height uint32) *MediaRef {
	ancillary := transport.Ancillary
	ref := &MediaRef{
		RemoteRef: remoteRef,
		Mime:      "application/octet-stream",
	}
	if ancillary != nil {
		if ancillary.GetMimetype() != "" {
			ref.Mime = ancillary.GetMimetype()
		}
		if ancillary.GetFileLength() > 0 {
			ref.SizeBytes = new(ancillary.GetFileLength())
		}
	}
	if width > 0 {
		ref.Width = new(width)
	}
	if height > 0 {
		ref.Height = new(height)
	}
	return ref
}

// handleE2EEReceipt turns read receipts into host read markers. Retry receipts are answered by
// whatsmeow itself — retry.go handleRetryReceipt re-encrypts the original payload and re-sends the
// frame to the device that failed to decrypt — so the sidecar only surfaces them here: a retry the
// library cannot satisfy (no stored payload) is exactly what leaves a message undecrypted.
func (m *Messenger) handleE2EEReceipt(ctx context.Context, evt *events.Receipt) {
	if evt.Type == waTypes.ReceiptTypeRetry {
		ids := make([]string, 0, len(evt.MessageIDs))
		for _, id := range evt.MessageIDs {
			ids = append(ids, string(id))
		}
		event := m.log.Warn().
			Str("chat", evt.Chat.String()).
			Str("recipient", evt.Sender.String()).
			Strs("message_ids", ids)
		m.e2eeMu.Lock()
		client := m.e2ee
		m.e2eeMu.Unlock()
		if ctx != nil && client != nil && len(evt.MessageIDs) > 0 {
			msg, err := client.DangerousInternals().GetMessageForRetry(ctx, evt, evt.MessageIDs[0])
			switch {
			case err != nil:
				event = event.Err(err)
			case msg == nil || msg.IsEmpty():
				event = event.Bool("retry_payload_missing", true)
			}
		}
		event.Msg("WhatsApp asked us to re-send an outgoing message to another device")
		return
	}
	if evt.Type != waTypes.ReceiptTypeRead && evt.Type != waTypes.ReceiptTypeReadSelf {
		return
	}
	if len(evt.MessageIDs) == 0 {
		return
	}
	chatID := "e2ee:" + evt.Chat.String()
	user := evt.Sender.ToNonAD().User
	if user == "" {
		user = evt.Chat.User
	}
	m.emit(NewReadMarkerEvent(chatID, user, string(evt.MessageIDs[len(evt.MessageIDs)-1])))
}

// handleE2EEUndecryptable logs a message the E2EE layer could not open and returns so the sync loop
// keeps going. whatsmeow has already sent a retry receipt to the sender's devices and re-emits the
// message as a normal event once one of them re-sends it decryptable, so nothing is dropped here.
func (m *Messenger) handleE2EEUndecryptable(evt *events.UndecryptableMessage) {
	info := evt.Info
	event := m.log.Warn().
		Str("message_id", string(info.ID)).
		Str("chat", info.Chat.String()).
		Str("sender", info.Sender.String()).
		Bool("unavailable", evt.IsUnavailable).
		Str("decrypt_fail_mode", string(evt.DecryptFailMode))
	if evt.UnavailableType != events.UnavailableTypeUnknown {
		event = event.Str("unavailable_type", string(evt.UnavailableType))
	}
	event.Msg("Failed to decrypt a WhatsApp message; a retry receipt was sent to the sender")
}

func (m *Messenger) handleE2EETyping(evt *events.ChatPresence) {
	chatID := "e2ee:" + evt.Chat.String()
	m.emit(NewTypingEvent(chatID, evt.Sender.ToNonAD().User, evt.State == waTypes.ChatPresenceComposing))
}

func (m *Messenger) sendE2EE(ctx context.Context, cli *messagix.Client, msg OutgoingMessage, jid waTypes.JID) (any, *WireError) {
	client, werr := m.e2eeClient()
	if werr != nil {
		return nil, werr
	}

	var content *waConsumerApplication.ConsumerApplication_Content
	if msg.Attachment != nil {
		var buildErr *WireError
		content, buildErr = m.buildE2EEMediaContent(ctx, client, jid, msg)
		if buildErr != nil {
			return nil, buildErr
		}
	} else {
		body := deref(msg.Body)
		content = &waConsumerApplication.ConsumerApplication_Content{
			Content: &waConsumerApplication.ConsumerApplication_Content_MessageText{
				MessageText: &waCommon.MessageText{Text: &body},
			},
		}
	}
	_ = cli
	return m.sendE2EEContent(ctx, client, msg, jid, content)
}

func (m *Messenger) sendE2EESticker(ctx context.Context, msg OutgoingMessage, jid waTypes.JID, form stickerForm, att *LocalAttachment, mime string, fileW, fileH uint32) (any, *WireError) {
	var client *whatsmeow.Client
	if m.uploadE2EE == nil || m.sendE2EEApp == nil {
		var werr *WireError
		client, werr = m.e2eeClient()
		if werr != nil {
			return nil, werr
		}
	}
	content, werr := m.buildE2EEStickerContent(ctx, client, msg.Sticker, form, att, mime, fileW, fileH)
	if werr != nil {
		return nil, werr
	}
	return m.sendE2EEContent(ctx, client, msg, jid, content)
}

func (m *Messenger) buildE2EEStickerContent(
	ctx context.Context,
	client *whatsmeow.Client,
	sticker *OutgoingSticker,
	form stickerForm,
	att *LocalAttachment,
	mime string,
	fileW, fileH uint32,
) (*waConsumerApplication.ConsumerApplication_Content, *WireError) {
	file, err := os.Open(att.Path)
	if err != nil {
		return nil, errInvalidInput(fmt.Sprintf("sticker file %q: %v", att.Path, err))
	}
	defer file.Close()

	var uploaded whatsmeow.UploadResponse
	if m.uploadE2EE != nil {
		uploaded, err = m.uploadE2EE(ctx, file, whatsmeow.MediaImage)
	} else {
		uploaded, err = client.UploadReader(ctx, file, nil, whatsmeow.MediaImage)
	}
	if err != nil {
		return nil, mapE2EEError(err)
	}

	width := fileW
	if sticker != nil && sticker.Width != nil && *sticker.Width > 0 {
		width = *sticker.Width
	}
	height := fileH
	if sticker != nil && sticker.Height != nil && *sticker.Height > 0 {
		height = *sticker.Height
	}

	transport := &waMediaTransport.WAMediaTransport{
		Integral: &waMediaTransport.WAMediaTransport_Integral{
			FileSHA256:        uploaded.FileSHA256,
			MediaKey:          uploaded.MediaKey,
			FileEncSHA256:     uploaded.FileEncSHA256,
			DirectPath:        &uploaded.DirectPath,
			MediaKeyTimestamp: new(time.Now().Unix()),
		},
		Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{
			FileLength: new(uploaded.FileLength),
			Mimetype:   &mime,
			Thumbnail: &waMediaTransport.WAMediaTransport_Ancillary_Thumbnail{
				ThumbnailWidth:  new(width),
				ThumbnailHeight: new(height),
			},
			ObjectID: &uploaded.ObjectID,
		},
	}
	integral := &waMediaTransport.StickerTransport_Integral{
		Transport: transport,
	}
	if form == formE2EEAnimated {
		integral.IsAnimated = new(true)
	}
	stickerMsg := &waConsumerApplication.ConsumerApplication_StickerMessage{}
	if err := stickerMsg.Set(&waMediaTransport.StickerTransport{
		Integral: integral,
		Ancillary: &waMediaTransport.StickerTransport_Ancillary{
			Height: new(height),
			Width:  new(width),
		},
	}); err != nil {
		return nil, errProtocol("encode sticker transport: " + err.Error())
	}
	return &waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_StickerMessage{
			StickerMessage: stickerMsg,
		},
	}, nil
}

func (m *Messenger) sendE2EEContent(
	ctx context.Context,
	client *whatsmeow.Client,
	msg OutgoingMessage,
	jid waTypes.JID,
	content *waConsumerApplication.ConsumerApplication_Content,
) (any, *WireError) {
	otid := methods.GenerateEpochID()
	id := strconv.FormatInt(otid, 10)

	app := &waConsumerApplication.ConsumerApplication{
		Payload: &waConsumerApplication.ConsumerApplication_Payload{
			Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
		},
	}
	var metadata *waMsgApplication.MessageApplication_Metadata
	if msg.ReplyTo != nil {
		metadata = &waMsgApplication.MessageApplication_Metadata{
			QuotedMessage: &waMsgApplication.MessageApplication_Metadata_QuotedMessage{
				StanzaID:    new(*msg.ReplyTo),
				Participant: new(jid.String()),
			},
		}
	}
	m.mu.Lock()
	m.rememberTxnLocked(id, msg.TxnID)
	m.mu.Unlock()

	sent := false
	defer func() {
		if !sent {
			m.mu.Lock()
			m.forgetTxnLocked(id)
			m.mu.Unlock()
		}
	}()

	var resp whatsmeow.SendResponse
	var err error
	if m.sendE2EEApp != nil {
		resp, err = m.sendE2EEApp(ctx, jid, app, metadata, whatsmeow.SendRequestExtra{ID: id})
	} else {
		resp, err = client.SendFBMessage(ctx, jid, app, metadata, whatsmeow.SendRequestExtra{ID: id})
	}
	if err != nil {
		return nil, mapE2EEError(err)
	}
	sent = true
	sentAt := resp.Timestamp.UnixMilli()
	if sentAt == 0 {
		sentAt = time.Now().UnixMilli()
	}
	chatID := "e2ee:" + jid.String()
	m.e2eeMu.Lock()
	device := m.device
	m.e2eeMu.Unlock()
	senderJID := waTypes.EmptyJID
	if device != nil && device.ID != nil {
		senderJID = device.ID.ToNonAD()
	}
	m.mu.Lock()
	alreadyEmitted := m.messages[id] != nil && m.messages[id].emitted
	m.rememberMessageLocked(id, &msgMeta{
		ThreadKey:   -1,
		ChatID:      chatID,
		SenderID:    m.ownID,
		SenderJID:   senderJID,
		IsOwn:       true,
		TimestampMs: sentAt,
		Text:        deref(msg.Body),
		emitted:     alreadyEmitted,
	})
	m.mu.Unlock()
	return SendAck{TxnID: msg.TxnID, RemoteMsgID: id, SentAt: sentAt}, nil
}

func (m *Messenger) buildE2EEMediaContent(ctx context.Context, client *whatsmeow.Client, jid waTypes.JID, msg OutgoingMessage) (*waConsumerApplication.ConsumerApplication_Content, *WireError) {
	att := msg.Attachment
	if _, werr := attachmentInfo(att.Path); werr != nil {
		return nil, werr
	}
	file, err := os.Open(att.Path)
	if err != nil {
		return nil, errInvalidInput(fmt.Sprintf("attachment %q: %v", att.Path, err))
	}
	defer file.Close()
	// Only a bounded prefix is buffered: enough for MIME sniffing and image dimensions, never the
	// whole file. The upload itself streams from the file handle.
	prefix, err := io.ReadAll(io.LimitReader(file, e2eeSniffBytes))
	if err != nil {
		return nil, errInvalidInput(fmt.Sprintf("attachment %q: %v", att.Path, err))
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return nil, errInvalidInput(fmt.Sprintf("attachment %q: %v", att.Path, err))
	}
	mime := ""
	if att.Mime != nil {
		mime = *att.Mime
	}
	if mime == "" {
		mime = detectMime(prefix)
	}
	name := filepath.Base(att.Path)
	if att.FileName != nil && *att.FileName != "" {
		name = *att.FileName
	}
	caption := deref(msg.Body)

	mediaType := whatsmeow.MediaDocument
	kind := "file"
	switch {
	case len(mime) >= 6 && mime[:6] == "image/":
		mediaType, kind = whatsmeow.MediaImage, "image"
	case len(mime) >= 6 && mime[:6] == "video/":
		mediaType, kind = whatsmeow.MediaVideo, "video"
	case len(mime) >= 6 && mime[:6] == "audio/":
		mediaType, kind = whatsmeow.MediaAudio, "audio"
	}
	// UploadReader streams through whatsmeow's own temp file; passing the attachment as that temp
	// file would overwrite the user's original with ciphertext.
	uploaded, err := client.UploadReader(ctx, file, nil, mediaType)
	if err != nil {
		return nil, mapE2EEError(err)
	}
	width, height := mediaDimensions(prefix, kind)
	transport := &waMediaTransport.WAMediaTransport{
		Integral: &waMediaTransport.WAMediaTransport_Integral{
			FileSHA256:        uploaded.FileSHA256,
			MediaKey:          uploaded.MediaKey,
			FileEncSHA256:     uploaded.FileEncSHA256,
			DirectPath:        &uploaded.DirectPath,
			MediaKeyTimestamp: new(time.Now().Unix()),
		},
		Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{
			FileLength: new(uploaded.FileLength),
			Mimetype:   &mime,
			Thumbnail: &waMediaTransport.WAMediaTransport_Ancillary_Thumbnail{
				ThumbnailWidth:  new(width),
				ThumbnailHeight: new(height),
			},
			ObjectID: &uploaded.ObjectID,
		},
	}
	var content *waConsumerApplication.ConsumerApplication_Content
	switch kind {
	case "image":
		imageMsg := &waConsumerApplication.ConsumerApplication_ImageMessage{Caption: textOrNil(caption)}
		if err := imageMsg.Set(&waMediaTransport.ImageTransport{
			Integral:  &waMediaTransport.ImageTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.ImageTransport_Ancillary{Width: new(width), Height: new(height)},
		}); err != nil {
			return nil, errProtocol("encode image transport: " + err.Error())
		}
		content = &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_ImageMessage{ImageMessage: imageMsg}}
	case "video":
		videoMsg := &waConsumerApplication.ConsumerApplication_VideoMessage{Caption: textOrNil(caption)}
		if err := videoMsg.Set(&waMediaTransport.VideoTransport{
			Integral:  &waMediaTransport.VideoTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.VideoTransport_Ancillary{Width: new(width), Height: new(height)},
		}); err != nil {
			return nil, errProtocol("encode video transport: " + err.Error())
		}
		content = &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_VideoMessage{VideoMessage: videoMsg}}
	case "audio":
		audioMsg := &waConsumerApplication.ConsumerApplication_AudioMessage{}
		if err := audioMsg.Set(&waMediaTransport.AudioTransport{
			Integral:  &waMediaTransport.AudioTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.AudioTransport_Ancillary{},
		}); err != nil {
			return nil, errProtocol("encode audio transport: " + err.Error())
		}
		content = &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_AudioMessage{AudioMessage: audioMsg}}
	default:
		documentMsg := &waConsumerApplication.ConsumerApplication_DocumentMessage{FileName: &name}
		if err := documentMsg.Set(&waMediaTransport.DocumentTransport{
			Integral:  &waMediaTransport.DocumentTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.DocumentTransport_Ancillary{},
		}); err != nil {
			return nil, errProtocol("encode document transport: " + err.Error())
		}
		content = &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_DocumentMessage{DocumentMessage: documentMsg}}
	}
	_ = jid
	return content, nil
}

// e2eeSniffBytes bounds how much of an E2EE attachment is buffered for MIME sniffing and image
// dimension reads; the upload streams the rest from disk.
const e2eeSniffBytes = 512 * 1024

func detectMime(data []byte) string {
	trimmed := data
	if len(trimmed) > 512 {
		trimmed = trimmed[:512]
	}
	return http.DetectContentType(trimmed)
}

// mediaDimensions returns the thumbnail box sent alongside media. Images are measured; other
// kinds use a 1:1 placeholder, which the client needs only to be non-empty.
func mediaDimensions(data []byte, kind string) (uint32, uint32) {
	if kind == "image" {
		if cfg, _, err := image.DecodeConfig(bytes.NewReader(data)); err == nil && cfg.Width > 0 && cfg.Height > 0 {
			w, h := cfg.Width, cfg.Height
			if w > 400 {
				h = h * 400 / w
				w = 400
			}
			if h > 400 {
				w = w * 400 / h
				h = 400
			}
			return uint32(w), uint32(h)
		}
		return 400, 400
	}
	return 1, 1
}

func textOrNil(text string) *waCommon.MessageText {
	return &waCommon.MessageText{Text: &text}
}

func (m *Messenger) editE2EE(ctx context.Context, cli *messagix.Client, jid waTypes.JID, p EditParams) (any, *WireError) {
	client, werr := m.e2eeClient()
	if werr != nil {
		return nil, werr
	}
	edit := &waConsumerApplication.ConsumerApplication_EditMessage{
		Key:         m.waMessageKey(jid, p.RemoteMsgID, true),
		Message:     textOrNil(p.Body),
		TimestampMS: new(time.Now().UnixMilli()),
	}
	app := wrapConsumerContent(&waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_EditMessage{EditMessage: edit},
	})
	if _, err := client.SendFBMessage(ctx, jid, app, nil, whatsmeow.SendRequestExtra{ID: strconv.FormatInt(methods.GenerateEpochID(), 10)}); err != nil {
		return nil, mapE2EEError(err)
	}
	_ = cli
	return nil, nil
}

func (m *Messenger) deleteE2EE(ctx context.Context, cli *messagix.Client, jid waTypes.JID, p DeleteParams) (any, *WireError) {
	client, werr := m.e2eeClient()
	if werr != nil {
		return nil, werr
	}
	revoke := &waConsumerApplication.ConsumerApplication_RevokeMessage{
		Key: m.waMessageKey(jid, p.RemoteMsgID, true),
	}
	app := &waConsumerApplication.ConsumerApplication{
		Payload: &waConsumerApplication.ConsumerApplication_Payload{
			Payload: &waConsumerApplication.ConsumerApplication_Payload_ApplicationData{
				ApplicationData: &waConsumerApplication.ConsumerApplication_ApplicationData{
					ApplicationContent: &waConsumerApplication.ConsumerApplication_ApplicationData_Revoke{Revoke: revoke},
				},
			},
		},
	}
	if _, err := client.SendFBMessage(ctx, jid, app, nil, whatsmeow.SendRequestExtra{ID: strconv.FormatInt(methods.GenerateEpochID(), 10)}); err != nil {
		return nil, mapE2EEError(err)
	}
	m.mu.Lock()
	m.forgetMessageLocked(p.RemoteMsgID)
	m.mu.Unlock()
	_ = cli
	return nil, nil
}

func (m *Messenger) reactE2EE(ctx context.Context, cli *messagix.Client, jid waTypes.JID, p ReactParams, add bool) (any, *WireError) {
	client, werr := m.e2eeClient()
	if werr != nil {
		return nil, werr
	}
	emoji := ""
	if add {
		emoji = p.Emoji
	}
	reaction := &waConsumerApplication.ConsumerApplication_ReactionMessage{
		Key:               m.waMessageKey(jid, p.RemoteMsgID, false),
		Text:              &emoji,
		SenderTimestampMS: new(time.Now().UnixMilli()),
	}
	app := wrapConsumerContent(&waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_ReactionMessage{ReactionMessage: reaction},
	})
	if _, err := client.SendFBMessage(ctx, jid, app, nil, whatsmeow.SendRequestExtra{ID: strconv.FormatInt(methods.GenerateEpochID(), 10)}); err != nil {
		return nil, mapE2EEError(err)
	}
	_ = cli
	return nil, nil
}

func (m *Messenger) markReadE2EE(ctx context.Context, cli *messagix.Client, jid waTypes.JID, p MarkReadParams) (any, *WireError) {
	client, werr := m.e2eeClient()
	if werr != nil {
		return nil, werr
	}
	if err := client.MarkRead(ctx, []waTypes.MessageID{waTypes.MessageID(p.UpToRemoteMsgID)}, time.Now(), jid, waTypes.EmptyJID); err != nil {
		return nil, mapE2EEError(err)
	}
	_ = cli
	return nil, nil
}

func (m *Messenger) setTypingE2EE(ctx context.Context, cli *messagix.Client, jid waTypes.JID, typing bool) (any, *WireError) {
	client, werr := m.e2eeClient()
	if werr != nil {
		return nil, werr
	}
	state := waTypes.ChatPresencePaused
	if typing {
		state = waTypes.ChatPresenceComposing
		if err := client.SendPresence(ctx, waTypes.PresenceAvailable); err != nil {
			m.log.Debug().Err(err).Msg("Failed to mark the E2EE client available before typing")
		}
	}
	if err := client.SendChatPresence(ctx, jid, state, waTypes.ChatPresenceMediaText); err != nil {
		return nil, mapE2EEError(err)
	}
	_ = cli
	return nil, nil
}

// archiveMediaMACLength is the trailing MAC every WhatsApp media blob carries.
const archiveMediaMACLength = 10

// e2eeMediaOverhead is the maximum number of extra bytes added by AES-CBC PKCS#7 padding (up to
// one full AES block) plus the trailing 10-byte HMAC.
const e2eeMediaOverhead = uint64(aes.BlockSize + archiveMediaMACLength)

// e2eeStreamBufSize is the fixed buffer size used when streaming encrypted media downloads and
// hash/HMAC passes.
const e2eeStreamBufSize = 32 * 1024

var errE2EEMediaTooLarge = errors.New("e2ee media download exceeds size limit")

// encryptedMediaLimit returns the maximum encrypted blob size permitted for a given plaintext
// limit, accounting for PKCS#7 padding and the trailing 10-byte HMAC while guarding against
// uint64 overflow.
func encryptedMediaLimit(plaintextLimit uint64) uint64 {
	if plaintextLimit > math.MaxUint64-e2eeMediaOverhead {
		return math.MaxUint64
	}
	return plaintextLimit + e2eeMediaOverhead
}

// limitedWhatsmeowFile wraps an *os.File to implement whatsmeow.File while enforcing an upper
// bound on bytes written during streaming live E2EE downloads.
type limitedWhatsmeowFile struct {
	*os.File
	maxBytes uint64
	written  uint64
}

var _ whatsmeow.File = (*limitedWhatsmeowFile)(nil)

func newLimitedWhatsmeowFile(file *os.File, maxBytes uint64) *limitedWhatsmeowFile {
	return &limitedWhatsmeowFile{
		File:     file,
		maxBytes: maxBytes,
	}
}

func (f *limitedWhatsmeowFile) Write(p []byte) (int, error) {
	if uint64(len(p)) > f.maxBytes-f.written {
		return 0, errE2EEMediaTooLarge
	}
	n, err := f.File.Write(p)
	f.written += uint64(n)
	return n, err
}

func (f *limitedWhatsmeowFile) WriteAt(p []byte, off int64) (int, error) {
	if off < 0 || uint64(off) > f.maxBytes || uint64(len(p)) > f.maxBytes-uint64(off) {
		return 0, errE2EEMediaTooLarge
	}
	return f.File.WriteAt(p, off)
}

func (f *limitedWhatsmeowFile) Seek(offset int64, whence int) (int64, error) {
	pos, err := f.File.Seek(offset, whence)
	if err == nil && pos == 0 {
		f.written = 0
	}
	return pos, err
}

func (f *limitedWhatsmeowFile) Truncate(size int64) error {
	if err := f.File.Truncate(size); err != nil {
		return err
	}
	if size == 0 {
		f.written = 0
	}
	return nil
}

type errTrackingWriter struct {
	w   io.Writer
	err error
}

func (e *errTrackingWriter) Write(p []byte) (int, error) {
	n, err := e.w.Write(p)
	if err != nil {
		e.err = err
	}
	return n, err
}

// fetchE2EEMedia streams, decrypts, and atomically writes one encrypted attachment to destPath.
func (m *Messenger) fetchE2EEMedia(ctx context.Context, ref *e2eeMediaRef, destPath string, limit uint64) (uint64, *WireError) {
	encLimit := encryptedMediaLimit(limit)

	// Handle both explicit archive references and legacy cached e2ee: references stored before
	// IsArchive existed; mediaGet still validates that any URL targets an allowlisted Meta HTTPS
	// host before issuing a request.
	if ref.IsArchive || isHTTPURL(ref.DirectPath) {
		if !isHTTPURL(ref.DirectPath) {
			return 0, errInvalidInput("archive media reference is not a URL")
		}
		tmpFile, encryptedSize, encHash, werr := m.downloadArchiveBlob(ctx, ref.DirectPath, destPath, encLimit)
		if werr != nil {
			return 0, werr
		}
		tmpPath := tmpFile.Name()
		closed := false
		keepTemp := false
		defer func() {
			if !closed {
				_ = tmpFile.Close()
			}
			if !keepTemp {
				removePartial(tmpPath)
			}
		}()

		plaintextSize, werr := decryptMediaBlob(ref, tmpFile, encryptedSize, encHash, limit)
		if werr != nil {
			return 0, werr
		}
		if err := tmpFile.Close(); err != nil {
			return 0, errInvalidInput(fmt.Sprintf("cannot finish writing %q: %v", destPath, err))
		}
		closed = true
		if err := os.Rename(tmpPath, destPath); err != nil {
			return 0, errInvalidInput(fmt.Sprintf("cannot write %q: %v", destPath, err))
		}
		keepTemp = true
		return plaintextSize, nil
	}

	if !isValidLiveDirectPath(ref.DirectPath) {
		return 0, errInvalidInput("e2ee media reference does not have a valid relative direct path")
	}
	client, werr := m.e2eeClient()
	if werr != nil {
		return 0, werr
	}
	tmpFile, err := os.CreateTemp(filepath.Dir(destPath), ".alloy-e2ee-*")
	if err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot create %q: %v", destPath, err))
	}
	tmpPath := tmpFile.Name()
	closed := false
	keepTemp := false
	defer func() {
		if !closed {
			_ = tmpFile.Close()
		}
		if !keepTemp {
			removePartial(tmpPath)
		}
	}()

	limited := newLimitedWhatsmeowFile(tmpFile, encLimit)
	if err := client.DownloadMediaWithPathToFile(ctx, ref.DirectPath, ref.FileEncSHA256,
		ref.FileSHA256, ref.MediaKey, whatsmeow.MediaType(ref.MediaType), "", false, limited); err != nil {
		if errors.Is(err, errE2EEMediaTooLarge) {
			return 0, errProtocol(fmt.Sprintf("media download exceeds the accepted limit of %d bytes", encLimit))
		}
		return 0, mapE2EEError(err)
	}
	info, err := tmpFile.Stat()
	if err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot stat %q: %v", destPath, err))
	}
	plaintextSize := uint64(info.Size())
	if plaintextSize > limit {
		return 0, errProtocol(fmt.Sprintf("media download exceeds the accepted limit of %d bytes", limit))
	}
	if err := tmpFile.Close(); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot finish writing %q: %v", destPath, err))
	}
	closed = true
	if err := os.Rename(tmpPath, destPath); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot write %q: %v", destPath, err))
	}
	keepTemp = true
	return plaintextSize, nil
}

// downloadArchiveBlob streams the encrypted blob an archive CDN URL points at into a temporary
// file next to destPath, enforcing maxEncryptedBytes and computing the encrypted-file SHA-256 on
// the fly. On success the caller owns the open temp file and must close/remove or rename it.
func (m *Messenger) downloadArchiveBlob(ctx context.Context, rawURL, destPath string, maxEncryptedBytes uint64) (*os.File, int64, []byte, *WireError) {
	resp, werr := m.mediaGet(ctx, rawURL, "archive media")
	if werr != nil {
		return nil, 0, nil, werr
	}
	defer resp.Body.Close()

	if resp.ContentLength > 0 && uint64(resp.ContentLength) > maxEncryptedBytes {
		return nil, 0, nil, errProtocol(fmt.Sprintf("archive media download is %d bytes; the accepted limit is %d",
			resp.ContentLength, maxEncryptedBytes))
	}

	tmpFile, err := os.CreateTemp(filepath.Dir(destPath), ".alloy-e2ee-*")
	if err != nil {
		return nil, 0, nil, errInvalidInput(fmt.Sprintf("cannot create %q: %v", destPath, err))
	}
	tmpPath := tmpFile.Name()
	keepTemp := false
	defer func() {
		if !keepTemp {
			_ = tmpFile.Close()
			removePartial(tmpPath)
		}
	}()

	readLimit := int64(math.MaxInt64)
	if maxEncryptedBytes < math.MaxInt64 {
		readLimit = int64(maxEncryptedBytes) + 1
	}
	encHasher := sha256.New()
	fileWriter := &errTrackingWriter{w: tmpFile}
	buf := make([]byte, e2eeStreamBufSize)
	written, copyErr := io.CopyBuffer(io.MultiWriter(fileWriter, encHasher), io.LimitReader(resp.Body, readLimit), buf)
	if fileWriter.err != nil {
		return nil, 0, nil, errInvalidInput(fmt.Sprintf("cannot write %q: %v", destPath, fileWriter.err))
	}
	if copyErr != nil {
		return nil, 0, nil, errNetwork(fmt.Sprintf("archive media download failed: %v", copyErr))
	}
	if uint64(written) > maxEncryptedBytes {
		return nil, 0, nil, errProtocol(fmt.Sprintf("archive media download exceeds the accepted limit of %d bytes", maxEncryptedBytes))
	}

	keepTemp = true
	return tmpFile, written, encHasher.Sum(nil), nil
}

// decryptMediaBlob verifies and decrypts one encrypted archive blob in place in file using
// fixed-size buffers: it checks the encrypted-file hash over the whole blob (the MAC included),
// strips and stream-verifies the trailing 10-byte HMAC over IV plus ciphertext, decrypts in place
// via cbcutil.DecryptFile, stream-verifies the plaintext hash, and checks the plaintext length
// against plaintextLimit.
func decryptMediaBlob(ref *e2eeMediaRef, file *os.File, encryptedSize int64, encHash []byte, plaintextLimit uint64) (uint64, *WireError) {
	if encryptedSize <= archiveMediaMACLength {
		return 0, errNetwork("archive media blob is too short to carry a MAC")
	}
	if len(ref.FileEncSHA256) != sha256.Size || !hmac.Equal(encHash, ref.FileEncSHA256) {
		return 0, errNetwork("archive media blob does not match its encrypted hash")
	}
	expanded := hkdfutil.SHA256(ref.MediaKey, nil, []byte(ref.MediaType), 112)
	if len(expanded) != 112 {
		return 0, errNetwork("archive media reference has no usable media key")
	}
	iv, cipherKey, macKey := expanded[:16], expanded[16:48], expanded[48:80]

	cipherSize := encryptedSize - archiveMediaMACLength
	var mac [archiveMediaMACLength]byte
	if _, err := file.ReadAt(mac[:], cipherSize); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot read archive media MAC: %v", err))
	}
	if err := file.Truncate(cipherSize); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot truncate archive media MAC: %v", err))
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot seek archive media file: %v", err))
	}

	buf := make([]byte, e2eeStreamBufSize)
	digest := hmac.New(sha256.New, macKey)
	digest.Write(iv)
	if _, err := io.CopyBuffer(digest, file, buf); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot read archive media for authentication: %v", err))
	}
	if !hmac.Equal(digest.Sum(nil)[:archiveMediaMACLength], mac[:]) {
		return 0, errNetwork("archive media blob failed its authentication check")
	}

	if cipherSize == 0 || cipherSize%aes.BlockSize != 0 {
		return 0, errNetwork(fmt.Sprintf("archive media blob cannot be decrypted: ciphertext isn't a multiple of block size: %d / %d", cipherSize, aes.BlockSize))
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot seek archive media file: %v", err))
	}
	if err := cbcutil.DecryptFile(cipherKey, iv, file); err != nil {
		return 0, errNetwork(fmt.Sprintf("archive media blob cannot be decrypted: %v", err))
	}

	if len(ref.FileSHA256) != sha256.Size {
		return 0, errNetwork("archive media blob does not match its plaintext hash")
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot seek decrypted archive media file: %v", err))
	}
	plainHasher := sha256.New()
	plaintextSize, err := io.CopyBuffer(plainHasher, file, buf)
	if err != nil {
		return 0, errInvalidInput(fmt.Sprintf("cannot hash decrypted archive media: %v", err))
	}
	if !hmac.Equal(plainHasher.Sum(nil), ref.FileSHA256) {
		return 0, errNetwork("archive media blob does not match its plaintext hash")
	}
	if uint64(plaintextSize) > plaintextLimit {
		return 0, errProtocol(fmt.Sprintf("archive media download exceeds the accepted limit of %d bytes", plaintextLimit))
	}
	return uint64(plaintextSize), nil
}

// waMessageKey builds the WhatsApp message key used for edits, revokes and reactions.
func (m *Messenger) waMessageKey(chatJID waTypes.JID, msgID string, forceOwn bool) *waCommon.MessageKey {
	key := &waCommon.MessageKey{
		RemoteJID: new(chatJID.String()),
		ID:        new(msgID),
	}
	m.mu.Lock()
	meta := m.messages[msgID]
	m.mu.Unlock()
	if meta == nil {
		if forceOwn || chatJID.Server == waTypes.MessengerServer || chatJID.Server == waTypes.DefaultUserServer {
			key.FromMe = new(forceOwn)
		}
		return key
	}
	if meta.IsOwn || forceOwn {
		key.FromMe = new(true)
		return key
	}
	key.FromMe = new(false)
	if chatJID.Server != waTypes.MessengerServer && chatJID.Server != waTypes.DefaultUserServer {
		key.Participant = new(meta.SenderJID.String())
	}
	return key
}

func wrapConsumerContent(content *waConsumerApplication.ConsumerApplication_Content) *waConsumerApplication.ConsumerApplication {
	return &waConsumerApplication.ConsumerApplication{
		Payload: &waConsumerApplication.ConsumerApplication_Payload{
			Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
		},
	}
}

func mapE2EEError(err error) *WireError {
	if err == nil {
		return nil
	}
	switch {
	case errors.Is(err, whatsmeow.ErrClientIsNil):
		return errNotSupported("e2ee")
	case errors.Is(err, store.ErrDeviceDeleted), errors.Is(err, whatsmeow.ErrNotLoggedIn):
		// The device identity is gone; only a fresh login fixes it, so retrying is pointless.
		return errUnauthorized()
	}
	// Everything else is a transport or session-level fault the socket reconnect can clear:
	// io.EOF, net.ErrClosed, a noise-handshake failure. NotSupported here would permanently fail
	// the host's outbox row for a momentary outage.
	return errNetwork(err.Error())
}

func deref(value *string) string {
	if value == nil {
		return ""
	}
	return *value
}
