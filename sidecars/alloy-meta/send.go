package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	waTypes "go.mau.fi/whatsmeow/types"
	xwebp "golang.org/x/image/webp"
)

func (m *Messenger) requireClient() (*messagix.Client, *WireError) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.cli == nil || m.loggedOut {
		return nil, errUnauthorized()
	}
	return m.cli, nil
}

func (m *Messenger) sendMessage(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p SendParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("send params: " + err.Error())
	}
	msg := p.Message
	if strings.TrimSpace(msg.TxnID) == "" {
		return nil, errInvalidInput("txn_id must not be empty")
	}
	if msg.Sticker != nil {
		key, jid, isE2EE, err := parseChatID(msg.RemoteChatID)
		if err != nil {
			return nil, errInvalidInput(err.Error())
		}
		cli, werr := m.requireClient()
		if werr != nil {
			return nil, werr
		}
		return m.sendSticker(ctx, cli, msg, key, jid, isE2EE)
	}
	body := ""
	if msg.Body != nil {
		body = *msg.Body
	}
	if body == "" && msg.Attachment == nil {
		return nil, errInvalidInput("message needs a body or an attachment")
	}
	key, jid, isE2EE, err := parseChatID(msg.RemoteChatID)
	if err != nil {
		return nil, errInvalidInput(err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	if isE2EE {
		return m.sendE2EE(ctx, cli, msg, jid)
	}
	return m.sendMeta(ctx, cli, msg, key, body)
}

type stickerForm int

const (
	formNone stickerForm = iota
	formCatalogue
	formE2EEAnimated
	formE2EEStatic
	formPhoto
)

func nonEmptyPath(att *LocalAttachment) string {
	if att == nil || strings.TrimSpace(att.Path) == "" {
		return ""
	}
	return att.Path
}

// chooseStickerTarget picks the form and the exact attachment (or catalogue id) in one place so
// the send path never re-selects a different file than the form decision named.
func chooseStickerTarget(s *OutgoingSticker, isE2EE bool) (form stickerForm, att *LocalAttachment, target string) {
	if s == nil {
		return formNone, nil, ""
	}
	if isE2EE {
		if nonEmptyPath(s.AnimatedWebP) != "" {
			return formE2EEAnimated, s.AnimatedWebP, s.AnimatedWebP.Path
		}
		if nonEmptyPath(s.File) != "" {
			return formE2EEStatic, s.File, s.File.Path
		}
		if nonEmptyPath(s.Still) != "" {
			return formE2EEStatic, s.Still, s.Still.Path
		}
		return formNone, nil, ""
	}
	if s.CatalogueID != nil {
		if id := strings.TrimSpace(*s.CatalogueID); id != "" {
			return formCatalogue, nil, id
		}
	}
	if nonEmptyPath(s.Still) != "" {
		return formPhoto, s.Still, s.Still.Path
	}
	if nonEmptyPath(s.File) != "" {
		return formPhoto, s.File, s.File.Path
	}
	return formNone, nil, ""
}

// chooseStickerForm picks the best form for a sticker based on whether the chat is encrypted.
func chooseStickerForm(s *OutgoingSticker, isE2EE bool) (form stickerForm, path string) {
	form, _, path = chooseStickerTarget(s, isE2EE)
	return form, path
}

// inspectStickerFile validates a local sticker file before upload: it must exist, be a non-empty
// regular file within maxUploadBytes, sniff via http.DetectContentType on its first 512 bytes as
// a supported image type, and pass a structural/decode check so truncated or mislabelled files
// fail cleanly with errInvalidInput. It returns the detected MIME and real pixel dimensions.
func inspectStickerFile(path string) (mime string, width, height uint32, werr *WireError) {
	info, werr := attachmentInfo(path)
	if werr != nil {
		return "", 0, 0, werr
	}
	if info.Size() == 0 {
		return "", 0, 0, errInvalidInput(fmt.Sprintf("sticker file %q is empty", path))
	}
	file, err := os.Open(path)
	if err != nil {
		return "", 0, 0, errInvalidInput(fmt.Sprintf("sticker file %q: %v", path, err))
	}
	defer file.Close()

	sniff := make([]byte, 512)
	n, readErr := io.ReadFull(file, sniff)
	if readErr != nil && readErr != io.ErrUnexpectedEOF {
		return "", 0, 0, errInvalidInput(fmt.Sprintf("sticker file %q: %v", path, readErr))
	}
	mime = http.DetectContentType(sniff[:n])
	switch mime {
	case "image/webp":
		w, h, err := parseWebPSticker(file, info.Size())
		if err != nil {
			return "", 0, 0, errInvalidInput(fmt.Sprintf("sticker file %q: %v", path, err))
		}
		return mime, w, h, nil
	case "image/png", "image/jpeg", "image/gif":
		w, h, err := validateStdImage(file)
		if err != nil {
			return "", 0, 0, errInvalidInput(fmt.Sprintf("sticker file %q: %v", path, err))
		}
		return mime, w, h, nil
	default:
		return "", 0, 0, errInvalidInput(fmt.Sprintf("sticker file %q has unsupported media type %q", path, mime))
	}
}

// maxStickerDimension is the largest accepted sticker edge in either direction.
const maxStickerDimension = 512

func checkStickerDimensions(width, height uint32) error {
	if width == 0 || height == 0 {
		return fmt.Errorf("invalid image dimensions %dx%d", width, height)
	}
	if width > maxStickerDimension || height > maxStickerDimension {
		return fmt.Errorf("image is %dx%d, larger than %dx%d", width, height, maxStickerDimension, maxStickerDimension)
	}
	return nil
}

// parseWebPSticker validates the RIFF/WEBP container and every image payload with bounded reads:
// headers and frame chunks are parsed structurally, VP8 partition sizes are range-checked, and
// VP8X/ANMF containers must carry a real VP8/VP8L frame rather than a bare header. The whole file
// is never loaded into memory.
func parseWebPSticker(file *os.File, fileSize int64) (uint32, uint32, error) {
	if fileSize < 20 {
		return 0, 0, fmt.Errorf("truncated WebP file")
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, 0, err
	}
	var hdr [12]byte
	if _, err := io.ReadFull(file, hdr[:]); err != nil {
		return 0, 0, fmt.Errorf("truncated WebP header: %w", err)
	}
	if string(hdr[0:4]) != "RIFF" || string(hdr[8:12]) != "WEBP" {
		return 0, 0, fmt.Errorf("invalid WebP RIFF header")
	}
	riffSize := uint64(binary.LittleEndian.Uint32(hdr[4:8]))
	if riffSize < 12 {
		return 0, 0, fmt.Errorf("truncated WebP container")
	}
	riffEnd := uint64(8) + riffSize
	if uint64(fileSize) < riffEnd {
		return 0, 0, fmt.Errorf("truncated WebP file: expected %d bytes, got %d", riffEnd, fileSize)
	}

	var width, height uint32
	extended := false
	animation := false
	sawAnim := false
	imageCount := 0
	frameCount := 0
	pendingAlpha := false
	first := true
	offset := uint64(12)
	for offset < riffEnd {
		fourcc, chunkSize, payloadOffset, payloadEnd, err := webPChunkAt(file, offset, riffEnd)
		if err != nil {
			return 0, 0, err
		}
		switch {
		case first:
			first = false
			switch fourcc {
			case "VP8X":
				if chunkSize < 10 {
					return 0, 0, fmt.Errorf("truncated VP8X chunk")
				}
				var vp8x [10]byte
				if _, err := file.ReadAt(vp8x[:], int64(payloadOffset)); err != nil {
					return 0, 0, fmt.Errorf("truncated VP8X header: %w", err)
				}
				if vp8x[0]&0x02 != 0 {
					animation = true
				}
				width = (uint32(vp8x[4]) | uint32(vp8x[5])<<8 | uint32(vp8x[6])<<16) + 1
				height = (uint32(vp8x[7]) | uint32(vp8x[8])<<8 | uint32(vp8x[9])<<16) + 1
				if err := checkStickerDimensions(width, height); err != nil {
					return 0, 0, err
				}
				extended = true
			case "VP8 ":
				w, h, err := webPVP8Dimensions(file, payloadOffset, chunkSize)
				if err != nil {
					return 0, 0, err
				}
				width, height = w, h
				imageCount++
			case "VP8L":
				w, h, err := webPVP8LDimensions(file, payloadOffset, chunkSize)
				if err != nil {
					return 0, 0, err
				}
				width, height = w, h
				imageCount++
			default:
				return 0, 0, fmt.Errorf("unsupported WebP chunk %q", fourcc)
			}
		case !extended:
			return 0, 0, fmt.Errorf("unexpected WebP chunk %q in simple file", fourcc)
		default:
			switch fourcc {
			case "VP8X":
				return 0, 0, fmt.Errorf("duplicate VP8X chunk")
			case "VP8 ":
				if pendingAlpha {
					pendingAlpha = false
				}
				if animation {
					return 0, 0, fmt.Errorf("still VP8 chunk in animated WebP")
				}
				w, h, err := webPVP8Dimensions(file, payloadOffset, chunkSize)
				if err != nil {
					return 0, 0, err
				}
				if w > width || h > height {
					return 0, 0, fmt.Errorf("VP8 frame %dx%d exceeds canvas %dx%d", w, h, width, height)
				}
				imageCount++
			case "VP8L":
				if pendingAlpha {
					return 0, 0, fmt.Errorf("ALPH chunk before lossless VP8L image")
				}
				if animation {
					return 0, 0, fmt.Errorf("still VP8L chunk in animated WebP")
				}
				w, h, err := webPVP8LDimensions(file, payloadOffset, chunkSize)
				if err != nil {
					return 0, 0, err
				}
				if w > width || h > height {
					return 0, 0, fmt.Errorf("VP8L frame %dx%d exceeds canvas %dx%d", w, h, width, height)
				}
				imageCount++
			case "ALPH":
				if animation || pendingAlpha || chunkSize == 0 {
					return 0, 0, fmt.Errorf("invalid ALPH chunk")
				}
				pendingAlpha = true
			case "ANIM":
				if !animation || chunkSize < 6 {
					return 0, 0, fmt.Errorf("invalid ANIM chunk")
				}
				sawAnim = true
			case "ANMF":
				if !animation {
					return 0, 0, fmt.Errorf("ANMF chunk in non-animated WebP")
				}
				if err := validateANMFFrame(file, payloadOffset, chunkSize, width, height); err != nil {
					return 0, 0, err
				}
				frameCount++
			case "ICCP", "EXIF", "XMP ":
				// Metadata chunks carry no pixels.
			default:
				return 0, 0, fmt.Errorf("unsupported WebP chunk %q", fourcc)
			}
		}
		offset = payloadEnd + (chunkSize & 1)
	}
	if pendingAlpha {
		return 0, 0, fmt.Errorf("ALPH chunk without a following VP8 image")
	}
	if !extended {
		if imageCount != 1 {
			return 0, 0, fmt.Errorf("incomplete WebP image")
		}
		if err := decodeStaticWebP(file, riffEnd, width, height); err != nil {
			return 0, 0, err
		}
		return width, height, nil
	}
	if animation {
		if !sawAnim || frameCount == 0 || imageCount != 0 {
			return 0, 0, fmt.Errorf("animated WebP has no frames")
		}
	} else {
		if imageCount != 1 || frameCount != 0 {
			return 0, 0, fmt.Errorf("incomplete WebP image")
		}
		if err := decodeStaticWebP(file, riffEnd, width, height); err != nil {
			return 0, 0, err
		}
	}
	if err := checkStickerDimensions(width, height); err != nil {
		return 0, 0, err
	}
	return width, height, nil
}

// webPChunkAt reads one RIFF chunk header at offset and bounds its payload inside limit.
func webPChunkAt(file *os.File, offset, limit uint64) (fourcc string, size, payloadOffset, payloadEnd uint64, err error) {
	if offset+8 > limit {
		return "", 0, 0, 0, fmt.Errorf("truncated WebP chunk header")
	}
	var ch [8]byte
	if _, err := file.ReadAt(ch[:], int64(offset)); err != nil {
		return "", 0, 0, 0, fmt.Errorf("truncated WebP chunk header: %w", err)
	}
	fourcc = string(ch[0:4])
	size = uint64(binary.LittleEndian.Uint32(ch[4:8]))
	payloadOffset = offset + 8
	payloadEnd = payloadOffset + size
	if payloadEnd > limit {
		return "", 0, 0, 0, fmt.Errorf("truncated WebP %q chunk", fourcc)
	}
	return fourcc, size, payloadOffset, payloadEnd, nil
}

// webPVP8Dimensions reads a lossy VP8 keyframe header and checks its dimensions before any
// pixel allocation. The actual bitstream is validated by decodeStaticWebP / validateANMFFrame.
func webPVP8Dimensions(file *os.File, offset, size uint64) (uint32, uint32, error) {
	if size < 10 {
		return 0, 0, fmt.Errorf("truncated VP8 chunk")
	}
	var vp8 [10]byte
	if _, err := file.ReadAt(vp8[:], int64(offset)); err != nil {
		return 0, 0, fmt.Errorf("truncated VP8 header: %w", err)
	}
	if vp8[0]&1 != 0 {
		return 0, 0, fmt.Errorf("VP8 chunk is not a keyframe")
	}
	if vp8[3] != 0x9d || vp8[4] != 0x01 || vp8[5] != 0x2a {
		return 0, 0, fmt.Errorf("corrupt VP8 frame header")
	}
	width := uint32(binary.LittleEndian.Uint16(vp8[6:8]) & 0x3fff)
	height := uint32(binary.LittleEndian.Uint16(vp8[8:10]) & 0x3fff)
	if err := checkStickerDimensions(width, height); err != nil {
		return 0, 0, err
	}
	return width, height, nil
}

// webPVP8LDimensions reads a lossless VP8L header and checks its dimensions before decoding.
func webPVP8LDimensions(file *os.File, offset, size uint64) (uint32, uint32, error) {
	if size < 5 {
		return 0, 0, fmt.Errorf("truncated VP8L chunk")
	}
	var vp8l [5]byte
	if _, err := file.ReadAt(vp8l[:], int64(offset)); err != nil {
		return 0, 0, fmt.Errorf("truncated VP8L header: %w", err)
	}
	if vp8l[0] != 0x2f {
		return 0, 0, fmt.Errorf("corrupt VP8L signature")
	}
	bits := binary.LittleEndian.Uint32(vp8l[1:5])
	width := (bits & 0x3fff) + 1
	height := ((bits >> 14) & 0x3fff) + 1
	if err := checkStickerDimensions(width, height); err != nil {
		return 0, 0, err
	}
	return width, height, nil
}

// decodeStaticWebP fully decodes a still WebP whose header dimensions were already bounded.
func decodeStaticWebP(file *os.File, riffEnd uint64, wantW, wantH uint32) error {
	img, err := xwebp.Decode(io.NewSectionReader(file, 0, int64(riffEnd)))
	if err != nil {
		return fmt.Errorf("corrupt WebP pixel data: %w", err)
	}
	bounds := img.Bounds()
	if err := checkStickerDimensions(uint32(bounds.Dx()), uint32(bounds.Dy())); err != nil {
		return err
	}
	if uint32(bounds.Dx()) != wantW || uint32(bounds.Dy()) != wantH {
		return fmt.Errorf("decoded WebP dimensions do not match header")
	}
	return nil
}

// validateANMFFrame validates one animated frame: its 16-byte header must fit the bounded canvas,
// its payload must contain one VP8/VP8L image (optionally preceded by ALPH), and that frame is
// decoded as a synthetic still WebP so corrupt frame pixels are rejected exactly like stills.
func validateANMFFrame(file *os.File, offset, size uint64, canvasW, canvasH uint32) error {
	if size < 16+8 {
		return fmt.Errorf("truncated ANMF frame")
	}
	var frame [16]byte
	if _, err := file.ReadAt(frame[:], int64(offset)); err != nil {
		return fmt.Errorf("truncated ANMF header: %w", err)
	}
	frameX := uint64(frame[0]) | uint64(frame[1])<<8 | uint64(frame[2])<<16
	frameY := uint64(frame[3]) | uint64(frame[4])<<8 | uint64(frame[5])<<16
	frameW := uint64(uint32(frame[6])|uint32(frame[7])<<8|uint32(frame[8])<<16) + 1
	frameH := uint64(uint32(frame[9])|uint32(frame[10])<<8|uint32(frame[11])<<16) + 1
	if err := checkStickerDimensions(uint32(frameW), uint32(frameH)); err != nil {
		return err
	}
	if frameX+frameW > uint64(canvasW) || frameY+frameH > uint64(canvasH) {
		return fmt.Errorf("ANMF frame lies outside the %dx%d canvas", canvasW, canvasH)
	}
	frameEnd := offset + size
	subStart := offset + 16
	sub := subStart
	sawImage := false
	sawAlpha := false
	var lastChunkSize, lastPayloadEnd uint64
	for sub < frameEnd {
		fourcc, chunkSize, _, payloadEnd, err := webPChunkAt(file, sub, frameEnd)
		if err != nil {
			return err
		}
		switch fourcc {
		case "ALPH":
			if sawImage || sawAlpha || chunkSize == 0 {
				return fmt.Errorf("invalid ALPH chunk in ANMF frame")
			}
			sawAlpha = true
		case "VP8 ":
			if sawImage {
				return fmt.Errorf("ANMF frame has more than one image chunk")
			}
			sawImage = true
		case "VP8L":
			if sawImage || sawAlpha {
				return fmt.Errorf("invalid VP8L chunk in ANMF frame")
			}
			sawImage = true
		default:
			return fmt.Errorf("unsupported ANMF sub-chunk %q", fourcc)
		}
		lastChunkSize = chunkSize
		lastPayloadEnd = payloadEnd
		sub = payloadEnd + (chunkSize & 1)
	}
	if !sawImage {
		return fmt.Errorf("ANMF frame has no image data")
	}
	rawLen := frameEnd - subStart
	var pad []byte
	if lastChunkSize&1 == 1 && lastPayloadEnd == frameEnd {
		pad = []byte{0}
	}
	var hdr [30]byte
	copy(hdr[0:4], "RIFF")
	binary.LittleEndian.PutUint32(hdr[4:8], uint32(4+18+rawLen+uint64(len(pad))))
	copy(hdr[8:12], "WEBP")
	copy(hdr[12:16], "VP8X")
	binary.LittleEndian.PutUint32(hdr[16:20], 10)
	if sawAlpha {
		hdr[20] = 0x10
	}
	wm1 := uint32(frameW - 1)
	hm1 := uint32(frameH - 1)
	hdr[24] = byte(wm1)
	hdr[25] = byte(wm1 >> 8)
	hdr[26] = byte(wm1 >> 16)
	hdr[27] = byte(hm1)
	hdr[28] = byte(hm1 >> 8)
	hdr[29] = byte(hm1 >> 16)
	var body io.Reader = io.NewSectionReader(file, int64(subStart), int64(rawLen))
	if len(pad) > 0 {
		body = io.MultiReader(body, bytes.NewReader(pad))
	}
	img, err := xwebp.Decode(io.MultiReader(bytes.NewReader(hdr[:]), body))
	if err != nil {
		return fmt.Errorf("corrupt ANMF frame pixel data: %w", err)
	}
	bounds := img.Bounds()
	if err := checkStickerDimensions(uint32(bounds.Dx()), uint32(bounds.Dy())); err != nil {
		return err
	}
	if uint32(bounds.Dx()) != uint32(frameW) || uint32(bounds.Dy()) != uint32(frameH) {
		return fmt.Errorf("decoded ANMF frame dimensions do not match header")
	}
	return nil
}

func validateStdImage(file *os.File) (uint32, uint32, error) {
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, 0, err
	}
	cfg, _, err := image.DecodeConfig(file)
	if err != nil {
		return 0, 0, fmt.Errorf("corrupt or truncated image: %w", err)
	}
	if cfg.Width <= 0 || cfg.Height <= 0 {
		return 0, 0, fmt.Errorf("invalid image dimensions")
	}
	if err := checkStickerDimensions(uint32(cfg.Width), uint32(cfg.Height)); err != nil {
		return 0, 0, err
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, 0, err
	}
	decoded, _, err := image.Decode(file)
	if err != nil {
		return 0, 0, fmt.Errorf("corrupt or truncated image: %w", err)
	}
	bounds := decoded.Bounds()
	if bounds.Dx() != cfg.Width || bounds.Dy() != cfg.Height {
		return 0, 0, fmt.Errorf("decoded image dimensions do not match header")
	}
	return uint32(cfg.Width), uint32(cfg.Height), nil
}

