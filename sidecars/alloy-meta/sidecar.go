package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/rs/zerolog"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/store"
	"go.mau.fi/whatsmeow/store/sqlstore"
	waTypes "go.mau.fi/whatsmeow/types"
)

const platformMessenger = types.Messenger

// maxUploadBytes matches Capabilities.MaxUploadBytes.
const maxUploadBytes = 26214400

// attachmentInfo enforces the checks every outgoing attachment shares before it is opened: the
// path must exist, name a regular file, and stay within the network's upload cap.
func attachmentInfo(path string) (os.FileInfo, *WireError) {
	info, err := os.Stat(path)
	if err != nil {
		return nil, errInvalidInput(fmt.Sprintf("attachment %q: %v", path, err))
	}
	if !info.Mode().IsRegular() {
		return nil, errInvalidInput(fmt.Sprintf("attachment %q is not a regular file", path))
	}
	if info.Size() > maxUploadBytes {
		return nil, errInvalidInput(fmt.Sprintf("attachment is %d bytes; the network accepts at most %d", info.Size(), maxUploadBytes))
	}
	return info, nil
}

// requestTimeout bounds every RPC. It sits below the host's 60 s timeout so the sidecar answers
// (with an error) before the host gives up and retries the same request, which would duplicate
// a send the first attempt is still executing.
const requestTimeout = 55 * time.Second

// inboxTimeout bounds the inbox load start does, so a stalled HTTP request cannot hold the
// context it was handed forever.
const inboxTimeout = requestTimeout

// msgMeta indexes one observed message so later table rows (edits, reactions, receipts) and
// RPC calls can be resolved back to their chat and sender without a database.
type msgMeta struct {
	id          string
	heapIndex   int
	ThreadKey   int64
	ChatID      string
	SenderID    int64
	SenderJID   waTypes.JID
	IsOwn       bool
	TimestampMs int64
	Text        string
	EditCount   int64
	emitted     bool
}

// threadInfo is the subset of a Messenger thread row the connector needs.
type threadInfo struct {
	Key            int64
	JID            waTypes.JID
	Type           table.ThreadType
	Name           string
	Picture        string
	Folder         string
	LastActivityMs int64
	LastReadMs     int64
	UnreadCount    int64
	MuteExpireMs   int64
}

// contactInfo is the name and profile picture URL of one person.
type contactInfo struct {
	Name    string
	Picture string
}

// Messenger is the connector instance. The host drives it from many goroutines, so every
// mutable field below is guarded by mu.
type Messenger struct {
	log     zerolog.Logger
	out     *writer
	dataDir string
	// settings is the runtime configuration the host passed in the environment; it never changes.
	settings settings

	mu                sync.Mutex
	cookies           *cookies.Cookies
	native            *types.NativeSession
	cli               *messagix.Client
	initial           *table.LSTable
	remoteUser        string
	display           string
	ownID             int64
	started           bool
	loggedOut         bool
	online            bool
	offlineAttempts   uint32
	messagixZeroBased bool

	threads map[int64]*threadInfo
	// contacts holds what contact rows say about people: one-to-one threads carry no name or
	// picture of their own, so both come from the other person's contact row.
	contacts map[int64]contactInfo
	// contactFetchSeen records every contact id whose missing profile has already been scheduled
	// in this session, so each id is fetched at most once regardless of outcome. contactQueue and
	// contactWorker serialize those lookups one at a time; contactSession invalidates stale work
	// across stop/restart/logout; contactRateLimited drops remaining lookups after a rate limit.
	contactFetchSeen   map[int64]bool
	contactQueue       []int64
	contactWorker      bool
	contactRateLimited bool
	contactSession     uint64
	contactFetchSem    chan struct{}
	// pendingRepairs holds host-reported encrypted direct chats whose stored title is still a
	// placeholder ("username"), waiting for a contact row with the person's real name.
	pendingRepairs map[string]*pendingChatRepair
	// members holds who is in each group thread, by thread key then contact id; the value says
	// whether that person is an admin.
	members          map[int64]map[int64]bool
	e2eeThreads      map[string]*threadInfo
	threadsExhausted bool
	messages         map[string]*msgMeta
	msgHeap          msgMinHeap
	messagesByThread map[int64][]*msgMeta
	txns             map[string]string
	// txnOrder tracks txns insertion order so sends whose echo never arrives are evicted
	// oldest-first once the map reaches maxPendingTxns.
	txnOrder []string
	// pinned is the ordered pinned-chat list, top first, by remote chat id. messagix exposes no
	// pin API, so the list lives on this device: see chats.go and pins.json in dataDir.
	pinned []string

	pendingLogin bool
	lite         *liteLogin

	ctx    context.Context
	cancel context.CancelFunc

	e2eeMu      sync.Mutex
	e2ee        *whatsmeow.Client
	deviceStore *sqlstore.Container
	device      *store.Device
	// e2eeRetry is the one pending reconnect, e2eeRetryAt is when it will fire, e2eeMinRetryAt is
	// the earliest time any retry may run (for example a TemporaryBan cooldown), e2eeAttempts
	// counts the failed attempts of the current outage and e2eeBusy says a connect attempt is in
	// flight. All five are guarded by e2eeMu so a flapping socket keeps at most one retry alive.
	e2eeRetry      *time.Timer
	e2eeRetryAt    time.Time
	e2eeMinRetryAt time.Time
	e2eeAttempts   int
	e2eeBusy       bool
	// e2eePending says the supervisor is still retrying a start that has not succeeded. A data
	// call must wait on that rather than answer NotSupported, which is fatal for the host.
	e2eePending bool
	// e2eeLoggedOut says WhatsApp revoked the device identity; only a fresh login can restore it.
	e2eeLoggedOut bool
	// e2eeClientWait overrides e2eeClientWait in tests, which cannot afford a 10 s stall.
	e2eeClientWait time.Duration

	// loadPage is a test seam for the inbox request; production leaves it nil.
	loadPage func(context.Context) (types.UserInfo, *table.LSTable, error)
	// executeTasks is a test seam for messagix.Client.ExecuteTasks; production leaves it nil.
	executeTasks func(context.Context, ...socket.Task) (*table.LSTable, error)
	// waitSocket is a test seam for waitThreadSocket during contact lookups; production leaves it nil.
	waitSocket func(context.Context, *messagix.Client) bool
	// waitCanSend is a test seam for messagix.Client.WaitUntilCanSendMessages; production leaves it nil.
	waitCanSend func(context.Context, time.Duration) error
	// uploadE2EE is a test seam for whatsmeow.Client.UploadReader; production leaves it nil.
	uploadE2EE func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error)
	// sendE2EEApp is a test seam for whatsmeow.Client.SendFBMessage; production leaves it nil.
	sendE2EEApp func(context.Context, waTypes.JID, *waConsumerApplication.ConsumerApplication, *waMsgApplication.MessageApplication_Metadata, whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error)

	// historyMu guards in-memory reads and pointer swaps of the enrolled encrypted-archive
	// device (historyDev); it is never held across network I/O.
	historyMu  sync.Mutex
	historyDev *securehistory.Device
	// historyClient and historyKeyDeriver are test seams; production leaves both nil so the live
	// messagix session and the library's own crypto are used.
	historyClient     historyTransport
	historyKeyDeriver historyKeys
}

