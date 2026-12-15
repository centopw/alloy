package main

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/hkdf"
	"crypto/sha256"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waArmadilloBackupCommon"
	"go.mau.fi/whatsmeow/proto/waArmadilloBackupMessage"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	"go.mau.fi/whatsmeow/store"
	waTypes "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/util/keys"
	"golang.org/x/crypto/chacha20"
	"google.golang.org/protobuf/proto"
)

// fakeHistoryTransport stubs Meta's backup service. It counts the one write enrolment performs so
// a test can prove nothing was registered, and it records the PIN-derived input indirectly by
// never seeing the PIN: RecoverPIN gets it, and the test asserts it reaches no log or blob.
type fakeHistoryTransport struct {
	mu         sync.Mutex
	backup     *securehistory.Backup
	backupErr  error
	recovery   *securehistory.Recovery
	recoverErr error
	virtual    *securehistory.VirtualDevice
	device     *securehistory.Device
	addErr     error
	addCalls   int
	page       *securehistory.MessageRange
	fetchErr   error
	fetchCalls int
	fetchFn    func(ctx context.Context, device *securehistory.Device, threadID string, before bool, timestampMS int64, count int) (*securehistory.MessageRange, error)
}

func (f *fakeHistoryTransport) RegistrationID() string { return "registration-1" }

func (f *fakeHistoryTransport) GetBackup(context.Context) (*securehistory.Backup, error) {
	return f.backup, f.backupErr
}

func (f *fakeHistoryTransport) RecoverPIN(_ context.Context, _ *securehistory.Backup, pin []byte) (*securehistory.Recovery, error) {
	if f.recoverErr != nil {
		return nil, f.recoverErr
	}
	if f.recovery == nil {
		return &securehistory.Recovery{Code: bytes.Repeat([]byte{1}, 40)}, nil
	}
	return f.recovery, nil
}

func (f *fakeHistoryTransport) GetVirtualDevice(context.Context, *securehistory.Backup, int64, []byte) (*securehistory.VirtualDevice, error) {
	if f.virtual == nil {
		return &securehistory.VirtualDevice{}, nil
	}
	return f.virtual, nil
}

func (f *fakeHistoryTransport) AddDevice(_ context.Context, enrollment *securehistory.Enrollment) (*securehistory.Device, error) {
	f.addCalls++
	if f.addErr != nil {
		return nil, f.addErr
	}
	if f.device != nil {
		return f.device, nil
	}
	device := *enrollment.Device
	device.ID = "device-1"
	return &device, nil
}

func (f *fakeHistoryTransport) FetchMessages(ctx context.Context, device *securehistory.Device, threadID string, before bool, timestampMS int64, count int) (*securehistory.MessageRange, error) {
	f.mu.Lock()
	f.fetchCalls++
	fn := f.fetchFn
	page := f.page
	fetchErr := f.fetchErr
	f.mu.Unlock()
	if fn != nil {
		return fn(ctx, device, threadID, before, timestampMS, count)
	}
	return page, fetchErr
}

// fakeHistoryKeys stands in for the library's local crypto so enrolment can be exercised without
// real ciphertext.
type fakeHistoryKeys struct{}

func (fakeHistoryKeys) DeriveEpochs(*securehistory.VirtualDevice) (map[string]securehistory.Epoch, error) {
	return map[string]securehistory.Epoch{"epoch-1": {ID: "epoch-1", AnonID: []byte("1"), RootKey: bytes.Repeat([]byte{2}, 32)}}, nil
}

func (fakeHistoryKeys) PrepareDevice(_ *securehistory.VirtualDevice, backupID, registrationID string, _ *keys.KeyPair, epochs map[string]securehistory.Epoch) (*securehistory.Enrollment, error) {
	return &securehistory.Enrollment{
		Device: &securehistory.Device{BackupID: backupID, Epochs: epochs},
		Info:   &securehistory.DeviceInfo{BackupID: backupID, DeviceRegistrationID: registrationID},
	}, nil
}

// testMessenger assembles a logged-in connector wired to stubs, with a log the test can inspect.
func testMessenger(t *testing.T, transport *fakeHistoryTransport) (*Messenger, *bytes.Buffer, *bytes.Buffer) {
	t.Helper()
	var logBuf bytes.Buffer
	var out bytes.Buffer
	m := newMessenger(zerolog.New(zerolog.SyncWriter(&logBuf)).Level(zerolog.DebugLevel), newWriter(&out), defaultSettings())
	c := &cookies.Cookies{Platform: types.Messenger}
	c.UpdateValues(map[cookies.MetaCookieName]string{
		cookies.FBCookieXS:     "token",
		cookies.FBCookieCUser:  "100012345",
		cookies.MetaCookieDatr: "datr-value",
	})
	m.cookies = c
	m.cli = &messagix.Client{}
	m.ownID = 100012345
	m.remoteUser = "100012345"
	m.device = &store.Device{IdentityKey: keys.NewKeyPair()}
	m.historyClient = transport
	m.historyKeyDeriver = fakeHistoryKeys{}
	return m, &logBuf, &out
}

// sessionFrames decodes the SessionUpdated blobs written to stdout.
func sessionFrames(t *testing.T, out *bytes.Buffer) []string {
	t.Helper()
	var blobs []string
	for _, line := range strings.Split(strings.TrimSpace(out.String()), "\n") {
		if line == "" {
			continue
		}
		var frame EventFrame
		if err := json.Unmarshal([]byte(line), &frame); err != nil {
			t.Fatalf("event frame is not JSON: %v (%s)", err, line)
		}
		if frame.Type != "event" {
			continue
		}
		raw, err := json.Marshal(frame.Event)
		if err != nil {
			t.Fatalf("event is not JSON: %v", err)
		}
		var typed struct {
			Type    string `json:"type"`
			Session string `json:"session"`
		}
		if err := json.Unmarshal(raw, &typed); err != nil {
			continue
		}
		if typed.Type == "session_updated" {
			blobs = append(blobs, typed.Session)
		}
	}
	return blobs
}

