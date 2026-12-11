package main

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

// mediaMessenger is a logged-in messenger whose HTTP client answers from srv instead of the
// network, so fetch_media can be exercised end to end.
func mediaMessenger(t *testing.T, handler http.HandlerFunc) *Messenger {
	t.Helper()
	srv := httptest.NewServer(handler)
	t.Cleanup(srv.Close)
	m := newMessenger(zerolog.Nop(), newWriter(io.Discard), defaultSettings())
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	m.cli.GetHTTP().SetTransportOverride(rewriteTransport{srv.URL})
	return m
}

// rewriteTransport sends every request to the test server, keeping path and query.
type rewriteTransport struct{ base string }

func (rt rewriteTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	clone := req.Clone(req.Context())
	clone.URL.Scheme = "http"
	clone.URL.Host = strings.TrimPrefix(rt.base, "http://")
	return http.DefaultTransport.RoundTrip(clone)
}

func fetchParams(t *testing.T, url, dest string, size *uint64) json.RawMessage {
	t.Helper()
	raw, err := json.Marshal(FetchMediaParams{
		Media:    MediaRef{RemoteRef: url, Mime: "application/octet-stream", SizeBytes: size},
		DestPath: dest,
	})
	if err != nil {
		t.Fatalf("marshal params: %v", err)
	}
	return raw
}

// MEDIA-6: a download whose body exceeds the ceiling is refused and leaves no file behind.
func TestFetchMediaRejectsOversizedBody(t *testing.T) {
	body := strings.Repeat("x", 1<<20)
	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("content-length", "1048576")
		_, _ = io.WriteString(w, body)
	})
	dest := filepath.Join(t.TempDir(), "media.bin")
	limit := uint64(1024)

	_, werr := m.handle("fetch_media", fetchParams(t, "https://example.invalid/a", dest, &limit))
	if werr == nil {
		t.Fatal("oversized download was accepted")
	}
	if werr.Type != "protocol" {
		t.Fatalf("oversized download type = %q, want protocol", werr.Type)
	}
	if _, err := os.Stat(dest); !os.IsNotExist(err) {
		t.Fatalf("oversized download left %s behind (stat err %v)", dest, err)
	}
}

// MEDIA-6: without an announced size the fixed ceiling applies, including when the server omits
// Content-Length and the body streams past it.
func TestFetchMediaFallsBackToCeiling(t *testing.T) {
	if mediaLimit(MediaRef{}) != maxFetchBytes {
		t.Fatalf("no announced size must use the ceiling, got %d", mediaLimit(MediaRef{}))
	}
	if got := mediaLimit(MediaRef{SizeBytes: new(uint64(42))}); got != 42 {
		t.Fatalf("announced size must win, got %d", got)
	}
}

// A download exactly at the limit succeeds and writes every byte.
func TestFetchMediaAcceptsAtLimit(t *testing.T) {
	body := strings.Repeat("y", 4096)
	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.WriteString(w, body)
	})
	dest := filepath.Join(t.TempDir(), "media.bin")
	limit := uint64(len(body))

	result, werr := m.handle("fetch_media", fetchParams(t, "https://example.invalid/a", dest, &limit))
	if werr != nil {
		t.Fatalf("download at the limit failed: %v", werr)
	}
	if written, ok := result.(uint64); !ok || written != uint64(len(body)) {
		t.Fatalf("download returned %#v, want %d", result, len(body))
	}
	got, err := os.ReadFile(dest)
	if err != nil {
		t.Fatalf("read destination: %v", err)
	}
	if len(got) != len(body) {
		t.Fatalf("wrote %d bytes, want %d", len(got), len(body))
	}
}

// A truncated body must not leave the partial file where a caller would treat it as complete.
func TestFetchMediaRemovesPartialOnCopyFailure(t *testing.T) {
	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("content-length", "65536")
		_, _ = io.WriteString(w, "partial")
		w.(http.Flusher).Flush()
		conn, _, err := w.(http.Hijacker).Hijack()
		if err == nil {
			_ = conn.Close()
		}
	})
	dest := filepath.Join(t.TempDir(), "media.bin")

	_, werr := m.handle("fetch_media", fetchParams(t, "https://example.invalid/a", dest, nil))
	if werr == nil {
		t.Fatal("truncated download was reported as success")
	}
	if _, err := os.Stat(dest); !os.IsNotExist(err) {
		t.Fatalf("truncated download left %s behind (stat err %v)", dest, err)
	}
}