func newMessenger(log zerolog.Logger, out *writer, cfg settings) *Messenger {
	dataDir := os.Getenv("ALLOY_SIDECAR_DATA_DIR")
	if dataDir == "" {
		if configDir, err := os.UserConfigDir(); err == nil {
			dataDir = filepath.Join(configDir, "alloy-meta")
		} else {
			dataDir = filepath.Join(os.TempDir(), "alloy-meta")
		}
	}
	return &Messenger{
		log:              log,
		out:              out,
		dataDir:          dataDir,
		settings:         cfg,
		threads:          make(map[int64]*threadInfo),
		contacts:         make(map[int64]contactInfo),
		contactFetchSeen: make(map[int64]bool),
		contactSession:   1,
		contactFetchSem:  make(chan struct{}, 1),
		pendingRepairs:   make(map[string]*pendingChatRepair),
		members:          make(map[int64]map[int64]bool),
		e2eeThreads:      make(map[string]*threadInfo),
		messages:         make(map[string]*msgMeta),
		messagesByThread: make(map[int64][]*msgMeta),
		txns:             make(map[string]string),
		ctx:              context.Background(),
	}
}

// maxPendingTxns bounds sends awaiting an echo. A send whose echo never arrives loses its txn_id
// mapping once this many newer sends have been recorded; the message still arrives, just without
// txn_id, and memory stays bounded across a long session.
const maxPendingTxns = 512

// rememberTxnLocked records a pending send's otid -> txn_id mapping, evicting the oldest entry
// when the cap is reached. mu must be held.
func (m *Messenger) rememberTxnLocked(otid, txnID string) {
	if _, exists := m.txns[otid]; exists {
		m.txns[otid] = txnID
		return
	}
	for len(m.txns) >= maxPendingTxns && len(m.txnOrder) > 0 {
		oldest := m.txnOrder[0]
		m.txnOrder = m.txnOrder[1:]
		delete(m.txns, oldest)
	}
	m.txns[otid] = txnID
	m.txnOrder = append(m.txnOrder, otid)
}

// forgetTxnLocked drops one otid mapping, on echo or send failure. mu must be held.
func (m *Messenger) forgetTxnLocked(otid string) {
	if _, ok := m.txns[otid]; !ok {
		return
	}
	delete(m.txns, otid)
	for i, key := range m.txnOrder {
		if key == otid {
			copy(m.txnOrder[i:], m.txnOrder[i+1:])
			m.txnOrder = m.txnOrder[:len(m.txnOrder)-1]
			break
		}
	}
}

func (m *Messenger) emit(event any) {
	if err := m.out.write(EventFrame{Type: "event", Event: event}); err != nil {
		m.log.Err(err).Msg("Failed to write an event frame; exiting")
		m.exit()
	}
}

// exitProcess ends the process; a test replaces it to observe the exit.
var exitProcess = func(code int) { os.Exit(code) }

// exit tears the connection down and ends the process. stdout is the only channel to the host,
// so once a frame cannot be written the sidecar has nothing left to do: it stops cleanly and
// lets the supervisor respawn it instead of logging the same write error forever (CONN-11).
func (m *Messenger) exit() {
	m.stop()
	exitProcess(1)
}