func pinPin() string { return "123456" }

// TestEnrollmentPersistsOnlyAfterAddDevice pins the one-time nature of enrolment: a successful
// AddDevice stores the device and publishes the session once; a rejected AddDevice stores nothing.
func TestEnrollmentPersistsOnlyAfterAddDevice(t *testing.T) {
	transport := &fakeHistoryTransport{backup: &securehistory.Backup{ID: "backup-1"}}
	m, _, out := testMessenger(t, transport)

	result, werr := m.historyPin(context.Background(), json.RawMessage(`{"pin":"123456"}`))
	if werr != nil {
		t.Fatalf("historyPin failed: %s", werr)
	}
	status, ok := result.(*HistoryStatus)
	if !ok || !status.Enrolled || !status.PinBackup {
		t.Fatalf("historyPin result = %#v, want enrolled", result)
	}
	if transport.addCalls != 1 {
		t.Fatalf("AddDevice calls = %d, want 1", transport.addCalls)
	}
	if m.historyDev == nil || m.historyDev.ID != "device-1" {
		t.Fatalf("device not persisted: %+v", m.historyDev)
	}
	blobs := sessionFrames(t, out)
	if len(blobs) != 1 {
		t.Fatalf("session_updated count = %d, want 1", len(blobs))
	}
	raw, err := base64.StdEncoding.DecodeString(blobs[0])
	if err != nil {
		t.Fatalf("session blob is not base64: %v", err)
	}
	var stored sessionData
	if err := json.Unmarshal(raw, &stored); err != nil {
		t.Fatalf("session blob is not JSON: %v", err)
	}
	if stored.History == nil || stored.History.ID != "device-1" {
		t.Fatalf("session did not carry the enrolled device: %+v", stored.History)
	}

	// A second request must not register again.
	if _, werr := m.historyPin(context.Background(), json.RawMessage(`{"pin":"123456"}`)); werr != nil {
		t.Fatalf("second historyPin failed: %s", werr)
	}
	if transport.addCalls != 1 {
		t.Fatalf("AddDevice calls after second request = %d, want 1", transport.addCalls)
	}
}

func TestEnrollmentPersistsNothingWhenAddDeviceFails(t *testing.T) {
	transport := &fakeHistoryTransport{
		backup: &securehistory.Backup{ID: "backup-1"},
		addErr: &securehistory.EnrollmentError{Code: "rejected"},
	}
	m, _, out := testMessenger(t, transport)

	_, werr := m.historyPin(context.Background(), json.RawMessage(`{"pin":"123456"}`))
	if werr == nil {
		t.Fatal("historyPin should fail when AddDevice fails")
	}
	if m.historyDev != nil {
		t.Fatalf("a failed enrolment persisted a device: %+v", m.historyDev)
	}
	if blobs := sessionFrames(t, out); len(blobs) != 0 {
		t.Fatalf("a failed enrolment published a session: %d blobs", len(blobs))
	}
}

// TestHistoryPinFailureCodes keeps the three stable codes and proves none of them logs at warn.
func TestHistoryPinFailureCodes(t *testing.T) {
	attempts := 2
	cases := []struct {
		name         string
		transport    *fakeHistoryTransport
		wantType     string
		wantAttempts *int
	}{
		{
			name:      "no backup",
			transport: &fakeHistoryTransport{backupErr: securehistory.ErrNoPINBackup},
			wantType:  "pin_backup_unavailable",
		},
		{
			name: "wrong pin",
			transport: &fakeHistoryTransport{
				backup:     &securehistory.Backup{ID: "backup-1"},
				recoverErr: &securehistory.RecoveryError{Code: "wrong_pin", AttemptsRemaining: &attempts},
			},
			wantType:     "pin_rejected",
			wantAttempts: &attempts,
		},
		{
			name: "locked out",
			transport: &fakeHistoryTransport{
				backup:     &securehistory.Backup{ID: "backup-1"},
				recoverErr: &securehistory.RecoveryError{Code: "locked", AttemptsRemaining: new(0)},
			},
			wantType:     "pin_locked_out",
			wantAttempts: new(0),
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			m, logBuf, out := testMessenger(t, tc.transport)
			_, werr := m.historyPin(context.Background(), json.RawMessage(`{"pin":"123456"}`))
			if werr == nil || werr.Type != tc.wantType {
				t.Fatalf("error = %#v, want type %q", werr, tc.wantType)
			}
			if tc.wantAttempts != nil {
				if werr.AttemptsRemaining == nil || *werr.AttemptsRemaining != *tc.wantAttempts {
					t.Fatalf("attempts_remaining = %v, want %d", werr.AttemptsRemaining, *tc.wantAttempts)
				}
				raw, err := json.Marshal(werr)
				if err != nil {
					t.Fatalf("error does not encode: %v", err)
				}
				if !strings.Contains(string(raw), `"attempts_remaining":`) {
					t.Fatalf("attempts_remaining missing from the wire shape: %s", raw)
				}
			}
			if strings.Contains(logBuf.String(), `"level":"warn"`) {
				t.Fatalf("a normal PIN failure logged at warn:\n%s", logBuf.String())
			}
			if blobs := sessionFrames(t, out); len(blobs) != 0 {
				t.Fatalf("a PIN failure published a session: %d blobs", len(blobs))
			}
		})
	}
}