// newPlainSendTask builds the fields every unencrypted Messenger send shares: thread, reply
// metadata and sync group. Catalogue stickers, text and media all start from this so a change to
// one path cannot drift from the others.
func newPlainSendTask(threadKey int64, threadType table.ThreadType, otid int64, replyTo *string, replySender int64) *socket.SendMessageTask {
	task := &socket.SendMessageTask{
		ThreadId:         threadKey,
		Otid:             otid,
		Source:           table.MESSENGER_INBOX_IN_THREAD,
		InitiatingSource: table.FACEBOOK_INBOX,
		SyncGroup:        1,
	}
	if threadType == table.COMMUNITY_GROUP {
		task.SyncGroup = 104
	}
	if replyTo != nil {
		task.ReplyMetaData = &socket.ReplyMetaData{
			ReplyMessageId:  *replyTo,
			ReplySourceType: 1,
			ReplyType:       0,
			ReplySender:     replySender,
		}
	}
	return task
}

func buildCatalogueStickerTask(threadKey int64, threadType table.ThreadType, otid, stickerID int64, replyTo *string, replySender int64) *socket.SendMessageTask {
	task := newPlainSendTask(threadKey, threadType, otid, replyTo, replySender)
	task.SendType = table.STICKER
	task.StickerId = stickerID
	return task
}

