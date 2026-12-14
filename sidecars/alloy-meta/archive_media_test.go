package main

import (
	"bytes"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"testing"

	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/util/cbcutil"
	"go.mau.fi/whatsmeow/util/hkdfutil"
	"google.golang.org/protobuf/proto"
)

// mediaMACLength is the trailing HMAC every WhatsApp media blob carries.
const mediaMACLength = 10

// encryptMediaBlob encrypts plaintext exactly the way WhatsApp media is encrypted: the media key
// is expanded into an IV, an AES-CBC key and an HMAC key, and the ciphertext carries a trailing
// 10-byte HMAC over the IV and ciphertext. The archive's CDN serves this blob unchanged.
func encryptMediaBlob(t *testing.T, mediaType whatsmeow.MediaType, key, plaintext []byte) (blob, fileHash, encHash []byte) {
	t.Helper()
	expanded := hkdfutil.SHA256(key, nil, []byte(mediaType), 112)
	if len(expanded) != 112 {
		t.Fatalf("media keys = %d bytes, want 112", len(expanded))
	}
	iv, cipherKey, macKey := expanded[:16], expanded[16:48], expanded[48:80]
	ciphertext, err := cbcutil.Encrypt(cipherKey, iv, plaintext)
	if err != nil {
		t.Fatalf("encrypt media: %v", err)
	}
	digest := hmac.New(sha256.New, macKey)
	digest.Write(iv)
	digest.Write(ciphertext)
	blob = append(ciphertext, digest.Sum(nil)[:mediaMACLength]...)
	plaintextHash := sha256.Sum256(plaintext)
	encryptedHash := sha256.Sum256(blob)
	return blob, plaintextHash[:], encryptedHash[:]
}

// archiveImageMessage builds the image transport an archived page carries: the media path,
// key and hashes a live message has, plus the ancillary object id the page's attachment names.
func archiveImageMessage(t *testing.T, objectID string, encryptedSize int, key, fileHash, encHash []byte) *waConsumerApplication.ConsumerApplication_ImageMessage {
	t.Helper()
	transport := &waMediaTransport.ImageTransport{
		Integral: &waMediaTransport.ImageTransport_Integral{
			Transport: &waMediaTransport.WAMediaTransport{
				Integral: &waMediaTransport.WAMediaTransport_Integral{
					FileSHA256:    fileHash,
					MediaKey:      key,
					FileEncSHA256: encHash,
					DirectPath:    proto.String("/v/t62.7118-24/photo.enc"),
				},
				Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{
					ObjectID:   proto.String(objectID),
					Mimetype:   proto.String("image/jpeg"),
					FileLength: proto.Uint64(uint64(encryptedSize)),
				},
			},
		},
		Ancillary: &waMediaTransport.ImageTransport_Ancillary{
			Width:  proto.Uint32(64),
			Height: proto.Uint32(64),
		},
	}
	var message waConsumerApplication.ConsumerApplication_ImageMessage
	if err := message.Set(transport); err != nil {
		t.Fatalf("set image transport: %v", err)
	}
	return &message
}

// archiveMediaParams builds a fetch_media request from an archived page exactly as archiveRows
// maps it: the page's attachment URL names the download location and the transport keeps the
// e2ee key and hashes.
func archiveMediaParams(t *testing.T, archiveURL, objectID string, blobSize int, key, fileHash, encHash []byte, dest string) json.RawMessage {
	t.Helper()
	message := archiveImageMessage(t, objectID, blobSize, key, fileHash, encHash)
	urls := archiveAttachmentURLs([]securehistory.ArchiveAttachment{{ObjectID: objectID, URL: archiveURL}})
	media := archiveImageRef(message, urls)
	if media == nil {
		t.Fatal("archive image produced no media ref")
	}
	raw, err := json.Marshal(FetchMediaParams{Media: *media, DestPath: dest})
	if err != nil {
		t.Fatalf("marshal params: %v", err)
	}
	return raw
}

// An encrypted archive attachment carries the same key and hashes as a live one, so fetch_media
// must decrypt the blob the archive URL serves and write the plaintext. Served as-is the blob is
// ciphertext, which is why the webview showed nothing.
func TestArchiveE2EEMediaRoundTrip(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/photo.enc"
	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := []byte("\xff\xd8\xff the archive stores ciphertext, the host wants the picture")
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v/t62.7118-24/photo.enc" {
			t.Errorf("downloaded %q, want the archive attachment path", r.URL.Path)
		}
		if r.Header.Get("Cookie") != "" {
			t.Errorf("archive CDN request unexpectedly attached Cookie header: %q", r.Header.Get("Cookie"))
		}
		_, _ = w.Write(blob)
	})
	dest := filepath.Join(t.TempDir(), "photo.jpg")

	result, werr := m.handle("fetch_media",
		archiveMediaParams(t, archiveURL, "object-1", len(blob), key, fileHash, encHash, dest))
	if werr != nil {
		t.Fatalf("archive media fetch failed: %s", werr)
	}
	if written, ok := result.(uint64); !ok || written != uint64(len(plaintext)) {
		t.Fatalf("fetch returned %#v, want %d plaintext bytes", result, len(plaintext))
	}
	got, err := os.ReadFile(dest)
	if err != nil {
		t.Fatalf("read destination: %v", err)
	}
	if !bytes.Equal(got, plaintext) {
		t.Fatalf("wrote %d bytes that are not the plaintext (first bytes %x)", len(got), got[:min(8, len(got))])
	}
}

