package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"

	"github.com/google/go-querystring/query"
	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

// uploadBoundaryPrefix is the boundary prefix messagix sends, kept so the request looks the same
// to the upload endpoint.
const uploadBoundaryPrefix = "----WebKitFormBoundary"

// maxUploadAttempts mirrors httpclient.MaxHTTPRetries for the streaming upload, where the retry
// loop is ours because messagix's only accepts an in-memory payload.
const maxUploadAttempts = 5

// uploadBackoff matches messagix's retry delay (attempt * 3 s, doubled for a 429). It is a var so
// tests can shrink it without changing what the sidecar does in production.
var uploadBackoff = func(attempt int) time.Duration { return time.Duration(attempt) * 3 * time.Second }

// multipartFileBody streams one file part instead of copying the whole file into the request
// buffer, which is what messagix's SendMercuryUploadRequest does. The head and trailer are tiny,
// so the body is the file itself and memory stays bounded however large the attachment is.
func multipartFileBody(src io.Reader, size int64, name, mime string) (io.Reader, int64, string) {
	boundary := uploadBoundaryPrefix + randomHex(16)
	var head bytes.Buffer
	fmt.Fprintf(&head, "--%s\r\n", boundary)
	fmt.Fprintf(&head, "Content-Disposition: form-data; name=\"farr\"; filename=\"%s\"\r\n", escapeQuoted(name))
	fmt.Fprintf(&head, "Content-Type: %s\r\n\r\n", mime)
	trailer := "\r\n--" + boundary + "--\r\n"
	body := io.MultiReader(bytes.NewReader(head.Bytes()), src, strings.NewReader(trailer))
	return body, int64(head.Len()) + size + int64(len(trailer)), "multipart/form-data; boundary=" + boundary
}

