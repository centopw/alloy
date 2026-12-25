package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"hash/crc32"
	"image"
	"image/color"
	"image/jpeg"
	"image/png"
	"io"
	"math"
	"mime"
	"mime/multipart"
	"net/http"
	"os"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	waTypes "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
)

func makeTestPNG(t *testing.T, w, h int) []byte {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			img.SetNRGBA(x, y, color.NRGBA{R: uint8(x * 3), G: uint8(y * 5), B: 180, A: 255})
		}
	}
	var buf bytes.Buffer
	if err := png.Encode(&buf, img); err != nil {
		t.Fatalf("encode test png: %v", err)
	}
	return buf.Bytes()
}

func makeTestJPEG(t *testing.T, w, h int) []byte {
	t.Helper()
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			img.SetRGBA(x, y, color.RGBA{R: uint8(x * 2), G: uint8(y * 2), B: 120, A: 255})
		}
	}
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: 85}); err != nil {
		t.Fatalf("encode test jpeg: %v", err)
	}
	return buf.Bytes()
}

func writeTempFile(t *testing.T, dir, name string, data []byte) string {
	t.Helper()
	p := filepath.Join(dir, name)
	if err := os.WriteFile(p, data, 0o600); err != nil {
		t.Fatalf("write %s: %v", p, err)
	}
	return p
}

func newTestStickerMessenger(t *testing.T) (*Messenger, *bytes.Buffer) {
	t.Helper()
	var buf bytes.Buffer
	m := newMessenger(zerolog.Nop(), newWriter(&buf), settings{})
	m.ownID = 1001
	m.remoteUser = "1001"
	m.cli = &messagix.Client{}
	m.started = true
	return m, &buf
}

func decodeMessageEvents(t *testing.T, buf *bytes.Buffer) []RemoteMessage {
	t.Helper()
	var msgs []RemoteMessage
	for _, line := range strings.Split(strings.TrimSpace(buf.String()), "\n") {
		if line == "" {
			continue
		}
		var env struct {
			Type  string          `json:"type"`
			Event json.RawMessage `json:"event"`
		}
		if err := json.Unmarshal([]byte(line), &env); err != nil {
			t.Fatalf("decode frame %q: %v", line, err)
		}
		if env.Type != "event" {
			continue
		}
		var kind struct {
			Type    string        `json:"type"`
			Message RemoteMessage `json:"message"`
		}
		if err := json.Unmarshal(env.Event, &kind); err != nil {
			t.Fatalf("decode event %q: %v", string(env.Event), err)
		}
		if kind.Type == "message" {
			msgs = append(msgs, kind.Message)
		}
	}
	return msgs
}

// --- Plan Task 4 tests ---

func TestChooseStickerFormE2EEPrefersAnimated(t *testing.T) {
	s := &OutgoingSticker{
		CatalogueID:  new("12345"),
		AnimatedWebP: &LocalAttachment{Path: "/tmp/anim.webp"},
		File:         &LocalAttachment{Path: "/tmp/file.webp"},
		Still:        &LocalAttachment{Path: "/tmp/still.png"},
	}
	form, path := chooseStickerForm(s, true)
	if form != formE2EEAnimated || path != "/tmp/anim.webp" {
		t.Fatalf("chooseStickerForm(e2ee) = (%v, %q), want (%v, %q)", form, path, formE2EEAnimated, "/tmp/anim.webp")
	}
}

func TestChooseStickerFormE2EEFallsBackToStill(t *testing.T) {
	// File comes before still when animated_webp is absent.
	withFile := &OutgoingSticker{
		File:  &LocalAttachment{Path: "/tmp/file.webp"},
		Still: &LocalAttachment{Path: "/tmp/still.webp"},
	}
	form, path := chooseStickerForm(withFile, true)
	if form != formE2EEStatic || path != "/tmp/file.webp" {
		t.Fatalf("chooseStickerForm(e2ee, file+still) = (%v, %q), want (%v, %q)", form, path, formE2EEStatic, "/tmp/file.webp")
	}

	// Still is used when both animated_webp and file are absent.
	stillOnly := &OutgoingSticker{
		CatalogueID: new("999"),
		Still:       &LocalAttachment{Path: "/tmp/still.webp"},
	}
	form, path = chooseStickerForm(stillOnly, true)
	if form != formE2EEStatic || path != "/tmp/still.webp" {
		t.Fatalf("chooseStickerForm(e2ee, still only) = (%v, %q), want (%v, %q)", form, path, formE2EEStatic, "/tmp/still.webp")
	}
}

func TestChooseStickerFormPlainUsesCatalogue(t *testing.T) {
	s := &OutgoingSticker{
		CatalogueID:  new("369239263222822"),
		AnimatedWebP: &LocalAttachment{Path: "/tmp/anim.webp"},
		Still:        &LocalAttachment{Path: "/tmp/still.png"},
		File:         &LocalAttachment{Path: "/tmp/file.webp"},
	}
	form, id := chooseStickerForm(s, false)
	if form != formCatalogue || id != "369239263222822" {
		t.Fatalf("chooseStickerForm(plain, catalogue) = (%v, %q), want (%v, %q)", form, id, formCatalogue, "369239263222822")
	}
}

func TestChooseStickerFormPlainFallsBackToPhoto(t *testing.T) {
	// Still takes precedence over file on plain chats.
	both := &OutgoingSticker{
		Still: &LocalAttachment{Path: "/tmp/still.png"},
		File:  &LocalAttachment{Path: "/tmp/file.webp"},
	}
	form, path := chooseStickerForm(both, false)
	if form != formPhoto || path != "/tmp/still.png" {
		t.Fatalf("chooseStickerForm(plain, still+file) = (%v, %q), want (%v, %q)", form, path, formPhoto, "/tmp/still.png")
	}

	// File is used when still is absent.
	fileOnly := &OutgoingSticker{
		File: &LocalAttachment{Path: "/tmp/file.webp"},
	}
	form, path = chooseStickerForm(fileOnly, false)
	if form != formPhoto || path != "/tmp/file.webp" {
		t.Fatalf("chooseStickerForm(plain, file only) = (%v, %q), want (%v, %q)", form, path, formPhoto, "/tmp/file.webp")
	}
}

func TestPlainCatalogueTaskHasStickerSendType(t *testing.T) {
	m, _ := newTestStickerMessenger(t)
	m.threads[777] = &threadInfo{Key: 777, Type: table.ONE_TO_ONE, Name: "Demo Friend"}

	var captured *socket.SendMessageTask
	m.waitCanSend = func(context.Context, time.Duration) error { return nil }
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		if len(tasks) != 1 {
			t.Fatalf("expected 1 task, got %d", len(tasks))
		}
		task, ok := tasks[0].(*socket.SendMessageTask)
		if !ok {
			t.Fatalf("expected *socket.SendMessageTask, got %T", tasks[0])
		}
		captured = task
		otid := strconv.FormatInt(task.Otid, 10)
		return &table.LSTable{
			LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
				{OfflineThreadingId: otid, MessageId: "mid.$catalogue1"},
			},
		}, nil
	}

	params, _ := json.Marshal(SendParams{
		Message: OutgoingMessage{
			TxnID:        "txn-cat-1",
			RemoteChatID: "777",
			Sticker: &OutgoingSticker{
				CatalogueID: new("369239263222822"),
			},
		},
	})
	res, werr := m.sendMessage(context.Background(), params)
	if werr != nil {
		t.Fatalf("sendMessage failed: %v", werr)
	}
	ack, ok := res.(SendAck)
	if !ok || ack.TxnID != "txn-cat-1" || ack.RemoteMsgID != "mid.$catalogue1" {
		t.Fatalf("unexpected ack: %#v", res)
	}
	if captured == nil {
		t.Fatal("expected SendMessageTask to be executed")
	}
	if captured.SendType != table.STICKER {
		t.Fatalf("SendType = %v, want table.STICKER (%v)", captured.SendType, table.STICKER)
	}
	if captured.StickerId != 369239263222822 {
		t.Fatalf("StickerId = %d, want 369239263222822", captured.StickerId)
	}
	if captured.ThreadId != 777 {
		t.Fatalf("ThreadId = %d, want 777", captured.ThreadId)
	}
}

