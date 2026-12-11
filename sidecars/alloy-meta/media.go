package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
)

// maxFetchBytes is the ceiling for one download whose size the host did not announce.
const maxFetchBytes = 512 << 20

// mediaLimit is how many bytes fetch_media accepts for one download: the size the host announced
// when it knows it, otherwise the fixed ceiling. The opaque ref never says how big the file is, so
// the host's MediaRef.size_bytes is the only trustworthy expectation.
func mediaLimit(media MediaRef) uint64 {
	if media.SizeBytes != nil && *media.SizeBytes > 0 {
		return *media.SizeBytes
	}
	return maxFetchBytes
}

// removePartial deletes a download that failed, so a truncated file is never left where the host
// expects a complete one.
func removePartial(path string) {
	_ = os.Remove(path)
}

// isHTTPURL reports whether ref points at a full HTTP URL rather than a host-relative media path:
// a plain attachment carries its URL, and an encrypted archive hands out the CDN URL of the
// encrypted blob, while a live WhatsApp download builds its URL from a media host and a path.
func isHTTPURL(ref string) bool {
	return strings.HasPrefix(ref, "https://") || strings.HasPrefix(ref, "http://")
}

// mediaGet performs the authenticated GET both download paths share: the session's headers, the
// accept header, and the 2xx check. subject names the download in the error text so a fetch_media
// failure stays distinguishable from an archive blob failure. The caller closes resp.Body on
// success; on a non-2xx status the body is closed here before the error is returned.
func (m *Messenger) mediaGet(ctx context.Context, url, subject string) (*http.Response, *WireError) {
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return nil, errInvalidInput(subject + " reference is not a valid URL: " + err.Error())
	}
	headers := cli.GetHTTP().BuildHeaders(true, false)
	headers.Set("accept", "*/*")
	req.Header = headers
	resp, err := cli.GetHTTP().HTTP.Do(req)
	if err != nil {
		return nil, errNetwork(err.Error())
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		resp.Body.Close()
		return nil, errNetwork(fmt.Sprintf("%s download returned HTTP %d", subject, resp.StatusCode))
	}
	return resp, nil
}

// fetchMedia writes one attachment to dest_path and returns the bytes written. Plain
// Messenger attachments are HTTP URLs; encrypted ones carry the media keys in remote_ref.
func (m *Messenger) fetchMedia(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p FetchMediaParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("fetch_media params: " + err.Error())
	}
	if strings.TrimSpace(p.DestPath) == "" {
		return nil, errInvalidInput("dest_path must not be empty")
	}
	if p.Media.RemoteRef == "" {
		return nil, errInvalidInput("media has no remote reference")
	}
	if strings.HasPrefix(p.Media.RemoteRef, e2eeRefPrefix) {
		ref, err := decodeE2EEMediaRef(p.Media.RemoteRef)
		if err != nil {
			return nil, errInvalidInput(err.Error())
		}
		return m.fetchE2EEMedia(ctx, ref, p.DestPath)
	}
	if !isHTTPURL(p.Media.RemoteRef) {
		return nil, errInvalidInput("media reference is not a URL")
	}
	resp, werr := m.mediaGet(ctx, p.Media.RemoteRef, "media")
	if werr != nil {
		return nil, werr
	}
	defer resp.Body.Close()
	limit := mediaLimit(p.Media)
	if resp.ContentLength > int64(limit) {
		return nil, errProtocol(fmt.Sprintf("media download is %d bytes; the accepted limit is %d",
			resp.ContentLength, limit))
	}

	file, err := os.Create(p.DestPath)
	if err != nil {
		return nil, errInvalidInput(fmt.Sprintf("cannot create %q: %v", p.DestPath, err))
	}
	written, copyErr := io.Copy(file, io.LimitReader(resp.Body, int64(limit)+1))
	closeErr := file.Close()
	if copyErr != nil {
		removePartial(p.DestPath)
		return nil, errNetwork(fmt.Sprintf("media download failed: %v", copyErr))
	}
	if closeErr != nil {
		removePartial(p.DestPath)
		return nil, errInvalidInput(fmt.Sprintf("cannot finish writing %q: %v", p.DestPath, closeErr))
	}
	if uint64(written) > limit {
		removePartial(p.DestPath)
		return nil, errProtocol(fmt.Sprintf("media download exceeds the accepted limit of %d bytes", limit))
	}
	return uint64(written), nil
}

// writeMediaFile writes downloaded bytes to dest_path, mapping filesystem failures to
// InvalidInput as the connector contract requires.
func writeMediaFile(destPath string, data []byte) *WireError {
	file, err := os.Create(destPath)
	if err != nil {
		return errInvalidInput(fmt.Sprintf("cannot create %q: %v", destPath, err))
	}
	if _, err := file.Write(data); err != nil {
		_ = file.Close()
		return errInvalidInput(fmt.Sprintf("cannot write %q: %v", destPath, err))
	}
	if err := file.Close(); err != nil {
		return errInvalidInput(fmt.Sprintf("cannot finish writing %q: %v", destPath, err))
	}
	return nil
}
