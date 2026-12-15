package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"google.golang.org/protobuf/proto"
)

// mediaMessenger is a logged-in messenger whose HTTP client answers from srv instead of the
// network, so fetch_media can be exercised end to end.
func mediaMessenger(t *testing.T, handler http.HandlerFunc) *Messenger {
	t.Helper()
	srv := httptest.NewServer(handler)
	t.Cleanup(srv.Close)
	m := newMessenger(zerolog.Nop(), newWriter(io.Discard), defaultSettings())
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cookies.UpdateValues(map[cookies.MetaCookieName]string{
		cookies.MetaCookieDatr: "test-datr",
		cookies.FBCookieCUser:  "123456789",
		cookies.FBCookieXS:     "test-xs-secret",
	})
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)
	m.cli.GetHTTP().SetTransportOverride(rewriteTransport{srv.URL})
	return m
}

// rewriteTransport sends every request to the test server, keeping path, query, and Host header.
type rewriteTransport struct{ base string }

func (rt rewriteTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	clone := req.Clone(req.Context())
	clone.Host = req.URL.Host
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

	_, werr := m.handle("fetch_media", fetchParams(t, "https://scontent.xx.fbcdn.net/a", dest, &limit))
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

	result, werr := m.handle("fetch_media", fetchParams(t, "https://scontent.xx.fbcdn.net/a", dest, &limit))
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

	_, werr := m.handle("fetch_media", fetchParams(t, "https://scontent.xx.fbcdn.net/a", dest, nil))
	if werr == nil {
		t.Fatal("truncated download was reported as success")
	}
	if _, err := os.Stat(dest); !os.IsNotExist(err) {
		t.Fatalf("truncated download left %s behind (stat err %v)", dest, err)
	}
}

// transportRef must reject any untrusted DirectPath that is not a relative path starting with "/".
func TestTransportRefRejectsURLDirectPath(t *testing.T) {
	cases := []struct {
		name       string
		directPath string
		wantAccept bool
	}{
		{"valid relative path", "/v/t62.7118-24/photo.enc", true},
		{"valid path with query", "/o1/v/t24/f2/m234/photo.enc?ccb=9-4&oh=abc", true},
		{"https URL", "https://evil.example/steal", false},
		{"http URL", "http://127.0.0.1:8080/internal", false},
		{"https Meta URL", "https://scontent.xx.fbcdn.net/v/photo.enc", false},
		{"protocol-relative URL", "//evil.example/steal", false},
		{"relative without leading slash", "v/t62.7118-24/photo.enc", false},
		{"empty path", "", false},
		{"backslash escape", `/\evil.example/steal`, false},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			transport := &waMediaTransport.WAMediaTransport{
				Integral: &waMediaTransport.WAMediaTransport_Integral{
					DirectPath:    proto.String(tc.directPath),
					MediaKey:      []byte("0123456789abcdef0123456789abcdef"),
					FileSHA256:    []byte("0123456789abcdef0123456789abcdef"),
					FileEncSHA256: []byte("0123456789abcdef0123456789abcdef"),
				},
			}
			ref := transportRef(whatsmeow.MediaImage, transport, 64, 64)
			if tc.wantAccept {
				if ref == nil {
					t.Fatalf("transportRef(%q) = nil, want MediaRef", tc.directPath)
				}
				decoded, err := decodeE2EEMediaRef(ref.RemoteRef)
				if err != nil {
					t.Fatalf("decodeE2EEMediaRef failed: %v", err)
				}
				if decoded.IsArchive {
					t.Fatalf("live transportRef set IsArchive = true")
				}
				if decoded.DirectPath != tc.directPath {
					t.Fatalf("DirectPath = %q, want %q", decoded.DirectPath, tc.directPath)
				}
			} else if ref != nil {
				t.Fatalf("transportRef(%q) = %+v, want nil", tc.directPath, ref)
			}
		})
	}
}