// plainThreadContext resolves the thread, wire chat id and reply sender for an unencrypted send.
func (m *Messenger) plainThreadContext(threadKey int64, msg OutgoingMessage) (*threadInfo, string, int64) {
	m.mu.Lock()
	defer m.mu.Unlock()
	thread := m.threads[threadKey]
	var replySender int64
	if msg.ReplyTo != nil {
		if meta := m.messages[*msg.ReplyTo]; meta != nil {
			replySender = meta.SenderID
		}
	}
	chatID := msg.RemoteChatID
	if thread != nil {
		chatID = remoteChatID(threadKey, thread.Type)
	}
	return thread, chatID, replySender
}

func (m *Messenger) sendSticker(ctx context.Context, cli *messagix.Client, msg OutgoingMessage, threadKey int64, jid waTypes.JID, isE2EE bool) (any, *WireError) {
	form, att, target := chooseStickerTarget(msg.Sticker, isE2EE)
	if form == formNone {
		return nil, errInvalidInput("sticker has no sendable form for this chat")
	}

	if isE2EE {
		if att == nil {
			return nil, errInvalidInput("sticker has no file for encrypted chat")
		}
		mime, fileW, fileH, werr := inspectStickerFile(att.Path)
		if werr != nil {
			return nil, werr
		}
		return m.sendE2EESticker(ctx, msg, jid, form, att, mime, fileW, fileH)
	}

	if form == formCatalogue {
		stickerID, err := strconv.ParseInt(target, 10, 64)
		if err != nil || stickerID <= 0 {
			return nil, errInvalidInput(fmt.Sprintf("invalid catalogue sticker id %q", target))
		}
		thread, chatID, replySender := m.plainThreadContext(threadKey, msg)
		if thread == nil {
			return nil, errInvalidInput(fmt.Sprintf("unknown chat %q", msg.RemoteChatID))
		}
		task := buildCatalogueStickerTask(threadKey, thread.Type, methods.GenerateEpochID(), stickerID, msg.ReplyTo, replySender)
		return m.executeSendMetaTask(ctx, cli, msg, threadKey, chatID, "", task)
	}

	// Unencrypted non-catalogue stickers go through the normal photo path: sniff the real MIME,
	// pass the chosen file as the attachment, and let sendMeta build the task and upload it.
	if att == nil {
		return nil, errInvalidInput("sticker has no photo file")
	}
	mime, _, _, werr := inspectStickerFile(att.Path)
	if werr != nil {
		return nil, werr
	}
	uploadAtt := *att
	uploadAtt.Mime = &mime
	photoMsg := msg
	photoMsg.Attachment = &uploadAtt
	photoMsg.Sticker = nil
	return m.sendMeta(ctx, cli, photoMsg, threadKey, "")
}