func TestCatalogueStickerIDReachesMediaRef(t *testing.T) {
	m, _ := newTestStickerMessenger(t)
	m.threads[100] = &threadInfo{Key: 100, Type: table.ONE_TO_ONE, Name: "Demo Friend"}

	tbl := &table.LSTable{
		LSInsertStickerAttachment: []*table.LSInsertStickerAttachment{
			{
				MessageId:           "mid.$with-att",
				PlayableUrl:         "https://scontent.xx.fbcdn.net/v/sticker.webp",
				PlayableUrlMimeType: "image/png",
				PreviewWidth:        240,
				PreviewHeight:       240,
			},
		},
		LSInsertMessage: []*table.LSInsertMessage{
			{
				ThreadKey:   100,
				MessageId:   "mid.$with-att",
				SenderId:    200,
				TimestampMs: 1700000001000,
				StickerId:   42,
			},
			{
				// Ref-less case: no attachment row, only StickerId on the message row.
				ThreadKey:   100,
				MessageId:   "mid.$ref-less",
				SenderId:    200,
				TimestampMs: 1700000002000,
				StickerId:   99,
			},
		},
	}

	refs := attachmentsByMessage(tbl)

	msg1, _ := m.messageFromRowLocked(tbl.LSInsertMessage[0], refs)
	if msg1.Kind != "sticker" {
		t.Fatalf("with-att Kind = %q, want sticker", msg1.Kind)
	}
	if msg1.Media == nil || msg1.Media.CatalogueStickerID == nil || *msg1.Media.CatalogueStickerID != "42" {
		t.Fatalf("with-att Media = %+v, want CatalogueStickerID == \"42\"", msg1.Media)
	}
	if msg1.Media.RemoteRef != "https://scontent.xx.fbcdn.net/v/sticker.webp" {
		t.Fatalf("with-att RemoteRef = %q, want sticker URL", msg1.Media.RemoteRef)
	}
	if msg1.Media.Mime != "image/webp" {
		t.Fatalf("with-att Mime = %q, want image/webp", msg1.Media.Mime)
	}

	msg2, _ := m.messageFromRowLocked(tbl.LSInsertMessage[1], refs)
	if msg2.Kind != "sticker" {
		t.Fatalf("ref-less Kind = %q, want sticker", msg2.Kind)
	}
	if msg2.Media == nil || msg2.Media.CatalogueStickerID == nil || *msg2.Media.CatalogueStickerID != "99" {
		t.Fatalf("ref-less Media = %+v, want CatalogueStickerID == \"99\"", msg2.Media)
	}
	if msg2.Media.RemoteRef != "" {
		t.Fatalf("ref-less RemoteRef = %q, want empty", msg2.Media.RemoteRef)
	}
}

func TestPlainChatsAreFlaggedStickersAsPhotos(t *testing.T) {
	m, _ := newTestStickerMessenger(t)
	plainDirect := &threadInfo{Key: 101, Type: table.ONE_TO_ONE, Name: "Plain Friend"}
	plainGroup := &threadInfo{Key: 102, Type: table.GROUP_THREAD, Name: "Plain Group"}
	e2eeDirect := &threadInfo{
		Key:  201,
		JID:  waTypes.JID{User: "201", Server: waTypes.MessengerServer},
		Type: table.ENCRYPTED_OVER_WA_ONE_TO_ONE,
		Name: "Encrypted Friend",
	}
	e2eeGroup := &threadInfo{
		Key:  202,
		JID:  waTypes.JID{User: "202", Server: waTypes.GroupServer},
		Type: table.ENCRYPTED_OVER_WA_GROUP,
		Name: "Encrypted Group",
	}

	if chat := m.chatForThreadLocked(plainDirect); !chat.StickersAsPhotos {
		t.Fatalf("plain direct chat %q StickersAsPhotos = false, want true", chat.RemoteChatID)
	}
	if chat := m.chatForThreadLocked(plainGroup); !chat.StickersAsPhotos {
		t.Fatalf("plain group chat %q StickersAsPhotos = false, want true", chat.RemoteChatID)
	}
	if chat := m.chatForThreadLocked(e2eeDirect); chat.StickersAsPhotos {
		t.Fatalf("e2ee direct chat %q StickersAsPhotos = true, want false", chat.RemoteChatID)
	}
	if chat := m.chatForThreadLocked(e2eeGroup); chat.StickersAsPhotos {
		t.Fatalf("e2ee group chat %q StickersAsPhotos = true, want false", chat.RemoteChatID)
	}

	// Verify wire JSON uses omitempty when false and emits true when plain.
	plainJSON, _ := json.Marshal(m.chatForThreadLocked(plainDirect))
	if !strings.Contains(string(plainJSON), `"stickers_as_photos":true`) {
		t.Fatalf("plain chat JSON missing stickers_as_photos:true: %s", plainJSON)
	}
	e2eeJSON, _ := json.Marshal(m.chatForThreadLocked(e2eeDirect))
	if strings.Contains(string(e2eeJSON), "stickers_as_photos") {
		t.Fatalf("e2ee chat JSON should omit stickers_as_photos: %s", e2eeJSON)
	}
}

// --- Real-world tests (AGENTS.md item 9) ---

func TestStickerSendDropsDuringUploadLeavesNoTxn(t *testing.T) {
	restore := uploadBackoff
	uploadBackoff = func(int) time.Duration { return time.Millisecond }
	t.Cleanup(func() { uploadBackoff = restore })

	dir := t.TempDir()
	pngPath := writeTempFile(t, dir, "still.png", makeTestPNG(t, 64, 64))
	webpPath := writeTempFile(t, dir, "anim.webp", makeTestVP8XWebP(128, 128, true))

	// Plain photo upload drops mid-transfer over the real uploadAttachment HTTP path.
	mPlain := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		conn, _, err := w.(http.Hijacker).Hijack()
		if err == nil {
			_ = conn.Close()
		}
	})
	mPlain.threads[501] = &threadInfo{Key: 501, Type: table.ONE_TO_ONE, Name: "Plain"}
	_, werr := mPlain.sendSticker(context.Background(), mPlain.cli, OutgoingMessage{
		TxnID:        "txn-drop-plain-upload",
		RemoteChatID: "501",
		Sticker:      &OutgoingSticker{Still: &LocalAttachment{Path: pngPath}},
	}, 501, waTypes.EmptyJID, false)
	if werr == nil || werr.Type != "network" {
		t.Fatalf("plain upload drop = %+v, want network WireError", werr)
	}
	if len(mPlain.txns) != 0 {
		t.Fatalf("plain upload drop left stale txns: %+v", mPlain.txns)
	}

	// E2EE upload drops mid-transfer.
	mE2EE, _ := newTestStickerMessenger(t)
	jid := waTypes.JID{User: "502", Server: waTypes.MessengerServer}
	mE2EE.uploadE2EE = func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
		return whatsmeow.UploadResponse{}, io.ErrUnexpectedEOF
	}
	mE2EE.sendE2EEApp = func(context.Context, waTypes.JID, *waConsumerApplication.ConsumerApplication, *waMsgApplication.MessageApplication_Metadata, whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error) {
		t.Fatal("SendFBMessage must not run after upload failure")
		return whatsmeow.SendResponse{}, nil
	}
	_, werr = mE2EE.sendSticker(context.Background(), mE2EE.cli, OutgoingMessage{
		TxnID:        "txn-drop-e2ee-upload",
		RemoteChatID: "e2ee:" + jid.String(),
		Sticker:      &OutgoingSticker{AnimatedWebP: &LocalAttachment{Path: webpPath}},
	}, 0, jid, true)
	if werr == nil || werr.Type != "network" {
		t.Fatalf("e2ee upload drop = %+v, want network WireError", werr)
	}
	if len(mE2EE.txns) != 0 {
		t.Fatalf("e2ee upload drop left stale txns: %+v", mE2EE.txns)
	}
}

