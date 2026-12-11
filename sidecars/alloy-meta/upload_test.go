package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"mime"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

// MEDIA-7: the upload body is streamed from the file handle, not a byte slice of the whole file.
// The server sees a multipart request whose declared length matches the file, and whose part
// content equals the file byte for byte.
func TestUploadAttachmentStreamsFile(t *testing.T) {
	payload := bytes.Repeat([]byte("alloy-media-"), 32*1024) // 384 KiB
	dir := t.TempDir()
	path := filepath.Join(dir, "clip.mp4")
	if err := os.WriteFile(path, payload, 0o600); err != nil {
		t.Fatalf("write fixture: %v", err)
	}

	var received int64
	var part bytes.Buffer
	var declaredLength int64
	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		declaredLength = r.ContentLength
		mediaType, params, err := mime.ParseMediaType(r.Header.Get("content-type"))
		if err != nil || !strings.HasPrefix(mediaType, "multipart/form-data") {
			http.Error(w, "bad content type", http.StatusBadRequest)
			return
		}
		reader := multipart.NewReader(r.Body, params["boundary"])
		form, err := reader.ReadForm(1 << 20)
		if err != nil {
			http.Error(w, "bad form", http.StatusBadRequest)
			return
		}
		defer form.RemoveAll()
		files := form.File["farr"]
		if len(files) != 1 {
			http.Error(w, "missing file part", http.StatusBadRequest)
			return
		}
		f, err := files[0].Open()
		if err != nil {
			http.Error(w, "open part", http.StatusBadRequest)
			return
		}
		defer f.Close()
		received, _ = io.Copy(&part, f)
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":987654321}]}}`)
	})

	fbid, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-1",
		&LocalAttachment{Path: path, Mime: new("video/mp4")})
	if werr != nil {
		t.Fatalf("upload failed: %v", werr)
	}
	if fbid != 987654321 {
		t.Fatalf("fbid = %d, want 987654321", fbid)
	}
	if received != int64(len(payload)) {
		t.Fatalf("server received %d bytes, want %d", received, len(payload))
	}
	if !bytes.Equal(part.Bytes(), payload) {
		t.Fatal("uploaded bytes differ from the file")
	}
	// A streamed body still declares its exact length, so the endpoint sees the same request.
	if declaredLength <= int64(len(payload)) {
		t.Fatalf("content-length = %d, want the file plus multipart framing", declaredLength)
	}
	if declaredLength > int64(len(payload))+4096 {
		t.Fatalf("content-length = %d, implausibly larger than the file", declaredLength)
	}
}

// A MIME the caller did not name is sniffed from a bounded prefix, and the full file still goes
// out: the sniff must not consume the body.
func TestUploadAttachmentSniffsWithoutConsuming(t *testing.T) {
	png := append([]byte("\x89PNG\r\n\x1a\n"), bytes.Repeat([]byte{0}, 64*1024)...)
	path := filepath.Join(t.TempDir(), "image.bin")
	if err := os.WriteFile(path, png, 0o600); err != nil {
		t.Fatalf("write fixture: %v", err)
	}
	var gotMime string
	var partLen int
	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		_, params, _ := mime.ParseMediaType(r.Header.Get("content-type"))
		reader := multipart.NewReader(r.Body, params["boundary"])
		part, err := reader.NextPart()
		if err != nil {
			http.Error(w, "no part", http.StatusBadRequest)
			return
		}
		gotMime = part.Header.Get("Content-Type")
		body, _ := io.ReadAll(part)
		partLen = len(body)
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":1}]}}`)
	})

	if _, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-1", &LocalAttachment{Path: path}); werr != nil {
		t.Fatalf("upload failed: %v", werr)
	}
	if gotMime != "image/png" {
		t.Fatalf("sniffed mime = %q, want image/png", gotMime)
	}
	if partLen != len(png) {
		t.Fatalf("uploaded %d bytes, want %d", partLen, len(png))
	}
}

// uploadMessenger is a logged-in messenger whose uploads go to a local test server.
func uploadMessenger(t *testing.T, handler http.HandlerFunc) *Messenger {
	t.Helper()
	srv := httptest.NewServer(handler)
	t.Cleanup(srv.Close)
	m := newMessenger(zerolog.Nop(), newWriter(io.Discard), defaultSettings())
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	m.cli.GetHTTP().SetTransportOverride(rewriteTransport{srv.URL})
	return m
}