func (m *Messenger) sendMeta(ctx context.Context, cli *messagix.Client, msg OutgoingMessage, threadKey int64, body string) (any, *WireError) {
	thread, chatID, replySender := m.plainThreadContext(threadKey, msg)
	if thread == nil {
		return nil, errInvalidInput(fmt.Sprintf("unknown chat %q", msg.RemoteChatID))
	}

	task := newPlainSendTask(threadKey, thread.Type, methods.GenerateEpochID(), msg.ReplyTo, replySender)
	task.SendType = table.TEXT
	task.Text = body
	if strings.Contains(body, "http://") || strings.Contains(body, "https://") {
		task.TextHasLinks = 1
	}
	if msg.Attachment != nil {
		attachmentID, werr := m.uploadAttachment(ctx, cli, threadKey, msg.TxnID, msg.Attachment)
		if werr != nil {
			return nil, werr
		}
		task.SendType = table.MEDIA
		task.AttachmentFBIds = []int64{attachmentID}
	} else {
		task.AttachmentFBIds = nil
	}

	return m.executeSendMetaTask(ctx, cli, msg, threadKey, chatID, body, task)
}

func (m *Messenger) executeSendMetaTask(ctx context.Context, cli *messagix.Client, msg OutgoingMessage, threadKey int64, chatID, body string, task *socket.SendMessageTask) (any, *WireError) {
	otid := strconv.FormatInt(task.Otid, 10)
	m.mu.Lock()
	m.rememberTxnLocked(otid, msg.TxnID)
	m.mu.Unlock()

	sent := false
	defer func() {
		if !sent {
			m.mu.Lock()
			m.forgetTxnLocked(otid)
			m.mu.Unlock()
		}
	}()

	var waitErr error
	if m.waitCanSend != nil {
		waitErr = m.waitCanSend(ctx, 15*time.Second)
	} else {
		waitErr = cli.WaitUntilCanSendMessages(ctx, 15*time.Second)
	}
	if waitErr != nil {
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, mapMetaError(ctxErr)
		}
		// The socket is still dialing (or reconnecting). Sending now would only earn
		// dgw.ErrSocketNotOpen, so the row goes back to the queue as transport instead: the host
		// retries it, and it goes out when the socket is up.
		return nil, errNetwork("the connection is still opening: " + waitErr.Error())
	}
	resp, err := runTasks(ctx, m.executeTasks, cli, task)
	if err != nil {
		return nil, mapMetaError(err)
	}
	if resp == nil {
		return nil, errProtocol("send response was empty")
	}
	remoteID := ""
	for _, replace := range resp.LSReplaceOptimsiticMessage {
		if replace.OfflineThreadingId == otid {
			remoteID = replace.MessageId
		}
	}
	if remoteID == "" {
		for _, inserted := range resp.LSInsertMessage {
			if inserted.OfflineThreadingId == otid {
				remoteID = inserted.MessageId
			}
		}
	}
	if remoteID == "" {
		for _, failed := range resp.LSMarkOptimisticMessageFailed {
			if failed.OTID == "" || failed.OTID == otid {
				return nil, errProtocol("server rejected the message: " + failed.Message)
			}
		}
		for _, failed := range resp.LSHandleFailedTask {
			if failed.OTID == "" || failed.OTID == otid {
				return nil, errProtocol("server rejected the message: " + failed.Message)
			}
		}
		return nil, errProtocol("send response did not include the message id")
	}

	sent = true
	sentAt := time.Now().UnixMilli()
	if parsed, err := methods.ParseMessageID(remoteID); err == nil && parsed > 0 {
		sentAt = parsed
	}
	m.mu.Lock()
	alreadyEmitted := m.messages[remoteID] != nil && m.messages[remoteID].emitted
	m.rememberMessageLocked(remoteID, &msgMeta{
		ThreadKey:   threadKey,
		ChatID:      chatID,
		SenderID:    m.ownID,
		IsOwn:       true,
		TimestampMs: sentAt,
		Text:        body,
		emitted:     alreadyEmitted,
	})
	m.mu.Unlock()
	return SendAck{TxnID: msg.TxnID, RemoteMsgID: remoteID, SentAt: sentAt}, nil
}