// handle dispatches one RPC method. A non-nil WireError is reported in the response frame.
func (m *Messenger) handle(method string, params json.RawMessage) (any, *WireError) {
	ctx, cancel := context.WithTimeout(context.Background(), requestTimeout)
	defer cancel()
	switch method {
	case "network":
		return networkMessenger, nil
	case "capabilities":
		return MessengerCapabilities(), nil
	case "begin_login":
		return m.beginLogin(), nil
	case "submit_login":
		return m.submitLogin(ctx, params)
	case "restore":
		return m.restore(ctx, params)
	case "start":
		return nil, m.start(ctx, params)
	case "stop":
		return nil, m.stop()
	case "list_chats":
		return m.listChats(ctx, params)
	case "list_members":
		return m.listMembers(ctx, params)
	case "backfill":
		return m.backfill(ctx, params)
	case "historyPin":
		return m.historyPin(ctx, params)
	case "send":
		return m.sendMessage(ctx, params)
	case "edit":
		return m.editMessage(ctx, params)
	case "delete":
		return m.deleteMessage(ctx, params)
	case "react":
		return m.react(ctx, params, true)
	case "unreact":
		return m.react(ctx, params, false)
	case "mark_read":
		return m.markRead(ctx, params)
	case "set_typing":
		return m.setTyping(ctx, params)
	case "set_chat_pinned":
		return m.setChatPinned(params)
	case "reorder_pinned_chats":
		return m.reorderPinnedChats(params)
	case "set_message_pinned":
		// Messenger has no message-pin API the sidecar can reach; the host pins locally.
		return nil, errNotSupported("pin_messages")
	case "fetch_media":
		return m.fetchMedia(ctx, params)
	case "logout":
		m.logout(ctx)
		return nil, nil
	default:
		return nil, errNotSupported(method)
	}
}

// ensureClientLocked builds the messagix client from the stored cookies. mu must be held.
func (m *Messenger) ensureClientLocked() *WireError {
	if m.loggedOut || m.cookies == nil {
		return errUnauthorized()
	}
	if m.cli == nil {
		m.cli = m.settings.newMessagixClient(m.logger(), m.cookies)
		m.cli.MessengerLite.SetNativeSession(m.native)
	}
	return nil
}

func (m *Messenger) logger() zerolog.Logger {
	return dependencyLogger(m.log.With().Str("component", "messagix").Logger())
}

// loadInbox performs the initial inbox load that authenticates the cookies. The HTTP call runs
// with mu released: holding it across a request that can take up to a minute would block every
// other sidecar operation behind it (CONN-14).
func (m *Messenger) loadInbox(ctx context.Context) *WireError {
	m.mu.Lock()
	if err := m.ensureClientLocked(); err != nil {
		m.mu.Unlock()
		return err
	}
	loadPage := m.loadPage
	cli := m.cli
	m.mu.Unlock()

	user, initial, err := loadInboxPage(ctx, loadPage, cli)
	if err != nil {
		return mapMetaError(err)
	}

	m.mu.Lock()
	defer m.mu.Unlock()
	m.ownID = user.GetFBID()
	m.remoteUser = strconv.FormatInt(m.ownID, 10)
	m.display = user.GetName()
	m.initial = initial
	m.applyThreadTableLocked(initial)
	m.loadPinsLocked()
	return nil
}

// loadInboxPage fetches the first inbox page, through the test seam when one is set.
func loadInboxPage(ctx context.Context, seam func(context.Context) (types.UserInfo, *table.LSTable, error), cli *messagix.Client) (types.UserInfo, *table.LSTable, error) {
	if seam != nil {
		return seam(ctx)
	}
	return cli.LoadMessagesPage(ctx)
}

func (m *Messenger) restore(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p RestoreParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("restore params: " + err.Error())
	}
	data, err := decodeSession(p.Session)
	if err != nil {
		return nil, errUnauthorized()
	}
	c, native, err := cookiesFromSession(data)
	if err != nil {
		return nil, errUnauthorized()
	}

	m.mu.Lock()
	m.cookies = c
	m.native = native
	m.cli = m.settings.newMessagixClient(m.logger(), c)
	m.cli.MessengerLite.SetNativeSession(native)
	m.loggedOut = false
	m.mu.Unlock()
	m.historyMu.Lock()
	m.historyDev = data.History
	m.historyMu.Unlock()

	if werr := m.loadInboxLockedGuarded(ctx); werr != nil {
		m.mu.Lock()
		m.cli = nil
		m.cookies = nil
		m.native = nil
		m.mu.Unlock()
		return nil, werr
	}

	m.mu.Lock()
	user := RemoteUser{RemoteUserID: m.remoteUser, DisplayName: m.display}
	m.mu.Unlock()
	return user, nil
}

func (m *Messenger) loadInboxLockedGuarded(ctx context.Context) *WireError {
	return m.loadInbox(ctx)
}