// MEDIA-7 root check: uploading a large file must not allocate a buffer the size of the file.
// TotalAlloc over the call is the measured value; the old os.ReadFile path allocated the whole
// file, the streamed path allocates only buffers.
func TestUploadAttachmentDoesNotBufferWholeFile(t *testing.T) {
	const size = 16 << 20
	path := filepath.Join(t.TempDir(), "big.bin")
	f, err := os.Create(path)
	if err != nil {
		t.Fatalf("create fixture: %v", err)
	}
	if err := f.Truncate(size); err != nil {
		f.Close()
		t.Fatalf("truncate fixture: %v", err)
	}
	f.Close()

	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.Copy(io.Discard, r.Body)
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":7}]}}`)
	})

	var before, after runtime.MemStats
	runtime.GC()
	runtime.ReadMemStats(&before)
	fbid, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-1",
		&LocalAttachment{Path: path, Mime: new("application/octet-stream")})
	runtime.ReadMemStats(&after)
	if werr != nil {
		t.Fatalf("upload failed: %v", werr)
	}
	if fbid != 7 {
		t.Fatalf("fbid = %d, want 7", fbid)
	}
	allocated := after.TotalAlloc - before.TotalAlloc
	if allocated >= size/2 {
		t.Fatalf("upload allocated %d bytes for a %d-byte file: the body was buffered", allocated, size)
	}
}

// MEDIA-7 / verifier finding: a permanent 4xx refusal must be sent exactly once, not retried with
// backoff (which held an upload open for ~45 s before failing).
func TestUploadRefusalIsNotRetried(t *testing.T) {
	for _, status := range []int{http.StatusBadRequest, http.StatusForbidden, http.StatusNotFound, http.StatusUnprocessableEntity} {
		hits := 0
		m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			hits++
			_, _ = io.Copy(io.Discard, r.Body)
			http.Error(w, "not going to work", status)
		})
		path := filepath.Join(t.TempDir(), "clip.mp4")
		if err := os.WriteFile(path, bytes.Repeat([]byte("z"), 1<<20), 0o600); err != nil {
			t.Fatalf("write fixture: %v", err)
		}
		start := time.Now()
		_, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-1",
			&LocalAttachment{Path: path, Mime: new("video/mp4")})
		if werr == nil {
			t.Fatalf("status %d was reported as success", status)
		}
		if hits != 1 {
			t.Fatalf("status %d sent %d requests, want 1", status, hits)
		}
		if werr.Type != "invalid_input" {
			t.Fatalf("status %d mapped to %q, want invalid_input", status, werr.Type)
		}
		if waited := time.Since(start); waited > 2*time.Second {
			t.Fatalf("status %d took %v: the refusal was retried", status, waited)
		}
	}
}

// A server error is still retried: the endpoint can be briefly unhealthy.
func TestUploadServerErrorIsRetried(t *testing.T) {
	restore := uploadBackoff
	uploadBackoff = func(int) time.Duration { return time.Millisecond }
	t.Cleanup(func() { uploadBackoff = restore })
	hits := 0
	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		hits++
		_, _ = io.Copy(io.Discard, r.Body)
		http.Error(w, "try again", http.StatusServiceUnavailable)
	})
	path := filepath.Join(t.TempDir(), "clip.mp4")
	if err := os.WriteFile(path, bytes.Repeat([]byte("z"), 1024), 0o600); err != nil {
		t.Fatalf("write fixture: %v", err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 500*time.Millisecond)
	defer cancel()
	_, werr := m.uploadAttachment(ctx, m.cli, 42, "txn-1", &LocalAttachment{Path: path, Mime: new("video/mp4")})
	if werr == nil {
		t.Fatal("5xx was reported as success")
	}
	if hits < 2 {
		t.Fatalf("5xx sent %d requests, want at least 2", hits)
	}
}