// uploadAttachment sends one file through the Messenger media upload endpoint and returns the
// attachment FBID used by SendMessageTask. The file is streamed, not read into memory: several
// concurrent uploads must not each hold the whole file. txnID is the send request's txn_id, used
// only to tag the upload_progress events so the host can attach them to that pending send.
func (m *Messenger) uploadAttachment(ctx context.Context, cli *messagix.Client, threadKey int64, txnID string, att *LocalAttachment) (int64, *WireError) {
	info, werr := attachmentInfo(att.Path)
	if werr != nil {
		return 0, werr
	}
	file, err := os.Open(att.Path)
	if err != nil {
		return 0, errInvalidInput(fmt.Sprintf("attachment %q: %v", att.Path, err))
	}
	defer file.Close()
	mime := ""
	if att.Mime != nil {
		mime = *att.Mime
	}
	if mime == "" {
		// Sniff the first bytes, then rewind so the whole file is uploaded.
		sniff := make([]byte, 512)
		n, readErr := io.ReadFull(file, sniff)
		if readErr != nil && readErr != io.ErrUnexpectedEOF && readErr != io.EOF {
			return 0, errInvalidInput(fmt.Sprintf("attachment %q: %v", att.Path, readErr))
		}
		mime = http.DetectContentType(sniff[:n])
		if _, err := file.Seek(0, io.SeekStart); err != nil {
			return 0, errInvalidInput(fmt.Sprintf("attachment %q: %v", att.Path, err))
		}
	}
	name := filepath.Base(att.Path)
	if att.FileName != nil && *att.FileName != "" {
		name = *att.FileName
	}
	httpClient := cli.GetHTTP()
	url, referer := uploadURL(cli, threadKey)
	headers := httpClient.BuildHeaders(true, false)
	headers.Set("accept", "*/*")
	headers.Set("origin", cli.GetEndpoint("base_url"))
	headers.Set("referer", referer)
	headers.Set("priority", "u=1, i")
	headers.Set("sec-fetch-dest", "empty")
	headers.Set("sec-fetch-mode", "cors")
	headers.Set("sec-fetch-site", "same-origin")
	resp, err := postMediaUpload(ctx, httpClient.HTTP, url, headers, name, mime, file, info.Size(),
		func(sent, total int64) { m.emit(NewUploadProgressEvent(txnID, sent, total)) })
	if err != nil {
		return 0, mapMetaError(err)
	}
	if resp.Payload.RealMetadata == nil {
		return 0, errProtocol("upload response had no metadata")
	}
	fbid := resp.Payload.RealMetadata.GetFbId()
	if fbid == 0 {
		return 0, errProtocol("upload response had no attachment id")
	}
	return fbid, nil
}