// start connects the socket, streams table updates as events and brings up the E2EE client.
func (m *Messenger) start(ctx context.Context, params json.RawMessage) *WireError {
	p, werr := parseStartParams(params)
	if werr != nil {
		return werr
	}
	m.mu.Lock()
	if m.loggedOut || m.cookies == nil {
		m.mu.Unlock()
		return errUnauthorized()
	}
	replacing := m.started
	m.mu.Unlock()
	if replacing {
		// A second connect replaces the previous session. Take the whole old one down first: its
		// messagix socket and its E2EE client both stay live otherwise, and two E2EE clients on the
		// same device identity race each other's Signal ratchets, so every message they share
		// fails to decrypt with a MAC mismatch.
		m.stop()
	}
	m.mu.Lock()
	runCtx, cancel := context.WithCancel(context.Background())
	m.ctx = runCtx
	m.cancel = cancel
	m.started = true
	m.online = false
	m.offlineAttempts = 0
	m.messagixZeroBased = false
	if err := m.ensureClientLocked(); err != nil {
		m.mu.Unlock()
		return err
	}
	// A fresh login arrives here with the inbox already loaded, so the pinned list is read
	// again: it is this device's own file and re-reading it is harmless after a restore.
	m.loadPinsLocked()
	initial := m.initial
	m.initial = nil
	cli := m.cli
	m.mu.Unlock()

	m.emit(NewConnectionEvent(stateConnecting()))

	if initial == nil {
		inboxCtx, cancelInbox := context.WithTimeout(runCtx, inboxTimeout)
		werr := m.loadInboxLockedGuarded(inboxCtx)
		cancelInbox()
		if werr != nil {
			m.connectFailed()
			return werr
		}
		m.mu.Lock()
		initial = m.initial
		m.initial = nil
		m.mu.Unlock()
	}
	if initial != nil {
		m.applyTable(runCtx, initial)
	}

	cli.SetEventHandler(m.handleMessagixEvent)
	if err := cli.Connect(runCtx); err != nil {
		cli.SetEventHandler(nil)
		m.connectFailed()
		return mapMetaError(err)
	}

	// Mark E2EE pending synchronously before spawning the supervisor so a send arriving right
	// after start() returns never sees client==nil && !e2eePending and fails with NotSupported.
	m.e2eeMu.Lock()
	m.e2eePending = true
	m.e2eeMu.Unlock()
	go m.e2eeSupervisor(runCtx)
	go m.sessionRotationLoop(runCtx)
	m.revisitStoredPlaceholderChats(p.StoredChats)
	return nil
}

// connectFailed rolls start back when it fails before the socket loop takes over (the inbox load,
// or a session precondition): the run context is cancelled so no goroutine keeps working against a
// dead socket and started is cleared so a later start is a real retry. It emits no connection
// state: the failure goes back to the caller as start's error, and the caller owns the retry and
// the state that describes it. `messagix.Client.Connect` returns after starting its own retry loop
// rather than dialing, so nothing inside this sidecar ever retries this failure; an Offline with a
// next_retry_millis here would be a countdown nobody serves, and it would overwrite the real
// attempt count the host's own retry reports. Online is only ever reported from the socket's own
// Connected/Reconnected events (CONN-9).
func (m *Messenger) connectFailed() {
	m.mu.Lock()
	m.online = false
	m.started = false
	m.resetContactFetchLocked()
	cancel := m.cancel
	m.cancel = nil
	m.mu.Unlock()
	if cancel != nil {
		cancel()
	}
}

// markNeedsRelogin reports an authentication rejection: the stored cookies no longer work, so
// every reconnect attempt fails the same way until the user signs in again.
func (m *Messenger) markNeedsRelogin() {
	m.mu.Lock()
	m.online = false
	m.loggedOut = true
	m.mu.Unlock()
	m.emit(NewConnectionEvent(stateNeedsRelogin()))
}

func (m *Messenger) markOnline() {
	m.mu.Lock()
	m.offlineAttempts = 0
	if m.online {
		m.mu.Unlock()
		return
	}
	m.online = true
	m.mu.Unlock()
	m.emit(NewConnectionEvent(stateOnline()))
}

// sessionRotationLoop emits SessionUpdated whenever the cookie jar changed (messagix rotates
// the activity cookie on responses). The host persists it so the next launch stays logged in. The
// enrolled archive device rides along: any epoch edges derived from a page must survive a restart.
func (m *Messenger) sessionRotationLoop(ctx context.Context) {
	ticker := time.NewTicker(2 * time.Minute)
	defer ticker.Stop()
	last, _ := m.encodeCurrentSession()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
		m.mu.Lock()
		c := m.cookies
		m.mu.Unlock()
		if c == nil {
			continue
		}
		current, err := m.encodeCurrentSession()
		if err != nil || current == last {
			continue
		}
		last = current
		m.emit(NewSessionUpdatedEvent(current))
	}
}

func (m *Messenger) stop() *WireError {
	m.mu.Lock()
	cancel := m.cancel
	m.cancel = nil
	wasStarted := m.started
	m.started = false
	m.online = false
	m.offlineAttempts = 0
	m.messagixZeroBased = false
	m.resetContactFetchLocked()
	if wasStarted && cancel == nil {
		stoppedCtx, stopCancel := context.WithCancel(context.Background())
		stopCancel()
		m.ctx = stoppedCtx
	}
	cli := m.cli
	m.mu.Unlock()
	if cancel != nil {
		cancel()
	}
	if cli != nil {
		cli.SetEventHandler(nil)
		cli.Disconnect()
	}
	m.e2eeMu.Lock()
	e2ee := m.e2ee
	m.e2ee = nil
	m.e2eePending = false
	m.cancelE2EERetryLocked()
	container := m.deviceStore
	m.deviceStore = nil
	m.device = nil
	m.e2eeMu.Unlock()
	if e2ee != nil {
		// Disconnect first: the client owns the store's prepared statements, and a second
		// connection opened on the same file while this one lives would keep two Signal states.
		e2ee.Disconnect()
	}
	if container != nil {
		_ = container.Close()
	}
	return nil
}

