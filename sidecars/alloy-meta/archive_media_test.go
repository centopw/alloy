package main

import (
	"bytes"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"io"
	"math"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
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

func assertDirEmpty(t *testing.T, dir string) {
	t.Helper()
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatalf("read dir %s: %v", dir, err)
	}
	if len(entries) != 0 {
		names := make([]string, len(entries))
		for i, e := range entries {
			names[i] = e.Name()
		}
		t.Fatalf("expected %s to be empty, found %v", dir, names)
	}
}

func TestEncryptedMediaLimitOverflowGuard(t *testing.T) {
	if got := encryptedMediaLimit(100); got != 100+e2eeMediaOverhead {
		t.Fatalf("encryptedMediaLimit(100) = %d, want %d", got, 100+e2eeMediaOverhead)
	}
	if got := encryptedMediaLimit(math.MaxUint64); got != math.MaxUint64 {
		t.Fatalf("encryptedMediaLimit(MaxUint64) = %d, want MaxUint64", got)
	}
	if got := encryptedMediaLimit(math.MaxUint64 - 5); got != math.MaxUint64 {
		t.Fatalf("encryptedMediaLimit(MaxUint64-5) = %d, want MaxUint64", got)
	}
}

func TestArchiveE2EEMediaRejectsOversizedContentLength(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/oversized.enc"
	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := bytes.Repeat([]byte("a"), 256)
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	limit := uint64(64)
	encLimit := encryptedMediaLimit(limit)
	announced := encLimit + 1

	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Length", strconv.FormatUint(announced, 10))
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write(blob[:min(uint64(len(blob)), announced)])
	})

	destDir := t.TempDir()
	dest := filepath.Join(destDir, "photo.jpg")
	_, werr := m.handle("fetch_media",
		archiveMediaParams(t, archiveURL, "object-1", int(limit), key, fileHash, encHash, dest))
	if werr == nil {
		t.Fatal("oversized Content-Length archive download was accepted")
	}
	if werr.Type != "protocol" {
		t.Fatalf("oversized Content-Length error type = %q, want protocol (%s)", werr.Type, werr)
	}
	assertDirEmpty(t, destDir)
}

func TestArchiveE2EEMediaRejectsOversizedChunkedStream(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/chunked.enc"
	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := bytes.Repeat([]byte("b"), 256)
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	limit := uint64(64)
	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		// Flush immediately so net/http uses chunked transfer encoding with no Content-Length.
		w.WriteHeader(http.StatusOK)
		if f, ok := w.(http.Flusher); ok {
			f.Flush()
		}
		for offset := 0; offset < len(blob); offset += 16 {
			end := min(offset+16, len(blob))
			if _, err := w.Write(blob[offset:end]); err != nil {
				return
			}
			if f, ok := w.(http.Flusher); ok {
				f.Flush()
			}
		}
	})

	destDir := t.TempDir()
	dest := filepath.Join(destDir, "photo.jpg")
	_, werr := m.handle("fetch_media",
		archiveMediaParams(t, archiveURL, "object-1", int(limit), key, fileHash, encHash, dest))
	if werr == nil {
		t.Fatal("oversized chunked archive download was accepted")
	}
	if werr.Type != "protocol" {
		t.Fatalf("oversized chunked error type = %q, want protocol (%s)", werr.Type, werr)
	}
	assertDirEmpty(t, destDir)
}