func TestStickerSendDropsDuringSendLeavesNoTxn(t *testing.T) {
	dir := t.TempDir()
	webpPath := writeTempFile(t, dir, "static.webp", makeTestVP8LWebP(128, 128))

	// 1. Plain catalogue send: ExecuteTasks drops.
	mPlain, _ := newTestStickerMessenger(t)
	mPlain.threads[601] = &threadInfo{Key: 601, Type: table.ONE_TO_ONE, Name: "Plain"}
	mPlain.waitCanSend = func(context.Context, time.Duration) error { return nil }
	mPlain.executeTasks = func(context.Context, ...socket.Task) (*table.LSTable, error) {
		return nil, dgw.ErrSocketNotOpen
	}
	_, werr := mPlain.sendSticker(context.Background(), mPlain.cli, OutgoingMessage{
		TxnID:        "txn-drop-plain-send",
		RemoteChatID: "601",
		Sticker:      &OutgoingSticker{CatalogueID: new("42")},
	}, 601, waTypes.EmptyJID, false)
	if werr == nil || werr.Type != "network" {
		t.Fatalf("plain send drop = %+v, want network WireError", werr)
	}
	if len(mPlain.txns) != 0 {
		t.Fatalf("plain send drop left stale txns: %+v", mPlain.txns)
	}

	// 2. Plain catalogue send: WaitUntilCanSendMessages cancelled.
	cancelCtx, cancel := context.WithCancel(context.Background())
	cancel()
	mPlain.waitCanSend = func(ctx context.Context, _ time.Duration) error { return ctx.Err() }
	_, werr = mPlain.sendSticker(cancelCtx, mPlain.cli, OutgoingMessage{
		TxnID:        "txn-drop-plain-cancel",
		RemoteChatID: "601",
		Sticker:      &OutgoingSticker{CatalogueID: new("42")},
	}, 601, waTypes.EmptyJID, false)
	if werr == nil {
		t.Fatal("expected WireError on cancelled context")
	}
	if len(mPlain.txns) != 0 {
		t.Fatalf("cancelled wait left stale txns: %+v", mPlain.txns)
	}

	// 3. Plain catalogue send: server rejects optimistic message.
	mPlain.waitCanSend = func(context.Context, time.Duration) error { return nil }
	mPlain.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		otid := strconv.FormatInt(tasks[0].(*socket.SendMessageTask).Otid, 10)
		return &table.LSTable{
			LSMarkOptimisticMessageFailed: []*table.LSMarkOptimisticMessageFailed{
				{OTID: otid, Message: "rejected"},
			},
		}, nil
	}
	_, werr = mPlain.sendSticker(context.Background(), mPlain.cli, OutgoingMessage{
		TxnID:        "txn-reject-plain",
		RemoteChatID: "601",
		Sticker:      &OutgoingSticker{CatalogueID: new("42")},
	}, 601, waTypes.EmptyJID, false)
	if werr == nil || werr.Type != "protocol" {
		t.Fatalf("plain reject = %+v, want protocol WireError", werr)
	}
	if len(mPlain.txns) != 0 {
		t.Fatalf("rejected send left stale txns: %+v", mPlain.txns)
	}

	// 4. E2EE sticker send: SendFBMessage drops after upload succeeds.
	mE2EE, _ := newTestStickerMessenger(t)
	jid := waTypes.JID{User: "602", Server: waTypes.MessengerServer}
	mE2EE.uploadE2EE = func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
		return whatsmeow.UploadResponse{
			DirectPath:    "/mms/image/demo",
			MediaKey:      []byte{1, 2, 3, 4},
			FileSHA256:    []byte{5, 6, 7, 8},
			FileEncSHA256: []byte{9, 10, 11, 12},
			FileLength:    20,
			ObjectID:      "obj-1",
		}, nil
	}
	mE2EE.sendE2EEApp = func(context.Context, waTypes.JID, *waConsumerApplication.ConsumerApplication, *waMsgApplication.MessageApplication_Metadata, whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error) {
		return whatsmeow.SendResponse{}, errors.New("connection closed")
	}
	_, werr = mE2EE.sendSticker(context.Background(), mE2EE.cli, OutgoingMessage{
		TxnID:        "txn-drop-e2ee-send",
		RemoteChatID: "e2ee:" + jid.String(),
		Sticker:      &OutgoingSticker{File: &LocalAttachment{Path: webpPath}},
	}, 0, jid, true)
	if werr == nil {
		t.Fatal("expected WireError on E2EE send drop")
	}
	if len(mE2EE.txns) != 0 {
		t.Fatalf("e2ee send drop left stale txns: %+v", mE2EE.txns)
	}
}

func TestStickerEchoEarlyAndDuplicatePlain(t *testing.T) {
	m, out := newTestStickerMessenger(t)
	m.threads[701] = &threadInfo{Key: 701, Type: table.ONE_TO_ONE, Name: "Plain"}
	m.waitCanSend = func(context.Context, time.Duration) error { return nil }

	var capturedOtid string
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		task := tasks[0].(*socket.SendMessageTask)
		capturedOtid = strconv.FormatInt(task.Otid, 10)
		// Deliver the echo TWICE BEFORE ExecuteTasks returns.
		echoTable := &table.LSTable{
			LSInsertStickerAttachment: []*table.LSInsertStickerAttachment{
				{MessageId: "mid.$early-plain", PlayableUrl: "https://scontent.xx.fbcdn.net/s.webp"},
			},
			LSInsertMessage: []*table.LSInsertMessage{
				{
					ThreadKey:          701,
					MessageId:          "mid.$early-plain",
					OfflineThreadingId: capturedOtid,
					SenderId:           m.ownID,
					TimestampMs:        1700000010000,
					StickerId:          777,
				},
			},
		}
		m.applyTable(context.Background(), echoTable)
		m.applyTable(context.Background(), echoTable)
		return &table.LSTable{
			LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
				{OfflineThreadingId: capturedOtid, MessageId: "mid.$early-plain"},
			},
		}, nil
	}

	res, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
		TxnID:        "txn-early-plain",
		RemoteChatID: "701",
		Sticker:      &OutgoingSticker{CatalogueID: new("777")},
	}, 701, waTypes.EmptyJID, false)
	if werr != nil {
		t.Fatalf("sendSticker failed: %v", werr)
	}
	ack := res.(SendAck)
	if ack.TxnID != "txn-early-plain" || ack.RemoteMsgID != "mid.$early-plain" {
		t.Fatalf("unexpected ack: %+v", ack)
	}

	// A third echo arriving after send returns must also be deduplicated.
	m.applyTable(context.Background(), &table.LSTable{
		LSInsertMessage: []*table.LSInsertMessage{
			{
				ThreadKey:          701,
				MessageId:          "mid.$early-plain",
				OfflineThreadingId: capturedOtid,
				SenderId:           m.ownID,
				TimestampMs:        1700000010000,
				StickerId:          777,
			},
		},
	})

	msgs := decodeMessageEvents(t, out)
	if len(msgs) != 1 {
		t.Fatalf("got %d message events (%+v), want exactly 1", len(msgs), msgs)
	}
	if msgs[0].TxnID == nil || *msgs[0].TxnID != "txn-early-plain" {
		t.Fatalf("echo TxnID = %v, want txn-early-plain", msgs[0].TxnID)
	}
	if msgs[0].Kind != "sticker" || msgs[0].Media == nil || msgs[0].Media.CatalogueStickerID == nil || *msgs[0].Media.CatalogueStickerID != "777" {
		t.Fatalf("echo message = %+v, want sticker with catalogue id 777", msgs[0])
	}
}

func TestStickerEchoEarlyAndDuplicateE2EE(t *testing.T) {
	dir := t.TempDir()
	webpPath := writeTempFile(t, dir, "sticker.webp", makeTestVP8LWebP(256, 256))

	m, out := newTestStickerMessenger(t)
	jid := waTypes.JID{User: "801", Server: waTypes.MessengerServer}
	m.e2eeThreads["e2ee:"+jid.String()] = &threadInfo{
		Key:  801,
		JID:  jid,
		Type: table.ENCRYPTED_OVER_WA_ONE_TO_ONE,
		Name: "Encrypted Friend",
	}

	m.uploadE2EE = func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
		return whatsmeow.UploadResponse{
			DirectPath:    "/mms/image/early",
			MediaKey:      []byte{1, 2, 3, 4},
			FileSHA256:    []byte{5, 6, 7, 8},
			FileEncSHA256: []byte{9, 10, 11, 12},
			FileLength:    20,
			ObjectID:      "obj-early",
		}, nil
	}

	var sentEvent *events.FBMessage
	var mu sync.Mutex
	m.sendE2EEApp = func(_ context.Context, target waTypes.JID, app *waConsumerApplication.ConsumerApplication, _ *waMsgApplication.MessageApplication_Metadata, extra whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error) {
		evt := &events.FBMessage{
			Info: waTypes.MessageInfo{
				MessageSource: waTypes.MessageSource{
					Chat:     target,
					Sender:   waTypes.JID{User: "1001", Server: waTypes.MessengerServer},
					IsFromMe: true,
				},
				ID:        extra.ID,
				Timestamp: time.UnixMilli(1700000020000),
			},
			Message: app,
		}
		mu.Lock()
		sentEvent = evt
		mu.Unlock()
		// Echo arrives TWICE before SendFBMessage returns.
		m.handleFBMessage(context.Background(), evt)
		m.handleFBMessage(context.Background(), evt)
		return whatsmeow.SendResponse{Timestamp: time.UnixMilli(1700000020000)}, nil
	}

	res, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
		TxnID:        "txn-early-e2ee",
		RemoteChatID: "e2ee:" + jid.String(),
		Sticker:      &OutgoingSticker{File: &LocalAttachment{Path: webpPath}},
	}, 0, jid, true)
	if werr != nil {
		t.Fatalf("sendSticker e2ee failed: %v", werr)
	}
	ack := res.(SendAck)
	if ack.TxnID != "txn-early-e2ee" || ack.RemoteMsgID == "" {
		t.Fatalf("unexpected ack: %+v", ack)
	}

	// Echo arriving a third time after ack is also ignored.
	m.handleFBMessage(context.Background(), sentEvent)

	msgs := decodeMessageEvents(t, out)
	if len(msgs) != 1 {
		t.Fatalf("got %d message events (%+v), want exactly 1", len(msgs), msgs)
	}
	if msgs[0].TxnID == nil || *msgs[0].TxnID != "txn-early-e2ee" {
		t.Fatalf("echo TxnID = %v, want txn-early-e2ee", msgs[0].TxnID)
	}
	if msgs[0].Kind != "sticker" {
		t.Fatalf("echo Kind = %q, want sticker", msgs[0].Kind)
	}
}