// mediaGet and fetchMedia must reject non-Meta hosts, plaintext HTTP, userinfo, non-443 ports,
// and IP literals without issuing any HTTP request or sending session cookies.
func TestMediaGetAndFetchMediaRejectUntrustedURLs(t *testing.T) {
	var hits atomic.Int32
	var sawCookie atomic.Bool
	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Header.Get("Cookie") != "" {
			sawCookie.Store(true)
		}
		_, _ = io.WriteString(w, "should-not-be-reached")
	})

	cases := []struct {
		name string
		url  string
	}{
		{"non-Meta host", "https://attacker.example/photo.jpg"},
		{"lookalike suffix dash", "https://evil-fbcdn.net/photo.jpg"},
		{"lookalike prefix subdomain", "https://fbcdn.net.evil.example/photo.jpg"},
		{"plaintext http on Meta CDN", "http://scontent.xx.fbcdn.net/photo.jpg"},
		{"userinfo in URL", "https://user:pass@scontent.xx.fbcdn.net/photo.jpg"},
		{"non-standard port", "https://scontent.xx.fbcdn.net:8443/photo.jpg"},
		{"loopback IPv4", "https://127.0.0.1/secret"},
		{"loopback IPv6", "https://[::1]/secret"},
		{"metadata IP", "http://169.254.169.254/latest/meta-data/"},
		{"private RFC1918 IP", "https://192.168.1.1/admin"},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if resp, werr := m.mediaGet(context.Background(), tc.url, "media"); werr == nil {
				resp.Body.Close()
				t.Fatalf("mediaGet(%q) succeeded, want rejection", tc.url)
			}
			dest := filepath.Join(t.TempDir(), "media.bin")
			if _, werr := m.handle("fetch_media", fetchParams(t, tc.url, dest, nil)); werr == nil {
				t.Fatalf("fetch_media(%q) succeeded, want rejection", tc.url)
			}
		})
	}

	if hits.Load() != 0 {
		t.Fatalf("rejected URLs still issued %d HTTP requests", hits.Load())
	}
	if sawCookie.Load() {
		t.Fatal("rejected URLs sent Cookie header to test server")
	}
}

// mediaGet must refuse a real non-Meta httptest.Server URL without sending any request or cookie.
func TestMediaGetNeverContactsNonMetaServer(t *testing.T) {
	var hits atomic.Int32
	var leakedCookie atomic.Bool
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Header.Get("Cookie") != "" {
			leakedCookie.Store(true)
		}
		_, _ = io.WriteString(w, "ok")
	}))
	defer srv.Close()

	m := newMessenger(zerolog.Nop(), newWriter(io.Discard), defaultSettings())
	m.cookies = &cookies.Cookies{Platform: types.MessengerLiteAndroid}
	m.cookies.UpdateValues(map[cookies.MetaCookieName]string{
		cookies.MetaCookieDatr: "test-datr",
		cookies.FBCookieCUser:  "123456789",
		cookies.FBCookieXS:     "test-xs-secret",
	})
	m.cli = defaultSettings().newMessagixClient(zerolog.Nop(), m.cookies)

	if resp, werr := m.mediaGet(context.Background(), srv.URL+"/steal", "media"); werr == nil {
		resp.Body.Close()
		t.Fatalf("mediaGet(%q) succeeded, want error", srv.URL)
	}
	if hits.Load() != 0 {
		t.Fatalf("non-Meta httptest.Server received %d requests, want 0", hits.Load())
	}
	if leakedCookie.Load() {
		t.Fatal("Cookie header leaked to non-Meta httptest.Server")
	}
}

// Session cookies must be attached only to authenticated Meta origins and omitted on public CDNs.
func TestMediaGetScopesCookiesByHost(t *testing.T) {
	cases := []struct {
		name       string
		url        string
		wantCookie bool
	}{
		{"public fbcdn", "https://scontent-sjc3-1.xx.fbcdn.net/v/photo.jpg", false},
		{"public whatsapp cdn", "https://mmg.whatsapp.net/v/t62.7118-24/photo.enc", false},
		{"public cdn.fbsbx.com", "https://cdn.fbsbx.com/v/doc.pdf", false},
		{"authenticated facebook.com", "https://www.facebook.com/attachments/123", true},
		{"authenticated messenger.com", "https://www.messenger.com/attachments/123", true},
		{"authenticated lookaside.fbsbx.com", "https://lookaside.fbsbx.com/file/123", true},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var gotCookie string
			m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
				gotCookie = r.Header.Get("Cookie")
				_, _ = io.WriteString(w, "ok")
			})
			resp, werr := m.mediaGet(context.Background(), tc.url, "media")
			if werr != nil {
				t.Fatalf("mediaGet(%q) failed: %v", tc.url, werr)
			}
			resp.Body.Close()

			hasCookie := strings.Contains(gotCookie, "xs=test-xs-secret")
			if hasCookie != tc.wantCookie {
				t.Fatalf("host %s: cookie present = %v (%q), want %v", tc.url, hasCookie, gotCookie, tc.wantCookie)
			}
		})
	}
}