// A 4xx whose body tears off mid-read is still a final refusal: the status must not be lost to the
// read error, or the retry loop sends the whole file again.
func TestUploadRefusalWithBrokenBodyIsNotRetried(t *testing.T) {
	hits := 0
	m := uploadMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		hits++
		_, _ = io.Copy(io.Discard, r.Body)
		w.Header().Set("content-length", "65536")
		w.WriteHeader(http.StatusForbidden)
		_, _ = io.WriteString(w, "denied")
		w.(http.Flusher).Flush()
		conn, _, err := w.(http.Hijacker).Hijack()
		if err == nil {
			_ = conn.Close()
		}
	})
	path := filepath.Join(t.TempDir(), "clip.mp4")
	if err := os.WriteFile(path, bytes.Repeat([]byte("z"), 1<<20), 0o600); err != nil {
		t.Fatalf("write fixture: %v", err)
	}
	start := time.Now()
	_, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-1",
		&LocalAttachment{Path: path, Mime: new("video/mp4")})
	if werr == nil {
		t.Fatal("broken 4xx was reported as success")
	}
	if hits != 1 {
		t.Fatalf("broken 4xx sent %d requests, want 1", hits)
	}
	if werr.Type != "invalid_input" {
		t.Fatalf("broken 4xx mapped to %q, want invalid_input", werr.Type)
	}
	if waited := time.Since(start); waited > 2*time.Second {
		t.Fatalf("broken 4xx took %v: the refusal was retried", waited)
	}
}

// lockedBuffer collects NDJSON frames written from an HTTP transport goroutine.
type lockedBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (b *lockedBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.Write(p)
}

func (b *lockedBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.String()
}

// uploadProgressEvents decodes the upload_progress events out of a captured frame stream.
func uploadProgressEvents(t *testing.T, stream string) []UploadProgressEvent {
	t.Helper()
	var events []UploadProgressEvent
	for _, line := range strings.Split(strings.TrimSpace(stream), "\n") {
		if line == "" {
			continue
		}
		var frame struct {
			Type  string          `json:"type"`
			Event json.RawMessage `json:"event"`
		}
		if err := json.Unmarshal([]byte(line), &frame); err != nil {
			t.Fatalf("line is not a frame: %v: %s", err, line)
		}
		if frame.Type != "event" {
			continue
		}
		var event UploadProgressEvent
		if err := json.Unmarshal(frame.Event, &event); err != nil {
			t.Fatalf("event does not decode: %v: %s", err, frame.Event)
		}
		if event.Type == "upload_progress" {
			events = append(events, event)
		}
	}
	return events
}

// MEDIA-1: the throttle itself. A fake clock makes the bound exact: one report at the start of
// each attempt, one per elapsed interval, and one when the last byte is read.
func TestUploadProgressThrottleBound(t *testing.T) {
	const total = 1000
	var got []int64
	clock := time.Unix(0, 0)
	p := &uploadProgress{
		emit:  func(sent, total int64) { got = append(got, sent) },
		total: total,
		now:   func() time.Time { return clock },
	}
	p.start()
	for i := 0; i < 1000; i++ {
		clock = clock.Add(10 * time.Millisecond)
		p.add(1)
	}
	// 10 s elapsed: the start, at most 40 interval reports, and the final read.
	if len(got) > 42 {
		t.Fatalf("%d events for 10 s of reads: throttle bound is 42", len(got))
	}
	for i := 1; i < len(got); i++ {
		if got[i] < got[i-1] {
			t.Fatalf("sent_bytes went backwards: %v", got)
		}
	}
	if last := got[len(got)-1]; last != total {
		t.Fatalf("last sent_bytes = %d, want %d", last, total)
	}
}