// TestPinNeverLeaks asserts the PIN appears in no log line and in no persisted blob.
func TestPinNeverLeaks(t *testing.T) {
	transport := &fakeHistoryTransport{
		backup:     &securehistory.Backup{ID: "backup-1"},
		recoverErr: &securehistory.RecoveryError{Code: "wrong_pin", AttemptsRemaining: new(3)},
	}
	m, logBuf, out := testMessenger(t, transport)
	if _, werr := m.historyPin(context.Background(), json.RawMessage(`{"pin":"975310"}`)); werr == nil {
		t.Fatal("expected the PIN to be rejected")
	}
	if strings.Contains(logBuf.String(), "975310") {
		t.Fatalf("the PIN reached the log:\n%s", logBuf.String())
	}
	for _, blob := range sessionFrames(t, out) {
		raw, err := base64.StdEncoding.DecodeString(blob)
		if err != nil {
			t.Fatalf("session blob is not base64: %v", err)
		}
		if strings.Contains(string(raw), "975310") {
			t.Fatalf("the PIN reached the session blob: %s", raw)
		}
	}

	// And with a successful enrolment, which is the path that does publish the session.
	transport = &fakeHistoryTransport{backup: &securehistory.Backup{ID: "backup-1"}}
	m, logBuf, out = testMessenger(t, transport)
	if _, werr := m.historyPin(context.Background(), json.RawMessage(`{"pin":"975310"}`)); werr != nil {
		t.Fatalf("historyPin failed: %s", werr)
	}
	if strings.Contains(logBuf.String(), "975310") {
		t.Fatalf("the PIN reached the log:\n%s", logBuf.String())
	}
	for _, blob := range sessionFrames(t, out) {
		raw, err := base64.StdEncoding.DecodeString(blob)
		if err != nil {
			t.Fatalf("session blob is not base64: %v", err)
		}
		if strings.Contains(string(raw), "975310") {
			t.Fatalf("the PIN reached the session blob: %s", raw)
		}
	}
}

// TestDecryptDegradesPerMessage proves one unsupported message does not cost the page: the library
// skips it and returns the rest, which backfillArchive relies on.
func TestDecryptDegradesPerMessage(t *testing.T) {
	good := unencryptedArchiveMessage(t, "mid.good", "200", 1_700_000_000_000, textContent("hello archive"))
	bad := &securehistory.ArchiveMessage{
		ID: "999",
		Protobufs: &securehistory.ArchiveProtobufs{
			Message: &securehistory.ArchiveProtobuf{
				EncryptionVersion: "ENCRYPTION_FROM_THE_FUTURE",
				EpochID:           "epoch-1",
				EpochAnonID:       "1",
				Encrypted:         bytes.Repeat([]byte{4}, 64),
			},
		},
	}
	page := &securehistory.MessageRange{Messages: []*securehistory.ArchiveMessage{good, bad}}
	device := &securehistory.Device{
		ID: "device-1",
		Epochs: map[string]securehistory.Epoch{
			"epoch-1": {ID: "epoch-1", AnonID: []byte("1"), RootKey: bytes.Repeat([]byte{2}, 32)},
		},
	}
	decrypted := page.Decrypt(t.Context(), device, "200", 100, false)
	if len(decrypted) != 1 {
		t.Fatalf("decrypted messages = %d, want 1", len(decrypted))
	}
	m, _, _ := testMessenger(t, &fakeHistoryTransport{})
	rows := m.archiveRows(decrypted, "e2ee:fbid:200@msgr", waTypesJID("200"))
	if len(rows) != 1 || rows[0].RemoteMsgID != "mid.good" {
		t.Fatalf("rows = %#v, want only the good message", rows)
	}
	if rows[0].Body == nil || *rows[0].Body != "hello archive" {
		t.Fatalf("body = %v, want hello archive", rows[0].Body)
	}
}