// Redirects must re-validate every hop and strip Cookie/Authorization headers on host changes.
func TestMediaGetRedirectPolicy(t *testing.T) {
	t.Run("rejects redirect to non-Meta host", func(t *testing.T) {
		var sawEvil atomic.Bool
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			if r.Host == "evil.example" {
				sawEvil.Store(true)
				_, _ = io.WriteString(w, "pwned")
				return
			}
			http.Redirect(w, r, "https://evil.example/steal", http.StatusFound)
		})
		resp, werr := m.mediaGet(context.Background(), "https://www.facebook.com/att/1", "media")
		if werr == nil {
			resp.Body.Close()
			t.Fatal("redirect to non-Meta host succeeded")
		}
		if sawEvil.Load() {
			t.Fatal("client followed redirect to non-Meta host")
		}
	})

	t.Run("rejects redirect downgrade to http", func(t *testing.T) {
		var sawSecond atomic.Bool
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			if r.URL.Path == "/downgraded" {
				sawSecond.Store(true)
				_, _ = io.WriteString(w, "bad")
				return
			}
			http.Redirect(w, r, "http://scontent.xx.fbcdn.net/downgraded", http.StatusFound)
		})
		resp, werr := m.mediaGet(context.Background(), "https://www.facebook.com/att/1", "media")
		if werr == nil {
			resp.Body.Close()
			t.Fatal("redirect downgrade to http succeeded")
		}
		if sawSecond.Load() {
			t.Fatal("client followed http downgrade redirect")
		}
	})

	t.Run("strips Cookie on cross-host Meta redirect", func(t *testing.T) {
		var firstCookie, secondCookie string
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			switch r.URL.Path {
			case "/start":
				firstCookie = r.Header.Get("Cookie")
				http.Redirect(w, r, "https://scontent.xx.fbcdn.net/final", http.StatusFound)
			case "/final":
				secondCookie = r.Header.Get("Cookie")
				_, _ = io.WriteString(w, "media-bytes")
			default:
				http.NotFound(w, r)
			}
		})
		resp, werr := m.mediaGet(context.Background(), "https://www.facebook.com/start", "media")
		if werr != nil {
			t.Fatalf("allowlisted cross-host redirect failed: %v", werr)
		}
		resp.Body.Close()
		if !strings.Contains(firstCookie, "xs=test-xs-secret") {
			t.Fatalf("initial facebook.com request missing cookie: %q", firstCookie)
		}
		if secondCookie != "" {
			t.Fatalf("cross-host redirect to fbcdn.net leaked Cookie header: %q", secondCookie)
		}
	})
}

// checkPublicIP and safePublicDialContext must block loopback, private, link-local, multicast,
// unspecified and shared-space addresses at dial time.
func TestSafePublicDialerBlocksPrivateIPs(t *testing.T) {
	cases := []struct {
		addr    string
		wantErr bool
	}{
		{"127.0.0.1", true},
		{"::1", true},
		{"::ffff:127.0.0.1", true},
		{"10.0.0.1", true},
		{"172.16.0.1", true},
		{"192.168.1.1", true},
		{"::ffff:10.0.0.1", true},
		{"169.254.169.254", true},
		{"fe80::1", true},
		{"fc00::1", true},
		{"0.0.0.0", true},
		{"::", true},
		{"224.0.0.1", true},
		{"ff02::1", true},
		{"100.64.0.1", true},
		{"157.240.1.35", false},
		{"2a03:2880:f100:83:face:b00c:0:25de", false},
	}
	for _, tc := range cases {
		ip := netip.MustParseAddr(tc.addr)
		err := checkPublicIP(ip)
		if (err != nil) != tc.wantErr {
			t.Errorf("checkPublicIP(%s) err = %v, wantErr %v", tc.addr, err, tc.wantErr)
		}
	}

	// Verify actual TCP dialing to a local loopback listener is blocked before connect.
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		t.Error("loopback server was reached despite safePublicDialContext")
	}))
	defer srv.Close()

	addr := strings.TrimPrefix(srv.URL, "http://")
	conn, err := safePublicDialContext(context.Background(), "tcp", addr)
	if err == nil {
		conn.Close()
		t.Fatalf("safePublicDialContext(%q) succeeded, want loopback rejection", addr)
	}
	if !strings.Contains(err.Error(), "non-public IP") {
		t.Fatalf("safePublicDialContext(%q) error = %v, want non-public IP error", addr, err)
	}
}

// TestFetchMediaE2EEErrorCarriesNoResult pins that a failed encrypted download answers with the
// error alone. fetchE2EEMedia counts bytes in a uint64, and boxing its zero into the any result
// next to the error produced a frame with both set, which the host treats as a protocol break and
// restarts the sidecar over.
func TestFetchMediaE2EEErrorCarriesNoResult(t *testing.T) {
	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.WriteString(w, "unused")
	})
	key := []byte("0123456789abcdef0123456789abcdef")
	ref := encodeE2EEMediaRef(whatsmeow.MediaImage, "http://evil.example/photo.enc", key, key, key)
	dest := filepath.Join(t.TempDir(), "media.enc")

	result, werr := m.handle("fetch_media", fetchParams(t, ref, dest, nil))
	if werr == nil {
		t.Fatal("an invalid e2ee reference was accepted")
	}
	if result != nil {
		t.Fatalf("failed e2ee download also returned result %#v", result)
	}
	frame := responseFor(Request{Type: "request", ID: 3, Method: "fetch_media"}, result, werr, zerolog.Nop())
	if got := encodeFrame(t, frame); !strings.Contains(got, `"result":null`) {
		t.Fatalf("response frame carries a result next to its error: %s", got)
	}
}