// MEDIA-1: a slow-reading server sees monotonic progress that ends at the file size, emitted at
// most once per uploadProgressInterval plus the final read.
func TestUploadProgressReportsWhileUploading(t *testing.T) {
	payload := bytes.Repeat([]byte("p"), 256*1024)
	path := filepath.Join(t.TempDir(), "clip.mp4")
	if err := os.WriteFile(path, payload, 0o600); err != nil {
		t.Fatalf("write fixture: %v", err)
	}

	out := &lockedBuffer{}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		chunk := make([]byte, 8*1024)
		for {
			if _, err := r.Body.Read(chunk); err != nil {
				break
			}
			time.Sleep(15 * time.Millisecond)
		}
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":11}]}}`)
	}))
	t.Cleanup(srv.Close)
	m := newMessenger(zerolog.Nop(), newWriter(out), defaultSettings())
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	m.cli.GetHTTP().SetTransportOverride(rewriteTransport{srv.URL})

	start := time.Now()
	if _, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-progress",
		&LocalAttachment{Path: path, Mime: new("video/mp4")}); werr != nil {
		t.Fatalf("upload failed: %v", werr)
	}
	elapsed := time.Since(start)

	events := uploadProgressEvents(t, out.String())
	if len(events) == 0 {
		t.Fatal("no upload_progress event was emitted")
	}
	// Start, one per elapsed interval, and the final read.
	if bound := 2 + int(elapsed/uploadProgressInterval) + 1; len(events) > bound {
		t.Fatalf("%d events in %v exceeds the throttle bound of %d", len(events), elapsed, bound)
	}
	for i, event := range events {
		if event.TxnID != "txn-progress" {
			t.Fatalf("event %d carries txn_id %q, want txn-progress", i, event.TxnID)
		}
		if event.TotalBytes != int64(len(payload)) {
			t.Fatalf("event %d total_bytes = %d, want %d", i, event.TotalBytes, len(payload))
		}
		if i > 0 && event.SentBytes < events[i-1].SentBytes {
			t.Fatalf("event %d sent_bytes %d < previous %d", i, event.SentBytes, events[i-1].SentBytes)
		}
	}
	if last := events[len(events)-1]; last.SentBytes != int64(len(payload)) {
		t.Fatalf("last sent_bytes = %d, want %d", last.SentBytes, len(payload))
	}
}

// MEDIA-1: a retried upload restarts from 0, because the bytes the failed attempt read never
// reached the endpoint and the host bar must not look stuck.
func TestUploadProgressRestartsAfterRetry(t *testing.T) {
	restore := uploadBackoff
	uploadBackoff = func(int) time.Duration { return time.Millisecond }
	t.Cleanup(func() { uploadBackoff = restore })

	payload := bytes.Repeat([]byte("r"), 128*1024)
	path := filepath.Join(t.TempDir(), "clip.mp4")
	if err := os.WriteFile(path, payload, 0o600); err != nil {
		t.Fatalf("write fixture: %v", err)
	}

	out := &lockedBuffer{}
	hits := 0
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits++
		chunk := make([]byte, 8*1024)
		for {
			if _, err := r.Body.Read(chunk); err != nil {
				break
			}
			time.Sleep(20 * time.Millisecond)
			if hits == 1 && len(chunk) > 0 {
				// Fail the first attempt partway through the body.
				conn, _, err := w.(http.Hijacker).Hijack()
				if err == nil {
					_ = conn.Close()
				}
				return
			}
		}
		_, _ = io.WriteString(w, `{"payload":{"metadata":[{"image_id":12}]}}`)
	}))
	t.Cleanup(srv.Close)
	m := newMessenger(zerolog.Nop(), newWriter(out), defaultSettings())
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	m.cli.GetHTTP().SetTransportOverride(rewriteTransport{srv.URL})

	if _, werr := m.uploadAttachment(context.Background(), m.cli, 42, "txn-retry",
		&LocalAttachment{Path: path, Mime: new("video/mp4")}); werr != nil {
		t.Fatalf("upload failed: %v", werr)
	}
	if hits != 2 {
		t.Fatalf("server hit %d times, want 2", hits)
	}
	events := uploadProgressEvents(t, out.String())
	restarted := false
	for i, event := range events {
		if i > 0 && event.SentBytes < events[i-1].SentBytes {
			if event.SentBytes != 0 {
				t.Fatalf("progress restarted at %d, want 0", event.SentBytes)
			}
			restarted = true
		}
	}
	if !restarted {
		t.Fatalf("retry did not restart progress at 0: %v", events)
	}
	if last := events[len(events)-1]; last.SentBytes != int64(len(payload)) {
		t.Fatalf("last sent_bytes = %d, want %d", last.SentBytes, len(payload))
	}
}
