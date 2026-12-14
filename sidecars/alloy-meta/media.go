package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"strings"
	"syscall"
	"time"
)

// maxFetchBytes is the ceiling for one download whose size the host did not announce.
const maxFetchBytes = 512 << 20

// maxMediaRedirects bounds how many HTTP redirects a single media fetch will follow.
const maxMediaRedirects = 5

// allowedMediaDomains lists the Meta domains permitted for media downloads.
var allowedMediaDomains = []string{
	"fbcdn.net",
	"fbsbx.com",
	"facebook.com",
	"messenger.com",
	"whatsapp.net",
}

// nonPublicPrefixes covers address ranges that netip.Addr's standard predicates do not reject on
// their own (RFC 6598 shared address space and RFC 1122 "this network").
var nonPublicPrefixes = []netip.Prefix{
	netip.MustParsePrefix("0.0.0.0/8"),
	netip.MustParsePrefix("100.64.0.0/10"),
}

// safePublicDialer is the TCP dialer used for direct connections (when no user-configured proxy is
// active): Control runs after DNS resolution and before connect(2), blocking loopback, private,
// link-local, multicast and unspecified addresses.
var safePublicDialer = &net.Dialer{
	Timeout:   30 * time.Second,
	KeepAlive: 30 * time.Second,
	Control:   rejectPrivateControl,
}

func safePublicDialContext(ctx context.Context, network, addr string) (net.Conn, error) {
	return safePublicDialer.DialContext(ctx, network, addr)
}

func rejectPrivateControl(_, address string, _ syscall.RawConn) error {
	host, _, err := net.SplitHostPort(address)
	if err != nil {
		return fmt.Errorf("invalid dial address %q: %w", address, err)
	}
	ip, err := netip.ParseAddr(host)
	if err != nil {
		return fmt.Errorf("non-IP dial address %q: %w", address, err)
	}
	return checkPublicIP(ip)
}

// checkPublicIP rejects addresses that must never be dialed directly by a media download.
func checkPublicIP(ip netip.Addr) error {
	ip = ip.Unmap()
	if !ip.IsValid() {
		return errors.New("refusing to dial invalid IP address")
	}
	if ip.IsLoopback() || ip.IsPrivate() || ip.IsLinkLocalUnicast() ||
		ip.IsLinkLocalMulticast() || ip.IsInterfaceLocalMulticast() ||
		ip.IsMulticast() || ip.IsUnspecified() {
		return fmt.Errorf("refusing to dial non-public IP address %s", ip)
	}
	for _, prefix := range nonPublicPrefixes {
		if prefix.Contains(ip) {
			return fmt.Errorf("refusing to dial non-public IP address %s", ip)
		}
	}
	return nil
}

func normalizeHost(host string) string {
	return strings.ToLower(strings.TrimSuffix(strings.TrimSpace(host), "."))
}

func hostMatchesDomain(host, domain string) bool {
	return host == domain || strings.HasSuffix(host, "."+domain)
}

// validateMediaURL enforces that a media download targets an allowlisted Meta HTTPS host with no
// userinfo and no non-standard port.
func validateMediaURL(rawURL string) (*url.URL, error) {
	u, err := url.Parse(rawURL)
	if err != nil {
		return nil, fmt.Errorf("invalid URL: %w", err)
	}
	if !strings.EqualFold(u.Scheme, "https") {
		return nil, fmt.Errorf("unsupported URL scheme %q (only https is allowed)", u.Scheme)
	}
	if u.User != nil {
		return nil, errors.New("URL must not contain userinfo")
	}
	host := normalizeHost(u.Hostname())
	if host == "" {
		return nil, errors.New("URL has no host")
	}
	if net.ParseIP(host) != nil {
		return nil, fmt.Errorf("URL host %q must not be an IP literal", host)
	}
	if port := u.Port(); port != "" && port != "443" {
		return nil, fmt.Errorf("unsupported port %q (only 443 is allowed)", port)
	}
	for _, domain := range allowedMediaDomains {
		if hostMatchesDomain(host, domain) {
			return u, nil
		}
	}
	return nil, fmt.Errorf("host %q is not an allowed Meta media host", host)
}

// mediaRequiresCookies reports whether a validated Meta host requires authenticated session
// cookies. Public signed-URL CDNs (fbcdn.net, whatsapp.net, cdn.fbsbx.com) do not receive cookies.
func mediaRequiresCookies(host string) bool {
	host = normalizeHost(host)
	return hostMatchesDomain(host, "facebook.com") ||
		hostMatchesDomain(host, "messenger.com") ||
		host == "lookaside.fbsbx.com"
}

// mediaCheckRedirect re-validates every redirect target against validateMediaURL and strips
// Cookie and Authorization headers whenever the host changes or the target does not need cookies.
func mediaCheckRedirect(req *http.Request, via []*http.Request) error {
	if len(via) >= maxMediaRedirects {
		return fmt.Errorf("stopped after %d redirects", maxMediaRedirects)
	}
	validated, err := validateMediaURL(req.URL.String())
	if err != nil {
		return fmt.Errorf("redirect target rejected: %w", err)
	}
	nextHost := normalizeHost(validated.Hostname())
	if len(via) > 0 {
		prevHost := normalizeHost(via[len(via)-1].URL.Hostname())
		if prevHost != nextHost {
			req.Header.Del("Cookie")
			req.Header.Del("Authorization")
		}
	}
	if !mediaRequiresCookies(nextHost) {
		req.Header.Del("Cookie")
		req.Header.Del("Authorization")
	}
	return nil
}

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
	lower := strings.ToLower(ref)
	return strings.HasPrefix(lower, "https://") || strings.HasPrefix(lower, "http://")
}

// mediaGet performs the GET both download paths share after validating the destination URL:
// HTTPS-only Meta hosts, scoped session cookies, redirect re-validation, the accept header, and
// the 2xx check. subject names the download in the error text so a fetch_media failure stays
// distinguishable from an archive blob failure. The caller closes resp.Body on success; on a
// non-2xx status the body is closed here before the error is returned.
func (m *Messenger) mediaGet(ctx context.Context, rawURL, subject string) (*http.Response, *WireError) {
	parsed, err := validateMediaURL(rawURL)
	if err != nil {
		return nil, errInvalidInput(subject + " reference is not an allowed URL: " + err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, parsed.String(), nil)
	if err != nil {
		return nil, errInvalidInput(subject + " reference is not a valid URL: " + err.Error())
	}
	headers := cli.GetHTTP().BuildHeaders(mediaRequiresCookies(parsed.Hostname()), false)
	headers.Set("accept", "*/*")
	req.Header = headers

	httpClient := *cli.GetHTTP().HTTP
	httpClient.CheckRedirect = mediaCheckRedirect

	resp, err := httpClient.Do(req)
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