// TestArchiveMappingMatchesLiveShape covers the field mapping: metadata id, timestamp, own flag,
// reply, edit override, reaction and the archive attachment URL matched by object id.
func TestArchiveMappingMatchesLiveShape(t *testing.T) {
	const objectID = "object-1"
	transportRaw, err := imageTransport(objectID, "image/jpeg", 1280, 720)
	if err != nil {
		t.Fatalf("build image transport: %v", err)
	}
	var image waConsumerApplication.ConsumerApplication_ImageMessage
	if err := image.Set(transportRaw); err != nil {
		t.Fatalf("set image transport: %v", err)
	}
	caption := "look"
	image.Caption = &waCommon.MessageText{Text: &caption}

	parent := archivedApplication(t, "mid.parent", "200", 1_700_000_000_000, &waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_ImageMessage{ImageMessage: &image},
	})
	parent.GetMetadata().TimestampMS = nil // the stanza timestamp is authoritative

	editBody := "look (edited)"
	edit := archivedApplication(t, "", "200", 1_700_000_000_500, &waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_EditMessage{
			EditMessage: &waConsumerApplication.ConsumerApplication_EditMessage{
				Key:     &waCommon.MessageKey{ID: proto.String("mid.parent")},
				Message: &waCommon.MessageText{Text: &editBody},
			},
		},
	})
	reaction := archivedApplication(t, "", "300", 1_700_000_000_600, &waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_ReactionMessage{
			ReactionMessage: &waConsumerApplication.ConsumerApplication_ReactionMessage{
				Key:  &waCommon.MessageKey{ID: proto.String("mid.parent")},
				Text: proto.String("\U0001F44D"),
			},
		},
	})

	message := &securehistory.DecryptedMessage{
		ID:      "archive-otid-1",
		Message: &securehistory.DecryptedProtobuf{Message: parent, TimestampMS: 1_700_000_000_000},
		Supplementals: map[string]*securehistory.DecryptedProtobuf{
			"edit:mid.parent": {Message: edit, TimestampMS: 1_700_000_000_500},
			"reaction:300":    {Message: reaction, TimestampMS: 1_700_000_000_600},
		},
		Attachments: []securehistory.ArchiveAttachment{{URL: "https://cdn.example/photo.jpg", ObjectID: objectID}},
	}

	m, _, out := testMessenger(t, &fakeHistoryTransport{})
	rows := m.archiveRows([]*securehistory.DecryptedMessage{message}, "e2ee:fbid:200@msgr", waTypesJID("200"))
	if len(rows) != 1 {
		t.Fatalf("rows = %d, want 1", len(rows))
	}
	row := rows[0]
	if row.RemoteMsgID != "mid.parent" {
		t.Errorf("remote_msg_id = %q, want the metadata message id", row.RemoteMsgID)
	}
	if row.SenderRemoteID != "200" || row.IsOwn {
		t.Errorf("sender = %q own = %v", row.SenderRemoteID, row.IsOwn)
	}
	if row.SentAt != 1_700_000_000_000 {
		t.Errorf("sent_at = %d", row.SentAt)
	}
	if row.Kind != "image" {
		t.Errorf("kind = %q, want image", row.Kind)
	}
	if row.Body == nil || *row.Body != editBody {
		t.Errorf("body = %v, want the edit override %q", row.Body, editBody)
	}
	if row.EditedAt == nil || *row.EditedAt != 1_700_000_000_500 {
		t.Errorf("edited_at = %v", row.EditedAt)
	}
	if row.Media == nil {
		t.Fatal("media ref is missing")
	}
	ref, err := decodeE2EEMediaRef(row.Media.RemoteRef)
	if err != nil {
		t.Fatalf("archive media ref is not an e2ee reference: %v (%q)", err, row.Media.RemoteRef)
	}
	if ref.DirectPath != "https://cdn.example/photo.jpg" {
		t.Errorf("direct_path = %q, want the archive attachment URL", ref.DirectPath)
	}
	if ref.MediaType != string(whatsmeow.MediaImage) {
		t.Errorf("media_type = %q, want the image key", ref.MediaType)
	}
	if !bytes.Equal(ref.MediaKey, bytes.Repeat([]byte{8}, 32)) {
		t.Errorf("media_key = %x, want the transport key", ref.MediaKey)
	}
	if !bytes.Equal(ref.FileSHA256, bytes.Repeat([]byte{7}, 32)) ||
		!bytes.Equal(ref.FileEncSHA256, bytes.Repeat([]byte{9}, 32)) {
		t.Errorf("hashes lost: sha256 = %x enc_sha256 = %x", ref.FileSHA256, ref.FileEncSHA256)
	}
	if row.Media.Mime != "image/jpeg" || row.Media.Width == nil || *row.Media.Width != 1280 {
		t.Errorf("media transport fields lost: %#v", row.Media)
	}

	var sawReaction bool
	for _, line := range strings.Split(strings.TrimSpace(out.String()), "\n") {
		if !strings.Contains(line, `"reaction"`) {
			continue
		}
		sawReaction = true
		if !strings.Contains(line, `"sender_remote_id":"300"`) || !strings.Contains(line, "mid.parent") {
			t.Errorf("reaction event wrong: %s", line)
		}
	}
	if !sawReaction {
		t.Errorf("no reaction event was emitted for the archive supplemental")
	}
}

// TestArchiveMappingWithoutAttachmentKeepsLivePath pins that a page which carries no attachment
// for the transport's object id leaves the reference on the live WhatsApp media path: only a
// matching attachment moves the download location to the archive.
func TestArchiveMappingWithoutAttachmentKeepsLivePath(t *testing.T) {
	transportRaw, err := imageTransport("object-2", "image/jpeg", 0, 0)
	if err != nil {
		t.Fatalf("build image transport: %v", err)
	}
	var image waConsumerApplication.ConsumerApplication_ImageMessage
	if err := image.Set(transportRaw); err != nil {
		t.Fatalf("set image transport: %v", err)
	}
	for name, urls := range map[string]map[string]string{
		"no attachments":    nil,
		"another object id": {"object-1": "https://cdn.example/other.jpg"},
	} {
		ref := archiveImageRef(&image, urls)
		if ref == nil {
			t.Fatalf("%s: media ref is missing", name)
		}
		decoded, err := decodeE2EEMediaRef(ref.RemoteRef)
		if err != nil {
			t.Fatalf("%s: media ref is not an e2ee reference: %v", name, err)
		}
		if decoded.DirectPath != "/v/t62.7118-24/photo.enc" {
			t.Errorf("%s: direct_path = %q, want the live media path", name, decoded.DirectPath)
		}
	}
}

// TestArchiveCursorRoundTrips pins that the cursor is a message id whose timestamp is the archive's
// next page boundary, which is what the next backfill parses.
func TestArchiveCursorRoundTrips(t *testing.T) {
	const ts = int64(1_700_000_123_456)
	cursor := archiveCursorID(ts)
	parsed, err := methodsParse(cursor)
	if err != nil {
		t.Fatalf("cursor does not parse as a message id: %v", err)
	}
	if parsed != ts {
		t.Fatalf("parsed cursor timestamp = %d, want %d", parsed, ts)
	}
}