// escapeQuoted makes a filename safe inside a quoted multipart header parameter.
func escapeQuoted(value string) string {
	value = strings.ReplaceAll(value, `\`, `\\`)
	value = strings.ReplaceAll(value, `"`, `\"`)
	return strings.ReplaceAll(strings.ReplaceAll(value, "\r", ""), "\n", "")
}

func randomHex(n int) string {
	raw := make([]byte, (n+1)/2)
	if _, err := rand.Read(raw); err != nil {
		// crypto/rand does not fail in practice; a fixed suffix still keeps one request's
		// boundary unique.
		return strings.Repeat("0", n)
	}
	return hex.EncodeToString(raw)[:n]
}

// uploadURL builds the media upload endpoint with the query parameters messagix sends: the same
// HTTPQuery the websocket and GraphQL calls carry, so the request is not fingerprinted as a bot.
func uploadURL(cli *messagix.Client, threadKey int64) (string, string) {
	values, err := query.Values(cli.GetHTTP().NewHTTPQuery())
	if err != nil {
		return cli.GetEndpoint("media_upload"), cli.GetEndpoint("thread") + fmt.Sprint(threadKey) + "/"
	}
	return cli.GetEndpoint("media_upload") + values.Encode(),
		cli.GetEndpoint("thread") + fmt.Sprint(threadKey) + "/"
}

// uploadStatusError records the HTTP status of a refused upload so the retry loop can tell a
// permanent refusal (4xx other than 429) from a transient one (5xx). messagix returns every
// status under one ErrUnexpectedError, which carries no status for the decision.
type uploadStatusError struct {
	status int
	err    error
}

func (e *uploadStatusError) Error() string { return e.err.Error() }
func (e *uploadStatusError) Unwrap() error { return e.err }

// retryableUpload reports whether another attempt can plausibly succeed: transport failures,
// server errors, rate limiting, and malformed responses are retried (the upload endpoint answers
// 200 with a broken body now and then); a 4xx refusal is the server's final answer.
func retryableUpload(err error) bool {
	if err == nil {
		return false
	}
	if httpclient.IsPermanentRequestError(err) || errors.Is(err, types.ErrPleaseReloadPage) {
		return false
	}
	var statusErr *uploadStatusError
	if errors.As(err, &statusErr) {
		return statusErr.status >= 500
	}
	return true
}

// uploadProgressInterval bounds how often one streaming upload reports progress. The event is a
// UI hint, not accounting: at most one report per interval, plus the final one when the last
// byte of the file is read, keeps a fast link from flooding the NDJSON pipe.
const uploadProgressInterval = 250 * time.Millisecond

// countingReader reports how many file bytes the multipart body's reader has pulled so the send
// can stream upload progress. It wraps the file only: the multipart head and trailer are framing,
// so the reported total stays the file size the caller already knows.
type countingReader struct {
	r      io.Reader
	onRead func(n int)
}

func (c *countingReader) Read(p []byte) (int, error) {
	n, err := c.r.Read(p)
	if n > 0 && c.onRead != nil {
		c.onRead(n)
	}
	return n, err
}

// uploadProgress throttles one upload attempt's progress reports. A new reporter per attempt
// means a retried upload starts again from zero, which is what the host needs to show: the
// bytes read by the failed attempt never arrived at the endpoint.
type uploadProgress struct {
	emit  func(sent, total int64)
	total int64
	now   func() time.Time

	sent int64
	last time.Time
}

// start reports the attempt's zero point and anchors the throttle window. A retried upload
// restarts from 0 here, so the host sees the failed attempt's bytes discarded rather than a bar
// that appears to jump backwards mid-send.
func (p *uploadProgress) start() {
	if p == nil || p.emit == nil {
		return
	}
	p.sent = 0
	p.last = p.now()
	p.emit(0, p.total)
}

// add counts bytes read from the file and reports them, throttled to one event per interval;
// the read that reaches the last byte is always reported, so sent_bytes ends at total_bytes.
func (p *uploadProgress) add(n int) {
	if p == nil || p.emit == nil {
		return
	}
	p.sent += int64(n)
	if p.sent >= p.total {
		p.emit(p.sent, p.total)
		return
	}
	if now := p.now(); now.Sub(p.last) >= uploadProgressInterval {
		p.last = now
		p.emit(p.sent, p.total)
	}
}

// postMediaUpload sends one file to the upload endpoint, streaming the body from src. client is the
// account's own HTTP client, so proxy, cookies and the browser fingerprint still apply. progress,
// when non-nil, receives the file bytes each attempt has handed to the transport.
func postMediaUpload(
	ctx context.Context,
	client *http.Client,
	dest string,
	headers http.Header,
	name, mime string,
	src io.ReadSeeker,
	size int64,
	progress func(sent, total int64),
) (*types.MercuryUploadResponse, error) {
	var lastErr error
	for attempt := 1; attempt <= maxUploadAttempts; attempt++ {
		if _, err := src.Seek(0, io.SeekStart); err != nil {
			return nil, fmt.Errorf("rewind attachment: %w", err)
		}
		report := &uploadProgress{emit: progress, total: size, now: time.Now}
		report.start()
		body := &countingReader{r: src, onRead: report.add}
		resp, err := postMediaUploadOnce(ctx, client, dest, headers, name, mime, body, size)
		if err == nil {
			return resp, nil
		}
		lastErr = err
		if !retryableUpload(err) || ctx.Err() != nil {
			return nil, err
		}
		select {
		case <-time.After(uploadBackoff(attempt)):
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	return nil, lastErr
}

func postMediaUploadOnce(
	ctx context.Context,
	client *http.Client,
	dest string,
	headers http.Header,
	name, mime string,
	src io.Reader,
	size int64,
) (*types.MercuryUploadResponse, error) {
	body, length, contentType := multipartFileBody(src, size, name, mime)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, dest, body)
	if err != nil {
		return nil, fmt.Errorf("build upload request: %w", err)
	}
	req.ContentLength = length
	req.Header = headers
	req.Header.Set("content-type", contentType)
	resp, err := client.Do(req)
	if err != nil {
		return nil, fmt.Errorf("%w: %w", httpclient.ErrRequestFailed, err)
	}
	defer resp.Body.Close()
	respBody, readErr := io.ReadAll(resp.Body)
	if resp.StatusCode == http.StatusTooManyRequests {
		return nil, httpclient.ErrRateLimited
	}
	// The status decides before the body does: a 4xx whose body tears off mid-read is still the
	// server's final answer, and losing the status here would make the retry loop treat it as a
	// transient read failure.
	if resp.StatusCode >= 400 {
		return nil, &uploadStatusError{
			status: resp.StatusCode,
			err:    fmt.Errorf("%w %d", httpclient.ErrUnexpectedError, resp.StatusCode),
		}
	}
	if readErr != nil {
		return nil, fmt.Errorf("%w: %w", httpclient.ErrResponseReadFailed, readErr)
	}
	return parseMercuryUploadResponse(respBody)
}

// parseMercuryUploadResponse mirrors messagix's parser: the body may carry the anti-JSON prefix,
// errors are reported in the payload, and metadata is an array for images and an object for videos.
func parseMercuryUploadResponse(raw []byte) (*types.MercuryUploadResponse, error) {
	data := bytes.TrimPrefix(raw, httpclient.AntiJSPrefix)
	var resp types.MercuryUploadResponse
	if err := json.Unmarshal(data, &resp); err != nil {
		return nil, fmt.Errorf("parse upload response: %w", err)
	}
	if resp.ErrorCode != 0 {
		return nil, &resp.ErrorResponse
	}
	if strings.Contains(resp.Redirect, "/consent/") {
		return nil, fmt.Errorf("%w: consent required", httpclient.ErrConsentRequired)
	}
	if err := parseUploadMetadata(&resp); err != nil {
		return nil, err
	}
	return &resp, nil
}

func parseUploadMetadata(resp *types.MercuryUploadResponse) error {
	if len(resp.Payload.Metadata) == 0 {
		return fmt.Errorf("upload response had no metadata")
	}
	switch resp.Payload.Metadata[0] {
	case '[':
		var list []types.FileMetadata
		if err := json.Unmarshal(resp.Payload.Metadata, &list); err != nil {
			return fmt.Errorf("parse image metadata: %w", err)
		}
		if len(list) == 0 {
			return fmt.Errorf("upload response had empty image metadata")
		}
		resp.Payload.RealMetadata = &list[0]
	case '{':
		var byIndex map[string]types.FileMetadata
		if err := json.Unmarshal(resp.Payload.Metadata, &byIndex); err != nil {
			return fmt.Errorf("parse video metadata: %w", err)
		}
		first, ok := byIndex["0"]
		if !ok {
			return fmt.Errorf("upload response had no video metadata entry")
		}
		resp.Payload.RealMetadata = &first
	default:
		return fmt.Errorf("upload response had unrecognized metadata")
	}
	return nil
}

// isUploadRefusal reports a 4xx upload refusal, which the server will not change its mind about
// without new input; the host should treat it like a rejected attachment, not a retryable network
// fault.
func isUploadRefusal(err error) bool {
	var statusErr *uploadStatusError
	if !errors.As(err, &statusErr) {
		return false
	}
	return statusErr.status >= 400 && statusErr.status < 500 && statusErr.status != http.StatusTooManyRequests
}