func (m *Messenger) logout(ctx context.Context) {
	// There is no remote unlink to ask for: the bundled library refuses `Logout` for a
	// Messenger-credentialled E2EE client and changes nothing when it tries. Only the local state
	// is ours to drop, so logout is local teardown: stop the process, close the device store and
	// its rows, and let every data call answer `unauthorized`.
	// The device row is deleted while its store is still open; stop() closes that store.
	m.e2eeMu.Lock()
	device := m.device
	m.e2eeMu.Unlock()
	if device != nil {
		if err := device.Delete(ctx); err != nil {
			m.log.Warn().Err(err).Msg("Failed to delete WhatsApp device from the store")
		}
	}
	_ = m.stop()
	m.mu.Lock()
	user := m.remoteUser
	m.cookies = nil
	m.native = nil
	m.cli = nil
	m.lite = nil
	m.pendingLogin = false
	m.loggedOut = true
	m.messages = make(map[string]*msgMeta)
	m.msgHeap = nil
	m.messagesByThread = make(map[int64][]*msgMeta)
	m.threads = make(map[int64]*threadInfo)
	m.contacts = make(map[int64]contactInfo)
	m.resetContactFetchLocked()
	m.members = make(map[int64]map[int64]bool)
	m.e2eeThreads = make(map[string]*threadInfo)
	m.pinned = nil
	m.mu.Unlock()
	if user != "" {
		if err := os.RemoveAll(filepath.Join(m.dataDir, user)); err != nil {
			m.log.Warn().Err(err).Msg("Failed to remove the E2EE store")
		}
	}
	if err := os.Remove(m.pinsPath()); err != nil && !errors.Is(err, os.ErrNotExist) {
		m.log.Warn().Err(err).Msg("Failed to remove the pinned-chat list")
	}
}

// handleMessagixEvent receives everything messagix pushes after Connect.
func (m *Messenger) handleMessagixEvent(_ context.Context, raw any) {
	switch evt := raw.(type) {
	case *table.LSTable:
		m.applyTable(m.backgroundCtx(), evt)
	case *messagix.ConnectedEvent:
		m.markOnline()
	case *messagix.ReconnectedEvent:
		m.markOnline()
	case *messagix.TransientDisconnectEvent:
		if dgw.IsUnauthorized(evt.Err) {
			// A deauth frame surfaces here as the read loop's fatal error. Retrying cannot help:
			// the cookies need re-authentication.
			m.markNeedsRelogin()
			return
		}
		reason := "connection lost"
		if evt.Err != nil {
			reason = evt.Err.Error()
		}
		m.mu.Lock()
		wasOnline := m.online
		m.online = false
		if evt.ConnectionAttempts == 0 {
			m.messagixZeroBased = true
		}
		var attempt uint32
		var retryAfterMs uint64
		if wasOnline {
			// messagix emits TransientDisconnectEvent before checking whether a >2 min session
			// resets attempts/delay to 0 (immediate redial). Never guess a countdown on a drop
			// from Online: attempt 1 with nil next_retry_millis lets the UI show "Reconnecting..."
			// without fabricated seconds, and consecutive actual reconnect failures count from 1.
			m.offlineAttempts = 0
			attempt = 1
		} else {
			m.offlineAttempts++
			attempt = m.offlineAttempts
			if m.messagixZeroBased && evt.ConnectionAttempts >= 0 {
				retryAfterMs = connectBackoffMillis(uint32(evt.ConnectionAttempts) + 1)
			} else if evt.ConnectionAttempts > 0 {
				retryAfterMs = connectBackoffMillis(uint32(evt.ConnectionAttempts))
			}
		}
		m.mu.Unlock()
		m.emit(NewConnectionEvent(stateOffline(reason, attempt, retryAfterMs)))
	case *messagix.PermanentErrorEvent:
		// The socket loop stopped for good (an unauthorized close). Nothing about the stored
		// cookies will change, so a reconnect would loop against the same rejection.
		m.markNeedsRelogin()
	}
}

// connectBackoffMillis is the delay messagix waits before its next connect attempt after failed
// attempt n (1-based). Its connection loop doubles the wait before sleeping and caps it at
// messagix.MaxConnectBackoff, so the wait is min(2^n s, 5 min): two seconds after the first
// failure. An uncounted attempt (0) is that first failure.
func connectBackoffMillis(attempt uint32) uint64 {
	if attempt == 0 {
		attempt = 1
	}
	// Clamp before the shift so a large count cannot overflow the duration.
	wait := time.Second << min(attempt, 9)
	if wait > messagix.MaxConnectBackoff {
		return uint64(messagix.MaxConnectBackoff / time.Millisecond)
	}
	return uint64(wait / time.Millisecond)
}

func (m *Messenger) backgroundCtx() context.Context {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.ctx
}

// remoteChatID renders a thread key for the host. E2EE threads use the WhatsApp JID in a
// separate namespace so the two id spaces never collide.
func remoteChatID(key int64, threadType table.ThreadType) string {
	if threadType.IsWhatsApp() {
		return "e2ee:" + jidForThread(key).String()
	}
	return strconv.FormatInt(key, 10)
}

func jidForThread(key int64) waTypes.JID {
	return waTypes.JID{User: strconv.FormatInt(key, 10), Server: waTypes.MessengerServer}
}