func TestHistoryUnavailableIsNotAnError(t *testing.T) {
	for _, err := range []error{
		errors.New("archive thread was not found"),
		errors.New("archive is no longer available"),
		errors.New("archive response belongs to a different backup"),
	} {
		result, werr := archiveFetchFailure(err)
		if werr != nil {
			t.Fatalf("%v became a protocol error instead of an empty page: %s", err, werr)
		}
		pageResult, ok := result.(MessagePage)
		if !ok {
			t.Fatalf("%v did not become an empty page: %#v", err, result)
		}
		if len(pageResult.Items) != 0 || pageResult.NextCursor != nil {
			t.Fatalf("unavailable history shaped wrongly: %#v", pageResult)
		}
	}
}

// TestArchiveFetchFailureKeepsRealErrorsAsErrors pins that a genuine archive failure is reported in
// the error slot. It used to travel back as the successful result of a backfill, so the host read
// an error object where it expected a page.
func TestArchiveFetchFailureKeepsRealErrorsAsErrors(t *testing.T) {
	result, werr := archiveFetchFailure(errors.New("archive request timed out"))
	if result != nil {
		t.Fatalf("a real failure also produced a result: %#v", result)
	}
	if werr == nil || werr.Type != "protocol" || !strings.Contains(werr.Message, "archive request timed out") {
		t.Fatalf("real failure became %+v, want a protocol error carrying its message", werr)
	}
}

// --- proto fixtures ---

func textContent(text string) *waConsumerApplication.ConsumerApplication_Content {
	return &waConsumerApplication.ConsumerApplication_Content{
		Content: &waConsumerApplication.ConsumerApplication_Content_MessageText{
			MessageText: &waCommon.MessageText{Text: proto.String(text)},
		},
	}
}

// archivedApplication builds the plaintext a backup message carries: a consumer application
// wrapped in a message application, exactly as the live socket decodes it.
func archivedApplication(t *testing.T, id, sender string, ts int64, content *waConsumerApplication.ConsumerApplication_Content) *waArmadilloBackupMessage.BackupMessage {
	t.Helper()
	consumer := &waConsumerApplication.ConsumerApplication{
		Payload: &waConsumerApplication.ConsumerApplication_Payload{
			Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
		},
	}
	var sub waMsgApplication.MessageApplication_SubProtocolPayload_ConsumerMessage
	if err := sub.Set(consumer); err != nil {
		t.Fatalf("set consumer application: %v", err)
	}
	application := &waMsgApplication.MessageApplication{
		Payload: &waMsgApplication.MessageApplication_Payload{
			Content: &waMsgApplication.MessageApplication_Payload_SubProtocol{
				SubProtocol: &waMsgApplication.MessageApplication_SubProtocolPayload{
					SubProtocol: &sub,
				},
			},
		},
		Metadata: &waMsgApplication.MessageApplication_Metadata{
			QuotedMessage: &waMsgApplication.MessageApplication_Metadata_QuotedMessage{
				StanzaID: proto.String("mid.quoted"),
			},
		},
	}
	raw, err := proto.Marshal(application)
	if err != nil {
		t.Fatalf("marshal application: %v", err)
	}
	return &waArmadilloBackupMessage.BackupMessage{
		Metadata: &waArmadilloBackupCommon.Metadata{
			MessageID:   proto.String(id),
			SenderID:    proto.String(sender),
			TimestampMS: proto.Int64(ts),
		},
		Payload: &waArmadilloBackupMessage.BackupMessage_EncryptedTransportMessage{
			EncryptedTransportMessage: raw,
		},
	}
}

// unencryptedArchiveMessage wraps a fixture in the library's plaintext stanza, which needs no key.
func unencryptedArchiveMessage(t *testing.T, id, sender string, ts int64, content *waConsumerApplication.ConsumerApplication_Content) *securehistory.ArchiveMessage {
	t.Helper()
	message := archivedApplication(t, id, sender, ts, content)
	raw, err := proto.Marshal(message)
	if err != nil {
		t.Fatalf("marshal backup message: %v", err)
	}
	return &securehistory.ArchiveMessage{
		ID: "otid-" + id,
		Protobufs: &securehistory.ArchiveProtobufs{
			Unencrypted: &struct {
				Message     []byte `json:"unencrypted_protobuf"`
				TimestampMS int64  `json:"protobuf_timestamp_ms,string"`
			}{Message: raw, TimestampMS: ts},
		},
	}
}

func imageTransport(objectID, mime string, width, height uint32) (*waMediaTransport.ImageTransport, error) {
	transport := &waMediaTransport.ImageTransport{
		Integral: &waMediaTransport.ImageTransport_Integral{
			Transport: &waMediaTransport.WAMediaTransport{
				Integral: &waMediaTransport.WAMediaTransport_Integral{
					FileSHA256:    bytes.Repeat([]byte{7}, 32),
					MediaKey:      bytes.Repeat([]byte{8}, 32),
					FileEncSHA256: bytes.Repeat([]byte{9}, 32),
					DirectPath:    proto.String("/v/t62.7118-24/photo.enc"),
				},
				Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{
					ObjectID:   proto.String(objectID),
					Mimetype:   proto.String(mime),
					FileLength: proto.Uint64(4096),
				},
			},
		},
		Ancillary: &waMediaTransport.ImageTransport_Ancillary{
			Width:  proto.Uint32(width),
			Height: proto.Uint32(height),
		},
	}
	return transport, nil
}

func waTypesJID(user string) (jid waTypes.JID) {
	jid.User = user
	jid.Server = waTypes.MessengerServer
	return jid
}

func methodsParse(id string) (int64, error) {
	return methods.ParseMessageID(id)
}