// A blob that does not verify is refused and leaves no file: a changed ciphertext fails the
// encrypted hash, a forged MAC fails authentication, and a mismatched plaintext hash fails the
// final check.
func TestArchiveE2EEMediaRejectsTamperedBlob(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/photo.enc"
	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := []byte("the picture the archive restored")
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	changed := bytes.Clone(blob)
	changed[0] ^= 0xff
	forged := bytes.Clone(blob)
	forged[len(forged)-1] ^= 0xff
	forgedHash := sha256.Sum256(forged)

	cases := []struct {
		name          string
		blob          []byte
		fileHash      []byte
		encryptedHash []byte
	}{
		{"ciphertext changed", changed, fileHash, encHash},
		{"mac forged", forged, fileHash, forgedHash[:]},
		{"plaintext hash mismatch", blob, bytes.Repeat([]byte{1}, 32), encHash},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
				_, _ = w.Write(tc.blob)
			})
			dest := filepath.Join(t.TempDir(), "photo.jpg")
			_, werr := m.handle("fetch_media",
				archiveMediaParams(t, archiveURL, "object-1", len(tc.blob), key, tc.fileHash, tc.encryptedHash, dest))
			if werr == nil {
				t.Fatal("tampered archive blob was accepted")
			}
			if _, err := os.Stat(dest); !os.IsNotExist(err) {
				t.Fatalf("tampered archive blob left %s behind (stat err %v)", dest, err)
			}
		})
	}
}

// Archive refs must carry IsArchive=true, refuse non-Meta URLs at download time, and keep legacy
// cached e2ee: refs (without IsArchive) working for allowlisted Meta HTTPS URLs while still
// rejecting untrusted URLs.
func TestArchiveE2EEMediaHostValidationAndLegacyRefs(t *testing.T) {
	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := []byte("cached archive payload")
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	t.Run("archiveTransportRef sets IsArchive", func(t *testing.T) {
		msg := archiveImageMessage(t, "object-1", len(blob), key, fileHash, encHash)
		urls := archiveAttachmentURLs([]securehistory.ArchiveAttachment{{
			ObjectID: "object-1",
			URL:      "https://scontent.xx.fbcdn.net/v/t62.7118-24/photo.enc",
		}})
		media := archiveImageRef(msg, urls)
		if media == nil {
			t.Fatal("archiveImageRef returned nil")
		}
		decoded, err := decodeE2EEMediaRef(media.RemoteRef)
		if err != nil {
			t.Fatalf("decodeE2EEMediaRef failed: %v", err)
		}
		if !decoded.IsArchive {
			t.Fatal("archiveImageRef did not set IsArchive = true")
		}
	})

	t.Run("rejects non-Meta archive URL without contacting server", func(t *testing.T) {
		var called bool
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			called = true
			_, _ = w.Write(blob)
		})
		dest := filepath.Join(t.TempDir(), "photo.jpg")
		_, werr := m.handle("fetch_media",
			archiveMediaParams(t, "https://evil.example/photo.enc", "object-1", len(blob), key, fileHash, encHash, dest))
		if werr == nil {
			t.Fatal("non-Meta archive URL was accepted")
		}
		if called {
			t.Fatal("non-Meta archive URL contacted test server")
		}
	})

	t.Run("legacy cached e2ee ref without IsArchive still validates URL", func(t *testing.T) {
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			_, _ = w.Write(blob)
		})

		// Allowed Meta CDN URL encoded without IsArchive (legacy cache format) succeeds.
		legacyAllowed := encodeE2EEMediaRef(whatsmeow.MediaImage, "https://scontent.xx.fbcdn.net/v/legacy.enc", key, fileHash, encHash)
		dest := filepath.Join(t.TempDir(), "legacy.jpg")
		result, werr := m.handle("fetch_media", fetchParams(t, legacyAllowed, dest, nil))
		if werr != nil {
			t.Fatalf("legacy allowlisted archive ref failed: %v", werr)
		}
		if written, ok := result.(uint64); !ok || written != uint64(len(plaintext)) {
			t.Fatalf("legacy ref wrote %#v, want %d", result, len(plaintext))
		}

		// Untrusted URL encoded without IsArchive is still rejected.
		legacyUntrusted := encodeE2EEMediaRef(whatsmeow.MediaImage, "https://evil.example/legacy.enc", key, fileHash, encHash)
		if _, werr := m.handle("fetch_media", fetchParams(t, legacyUntrusted, filepath.Join(t.TempDir(), "bad.jpg"), nil)); werr == nil {
			t.Fatal("legacy untrusted e2ee ref was accepted")
		}
	})
}