func TestStickerEchoAfterAckDuplicateE2EE(t *testing.T) {
	dir := t.TempDir()
	webpPath := writeTempFile(t, dir, "sticker.webp", makeTestVP8LWebP(256, 256))

	m, out := newTestStickerMessenger(t)
	jid := waTypes.JID{User: "802", Server: waTypes.MessengerServer}
	m.e2eeThreads["e2ee:"+jid.String()] = &threadInfo{
		Key:  802,
		JID:  jid,
		Type: table.ENCRYPTED_OVER_WA_ONE_TO_ONE,
		Name: "Encrypted Friend",
	}
	m.uploadE2EE = func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
		return whatsmeow.UploadResponse{
			DirectPath:    "/mms/image/after",
			MediaKey:      []byte{1, 2, 3, 4},
			FileSHA256:    []byte{5, 6, 7, 8},
			FileEncSHA256: []byte{9, 10, 11, 12},
			FileLength:    20,
			ObjectID:      "obj-after",
		}, nil
	}
	var builtApp *waConsumerApplication.ConsumerApplication
	var sentID string
	m.sendE2EEApp = func(_ context.Context, _ waTypes.JID, app *waConsumerApplication.ConsumerApplication, _ *waMsgApplication.MessageApplication_Metadata, extra whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error) {
		builtApp = app
		sentID = extra.ID
		return whatsmeow.SendResponse{Timestamp: time.UnixMilli(1700000030000)}, nil
	}

	_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
		TxnID:        "txn-after-e2ee",
		RemoteChatID: "e2ee:" + jid.String(),
		Sticker:      &OutgoingSticker{File: &LocalAttachment{Path: webpPath}},
	}, 0, jid, true)
	if werr != nil {
		t.Fatalf("sendSticker e2ee failed: %v", werr)
	}

	evt := &events.FBMessage{
		Info: waTypes.MessageInfo{
			MessageSource: waTypes.MessageSource{
				Chat:     jid,
				Sender:   waTypes.JID{User: "1001", Server: waTypes.MessengerServer},
				IsFromMe: true,
			},
			ID:        sentID,
			Timestamp: time.UnixMilli(1700000030000),
		},
		Message: builtApp,
	}
	m.handleFBMessage(context.Background(), evt)
	m.handleFBMessage(context.Background(), evt)

	msgs := decodeMessageEvents(t, out)
	if len(msgs) != 1 {
		t.Fatalf("got %d message events (%+v), want exactly 1", len(msgs), msgs)
	}
	if msgs[0].TxnID == nil || *msgs[0].TxnID != "txn-after-e2ee" {
		t.Fatalf("echo TxnID = %v, want txn-after-e2ee", msgs[0].TxnID)
	}
}

func TestBadStickerFilesReturnInvalidInput(t *testing.T) {
	dir := t.TempDir()
	validWebP := makeTestVP8XWebP(256, 256, true)
	validPNG := makeTestPNG(t, 64, 64)
	validJPEG := makeTestJPEG(t, 64, 64)

	// VP8X header with no image data chunks following it.
	var vp8xOnly bytes.Buffer
	vp8xOnly.WriteString("RIFF")
	var vp8xRiffLen [4]byte
	binary.LittleEndian.PutUint32(vp8xRiffLen[:], 4+8+10)
	vp8xOnly.Write(vp8xRiffLen[:])
	vp8xOnly.WriteString("WEBP")
	vp8xOnly.WriteString("VP8X")
	var vp8xChunkLen [4]byte
	binary.LittleEndian.PutUint32(vp8xChunkLen[:], 10)
	vp8xOnly.Write(vp8xChunkLen[:])
	vp8xOnly.Write([]byte{0x10, 0, 0, 0, 0xff, 0, 0, 0xff, 0, 0})

	cases := []struct {
		name string
		path string
	}{
		{"missing", filepath.Join(dir, "does-not-exist.webp")},
		{"zero_bytes", writeTempFile(t, dir, "empty.webp", nil)},
		{"truncated_webp_header", writeTempFile(t, dir, "trunc-hdr.webp", []byte("RIFF\x04\x00\x00\x00WEBP"))},
		{"truncated_webp_body", writeTempFile(t, dir, "trunc-body.webp", validWebP[:len(validWebP)-6])},
		{"header_only_vp8x", writeTempFile(t, dir, "vp8x-only.webp", vp8xOnly.Bytes())},
		{"truncated_png", writeTempFile(t, dir, "trunc.png", validPNG[:len(validPNG)/2])},
		{"truncated_jpeg", writeTempFile(t, dir, "trunc.jpg", validJPEG[:len(validJPEG)/2])},
		{"pdf_named_webp", writeTempFile(t, dir, "document.webp", []byte("%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n"))},
		{"directory", dir},
	}

	jid := waTypes.JID{User: "900", Server: waTypes.MessengerServer}

	for _, tc := range cases {
		for _, isE2EE := range []bool{false, true} {
			label := tc.name + "/plain"
			if isE2EE {
				label = tc.name + "/e2ee"
			}
			t.Run(label, func(t *testing.T) {
				m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
					t.Fatal("upload HTTP endpoint must not be hit for a bad sticker file")
				})
				m.threads[900] = &threadInfo{Key: 900, Type: table.ONE_TO_ONE, Name: "Plain"}
				m.uploadE2EE = func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
					t.Fatal("uploadE2EE must not run for a bad sticker file")
					return whatsmeow.UploadResponse{}, nil
				}
				fakeMime := "image/webp"
				att := &LocalAttachment{Path: tc.path, Mime: &fakeMime}
				var sticker *OutgoingSticker
				chatID := "900"
				if isE2EE {
					chatID = "e2ee:" + jid.String()
					sticker = &OutgoingSticker{File: att}
				} else {
					sticker = &OutgoingSticker{Still: att}
				}
				_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
					TxnID:        "txn-bad-" + label,
					RemoteChatID: chatID,
					Sticker:      sticker,
				}, 900, jid, isE2EE)
				if werr == nil {
					t.Fatalf("%s: expected errInvalidInput, got nil", label)
				}
				if werr.Type != "invalid_input" || strings.TrimSpace(werr.Message) == "" {
					t.Fatalf("%s: got %+v, want invalid_input with a clear message", label, werr)
				}
				if len(m.txns) != 0 {
					t.Fatalf("%s: left stale txns: %+v", label, m.txns)
				}
			})
		}
	}
}

func TestEmptyOutgoingStickerReturnsInvalidInput(t *testing.T) {
	m, _ := newTestStickerMessenger(t)
	m.threads[901] = &threadInfo{Key: 901, Type: table.ONE_TO_ONE, Name: "Plain"}
	jid := waTypes.JID{User: "901", Server: waTypes.MessengerServer}

	empties := []*OutgoingSticker{
		{},
		{CatalogueID: new("   "), File: &LocalAttachment{Path: ""}, Still: &LocalAttachment{Path: "  "}, AnimatedWebP: &LocalAttachment{Path: ""}},
	}
	for i, s := range empties {
		for _, isE2EE := range []bool{false, true} {
			chatID := "901"
			if isE2EE {
				chatID = "e2ee:" + jid.String()
			}
			_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
				TxnID:        "txn-empty",
				RemoteChatID: chatID,
				Sticker:      s,
			}, 901, jid, isE2EE)
			if werr == nil || werr.Type != "invalid_input" {
				t.Fatalf("case %d (e2ee=%v): got %+v, want invalid_input", i, isE2EE, werr)
			}
		}
	}
}