// backwardEpochEdge encrypts a valid backward epoch edge from source -> target matching
// securehistory.Device.WithEpochs so concurrency tests exercise real epoch derivation.
func backwardEpochEdge(t *testing.T, source, target securehistory.Epoch) securehistory.EpochEdge {
	t.Helper()
	fingerprint := func(rootKey []byte) string {
		fp, err := hkdf.Key(sha256.New, rootKey, nil, "meb/debug/fingerprint/MEBEpochRootKey", 18)
		if err != nil {
			t.Fatalf("derive epoch fingerprint: %v", err)
		}
		return base64.StdEncoding.EncodeToString(fp)
	}
	key, err := hkdf.Key(
		sha256.New,
		source.RootKey,
		nil,
		"epoch_data_storage_"+base64.StdEncoding.EncodeToString(source.AnonID),
		32,
	)
	if err != nil {
		t.Fatalf("derive epoch storage key: %v", err)
	}
	salt := bytes.Repeat([]byte{0x11}, 16)
	nonce := bytes.Repeat([]byte{0x22}, 12)
	subkey, err := chacha20.HChaCha20(key, salt)
	if err != nil {
		t.Fatalf("hchacha20: %v", err)
	}
	block, err := aes.NewCipher(subkey)
	if err != nil {
		t.Fatalf("aes cipher: %v", err)
	}
	aead, err := cipher.NewGCM(block)
	if err != nil {
		t.Fatalf("aes gcm: %v", err)
	}
	encoded := []byte(base64.StdEncoding.EncodeToString(target.RootKey))
	plaintext := make([]byte, 4+len(encoded))
	binary.BigEndian.PutUint32(plaintext[:4], uint32(len(encoded)))
	copy(plaintext[4:], encoded)
	sealed := aead.Seal(nil, nonce, plaintext, []byte("epoch_data_metadata"))
	ciphertext := append(append(append([]byte{}, salt...), nonce...), sealed...)

	return securehistory.EpochEdge{
		From: securehistory.EpochRef{
			ID:     source.ID,
			AnonID: base64.StdEncoding.EncodeToString(source.AnonID),
		},
		To: securehistory.EpochRef{
			ID:     target.ID,
			AnonID: base64.StdEncoding.EncodeToString(target.AnonID),
		},
		Backward:        ciphertext,
		FromFingerprint: fingerprint(source.RootKey),
		ToFingerprint:   fingerprint(target.RootKey),
	}
}

// TestBackfillArchiveAnchorsOnHostTimestamp pins the scroll-back rule for an encrypted chat after a
// restart: the id encodes no timestamp and this process has never seen it, so the page anchor is
// the time the host sends with it, and its absence is still invalid_input.
func TestBackfillArchiveAnchorsOnHostTimestamp(t *testing.T) {
	const before = "7537762911767253070"
	const sentAt = int64(1_700_000_123_456)
	var gotTS int64
	transport := &fakeHistoryTransport{
		fetchFn: func(_ context.Context, _ *securehistory.Device, _ string, _ bool, timestampMS int64, _ int) (*securehistory.MessageRange, error) {
			gotTS = timestampMS
			return &securehistory.MessageRange{}, nil
		},
	}
	m, _, _ := testMessenger(t, transport)
	m.historyDev = &securehistory.Device{ID: "device-1"}

	params := json.RawMessage(`{"remote_chat_id":"e2ee:200@msgr","before":"` + before +
		`","before_sent_at":1700000123456,"limit":10}`)
	result, werr := m.backfill(context.Background(), params)
	if werr != nil {
		t.Fatalf("backfill with before_sent_at failed: %s", werr)
	}
	if _, ok := result.(MessagePage); !ok {
		t.Fatalf("backfill result = %#v, want a MessagePage", result)
	}
	if gotTS != sentAt {
		t.Fatalf("page anchored at %d, want the host's %d", gotTS, sentAt)
	}

	gotTS = 0
	params = json.RawMessage(`{"remote_chat_id":"e2ee:200@msgr","before":"` + before + `","limit":10}`)
	if _, werr := m.backfill(context.Background(), params); werr == nil || werr.Type != "invalid_input" ||
		!strings.Contains(werr.Message, before) {
		t.Fatalf("an anchor with no time became %+v, want invalid_input naming the id", werr)
	}
	if gotTS != 0 {
		t.Fatalf("the archive was queried at %d despite the unknown anchor", gotTS)
	}
}

// TestAnchorTimePrefersTheDurableSource pins the resolution order: the id's own timestamp, then the
// index, then the host's time.
func TestAnchorTimePrefersTheDurableSource(t *testing.T) {
	m, _, _ := testMessenger(t, &fakeHistoryTransport{})
	const encoded = int64(1_700_000_000_000)
	id := archiveCursorID(encoded)
	if ts, werr := m.anchorTime(id, new(int64(5))); werr != nil || ts != encoded {
		t.Fatalf("anchorTime(%q) = %d, %v; want the id's own %d", id, ts, werr, encoded)
	}
	m.mu.Lock()
	m.rememberMessageLocked("7537762911767253070", &msgMeta{TimestampMs: 42})
	m.mu.Unlock()
	if ts, werr := m.anchorTime("7537762911767253070", new(int64(5))); werr != nil || ts != 42 {
		t.Fatalf("anchorTime of an indexed id = %d, %v; want the index's 42", ts, werr)
	}
	if ts, werr := m.anchorTime("7537762911767253071", new(int64(5))); werr != nil || ts != 5 {
		t.Fatalf("anchorTime of an unknown id = %d, %v; want the host's 5", ts, werr)
	}
}