// parseChatID splits a host-facing chat id into its thread key or WhatsApp JID.
func parseChatID(id string) (key int64, jid waTypes.JID, isE2EE bool, err error) {
	if strings.HasPrefix(id, "e2ee:") {
		raw := strings.TrimPrefix(id, "e2ee:")
		if strings.TrimSpace(raw) == "" {
			return 0, waTypes.EmptyJID, true, fmt.Errorf("invalid e2ee chat id %q: empty JID", id)
		}
		jid, err = waTypes.ParseJID(raw)
		if err != nil {
			return 0, waTypes.EmptyJID, true, fmt.Errorf("invalid e2ee chat id %q: %w", id, err)
		}
		if jid.IsEmpty() || jid.User == "" || jid.Server == "" {
			return 0, waTypes.EmptyJID, true, fmt.Errorf("invalid e2ee chat id %q: incomplete JID", id)
		}
		return 0, jid, true, nil
	}
	key, err = strconv.ParseInt(id, 10, 64)
	if err != nil {
		return 0, waTypes.EmptyJID, false, fmt.Errorf("invalid chat id %q: %w", id, err)
	}
	return key, waTypes.EmptyJID, false, nil
}

// chatID is the host-facing id of a thread: E2EE chats carry the WhatsApp JID and plain chats
// their numeric thread key.
func (t *threadInfo) chatID() string {
	if t.Type.IsWhatsApp() {
		jid := t.JID
		if jid.IsEmpty() {
			jid = jidForThread(t.Key)
		}
		return "e2ee:" + jid.String()
	}
	return strconv.FormatInt(t.Key, 10)
}

func (m *Messenger) chatForThreadLocked(t *threadInfo) RemoteChat {
	var title = t.Name
	var picture = t.Picture
	key := strconv.FormatInt(t.Key, 10)
	if t.Type.IsOneToOne() {
		// The thread key of a one-to-one chat is the other person's id, and a one-to-one chat has
		// no name of its own: Meta's thread name is a copy of the person's, or a placeholder such
		// as "username" for an encrypted one, so the person's name wins whenever it is known.
		contact := m.contacts[t.Key]
		if contact.Name != "" {
			title = contact.Name
		} else if isPlaceholderName(title) {
			title = ""
		}
		if picture == "" {
			picture = contact.Picture
		}
	}
	if title == "" {
		title = key
	}
	var avatar *MediaRef
	if picture != "" {
		avatar = &MediaRef{RemoteRef: picture, Mime: "image/jpeg"}
	}
	chatID := t.chatID()
	pinned, pinOrder := m.pinOrderLocked(chatID)
	return RemoteChat{
		RemoteChatID:     chatID,
		Kind:             chatKind(t.Type),
		Title:            title,
		Avatar:           avatar,
		LastActivityAt:   t.LastActivityMs,
		UnreadCount:      uint32(max(t.UnreadCount, 0)),
		IsPinned:         pinned,
		PinOrder:         pinOrder,
		IsArchived:       strings.Contains(strings.ToLower(t.Folder), "archived"),
		IsMuted:          t.MuteExpireMs > time.Now().UnixMilli(),
		StickersAsPhotos: !strings.HasPrefix(chatID, "e2ee:"),
	}
}

func chatSnapshot(chat RemoteChat) string {
	raw, err := json.Marshal(chat)
	if err != nil {
		return ""
	}
	return string(raw)
}

func chatKind(t table.ThreadType) string {
	if t.IsOneToOne() {
		return "direct"
	}
	if t == table.FOLDER || t == table.COMMUNITY_FOLDER || t == table.COMMUNITY_CHANNEL_CATEGORY {
		return "channel"
	}
	return "group"
}

// isTransientTransport names the errors that a reconnect clears: end-of-stream on a closed
// socket, a socket that is not open yet, a failed dial, a pong timeout, and the OS pipe/conn
// resets that surface when the peer goes away.
func isTransientTransport(err error) bool {
	return errors.Is(err, io.EOF) ||
		errors.Is(err, io.ErrUnexpectedEOF) ||
		errors.Is(err, net.ErrClosed) ||
		errors.Is(err, dgw.ErrSocketNotOpen) ||
		errors.Is(err, dgw.ErrSocketAlreadyOpen) ||
		errors.Is(err, dgw.ErrDial) ||
		errors.Is(err, dgw.ErrPongTimeout) ||
		errors.Is(err, syscall.EPIPE) ||
		errors.Is(err, syscall.ECONNRESET) ||
		errors.Is(err, syscall.ECONNABORTED)
}

// mapMetaError turns messagix/httpclient transport errors into the connector error taxonomy.
func mapMetaError(err error) *WireError {
	if err == nil {
		return nil
	}
	switch {
	case errors.Is(err, httpclient.ErrRateLimited):
		return errRateLimited(30_000)
	case errors.Is(err, httpclient.ErrTokenInvalidated),
		errors.Is(err, httpclient.ErrUserIDIsZero),
		errors.Is(err, httpclient.ErrCheckpointRequired),
		errors.Is(err, httpclient.ErrChallengeRequired),
		errors.Is(err, httpclient.ErrConsentRequired),
		errors.Is(err, httpclient.ErrAccountSuspended):
		return errUnauthorized()
	case dgw.IsUnauthorized(err):
		return errUnauthorized()
	case isUploadRefusal(err):
		return errInvalidInput(err.Error())
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded),
		errors.Is(err, httpclient.ErrUnexpectedError):
		return errNetwork(err.Error())
	}
	// A dropped socket, half-closed pipe or DNS failure is momentary: the host must retry it, not
	// fail the outbox row permanently (CONN-12).
	if isTransientTransport(err) {
		return errNetwork(err.Error())
	}
	var netErr interface{ Timeout() bool }
	if errors.As(err, &netErr) {
		return errNetwork(err.Error())
	}
	msg := err.Error()
	if strings.Contains(msg, "connection") || strings.Contains(msg, "network") ||
		strings.Contains(msg, "tls:") || strings.Contains(msg, "dial ") ||
		strings.Contains(msg, "no such host") || socketNotReady(err) {
		return errNetwork(msg)
	}
	return errProtocol(msg)
}