func TestMaxInt64CatalogueStickerID(t *testing.T) {
	maxStr := strconv.FormatInt(math.MaxInt64, 10) // "9223372036854775807"

	// 1. Inbound: LSInsertMessage with math.MaxInt64 converts exactly to MediaRef.CatalogueStickerID.
	m, _ := newTestStickerMessenger(t)
	m.threads[902] = &threadInfo{Key: 902, Type: table.ONE_TO_ONE, Name: "Plain"}
	tbl := &table.LSTable{
		LSInsertMessage: []*table.LSInsertMessage{
			{
				ThreadKey:   902,
				MessageId:   "mid.$max-int64",
				SenderId:    200,
				TimestampMs: 1700000040000,
				StickerId:   math.MaxInt64,
			},
		},
	}
	msg, _ := m.messageFromRowLocked(tbl.LSInsertMessage[0], attachmentsByMessage(tbl))
	if msg.Media == nil || msg.Media.CatalogueStickerID == nil || *msg.Media.CatalogueStickerID != maxStr {
		t.Fatalf("inbound max int64 CatalogueStickerID = %+v, want %q", msg.Media, maxStr)
	}

	// 2. Outbound: CatalogueID == math.MaxInt64 converts exactly into SendMessageTask.StickerId.
	var capturedID int64
	m.waitCanSend = func(context.Context, time.Duration) error { return nil }
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		task := tasks[0].(*socket.SendMessageTask)
		capturedID = task.StickerId
		otid := strconv.FormatInt(task.Otid, 10)
		return &table.LSTable{
			LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
				{OfflineThreadingId: otid, MessageId: "mid.$max-out"},
			},
		}, nil
	}
	_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
		TxnID:        "txn-max-int64",
		RemoteChatID: "902",
		Sticker:      &OutgoingSticker{CatalogueID: &maxStr},
	}, 902, waTypes.EmptyJID, false)
	if werr != nil {
		t.Fatalf("outbound max int64 failed: %v", werr)
	}
	if capturedID != math.MaxInt64 {
		t.Fatalf("outbound StickerId = %d, want %d", capturedID, int64(math.MaxInt64))
	}

	// 3. Overflow / zero / negative / non-numeric catalogue ids are rejected.
	for _, bad := range []string{"9223372036854775808", "0", "-1", "not-an-id"} {
		badCopy := bad
		_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
			TxnID:        "txn-bad-cat",
			RemoteChatID: "902",
			Sticker:      &OutgoingSticker{CatalogueID: &badCopy},
		}, 902, waTypes.EmptyJID, false)
		if werr == nil || werr.Type != "invalid_input" {
			t.Fatalf("catalogue id %q: got %+v, want invalid_input", bad, werr)
		}
	}
}

func TestMalformedChatIDRejected(t *testing.T) {
	m, _ := newTestStickerMessenger(t)
	badIDs := []string{"e2ee:", "e2ee:   ", "e2ee:@msgr", "e2ee:12345", "", "not-a-number"}
	for _, id := range badIDs {
		params, _ := json.Marshal(SendParams{
			Message: OutgoingMessage{
				TxnID:        "txn-bad-chat",
				RemoteChatID: id,
				Sticker:      &OutgoingSticker{CatalogueID: new("42")},
			},
		})
		_, werr := m.sendMessage(context.Background(), params)
		if werr == nil || werr.Type != "invalid_input" {
			t.Fatalf("chat id %q: got %+v, want invalid_input", id, werr)
		}
	}
}

func TestE2EEStickerDimensionsFallback(t *testing.T) {
	dir := t.TempDir()
	animPath := writeTempFile(t, dir, "anim.webp", makeTestVP8XWebP(512, 256, true))
	vp8lPath := writeTempFile(t, dir, "vp8l.webp", makeTestVP8LWebP(180, 120))
	vp8Path := writeTempFile(t, dir, "vp8.webp", makeTestVP8WebP(320, 240))
	pngPath := writeTempFile(t, dir, "pic.png", makeTestPNG(t, 144, 96))

	jid := waTypes.JID{User: "905", Server: waTypes.MessengerServer}

	cases := []struct {
		name         string
		sticker      *OutgoingSticker
		wantW, wantH uint32
		wantAnim     bool
		wantMime     string
	}{
		{
			name:     "animated_webp_missing_dims",
			sticker:  &OutgoingSticker{AnimatedWebP: &LocalAttachment{Path: animPath}},
			wantW:    512,
			wantH:    256,
			wantAnim: true,
			wantMime: "image/webp",
		},
		{
			name:     "static_vp8l_zero_dims",
			sticker:  &OutgoingSticker{File: &LocalAttachment{Path: vp8lPath}, Width: new(uint32(0)), Height: new(uint32(0))},
			wantW:    180,
			wantH:    120,
			wantAnim: false,
			wantMime: "image/webp",
		},
		{
			name:     "static_vp8_partial_dim_override",
			sticker:  &OutgoingSticker{File: &LocalAttachment{Path: vp8Path}, Width: new(uint32(400)), Height: nil},
			wantW:    400,
			wantH:    240,
			wantAnim: false,
			wantMime: "image/webp",
		},
		{
			name:     "still_png_missing_dims_and_wrong_mime",
			sticker:  &OutgoingSticker{Still: &LocalAttachment{Path: pngPath, Mime: new("image/webp")}},
			wantW:    144,
			wantH:    96,
			wantAnim: false,
			wantMime: "image/png",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			m, _ := newTestStickerMessenger(t)
			var uploadedType whatsmeow.MediaType
			m.uploadE2EE = func(_ context.Context, _ io.Reader, mediaType whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
				uploadedType = mediaType
				return whatsmeow.UploadResponse{
					DirectPath:    "/mms/image/dim",
					MediaKey:      []byte{1, 2, 3, 4},
					FileSHA256:    []byte{5, 6, 7, 8},
					FileEncSHA256: []byte{9, 10, 11, 12},
					FileLength:    42,
					ObjectID:      "obj-dim",
				}, nil
			}
			var gotApp *waConsumerApplication.ConsumerApplication
			m.sendE2EEApp = func(_ context.Context, _ waTypes.JID, app *waConsumerApplication.ConsumerApplication, _ *waMsgApplication.MessageApplication_Metadata, _ whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error) {
				gotApp = app
				return whatsmeow.SendResponse{Timestamp: time.UnixMilli(1700000050000)}, nil
			}

			_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
				TxnID:        "txn-dim-" + tc.name,
				RemoteChatID: "e2ee:" + jid.String(),
				Sticker:      tc.sticker,
			}, 0, jid, true)
			if werr != nil {
				t.Fatalf("sendSticker failed: %v", werr)
			}
			if uploadedType != whatsmeow.MediaImage {
				t.Fatalf("uploaded MediaType = %q, want %q", uploadedType, whatsmeow.MediaImage)
			}
			sm := gotApp.GetPayload().GetContent().GetStickerMessage()
			if sm == nil {
				t.Fatalf("expected ConsumerApplication_StickerMessage, got %+v", gotApp)
			}
			decoded, err := sm.Decode()
			if err != nil {
				t.Fatalf("decode StickerTransport: %v", err)
			}
			if decoded.GetAncillary().GetWidth() != tc.wantW || decoded.GetAncillary().GetHeight() != tc.wantH {
				t.Fatalf("dims = (%d, %d), want (%d, %d)",
					decoded.GetAncillary().GetWidth(), decoded.GetAncillary().GetHeight(), tc.wantW, tc.wantH)
			}
			if decoded.GetIntegral().GetIsAnimated() != tc.wantAnim {
				t.Fatalf("IsAnimated = %v, want %v", decoded.GetIntegral().GetIsAnimated(), tc.wantAnim)
			}
			if !tc.wantAnim && decoded.GetIntegral().IsAnimated != nil {
				t.Fatalf("static sticker must not set IsAnimated pointer, got %v", *decoded.GetIntegral().IsAnimated)
			}
			gotMime := decoded.GetIntegral().GetTransport().GetAncillary().GetMimetype()
			if gotMime != tc.wantMime {
				t.Fatalf("transport Mimetype = %q, want %q", gotMime, tc.wantMime)
			}
			// Verify round-trip through waMediaTransport.StickerTransport type.
			var _ *waMediaTransport.StickerTransport = decoded
		})
	}
}