// TestBackfillArchiveReleasesHistoryMuDuringFetch proves that historySnapshot and a second
// concurrent backfillArchive call proceed while a first FetchMessages RPC is blocked on I/O.
func TestBackfillArchiveReleasesHistoryMuDuringFetch(t *testing.T) {
	firstStarted := make(chan struct{})
	secondStarted := make(chan struct{})
	release := make(chan struct{})

	transport := &fakeHistoryTransport{
		fetchFn: func(_ context.Context, _ *securehistory.Device, threadID string, _ bool, _ int64, _ int) (*securehistory.MessageRange, error) {
			switch threadID {
			case "200":
				close(firstStarted)
				<-release
			case "201":
				close(secondStarted)
				<-release
			}
			return &securehistory.MessageRange{}, nil
		},
	}
	m, _, _ := testMessenger(t, transport)
	m.historyDev = &securehistory.Device{
		ID: "device-1",
		Epochs: map[string]securehistory.Epoch{
			"epoch-1": {ID: "epoch-1", AnonID: []byte("10"), RootKey: bytes.Repeat([]byte{2}, 32)},
		},
	}

	errCh := make(chan *WireError, 2)
	go func() {
		_, werr := m.backfillArchive(context.Background(), BackfillParams{}, waTypesJID("200"), 20)
		errCh <- werr
	}()

	select {
	case <-firstStarted:
	case <-time.After(2 * time.Second):
		t.Fatal("first FetchMessages did not start")
	}

	// historySnapshot must not block while FetchMessages is in flight.
	snapDone := make(chan *securehistory.Device, 1)
	go func() {
		snapDone <- m.historySnapshot()
	}()
	select {
	case dev := <-snapDone:
		if dev == nil || dev.ID != "device-1" {
			t.Fatalf("historySnapshot() = %+v, want device-1", dev)
		}
	case <-time.After(500 * time.Millisecond):
		close(release)
		t.Fatal("historySnapshot blocked while backfillArchive FetchMessages was in flight")
	}

	// A second backfillArchive call must also enter FetchMessages concurrently.
	go func() {
		_, werr := m.backfillArchive(context.Background(), BackfillParams{}, waTypesJID("201"), 20)
		errCh <- werr
	}()
	select {
	case <-secondStarted:
	case <-time.After(500 * time.Millisecond):
		close(release)
		t.Fatal("second backfillArchive blocked while first FetchMessages was in flight")
	}

	close(release)
	for range 2 {
		if werr := <-errCh; werr != nil {
			t.Fatalf("backfillArchive failed: %s", werr)
		}
	}
}

// TestBackfillArchiveConcurrentLatency measures wall-clock duration of two overlapping simulated
// fetches and an in-flight historySnapshot call to confirm concurrent execution.
func TestBackfillArchiveConcurrentLatency(t *testing.T) {
	const simulatedRPC = 150 * time.Millisecond
	firstInFlight := make(chan struct{})
	var once sync.Once

	transport := &fakeHistoryTransport{
		fetchFn: func(_ context.Context, _ *securehistory.Device, _ string, _ bool, _ int64, _ int) (*securehistory.MessageRange, error) {
			once.Do(func() { close(firstInFlight) })
			time.Sleep(simulatedRPC)
			return &securehistory.MessageRange{}, nil
		},
	}
	m, _, _ := testMessenger(t, transport)
	m.historyDev = &securehistory.Device{
		ID: "device-1",
		Epochs: map[string]securehistory.Epoch{
			"epoch-1": {ID: "epoch-1", AnonID: []byte("10"), RootKey: bytes.Repeat([]byte{2}, 32)},
		},
	}

	start := time.Now()
	var wg sync.WaitGroup
	wg.Add(2)
	for _, user := range []string{"200", "201"} {
		go func(u string) {
			defer wg.Done()
			if _, werr := m.backfillArchive(context.Background(), BackfillParams{}, waTypesJID(u), 20); werr != nil {
				t.Errorf("backfillArchive(%s) failed: %s", u, werr)
			}
		}(user)
	}

	<-firstInFlight
	snapStart := time.Now()
	_ = m.historySnapshot()
	snapDur := time.Since(snapStart)

	wg.Wait()
	totalDur := time.Since(start)
	t.Logf("overlapping fetches total=%v, in-flight historySnapshot=%v (simulated RPC=%v)", totalDur, snapDur, simulatedRPC)

	if snapDur >= simulatedRPC/2 {
		t.Fatalf("historySnapshot took %v while fetch was in flight (want < %v)", snapDur, simulatedRPC/2)
	}
	if totalDur >= simulatedRPC*2-30*time.Millisecond {
		t.Fatalf("two overlapping %v fetches serialized: total=%v", simulatedRPC, totalDur)
	}
}