func pageCursor(ts, key int64) string {
	raw, _ := json.Marshal(struct {
		TS  int64 `json:"ts"`
		Key int64 `json:"key"`
	}{TS: ts, Key: key})
	return base64.RawURLEncoding.EncodeToString(raw)
}

func decodeCursor(cursor string) (ts, key int64, err error) {
	raw, err := base64.RawURLEncoding.DecodeString(cursor)
	if err != nil {
		return 0, 0, fmt.Errorf("malformed cursor")
	}
	var decoded struct {
		TS  int64 `json:"ts"`
		Key int64 `json:"key"`
	}
	if err := json.Unmarshal(raw, &decoded); err != nil {
		return 0, 0, fmt.Errorf("malformed cursor")
	}
	return decoded.TS, decoded.Key, nil
}

// applyThreadTableLocked folds thread rows from a table into the local chat index. mu must be
// held.
func (m *Messenger) applyThreadTableLocked(tbl *table.LSTable) {
	if tbl == nil {
		return
	}
	m.applyContactsLocked(tbl)
	// A resync clears a thread's participants and adds them again in the same table.
	for _, row := range tbl.LSRemoveAllParticipantsForThread {
		delete(m.members, row.ThreadKey)
	}
	for _, row := range tbl.LSAddParticipantIdToGroupThread {
		if m.members[row.ThreadKey] == nil {
			m.members[row.ThreadKey] = make(map[int64]bool)
		}
		m.members[row.ThreadKey][row.ContactId] = row.IsAdmin || row.IsSuperAdmin
	}
	for _, row := range tbl.LSRemoveParticipantFromThread {
		delete(m.members[row.ThreadKey], row.ParticipantId)
	}
	for _, row := range tbl.LSUpdateThreadParticipantAdminStatus {
		if _, ok := m.members[row.ThreadKey][row.ContactId]; ok {
			m.members[row.ThreadKey][row.ContactId] = row.IsAdmin
		}
	}
	for _, row := range tbl.LSOverwriteAllThreadParticipantsAdminStatus {
		for id := range m.members[row.ThreadKey] {
			m.members[row.ThreadKey][id] = row.IsAdmin
		}
	}
	for _, row := range tbl.LSDeleteThenInsertThread {
		m.upsertThreadLocked(row.ThreadKey, row.ThreadType, row.ThreadName, row.ThreadPictureUrl,
			row.FolderName, row.LastActivityTimestampMs, row.LastReadWatermarkTimestampMs,
			row.UnreadMessageCount, row.MuteExpireTimeMs)
	}
	for _, row := range tbl.LSUpdateOrInsertThread {
		m.upsertThreadLocked(row.ThreadKey, row.ThreadType, row.ThreadName, row.ThreadPictureUrl,
			row.FolderName, row.LastActivityTimestampMs, row.LastReadWatermarkTimestampMs,
			0, row.MuteExpireTimeMs)
	}
	for _, row := range tbl.LSVerifyThreadExists {
		if m.threads[row.ThreadKey] != nil {
			continue
		}
		m.upsertThreadLocked(row.ThreadKey, row.ThreadType, "", "", row.FolderName, 0, 0, 0, 0)
	}
}

// applyContactsLocked folds the contact rows of a table into the contact index. mu must be held.
func (m *Messenger) applyContactsLocked(tbl *table.LSTable) {
	for _, row := range tbl.LSVerifyContactRowExists {
		m.upsertContactLocked(row.ContactId, row.Name, row.ProfilePictureUrl)
	}
	for _, row := range tbl.LSDeleteThenInsertContact {
		m.upsertContactLocked(row.Id, row.Name, row.ProfilePictureUrl)
	}
}

// profileLocked is what the contact rows say about one person, or nil while their name is
// unknown. mu must be held.
func (m *Messenger) profileLocked(id int64) *RemoteUser {
	contact := m.contacts[id]
	name := contact.Name
	if name == "" && id == m.ownID {
		name = m.display
	}
	if name == "" {
		return nil
	}
	user := &RemoteUser{RemoteUserID: strconv.FormatInt(id, 10), DisplayName: name}
	if contact.Picture != "" {
		user.Avatar = &MediaRef{RemoteRef: contact.Picture, Mime: "image/jpeg"}
	}
	return user
}

// upsertContactLocked remembers a person's name and picture; empty fields keep what is known.
func (m *Messenger) upsertContactLocked(id int64, name, picture string) {
	contact := m.contacts[id]
	if name != "" && !isPlaceholderName(name) {
		contact.Name = name
	}
	if picture != "" {
		contact.Picture = picture
	}
	m.contacts[id] = contact
}

func (m *Messenger) upsertThreadLocked(key int64, threadType table.ThreadType, name, picture, folder string, activity, read, unread, mute int64) {
	if key == 0 {
		return
	}
	t := m.threads[key]
	if t == nil {
		t = &threadInfo{Key: key}
		m.threads[key] = t
	}
	if threadType != table.UNKNOWN_THREAD_TYPE {
		t.Type = threadType
	}
	if name != "" {
		t.Name = name
	}
	if picture != "" {
		t.Picture = picture
	}
	if folder != "" {
		t.Folder = folder
	}
	if activity != 0 {
		t.LastActivityMs = activity
	}
	t.LastReadMs = read
	t.UnreadCount = unread
	t.MuteExpireMs = mute
}