func TestArchiveE2EEMediaPlaintextLimitWithPaddingAndMAC(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/sized.enc"
	key := bytes.Repeat([]byte{0x42}, 32)

	// Exact block-size multiple (64 bytes) triggers maximum 16-byte PKCS#7 padding + 10-byte MAC
	// (26 bytes total overhead). Setting SizeBytes to the plaintext length must succeed.
	for _, plainLen := range []int{64, 65} {
		t.Run("accepts plaintext at exact limit "+strconv.Itoa(plainLen), func(t *testing.T) {
			plaintext := bytes.Repeat([]byte("p"), plainLen)
			blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

			m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
				_, _ = w.Write(blob)
			})
			destDir := t.TempDir()
			dest := filepath.Join(destDir, "photo.jpg")
			result, werr := m.handle("fetch_media",
				archiveMediaParams(t, archiveURL, "object-1", plainLen, key, fileHash, encHash, dest))
			if werr != nil {
				t.Fatalf("archive fetch at exact plaintext limit %d failed: %s", plainLen, werr)
			}
			if written, ok := result.(uint64); !ok || written != uint64(plainLen) {
				t.Fatalf("archive fetch returned %#v, want %d", result, plainLen)
			}
			got, err := os.ReadFile(dest)
			if err != nil {
				t.Fatalf("read destination: %v", err)
			}
			if !bytes.Equal(got, plaintext) {
				t.Fatalf("decrypted content mismatch")
			}
			entries, err := os.ReadDir(destDir)
			if err != nil {
				t.Fatalf("read dest dir: %v", err)
			}
			if len(entries) != 1 || entries[0].Name() != "photo.jpg" {
				t.Fatalf("unexpected files in dest dir: %v", entries)
			}
		})
	}

	// Plaintext is 15 bytes (encrypted blob is 16 + 10 = 26 bytes). With SizeBytes=10, encLimit is
	// 10 + 26 = 36 bytes so the encrypted download completes, but the decrypted plaintext (15 > 10)
	// must still be rejected with a protocol error and leave no files behind.
	t.Run("rejects decrypted plaintext exceeding SizeBytes within padding slack", func(t *testing.T) {
		plaintext := bytes.Repeat([]byte("q"), 15)
		blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			_, _ = w.Write(blob)
		})
		destDir := t.TempDir()
		dest := filepath.Join(destDir, "photo.jpg")
		_, werr := m.handle("fetch_media",
			archiveMediaParams(t, archiveURL, "object-1", 10, key, fileHash, encHash, dest))
		if werr == nil {
			t.Fatal("plaintext exceeding SizeBytes within padding slack was accepted")
		}
		if werr.Type != "protocol" {
			t.Fatalf("error type = %q, want protocol (%s)", werr.Type, werr)
		}
		assertDirEmpty(t, destDir)
	})
}

func TestArchiveE2EEMediaCleansUpTempFilesOnFailure(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/fail.enc"
	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := []byte("temp file cleanup verification payload")
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	t.Run("tampered ciphertext leaves no temp files", func(t *testing.T) {
		tampered := bytes.Clone(blob)
		tampered[0] ^= 0x01
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			_, _ = w.Write(tampered)
		})
		destDir := t.TempDir()
		dest := filepath.Join(destDir, "photo.jpg")
		if _, werr := m.handle("fetch_media",
			archiveMediaParams(t, archiveURL, "object-1", len(plaintext), key, fileHash, encHash, dest)); werr == nil {
			t.Fatal("tampered blob was accepted")
		}
		assertDirEmpty(t, destDir)
	})

	t.Run("mid-stream disconnect leaves no temp files", func(t *testing.T) {
		m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
			w.Header().Set("Content-Length", strconv.Itoa(len(blob)*4))
			_, _ = w.Write(blob[:16])
			if f, ok := w.(http.Flusher); ok {
				f.Flush()
			}
			if h, ok := w.(http.Hijacker); ok {
				conn, _, err := h.Hijack()
				if err == nil {
					_ = conn.Close()
				}
			}
		})
		destDir := t.TempDir()
		dest := filepath.Join(destDir, "photo.jpg")
		if _, werr := m.handle("fetch_media",
			archiveMediaParams(t, archiveURL, "object-1", len(blob)*4, key, fileHash, encHash, dest)); werr == nil {
			t.Fatal("truncated archive download was accepted")
		}
		assertDirEmpty(t, destDir)
	})
}

