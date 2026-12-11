package main

import (
	"encoding/json"
	"testing"

	"go.mau.fi/mautrix-meta/pkg/messagix/table"
)

// MEDIA-5 (Messenger half): an attachment row with a preview URL yields a nested thumbnail ref
// whose remote_ref is the preview URL and whose mime is the preview's own type.
func TestAttachmentThumbnailFromPreview(t *testing.T) {
	tbl := &table.LSTable{
		LSInsertAttachment: []*table.LSInsertAttachment{{
			MessageId:          "mid.1",
			Filename:           "clip.mp4",
			Filesize:           4096,
			PlayableUrl:        "https://cdn.example.invalid/full.mp4",
			AttachmentMimeType: "video/mp4",
			PreviewUrl:         "https://cdn.example.invalid/preview.jpg",
			PreviewUrlMimeType: "image/jpeg",
			PreviewWidth:       320,
			PreviewHeight:      180,
		}},
	}

	ref := attachmentsByMessage(tbl)["mid.1"]
	if ref == nil {
		t.Fatal("attachment row produced no media ref")
	}
	if ref.Mime != "video/mp4" {
		t.Fatalf("full ref mime = %q, want video/mp4", ref.Mime)
	}
	if ref.Thumbnail == nil {
		t.Fatal("attachment with a preview URL has no thumbnail")
	}
	if ref.Thumbnail.RemoteRef != "https://cdn.example.invalid/preview.jpg" {
		t.Fatalf("thumbnail remote_ref = %q", ref.Thumbnail.RemoteRef)
	}
	if ref.Thumbnail.Mime != "image/jpeg" {
		t.Fatalf("thumbnail mime = %q, want the preview's image/jpeg", ref.Thumbnail.Mime)
	}
	if ref.Thumbnail.Width == nil || *ref.Thumbnail.Width != 320 {
		t.Fatalf("thumbnail width = %v, want 320", ref.Thumbnail.Width)
	}
}

// An attachment row without a preview URL yields no thumbnail, so the host falls back to the
// full file instead of fetching an empty reference.
func TestAttachmentWithoutPreviewHasNoThumbnail(t *testing.T) {
	tbl := &table.LSTable{
		LSInsertAttachment: []*table.LSInsertAttachment{{
			MessageId:          "mid.2",
			Filename:           "doc.pdf",
			PlayableUrl:        "https://cdn.example.invalid/doc.pdf",
			AttachmentMimeType: "application/pdf",
		}},
	}
	ref := attachmentsByMessage(tbl)["mid.2"]
	if ref == nil {
		t.Fatal("attachment row produced no media ref")
	}
	if ref.Thumbnail != nil {
		t.Fatalf("attachment without a preview got a thumbnail: %+v", ref.Thumbnail)
	}
}

// Blob (encrypted) attachments keep their media keys in remote_ref; a preview there is not
// fetchable without decrypting, so the thumbnail stays nil and the host uses the full file.
func TestBlobAttachmentHasNoThumbnail(t *testing.T) {
	tbl := &table.LSTable{
		LSInsertBlobAttachment: []*table.LSInsertBlobAttachment{{
			MessageId:          "mid.3",
			Filename:           "secret.jpg",
			PlayableUrl:        "https://cdn.example.invalid/enc",
			AttachmentMimeType: "image/jpeg",
			PreviewUrl:         "https://cdn.example.invalid/preview.jpg",
			PreviewUrlMimeType: "image/jpeg",
		}},
	}
	ref := attachmentsByMessage(tbl)["mid.3"]
	if ref == nil {
		t.Fatal("blob attachment row produced no media ref")
	}
	if ref.Thumbnail != nil {
		t.Fatalf("blob attachment got a thumbnail: %+v", ref.Thumbnail)
	}
}

// The wire shape stays compatible: no thumbnail key when it is absent, and a nested object when
// it is present. Old hosts ignore the new field.
func TestMediaRefThumbnailWireShape(t *testing.T) {
	plain, err := json.Marshal(MediaRef{RemoteRef: "http://x/y", Mime: "image/png"})
	if err != nil {
		t.Fatalf("marshal plain ref: %v", err)
	}
	if want := `{"remote_ref":"http://x/y","mime":"image/png","size_bytes":null,"width":null,"height":null,"duration_ms":null,"file_name":null}`; string(plain) != want {
		t.Fatalf("plain ref JSON = %s, want %s", plain, want)
	}

	nested := MediaRef{RemoteRef: "http://x/y", Mime: "image/png",
		Thumbnail: &MediaRef{RemoteRef: "http://x/small", Mime: "image/jpeg"}}
	raw, err := json.Marshal(nested)
	if err != nil {
		t.Fatalf("marshal nested ref: %v", err)
	}
	var decoded MediaRef
	if err := json.Unmarshal(raw, &decoded); err != nil {
		t.Fatalf("unmarshal nested ref: %v", err)
	}
	if decoded.Thumbnail == nil || decoded.Thumbnail.RemoteRef != "http://x/small" {
		t.Fatalf("nested thumbnail did not round-trip: %s", raw)
	}
}