func TestStickerUploadDetectsRealMimePlainPhoto(t *testing.T) {
	dir := t.TempDir()
	pngPath := writeTempFile(t, dir, "mislabeled.webp", makeTestPNG(t, 48, 48))

	var uploadedMime string
	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		mediaType, params, err := mime.ParseMediaType(r.Header.Get("content-type"))
		if err != nil || !strings.HasPrefix(mediaType, "multipart/form-data") {
			http.Error(w, "bad content type", http.StatusBadRequest)
			return
		}
		reader := multipart.NewReader(r.Body, params["boundary"])
		part, err := reader.NextPart()
		if err != nil {
			http.Error(w, "missing part", http.StatusBadRequest)
			return
		}
		uploadedMime = part.Header.Get("Content-Type")
		_, _ = io.Copy(io.Discard, part)
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":555123}]}}`)
	})
	m.threads[910] = &threadInfo{Key: 910, Type: table.ONE_TO_ONE, Name: "Plain"}
	var capturedTask *socket.SendMessageTask
	m.waitCanSend = func(context.Context, time.Duration) error { return nil }
	m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
		capturedTask = tasks[0].(*socket.SendMessageTask)
		otid := strconv.FormatInt(capturedTask.Otid, 10)
		return &table.LSTable{
			LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
				{OfflineThreadingId: otid, MessageId: "mid.$photo-sticker"},
			},
		}, nil
	}

	wrongMime := "image/webp"
	_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
		TxnID:        "txn-photo-mime",
		RemoteChatID: "910",
		Sticker:      &OutgoingSticker{Still: &LocalAttachment{Path: pngPath, Mime: &wrongMime}},
	}, 910, waTypes.EmptyJID, false)
	if werr != nil {
		t.Fatalf("sendSticker photo failed: %v", werr)
	}
	if uploadedMime != "image/png" {
		t.Fatalf("uploaded multipart Content-Type = %q, want image/png (detected from file bytes)", uploadedMime)
	}
	if capturedTask == nil || capturedTask.SendType != table.MEDIA || len(capturedTask.AttachmentFBIds) != 1 || capturedTask.AttachmentFBIds[0] != 555123 {
		t.Fatalf("unexpected photo task: %+v", capturedTask)
	}
}

func TestStickerWireTypesJSON(t *testing.T) {
	// Verify OutgoingMessage with sticker unmarshals exact snake_case names from Rust alloy-connector.
	raw := `{
		"message": {
			"txn_id": "txn-json-1",
			"remote_chat_id": "42",
			"body": null,
			"formatted": null,
			"reply_to": "mid.$parent",
			"attachment": null,
			"sticker": {
			"native_ref": "tg-ref",
			"set_short_name": "demo_pack",
			"remote_id": "777000111",
			"catalogue_id": "369239263222822",
				"file": {"path": "/tmp/f.webp", "mime": "image/webp", "file_name": "f.webp", "voice": false, "duration_ms": null},
				"animated_webp": {"path": "/tmp/a.webp", "mime": "image/webp", "file_name": null, "voice": false, "duration_ms": null},
				"still": {"path": "/tmp/s.png", "mime": "image/png", "file_name": null, "voice": false, "duration_ms": null},
				"emoji": "⭐",
				"width": 512,
				"height": 512
			}
		}
	}`
	var p SendParams
	if err := json.Unmarshal([]byte(raw), &p); err != nil {
		t.Fatalf("unmarshal SendParams: %v", err)
	}
	s := p.Message.Sticker
	if s == nil {
		t.Fatal("Sticker is nil")
	}
	if deref(s.NativeRef) != "tg-ref" || deref(s.SetShortName) != "demo_pack" ||
		deref(s.RemoteID) != "777000111" ||
		deref(s.CatalogueID) != "369239263222822" || deref(s.Emoji) != "⭐" ||
		s.File == nil || s.File.Path != "/tmp/f.webp" ||
		s.AnimatedWebP == nil || s.AnimatedWebP.Path != "/tmp/a.webp" ||
		s.Still == nil || s.Still.Path != "/tmp/s.png" ||
		s.Width == nil || *s.Width != 512 || s.Height == nil || *s.Height != 512 {
		t.Fatalf("decoded OutgoingSticker mismatch: %+v", s)
	}

	// Verify MediaRef omits catalogue_sticker_id when nil, includes it when set.
	plainRef := MediaRef{RemoteRef: "https://cdn.example/a.jpg", Mime: "image/jpeg"}
	if b, _ := json.Marshal(plainRef); strings.Contains(string(b), "catalogue_sticker_id") {
		t.Fatalf("nil CatalogueStickerID should be omitted: %s", b)
	}
	catRef := MediaRef{RemoteRef: "https://cdn.example/s.webp", Mime: "image/webp", CatalogueStickerID: new("42")}
	if b, _ := json.Marshal(catRef); !strings.Contains(string(b), `"catalogue_sticker_id":"42"`) {
		t.Fatalf("CatalogueStickerID missing in JSON: %s", b)
	}
	// RemoteID is optional and omitted when nil, present when set.
	if b, _ := json.Marshal(OutgoingSticker{}); strings.Contains(string(b), "remote_id") {
		t.Fatalf("nil RemoteID should be omitted: %s", b)
	}
	if b, _ := json.Marshal(OutgoingSticker{RemoteID: new("777000111")}); !strings.Contains(string(b), `"remote_id":"777000111"`) {
		t.Fatalf("RemoteID missing in JSON: %s", b)
	}
}

func testWebPChunk(fourcc string, payload []byte) []byte {
	var chunk bytes.Buffer
	chunk.WriteString(fourcc)
	var size [4]byte
	binary.LittleEndian.PutUint32(size[:], uint32(len(payload)))
	chunk.Write(size[:])
	chunk.Write(payload)
	if len(payload)%2 == 1 {
		chunk.WriteByte(0)
	}
	return chunk.Bytes()
}

func testWebPFile(chunks ...[]byte) []byte {
	var payload bytes.Buffer
	for _, c := range chunks {
		payload.Write(c)
	}
	var buf bytes.Buffer
	buf.WriteString("RIFF")
	var size [4]byte
	binary.LittleEndian.PutUint32(size[:], uint32(4+payload.Len()))
	buf.Write(size[:])
	buf.WriteString("WEBP")
	buf.Write(payload.Bytes())
	return buf.Bytes()
}

// buildIHDROnlyPNG is the 33-byte PNG the first review reproduced: a valid IHDR claiming
// 4097x4097 with no IDAT pixel data at all.
func buildIHDROnlyPNG(w, h uint32) []byte {
	var buf bytes.Buffer
	buf.Write([]byte{0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a})
	ihdr := make([]byte, 13)
	binary.BigEndian.PutUint32(ihdr[0:4], w)
	binary.BigEndian.PutUint32(ihdr[4:8], h)
	ihdr[8] = 8 // bit depth
	ihdr[9] = 2 // truecolour
	chunkBody := append([]byte("IHDR"), ihdr...)
	var length [4]byte
	binary.BigEndian.PutUint32(length[:], uint32(len(ihdr)))
	buf.Write(length[:])
	buf.Write(chunkBody)
	var crc [4]byte
	binary.BigEndian.PutUint32(crc[:], crc32.ChecksumIEEE(chunkBody))
	buf.Write(crc[:])
	return buf.Bytes()
}

func buildANMFHeaderOnlyWebP() []byte {
	var vp8x [10]byte
	vp8x[0] = 0x02 // animation
	vp8x[4] = 127
	vp8x[7] = 127
	return testWebPFile(
		testWebPChunk("VP8X", vp8x[:]),
		testWebPChunk("ANIM", make([]byte, 6)),
		testWebPChunk("ANMF", make([]byte, 16)), // frame header only, no VP8/VP8L sub-chunk
	)
}

func buildVP8FrameHeaderOnlyWebP() []byte {
	header := make([]byte, 10)
	header[0] = 0x30 // keyframe, version 0, show_frame, first partition size 1
	header[3] = 0x9d
	header[4] = 0x01
	header[5] = 0x2a
	binary.LittleEndian.PutUint16(header[6:8], 320)
	binary.LittleEndian.PutUint16(header[8:10], 240)
	return testWebPFile(testWebPChunk("VP8 ", header))
}

func buildVP8LHeaderOnlyWebP() []byte {
	header := make([]byte, 5)
	header[0] = 0x2f
	bits := uint32((128 - 1) | ((128 - 1) << 14))
	binary.LittleEndian.PutUint32(header[1:5], bits)
	return testWebPFile(testWebPChunk("VP8L", header))
}

func buildANMFHeader16(w, h uint32) []byte {
	header := make([]byte, 16)
	wm1, hm1 := w-1, h-1
	header[6] = byte(wm1)
	header[7] = byte(wm1 >> 8)
	header[8] = byte(wm1 >> 16)
	header[9] = byte(hm1)
	header[10] = byte(hm1 >> 8)
	header[11] = byte(hm1 >> 16)
	return header
}