// applyTable translates one messagix table into connector events. The caller owns no locks.
func (m *Messenger) applyTable(ctx context.Context, tbl *table.LSTable) {
	if tbl == nil {
		return
	}
	var events []any
	var missing []int64
	m.mu.Lock()
	if m.loggedOut || (ctx != nil && ctx.Err() != nil) {
		m.mu.Unlock()
		return
	}
	emitting := m.started
	touched := make(map[int64]bool, len(tbl.LSDeleteThenInsertThread)+len(tbl.LSUpdateOrInsertThread))
	for _, row := range tbl.LSDeleteThenInsertThread {
		touched[row.ThreadKey] = true
	}
	for _, row := range tbl.LSUpdateOrInsertThread {
		touched[row.ThreadKey] = true
	}
	for _, row := range tbl.LSVerifyThreadExists {
		touched[row.ThreadKey] = true
	}
	// A contact row changes the title and picture of that person's one-to-one chat.
	for _, row := range tbl.LSVerifyContactRowExists {
		touched[row.ContactId] = true
	}
	for _, row := range tbl.LSDeleteThenInsertContact {
		touched[row.Id] = true
	}
	before := make(map[int64]string, len(touched))
	for key := range touched {
		if t := m.threads[key]; t != nil {
			before[key] = chatSnapshot(m.chatForThreadLocked(t))
		}
	}
	beforeE2EE := make(map[string]string)
	for id, t := range m.e2eeThreads {
		if touched[t.Key] {
			beforeE2EE[id] = chatSnapshot(m.chatForThreadLocked(t))
		}
	}
	m.applyThreadTableLocked(tbl)
	emittedChatIDs := make(map[string]bool)
	for key := range touched {
		t := m.threads[key]
		if t == nil {
			continue
		}
		chat := m.chatForThreadLocked(t)
		if before[key] != chatSnapshot(chat) {
			events = append(events, NewChatUpsertedEvent(chat))
			emittedChatIDs[chat.RemoteChatID] = true
		}
		if id, ok := m.missingContactIDLocked(t); ok {
			missing = append(missing, id)
		}
	}
	for id, prev := range beforeE2EE {
		t := m.e2eeThreads[id]
		if t == nil {
			continue
		}
		chat := m.chatForThreadLocked(t)
		if prev != chatSnapshot(chat) {
			events = append(events, NewChatUpsertedEvent(chat))
			emittedChatIDs[chat.RemoteChatID] = true
		}
		if cid, ok := m.missingContactIDLocked(t); ok {
			missing = append(missing, cid)
		}
	}
	if emitting && len(m.pendingRepairs) > 0 {
		var resolvedIDs []string
		for id, repair := range m.pendingRepairs {
			if touched[repair.thread.Key] && m.contacts[repair.thread.Key].Name != "" {
				resolvedIDs = append(resolvedIDs, id)
			}
		}
		slices.Sort(resolvedIDs)
		for _, id := range resolvedIDs {
			repair := m.pendingRepairs[id]
			delete(m.pendingRepairs, id)
			if !emittedChatIDs[id] {
				events = append(events, NewChatUpsertedEvent(m.chatForPendingRepairLocked(repair)))
				emittedChatIDs[id] = true
			}
		}
	}
	for _, row := range tbl.LSDeleteThread {
		events = append(events, m.removeThreadLocked(row.ThreadKey))
	}
	for _, row := range tbl.LSHybridThreadDelete {
		events = append(events, m.removeThreadLocked(row.ThreadKey))
	}
	for _, row := range tbl.LSDeletePartialThread {
		events = append(events, m.removeThreadLocked(row.ThreadKey))
	}
	events = append(events, m.messageEventsLocked(tbl)...)
	m.mu.Unlock()

	if emitting {
		for _, evt := range events {
			if evt != nil {
				m.emit(evt)
			}
		}
	}
	m.scheduleContactFetches(missing)
	_ = ctx
}

func (m *Messenger) removeThreadLocked(key int64) any {
	t, ok := m.threads[key]
	if !ok {
		return nil
	}
	delete(m.threads, key)
	delete(m.members, key)
	if index := slices.Index(m.pinned, t.chatID()); index >= 0 {
		// A chat that is gone leaves the pinned list so the others keep contiguous positions.
		m.pinned = slices.Delete(slices.Clone(m.pinned), index, index+1)
		if werr := m.persistPinsLocked(); werr != nil {
			m.log.Warn().Str("error", werr.Error()).Msg("Failed to persist the pinned-chat list")
		}
	}
	return NewChatRemovedEvent(t.chatID())
}

// allThreadsLocked returns every chat, plain and E2EE. mu must be held.
func (m *Messenger) allThreadsLocked() []*threadInfo {
	out := make([]*threadInfo, 0, len(m.threads)+len(m.e2eeThreads))
	for _, t := range m.threads {
		out = append(out, t)
	}
	for _, t := range m.e2eeThreads {
		out = append(out, t)
	}
	return out
}

// threadTypeKnown reports whether the thread exists with a usable type.
func (m *Messenger) threadTypeKnown(key int64) (table.ThreadType, bool) {
	m.mu.Lock()
	defer m.mu.Unlock()
	t := m.threads[key]
	if t == nil {
		return table.UNKNOWN_THREAD_TYPE, false
	}
	return t.Type, true
}