// editWindowMillis is Capabilities.EditWindowSecs in milliseconds.
const editWindowMillis = 900 * 1000

func (m *Messenger) editMessage(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p EditParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("edit params: " + err.Error())
	}
	if p.Body == "" {
		return nil, errInvalidInput("edit body must not be empty")
	}
	if p.Formatted != nil && *p.Formatted != "" {
		return nil, errNotSupported("formatted_text")
	}
	m.mu.Lock()
	original := m.messages[p.RemoteMsgID]
	m.mu.Unlock()
	if original != nil && original.TimestampMs > 0 && time.Now().UnixMilli()-original.TimestampMs > editWindowMillis {
		return nil, errNotSupported("edit_window")
	}
	_, jid, isE2EE, err := parseChatID(p.RemoteChatID)
	if err != nil {
		return nil, errInvalidInput(err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	if isE2EE {
		return m.editE2EE(ctx, cli, jid, p)
	}
	resp, err := cli.ExecuteTasks(ctx, &socket.EditMessageTask{MessageID: p.RemoteMsgID, Text: p.Body})
	if err != nil {
		return nil, mapMetaError(err)
	}
	if resp == nil || len(resp.LSEditMessage) == 0 {
		return nil, errProtocol("edit was not acknowledged by the network")
	}
	if resp.LSEditMessage[0].Text != p.Body {
		return nil, errProtocol("network rejected the edit")
	}
	m.mu.Lock()
	if meta := m.messages[p.RemoteMsgID]; meta != nil {
		meta.Text = p.Body
		meta.EditCount = resp.LSEditMessage[0].EditCount
	}
	m.mu.Unlock()
	return nil, nil
}

func (m *Messenger) deleteMessage(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p DeleteParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("delete params: " + err.Error())
	}
	key, jid, isE2EE, err := parseChatID(p.RemoteChatID)
	if err != nil {
		return nil, errInvalidInput(err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	if isE2EE {
		return m.deleteE2EE(ctx, cli, jid, p)
	}
	var task socket.Task = &socket.DeleteMessageTask{MessageId: p.RemoteMsgID}
	if !p.ForEveryone {
		task = &socket.DeleteMessageMeOnlyTask{ThreadKey: key, MessageId: p.RemoteMsgID}
	}
	if _, err := cli.ExecuteTasks(ctx, task); err != nil {
		return nil, mapMetaError(err)
	}
	m.mu.Lock()
	m.forgetMessageLocked(p.RemoteMsgID)
	m.mu.Unlock()
	return nil, nil
}

func (m *Messenger) react(ctx context.Context, params json.RawMessage, add bool) (any, *WireError) {
	var p ReactParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("react params: " + err.Error())
	}
	if add && p.Emoji == "" {
		return nil, errInvalidInput("emoji must not be empty")
	}
	key, jid, isE2EE, err := parseChatID(p.RemoteChatID)
	if err != nil {
		return nil, errInvalidInput(err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	if isE2EE {
		return m.reactE2EE(ctx, cli, jid, p, add)
	}
	m.mu.Lock()
	thread := m.threads[key]
	actor := m.ownID
	m.mu.Unlock()
	if thread == nil {
		return nil, errInvalidInput(fmt.Sprintf("unknown chat %q", p.RemoteChatID))
	}
	emoji := ""
	if add {
		emoji = p.Emoji
	}
	if _, err := cli.ExecuteTasks(ctx, &socket.SendReactionTask{
		ThreadKey:       key,
		MessageID:       p.RemoteMsgID,
		ActorID:         actor,
		Reaction:        emoji,
		SyncGroup:       1,
		SendAttribution: table.MESSENGER_INBOX_IN_THREAD,
	}); err != nil {
		return nil, mapMetaError(err)
	}
	return nil, nil
}

func (m *Messenger) markRead(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p MarkReadParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("mark_read params: " + err.Error())
	}
	key, jid, isE2EE, err := parseChatID(p.RemoteChatID)
	if err != nil {
		return nil, errInvalidInput(err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	if isE2EE {
		return m.markReadE2EE(ctx, cli, jid, p)
	}
	ts, err := methods.ParseMessageID(p.UpToRemoteMsgID)
	if err != nil || ts <= 0 {
		return nil, errInvalidInput(fmt.Sprintf("unknown message id %q", p.UpToRemoteMsgID))
	}
	if _, err := cli.ExecuteTasks(ctx, &socket.ThreadMarkReadTask{
		ThreadId:            key,
		LastReadWatermarkTs: ts,
		SyncGroup:           1,
	}); err != nil {
		return nil, mapMetaError(err)
	}
	return nil, nil
}

func (m *Messenger) setTyping(ctx context.Context, params json.RawMessage) (any, *WireError) {
	var p TypingParams
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, errInvalidInput("set_typing params: " + err.Error())
	}
	key, jid, isE2EE, err := parseChatID(p.RemoteChatID)
	if err != nil {
		return nil, errInvalidInput(err.Error())
	}
	cli, werr := m.requireClient()
	if werr != nil {
		return nil, werr
	}
	if isE2EE {
		return m.setTypingE2EE(ctx, cli, jid, p.Typing)
	}
	threadType, ok := m.threadTypeKnown(key)
	if !ok {
		return nil, errInvalidInput(fmt.Sprintf("unknown chat %q", p.RemoteChatID))
	}
	isGroup := int64(1)
	if threadType.IsOneToOne() {
		isGroup = 0
	}
	isTyping := int64(0)
	if p.Typing {
		isTyping = 1
	}
	if err := cli.ExecuteStatelessTask(ctx, &socket.UpdatePresenceTask{
		ThreadKey:     key,
		IsGroupThread: isGroup,
		IsTyping:      isTyping,
		Attribution:   0,
		SyncGroup:     1,
		ThreadType:    int64(threadType),
	}); err != nil {
		return nil, mapMetaError(err)
	}
	return nil, nil
}
