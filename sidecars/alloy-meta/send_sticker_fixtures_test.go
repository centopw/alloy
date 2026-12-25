package main

import (
	"embed"
	"fmt"
)

// Real, decodable WebP fixtures in testdata/stickers are tiny self-made files produced once with
// cwebp/PIL. Using real pixel data means the validation tests cannot be satisfied by frame
// headers alone: every positive fixture is a full image or animated sequence.
//
//go:embed testdata/stickers/*.webp
var stickerWebPFixtures embed.FS

func mustStickerFixture(name string) []byte {
	data, err := stickerWebPFixtures.ReadFile("testdata/stickers/" + name)
	if err != nil {
		panic(fmt.Sprintf("read embedded sticker fixture %q: %v", name, err))
	}
	return data
}

func makeTestVP8LWebP(w, h uint32) []byte {
	switch {
	case w == 128 && h == 128:
		return mustStickerFixture("lossless128.webp")
	case w == 256 && h == 256:
		return mustStickerFixture("lossless256.webp")
	case w == 180 && h == 120:
		return mustStickerFixture("lossless180x120.webp")
	default:
		panic(fmt.Sprintf("no embedded VP8L fixture for %dx%d", w, h))
	}
}

func makeTestVP8XWebP(w, h uint32, animated bool) []byte {
	if !animated {
		panic(fmt.Sprintf("no embedded still VP8X fixture for %dx%d", w, h))
	}
	switch {
	case w == 128 && h == 128:
		return mustStickerFixture("anim128.webp")
	case w == 256 && h == 256:
		return mustStickerFixture("anim256.webp")
	case w == 512 && h == 256:
		return mustStickerFixture("anim512x256.webp")
	default:
		panic(fmt.Sprintf("no embedded animated fixture for %dx%d", w, h))
	}
}

func makeTestVP8WebP(w, h uint16) []byte {
	if w == 320 && h == 240 {
		return mustStickerFixture("lossy320x240.webp")
	}
	panic(fmt.Sprintf("no embedded VP8 fixture for %dx%d", w, h))
}