func TestLimitedWhatsmeowFile(t *testing.T) {
	tmpFile, err := os.CreateTemp(t.TempDir(), "limited-*")
	if err != nil {
		t.Fatalf("create temp file: %v", err)
	}
	defer tmpFile.Close()

	limited := newLimitedWhatsmeowFile(tmpFile, 16)

	if n, err := limited.Write([]byte("0123456789")); err != nil || n != 10 {
		t.Fatalf("first Write = (%d, %v), want (10, nil)", n, err)
	}
	if n, err := limited.Write([]byte("abcdef")); err != nil || n != 6 {
		t.Fatalf("second Write at exact limit = (%d, %v), want (6, nil)", n, err)
	}
	if _, err := limited.Write([]byte("x")); !errors.Is(err, errE2EEMediaTooLarge) {
		t.Fatalf("Write past limit err = %v, want errE2EEMediaTooLarge", err)
	}
	info, err := limited.Stat()
	if err != nil {
		t.Fatalf("Stat failed: %v", err)
	}
	if info.Size() != 16 {
		t.Fatalf("file size = %d, want 16", info.Size())
	}

	// WriteAt within limit (as used by cbcutil.DecryptFile) succeeds; beyond limit fails.
	if n, err := limited.WriteAt([]byte("ABCDEF"), 10); err != nil || n != 6 {
		t.Fatalf("WriteAt within limit = (%d, %v), want (6, nil)", n, err)
	}
	if _, err := limited.WriteAt([]byte("XY"), 15); !errors.Is(err, errE2EEMediaTooLarge) {
		t.Fatalf("WriteAt past limit err = %v, want errE2EEMediaTooLarge", err)
	}
	if _, err := limited.WriteAt([]byte("X"), -1); !errors.Is(err, errE2EEMediaTooLarge) {
		t.Fatalf("WriteAt negative offset err = %v, want errE2EEMediaTooLarge", err)
	}

	// Seek(0, io.SeekStart) simulates a whatsmeow retry and resets the byte counter.
	if pos, err := limited.Seek(0, io.SeekStart); err != nil || pos != 0 {
		t.Fatalf("Seek(0, SeekStart) = (%d, %v), want (0, nil)", pos, err)
	}
	if n, err := limited.Write([]byte("0123456789abcdef")); err != nil || n != 16 {
		t.Fatalf("Write after Seek(0) = (%d, %v), want (16, nil)", n, err)
	}
	if _, err := limited.Write([]byte("!")); !errors.Is(err, errE2EEMediaTooLarge) {
		t.Fatalf("Write past limit after Seek(0) err = %v, want errE2EEMediaTooLarge", err)
	}

	// Truncate(0) also resets the byte counter.
	if err := limited.Truncate(0); err != nil {
		t.Fatalf("Truncate(0) failed: %v", err)
	}
	if _, err := limited.Seek(0, io.SeekStart); err != nil {
		t.Fatalf("Seek(0) after Truncate(0) failed: %v", err)
	}
	if n, err := limited.Write([]byte("0123456789abcdef")); err != nil || n != 16 {
		t.Fatalf("Write after Truncate(0) = (%d, %v), want (16, nil)", n, err)
	}
}

func TestArchiveE2EEMediaConstantMemoryAllocation(t *testing.T) {
	const archiveURL = "https://scontent.xx.fbcdn.net/v/t62.7118-24/large.enc"
	const payloadSize = 4 << 20 // 4 MiB

	key := bytes.Repeat([]byte{0x42}, 32)
	plaintext := make([]byte, payloadSize)
	for i := range plaintext {
		plaintext[i] = byte(i*31 + 7)
	}
	blob, fileHash, encHash := encryptMediaBlob(t, whatsmeow.MediaImage, key, plaintext)

	m := mediaMessenger(t, func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Length", strconv.Itoa(len(blob)))
		_, _ = io.Copy(w, bytes.NewReader(blob))
	})

	destDir := t.TempDir()
	// Warm up HTTP transport and goroutine pools once before measuring allocations.
	warmupDest := filepath.Join(destDir, "warmup.bin")
	params := archiveMediaParams(t, archiveURL, "object-large", payloadSize, key, fileHash, encHash, warmupDest)
	if _, werr := m.handle("fetch_media", params); werr != nil {
		t.Fatalf("warmup archive fetch failed: %s", werr)
	}

	dest := filepath.Join(destDir, "large.bin")
	params = archiveMediaParams(t, archiveURL, "object-large", payloadSize, key, fileHash, encHash, dest)

	runtime.GC()
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)

	result, werr := m.handle("fetch_media", params)
	runtime.ReadMemStats(&after)

	if werr != nil {
		t.Fatalf("large archive fetch failed: %s", werr)
	}
	if written, ok := result.(uint64); !ok || written != payloadSize {
		t.Fatalf("large archive fetch returned %#v, want %d", result, payloadSize)
	}
	got, err := os.ReadFile(dest)
	if err != nil {
		t.Fatalf("read large destination: %v", err)
	}
	if !bytes.Equal(got, plaintext) {
		t.Fatal("large decrypted archive blob does not match plaintext")
	}

	allocated := after.TotalAlloc - before.TotalAlloc
	const maxExpectedAlloc = 1 << 20 // 1 MiB ceiling for a 4 MiB download (streaming uses fixed 32 KiB buffers)
	if allocated > maxExpectedAlloc {
		t.Fatalf("fetch_media allocated %d bytes for a %d-byte archive blob (want <= %d bytes)",
			allocated, payloadSize, maxExpectedAlloc)
	}
}