func buildCorruptVP8PayloadWebP() []byte {
	// Valid dimensions header, then junk that is not a decodable VP8 bitstream.
	payload := append(buildVP8FrameHeaderOnlyWebP()[20:], 0, 0)
	return testWebPFile(testWebPChunk("VP8 ", payload))
}

func buildCorruptVP8LPayloadWebP() []byte {
	// Valid dimensions header plus one non-zero garbage byte: x/image/webp rejects it.
	payload := append(buildVP8LHeaderOnlyWebP()[20:25], 1)
	return testWebPFile(testWebPChunk("VP8L", payload))
}

func buildCorruptAnimatedWebP(vp8l bool) []byte {
	var vp8x [10]byte
	vp8x[0] = 0x02 // animation
	vp8x[4] = 127
	vp8x[7] = 127
	var frameChunk []byte
	if vp8l {
		// Valid 128x128 VP8L header + one garbage byte, inside ANMF.
		frameChunk = testWebPChunk("VP8L", append(buildVP8LHeaderOnlyWebP()[20:25], 1))
	} else {
		// Non-decodable VP8 payload with dimensions header only.
		frameChunk = testWebPChunk("VP8 ", append(buildVP8FrameHeaderOnlyWebP()[20:], 0, 0))
	}
	framePayload := append(buildANMFHeader16(128, 128), frameChunk...)
	return testWebPFile(
		testWebPChunk("VP8X", vp8x[:]),
		testWebPChunk("ANIM", make([]byte, 6)),
		testWebPChunk("ANMF", framePayload),
	)
}

func TestInspectStickerFileValidatesRealPixelData(t *testing.T) {
	dir := t.TempDir()

	valid := []struct {
		name     string
		data     []byte
		wantMime string
		wantW    uint32
		wantH    uint32
	}{
		{"real.png", makeTestPNG(t, 64, 64), "image/png", 64, 64},
		{"real.jpg", makeTestJPEG(t, 64, 64), "image/jpeg", 64, 64},
		{"real_lossy.webp", makeTestVP8WebP(320, 240), "image/webp", 320, 240},
		{"real_lossless.webp", makeTestVP8LWebP(180, 120), "image/webp", 180, 120},
		{"real_alpha.webp", mustStickerFixture("alpha64.webp"), "image/webp", 64, 64},
		{"real_animated.webp", makeTestVP8XWebP(256, 256, true), "image/webp", 256, 256},
		{"real_animated_alpha.webp", mustStickerFixture("anim_alpha64.webp"), "image/webp", 64, 64},
	}
	for _, tc := range valid {
		path := writeTempFile(t, dir, tc.name, tc.data)
		mime, w, h, werr := inspectStickerFile(path)
		if werr != nil {
			t.Fatalf("%s: inspectStickerFile failed: %+v", tc.name, werr)
		}
		if mime != tc.wantMime || w != tc.wantW || h != tc.wantH {
			t.Fatalf("%s: got (%q, %d, %d), want (%q, %d, %d)", tc.name, mime, w, h, tc.wantMime, tc.wantW, tc.wantH)
		}
	}

	invalid := []struct {
		name string
		data []byte
	}{
		{"ihdr_only_33_bytes.png", buildIHDROnlyPNG(4097, 4097)},
		{"oversized_png_513x513.png", makeTestPNG(t, 513, 513)},
		{"anmf_header_only.webp", buildANMFHeaderOnlyWebP()},
		{"vp8_frame_header_only.webp", buildVP8FrameHeaderOnlyWebP()},
		{"vp8l_header_only.webp", buildVP8LHeaderOnlyWebP()},
		{"corrupt_vp8_payload.webp", buildCorruptVP8PayloadWebP()},
		{"corrupt_vp8l_payload.webp", buildCorruptVP8LPayloadWebP()},
		{"corrupt_animated_vp8.webp", buildCorruptAnimatedWebP(false)},
		{"corrupt_animated_vp8l.webp", buildCorruptAnimatedWebP(true)},
		{"oversized_png_513x1.png", makeTestPNG(t, 513, 1)},
	}
	for _, tc := range invalid {
		path := writeTempFile(t, dir, tc.name, tc.data)
		_, _, _, werr := inspectStickerFile(path)
		if werr == nil {
			t.Fatalf("%s: inspectStickerFile accepted a file with no pixel data", tc.name)
		}
		if werr.Type != "invalid_input" || strings.TrimSpace(werr.Message) == "" {
			t.Fatalf("%s: got %+v, want invalid_input with clear message", tc.name, werr)
		}
	}
}