// TestBackfillArchiveMergesConcurrentEpochs verifies that two concurrent fetches deriving
// distinct epochs merge both into m.historyDev without lost updates.
func TestBackfillArchiveMergesConcurrentEpochs(t *testing.T) {
	epoch10 := securehistory.Epoch{ID: "epoch-10", AnonID: []byte("10"), RootKey: bytes.Repeat([]byte{0x0a}, 32)}
	epoch9 := securehistory.Epoch{ID: "epoch-9", AnonID: []byte("9"), RootKey: bytes.Repeat([]byte{0x09}, 32)}
	epoch20 := securehistory.Epoch{ID: "epoch-20", AnonID: []byte("20"), RootKey: bytes.Repeat([]byte{0x14}, 32)}
	epoch19 := securehistory.Epoch{ID: "epoch-19", AnonID: []byte("19"), RootKey: bytes.Repeat([]byte{0x13}, 32)}

	edgeA := backwardEpochEdge(t, epoch10, epoch9)
	edgeB := backwardEpochEdge(t, epoch20, epoch19)

	bothStarted := make(chan struct{}, 2)
	releaseA := make(chan struct{})
	releaseB := make(chan struct{})

	transport := &fakeHistoryTransport{
		fetchFn: func(_ context.Context, _ *securehistory.Device, threadID string, _ bool, _ int64, _ int) (*securehistory.MessageRange, error) {
			bothStarted <- struct{}{}
			if threadID == "200" {
				<-releaseA
				return &securehistory.MessageRange{
					Epochs: &securehistory.EpochDerivationSet{Edges: []securehistory.EpochEdge{edgeA}},
				}, nil
			}
			<-releaseB
			return &securehistory.MessageRange{
				Epochs: &securehistory.EpochDerivationSet{Edges: []securehistory.EpochEdge{edgeB}},
			}, nil
		},
	}
	m, _, out := testMessenger(t, transport)
	m.historyDev = &securehistory.Device{
		ID: "device-1",
		Epochs: map[string]securehistory.Epoch{
			epoch10.ID: epoch10,
			epoch20.ID: epoch20,
		},
	}

	doneA := make(chan *WireError, 1)
	doneB := make(chan *WireError, 1)
	go func() {
		_, werr := m.backfillArchive(context.Background(), BackfillParams{}, waTypesJID("200"), 20)
		doneA <- werr
	}()
	go func() {
		_, werr := m.backfillArchive(context.Background(), BackfillParams{}, waTypesJID("201"), 20)
		doneB <- werr
	}()

	for range 2 {
		select {
		case <-bothStarted:
		case <-time.After(2 * time.Second):
			t.Fatal("both FetchMessages calls did not start concurrently")
		}
	}

	close(releaseA)
	if werr := <-doneA; werr != nil {
		t.Fatalf("first backfillArchive failed: %s", werr)
	}
	close(releaseB)
	if werr := <-doneB; werr != nil {
		t.Fatalf("second backfillArchive failed: %s", werr)
	}

	dev := m.historySnapshot()
	if dev == nil {
		t.Fatal("historyDev is nil")
	}
	for _, id := range []string{"epoch-10", "epoch-9", "epoch-20", "epoch-19"} {
		if _, ok := dev.Epochs[id]; !ok {
			t.Fatalf("missing epoch %q after concurrent merge; have keys=%v", id, dev.Epochs)
		}
	}
	if blobs := sessionFrames(t, out); len(blobs) != 2 {
		t.Fatalf("session_updated count = %d, want 2", len(blobs))
	}
}

// TestBackfillArchiveDoesNotOverwriteClearedOrReplacedDevice ensures a stale in-flight fetch
// cannot resurrect a cleared device (logout/account switch) or overwrite a newly enrolled device.
func TestBackfillArchiveDoesNotOverwriteClearedOrReplacedDevice(t *testing.T) {
	epoch10 := securehistory.Epoch{ID: "epoch-10", AnonID: []byte("10"), RootKey: bytes.Repeat([]byte{0x0a}, 32)}
	epoch9 := securehistory.Epoch{ID: "epoch-9", AnonID: []byte("9"), RootKey: bytes.Repeat([]byte{0x09}, 32)}
	edge := backwardEpochEdge(t, epoch10, epoch9)

	cases := []struct {
		name       string
		mutate     func(m *Messenger)
		wantDevID  string
		wantNil    bool
		wantEpoch9 bool
	}{
		{
			name: "cleared on logout",
			mutate: func(m *Messenger) {
				m.historyMu.Lock()
				m.historyDev = nil
				m.historyMu.Unlock()
			},
			wantNil: true,
		},
		{
			name: "replaced by new device",
			mutate: func(m *Messenger) {
				m.historyMu.Lock()
				m.historyDev = &securehistory.Device{
					ID: "device-2",
					Epochs: map[string]securehistory.Epoch{
						epoch10.ID: epoch10,
					},
				}
				m.historyMu.Unlock()
			},
			wantDevID:  "device-2",
			wantEpoch9: false,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			started := make(chan struct{})
			release := make(chan struct{})
			transport := &fakeHistoryTransport{
				fetchFn: func(_ context.Context, _ *securehistory.Device, _ string, _ bool, _ int64, _ int) (*securehistory.MessageRange, error) {
					close(started)
					<-release
					return &securehistory.MessageRange{
						Epochs: &securehistory.EpochDerivationSet{Edges: []securehistory.EpochEdge{edge}},
					}, nil
				},
			}
			m, _, out := testMessenger(t, transport)
			m.historyDev = &securehistory.Device{
				ID: "device-1",
				Epochs: map[string]securehistory.Epoch{
					epoch10.ID: epoch10,
				},
			}

			done := make(chan *WireError, 1)
			go func() {
				_, werr := m.backfillArchive(context.Background(), BackfillParams{}, waTypesJID("200"), 20)
				done <- werr
			}()

			<-started
			tc.mutate(m)
			close(release)

			if werr := <-done; werr != nil {
				t.Fatalf("backfillArchive failed: %s", werr)
			}

			got := m.historySnapshot()
			if tc.wantNil {
				if got != nil {
					t.Fatalf("historyDev was resurrected after clear: %+v", got)
				}
			} else {
				if got == nil || got.ID != tc.wantDevID {
					t.Fatalf("historyDev = %+v, want ID %q", got, tc.wantDevID)
				}
				if _, ok := got.Epochs[epoch9.ID]; ok != tc.wantEpoch9 {
					t.Fatalf("epoch-9 presence = %v, want %v", ok, tc.wantEpoch9)
				}
			}
			if blobs := sessionFrames(t, out); len(blobs) != 0 {
				t.Fatalf("stale fetch published %d session_updated events, want 0", len(blobs))
			}
		})
	}
}