func TestStickerTxnConsumedOnEchoAndBoundedWithoutEcho(t *testing.T) {
	t.Run("plain_early_echo_consumes", func(t *testing.T) {
		m, _ := newTestStickerMessenger(t)
		m.threads[702] = &threadInfo{Key: 702, Type: table.ONE_TO_ONE, Name: "Plain"}
		m.waitCanSend = func(context.Context, time.Duration) error { return nil }
		var capturedOtid string
		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			task := tasks[0].(*socket.SendMessageTask)
			capturedOtid = strconv.FormatInt(task.Otid, 10)
			m.applyTable(context.Background(), &table.LSTable{
				LSInsertMessage: []*table.LSInsertMessage{
					{
						ThreadKey:          702,
						MessageId:          "mid.$plain-txn",
						OfflineThreadingId: capturedOtid,
						SenderId:           m.ownID,
						TimestampMs:        1700000010000,
					},
				},
			})
			return &table.LSTable{
				LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
					{OfflineThreadingId: capturedOtid, MessageId: "mid.$plain-txn"},
				},
			}, nil
		}
		_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
			TxnID:        "txn-plain-consume",
			RemoteChatID: "702",
			Sticker:      &OutgoingSticker{CatalogueID: new("777")},
		}, 702, waTypes.EmptyJID, false)
		if werr != nil {
			t.Fatalf("sendSticker failed: %v", werr)
		}
		if len(m.txns) != 0 {
			t.Fatalf("txn survived its echo: %+v", m.txns)
		}
	})

	t.Run("e2ee_echo_consumes", func(t *testing.T) {
		dir := t.TempDir()
		webpPath := writeTempFile(t, dir, "sticker.webp", makeTestVP8LWebP(256, 256))
		m, out := newTestStickerMessenger(t)
		jid := waTypes.JID{User: "803", Server: waTypes.MessengerServer}
		m.e2eeThreads["e2ee:"+jid.String()] = &threadInfo{
			Key: 803, JID: jid, Type: table.ENCRYPTED_OVER_WA_ONE_TO_ONE, Name: "Encrypted",
		}
		m.uploadE2EE = func(context.Context, io.Reader, whatsmeow.MediaType) (whatsmeow.UploadResponse, error) {
			return whatsmeow.UploadResponse{
				DirectPath: "/mms/image/txn", MediaKey: []byte{1}, FileSHA256: []byte{2},
				FileEncSHA256: []byte{3}, FileLength: 10, ObjectID: "obj-txn",
			}, nil
		}
		var builtApp *waConsumerApplication.ConsumerApplication
		var sentID string
		m.sendE2EEApp = func(_ context.Context, _ waTypes.JID, app *waConsumerApplication.ConsumerApplication, _ *waMsgApplication.MessageApplication_Metadata, extra whatsmeow.SendRequestExtra) (whatsmeow.SendResponse, error) {
			builtApp = app
			sentID = extra.ID
			return whatsmeow.SendResponse{Timestamp: time.UnixMilli(1700000040000)}, nil
		}
		_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
			TxnID:        "txn-e2ee-consume",
			RemoteChatID: "e2ee:" + jid.String(),
			Sticker:      &OutgoingSticker{File: &LocalAttachment{Path: webpPath}},
		}, 0, jid, true)
		if werr != nil {
			t.Fatalf("sendSticker e2ee failed: %v", werr)
		}
		if len(m.txns) != 1 {
			t.Fatalf("txn missing before echo: %+v", m.txns)
		}
		evt := &events.FBMessage{
			Info: waTypes.MessageInfo{
				MessageSource: waTypes.MessageSource{
					Chat:     jid,
					Sender:   waTypes.JID{User: "1001", Server: waTypes.MessengerServer},
					IsFromMe: true,
				},
				ID:        sentID,
				Timestamp: time.UnixMilli(1700000040000),
			},
			Message: builtApp,
		}
		m.handleFBMessage(context.Background(), evt)
		if len(m.txns) != 0 {
			t.Fatalf("e2ee txn survived its echo: %+v", m.txns)
		}
		// A duplicate echo must still be deduplicated after the txn is gone.
		m.handleFBMessage(context.Background(), evt)
		if msgs := decodeMessageEvents(t, out); len(msgs) != 1 {
			t.Fatalf("duplicate echo after consumption emitted %d events", len(msgs))
		}
	})

	t.Run("plain_late_echo_after_ack", func(t *testing.T) {
		m, out := newTestStickerMessenger(t)
		m.threads[703] = &threadInfo{Key: 703, Type: table.ONE_TO_ONE, Name: "Plain"}
		m.waitCanSend = func(context.Context, time.Duration) error { return nil }
		var capturedOtid string
		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			task := tasks[0].(*socket.SendMessageTask)
			capturedOtid = strconv.FormatInt(task.Otid, 10)
			return &table.LSTable{
				LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
					{OfflineThreadingId: capturedOtid, MessageId: "mid.$plain-late"},
				},
			}, nil
		}
		_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
			TxnID:        "txn-plain-late",
			RemoteChatID: "703",
			Sticker:      &OutgoingSticker{CatalogueID: new("777")},
		}, 703, waTypes.EmptyJID, false)
		if werr != nil {
			t.Fatalf("sendSticker failed: %v", werr)
		}
		if len(m.txns) != 1 {
			t.Fatalf("txn missing before late echo: %+v", m.txns)
		}
		echo := &table.LSTable{LSInsertMessage: []*table.LSInsertMessage{{
			ThreadKey:          703,
			MessageId:          "mid.$plain-late",
			OfflineThreadingId: capturedOtid,
			SenderId:           m.ownID,
			TimestampMs:        1700000050000,
		}}}
		m.applyTable(context.Background(), echo)
		if len(m.txns) != 0 {
			t.Fatalf("txn survived late echo: %+v", m.txns)
		}
		m.applyTable(context.Background(), echo)
		msgs := decodeMessageEvents(t, out)
		if len(msgs) != 1 || msgs[0].TxnID == nil || *msgs[0].TxnID != "txn-plain-late" {
			t.Fatalf("late echo = %+v, want one event with txn id", msgs)
		}
	})

	t.Run("no_echo_is_bounded", func(t *testing.T) {
		m, out := newTestStickerMessenger(t)
		m.threads[704] = &threadInfo{Key: 704, Type: table.ONE_TO_ONE, Name: "Plain"}
		m.waitCanSend = func(context.Context, time.Duration) error { return nil }
		var capturedOtid string
		m.executeTasks = func(_ context.Context, tasks ...socket.Task) (*table.LSTable, error) {
			task := tasks[0].(*socket.SendMessageTask)
			capturedOtid = strconv.FormatInt(task.Otid, 10)
			return &table.LSTable{
				LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
					{OfflineThreadingId: capturedOtid, MessageId: "mid.$never-echo"},
				},
			}, nil
		}
		_, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
			TxnID:        "txn-never-echo",
			RemoteChatID: "704",
			Sticker:      &OutgoingSticker{CatalogueID: new("777")},
		}, 704, waTypes.EmptyJID, false)
		if werr != nil {
			t.Fatalf("sendSticker failed: %v", werr)
		}
		if len(m.txns) != 1 || m.txns[capturedOtid] != "txn-never-echo" {
			t.Fatalf("pending send txn not retained for late echo: %+v", m.txns)
		}
		m.mu.Lock()
		for i := range maxPendingTxns + 25 {
			m.rememberTxnLocked(fmt.Sprintf("otid-%d", i), fmt.Sprintf("txn-%d", i))
		}
		m.mu.Unlock()
		if len(m.txns) != maxPendingTxns {
			t.Fatalf("txns len = %d, want cap %d", len(m.txns), maxPendingTxns)
		}
		if len(m.txnOrder) != maxPendingTxns {
			t.Fatalf("txnOrder len = %d, want cap %d", len(m.txnOrder), maxPendingTxns)
		}
		if _, ok := m.txns[capturedOtid]; ok {
			t.Fatal("oldest pending send txn was not evicted")
		}
		if _, ok := m.txns[fmt.Sprintf("otid-%d", maxPendingTxns+24)]; !ok {
			t.Fatal("newest txn missing after eviction")
		}
		// An echo arriving after eviction still emits the message, just without txn_id.
		m.applyTable(context.Background(), &table.LSTable{
			LSInsertMessage: []*table.LSInsertMessage{{
				ThreadKey:          704,
				MessageId:          "mid.$never-echo",
				OfflineThreadingId: capturedOtid,
				SenderId:           m.ownID,
				TimestampMs:        1700000060000,
			}},
		})
		msgs := decodeMessageEvents(t, out)
		if len(msgs) != 1 || msgs[0].TxnID != nil {
			t.Fatalf("evicted late echo = %+v, want one event without txn_id", msgs)
		}
	})
}

func TestStickerPhotoTaskMatchesNormalPhotoTask(t *testing.T) {
	dir := t.TempDir()
	pngPath := writeTempFile(t, dir, "photo.png", makeTestPNG(t, 48, 48))

	var mu sync.Mutex
	var uploadedMimes []string
	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		mediaType, params, err := mime.ParseMediaType(r.Header.Get("content-type"))
		if err != nil || !strings.HasPrefix(mediaType, "multipart/form-data") {
			http.Error(w, "bad content type", http.StatusBadRequest)
			return
		}
		part, err := multipart.NewReader(r.Body, params["boundary"]).NextPart()
		if err != nil {
			http.Error(w, "missing part", http.StatusBadRequest)
			return
		}
		mu.Lock()
		uploadedMimes = append(uploadedMimes, part.Header.Get("Content-Type"))
		mu.Unlock()
		_, _ = io.Copy(io.Discard, part)
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":4242}]}}`)
	})
	m.threads[1234] = &threadInfo{Key: 1234, Type: table.ONE_TO_ONE, Name: "Chat"}
	m.messages["mid.$reply"] = &msgMeta{ThreadKey: 1234, ChatID: "1234", SenderID: 4321, TimestampMs: 1}
	m.waitCanSend = func(context.Context, time.Duration) error { return nil }

	var tasks []*socket.SendMessageTask
	m.executeTasks = func(_ context.Context, ts ...socket.Task) (*table.LSTable, error) {
		task := ts[0].(*socket.SendMessageTask)
		cloned := *task
		tasks = append(tasks, &cloned)
		otid := strconv.FormatInt(task.Otid, 10)
		mid := fmt.Sprintf("mid.$equal-%d", len(tasks))
		return &table.LSTable{
			LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{
				{OfflineThreadingId: otid, MessageId: mid},
			},
		}, nil
	}

	wrongMime := "image/webp"
	if _, werr := m.sendSticker(context.Background(), m.cli, OutgoingMessage{
		TxnID:        "txn-sticker-photo",
		RemoteChatID: "1234",
		ReplyTo:      new("mid.$reply"),
		Sticker:      &OutgoingSticker{Still: &LocalAttachment{Path: pngPath, Mime: &wrongMime}},
	}, 1234, waTypes.EmptyJID, false); werr != nil {
		t.Fatalf("sticker photo send failed: %+v", werr)
	}

	normalMime := "image/png"
	params, _ := json.Marshal(SendParams{Message: OutgoingMessage{
		TxnID:        "txn-normal-photo",
		RemoteChatID: "1234",
		ReplyTo:      new("mid.$reply"),
		Attachment:   &LocalAttachment{Path: pngPath, Mime: &normalMime},
	}})
	if _, werr := m.sendMessage(context.Background(), params); werr != nil {
		t.Fatalf("normal photo send failed: %+v", werr)
	}

	if len(tasks) != 2 {
		t.Fatalf("captured %d tasks, want 2", len(tasks))
	}
	stickerTask := *tasks[0]
	normalTask := *tasks[1]
	stickerTask.Otid = 0
	normalTask.Otid = 0
	if !reflect.DeepEqual(stickerTask, normalTask) {
		t.Fatalf("sticker photo task differs from normal photo task:\n sticker=%+v\n normal=%+v", stickerTask, normalTask)
	}
	if normalTask.SendType != table.MEDIA || len(normalTask.AttachmentFBIds) != 1 || normalTask.AttachmentFBIds[0] != 4242 {
		t.Fatalf("shared photo task = %+v, want MEDIA with uploaded attachment 4242", normalTask)
	}
	if normalTask.ReplyMetaData == nil || normalTask.ReplyMetaData.ReplyMessageId != "mid.$reply" || normalTask.ReplyMetaData.ReplySender != 4321 {
		t.Fatalf("shared photo task reply metadata = %+v", normalTask.ReplyMetaData)
	}
	mu.Lock()
	defer mu.Unlock()
	if !reflect.DeepEqual(uploadedMimes, []string{"image/png", "image/png"}) {
		t.Fatalf("uploaded media types = %v, want [image/png image/png]", uploadedMimes)
	}
}
