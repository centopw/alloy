use image::{DynamicImage, ImageDecoder, ImageEncoder};
use std::{fs::File, io::BufReader, path::PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConvertError {
    #[error("sticker has no frames")]
    NoFrames,
    #[error("cannot read frame {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot decode frame {path}: {source}")]
    Decode {
        path: PathBuf,
        source: image::ImageError,
    },
    #[error("sticker frames have inconsistent dimensions")]
    MixedDimensions,
    #[error("sticker frame exceeds 512x512")]
    TooLarge,
    #[error("sticker requires at most 90 frames, 30 fps and 3 seconds")]
    InvalidFrameInterval,
    #[error("cannot encode sticker: {0}")]
    Encode(String),
}

#[derive(Debug)]
pub struct Encoded {
    pub animated: Option<Vec<u8>>,
    pub still: Vec<u8>,
}

pub fn encode_sticker(
    frames: &[PathBuf],
    frame_ms: u32,
    budget_bytes: usize,
) -> Result<Encoded, ConvertError> {
    if frames.is_empty() {
        return Err(ConvertError::NoFrames);
    }
    if frames.len() > 90 || frame_ms < 33 || frame_ms > 3000 / frames.len() as u32 {
        return Err(ConvertError::InvalidFrameInterval);
    }
    let mut decoded = Vec::with_capacity(frames.len());
    let mut dimensions = None;
    for path in frames {
        let file = File::open(path).map_err(|source| ConvertError::Read {
            path: path.clone(),
            source,
        })?;
        let decode_error = |source| ConvertError::Decode {
            path: path.clone(),
            source,
        };
        let decoder =
            image::codecs::png::PngDecoder::new(BufReader::new(file)).map_err(decode_error)?;
        let dims = decoder.dimensions();
        if dims.0 == 0 || dims.1 == 0 || dims.0 > 512 || dims.1 > 512 {
            return Err(ConvertError::TooLarge);
        }
        if dimensions.is_some_and(|d| d != dims) {
            return Err(ConvertError::MixedDimensions);
        }
        dimensions = Some(dims);
        decoded.push(
            DynamicImage::from_decoder(decoder)
                .map_err(decode_error)?
                .into_rgba8(),
        );
    }
    let middle = &decoded[decoded.len() / 2];
    let mut still = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut still)
        .write_image(
            middle.as_raw(),
            middle.width(),
            middle.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| ConvertError::Encode(e.to_string()))?;
    let (width, height) = decoded[0].dimensions();
    for (stride, edge) in [(1, 512), (2, 512), (2, 384), (2, 256)] {
        if edge < 512 && width.max(height) <= edge {
            continue;
        }
        let scaled;
        let frames = if edge == 512 {
            &decoded
        } else {
            scaled = decoded
                .iter()
                .step_by(stride)
                .map(|frame| {
                    image::imageops::resize(
                        frame,
                        (width * edge / width.max(height)).max(1),
                        (height * edge / width.max(height)).max(1),
                        image::imageops::FilterType::Triangle,
                    )
                })
                .collect();
            &scaled
        };
        for quality in [75.0, 60.0, 45.0] {
            let bytes = encode_attempt(
                frames.iter().step_by(if edge == 512 { stride } else { 1 }),
                frame_ms * stride as u32,
                decoded.len() as u32 * frame_ms,
                quality,
            )?;
            // libwebp collapses identical frames to a static WebP.
            if !image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
                .map_err(|e| ConvertError::Encode(e.to_string()))?
                .has_animation()
            {
                return Ok(Encoded {
                    animated: None,
                    still,
                });
            }
            if bytes.len() <= budget_bytes {
                return Ok(Encoded {
                    animated: Some(bytes),
                    still,
                });
            }
        }
    }
    Ok(Encoded {
        animated: None,
        still,
    })
}

fn encode_attempt<'a>(
    frames: impl Iterator<Item = &'a image::RgbaImage>,
    interval: u32,
    duration: u32,
    quality: f32,
) -> Result<Vec<u8>, ConvertError> {
    let mut frames = frames.peekable();
    let dims = frames.peek().unwrap().dimensions();
    let options = webp_animation::EncoderOptions {
        encoding_config: Some(webp_animation::EncodingConfig::new_lossy(quality)),
        ..Default::default()
    };
    let mut encoder = webp_animation::Encoder::new_with_options(dims, options)
        .map_err(|e| ConvertError::Encode(e.to_string()))?;
    for (index, frame) in frames.enumerate() {
        encoder
            .add_frame(frame.as_raw(), (index as u32 * interval) as i32)
            .map_err(|e| ConvertError::Encode(e.to_string()))?;
    }
    let data = encoder
        .finalize(duration as i32)
        .map_err(|e| ConvertError::Encode(e.to_string()))?;
    Ok(data.as_ref().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    use tempfile::TempDir;

    fn write_frame(dir: &TempDir, index: usize, image: &image::RgbaImage) -> PathBuf {
        let path = dir.path().join(format!("frame-{index}.png"));
        image.save(&path).expect("write PNG fixture");
        path
    }

    fn solid_frame(size: u32, color: [u8; 4]) -> image::RgbaImage {
        ImageBuffer::from_pixel(size, size, Rgba(color))
    }

    #[test]
    fn rejects_zero_frames() {
        let error = encode_sticker(&[], 100, 500_000).expect_err("empty input must fail");
        assert!(matches!(error, ConvertError::NoFrames));
    }

    #[test]
    fn still_is_the_middle_frame() {
        let dir = tempfile::tempdir().unwrap();
        let frames = [
            write_frame(&dir, 0, &solid_frame(8, [255, 0, 0, 255])),
            write_frame(&dir, 1, &solid_frame(8, [0, 255, 0, 255])),
            write_frame(&dir, 2, &solid_frame(8, [0, 0, 255, 255])),
        ];
        let encoded = encode_sticker(&frames, 100, 1_000_000).unwrap();
        let decoded = image::load_from_memory(&encoded.still).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn encodes_alpha_and_stays_under_budget() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for frame in 0..30 {
            let mut image = solid_frame(512, [30, 100, 200, 255]);
            for y in 100..412 {
                for x in 100..412 {
                    image.put_pixel(x, y, Rgba([frame as u8 * 3, 80, 150, 255]));
                }
            }
            image.put_pixel(0, 0, Rgba([0, 0, 0, 0]));
            paths.push(write_frame(&dir, frame as usize, &image));
        }
        let encoded = encode_sticker(&paths, 100, 500_000).unwrap();
        let animated = encoded.animated.expect("animation should fit ladder");
        assert!(animated.len() <= 500_000);
        assert!(animated.starts_with(b"RIFF") && animated.windows(4).any(|w| w == b"ANIM"));
        let decoded_animation = image::load_from_memory(&animated).unwrap().to_rgba8();
        assert_eq!(decoded_animation.get_pixel(0, 0).0[3], 0);
        let still = image::load_from_memory(&encoded.still).unwrap().to_rgba8();
        assert_eq!(still.get_pixel(0, 0).0[3], 0);
    }

    #[test]
    fn ladder_reduces_until_it_fits() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for frame in 0..90 {
            let mut image = solid_frame(96, [0, 0, 0, 255]);
            for (i, pixel) in image.pixels_mut().enumerate() {
                let n = (i as u32 + frame * 7919).wrapping_mul(2654435761);
                let n = (n ^ (n >> 16)).wrapping_mul(2246822519);
                *pixel = Rgba([
                    (n & 255) as u8,
                    ((n >> 8) & 255) as u8,
                    ((n >> 16) & 255) as u8,
                    255,
                ]);
            }
            paths.push(write_frame(&dir, frame as usize, &image));
        }
        let encoded = encode_sticker(&paths, 33, 150_000).unwrap();
        assert!(
            encoded
                .animated
                .as_ref()
                .is_none_or(|bytes| bytes.len() <= 150_000)
        );
        assert!(!encoded.still.is_empty());
    }

    #[test]
    fn malformed_and_inconsistent_frames_are_rejected_without_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let corrupt = dir.path().join("corrupt.png");
        std::fs::write(&corrupt, b"not a PNG").unwrap();
        let error = encode_sticker(std::slice::from_ref(&corrupt), 100, 500_000).unwrap_err();
        assert!(matches!(error, ConvertError::Decode { .. }));
        assert_eq!(std::fs::read(&corrupt).unwrap(), b"not a PNG");
        let missing = dir.path().join("missing.png");
        let error = encode_sticker(std::slice::from_ref(&missing), 100, 500_000).unwrap_err();
        assert!(matches!(error, ConvertError::Read { .. }));
        let a = write_frame(&dir, 1, &solid_frame(8, [1, 2, 3, 255]));
        let b = write_frame(&dir, 2, &solid_frame(9, [1, 2, 3, 255]));
        let error = encode_sticker(&[a, b], 100, 500_000).unwrap_err();
        assert!(matches!(error, ConvertError::MixedDimensions));
    }

    #[test]
    fn limits_checked_before_opening_frames() {
        for (count, ms) in [(91, 33), (2, 32), (2, u32::MAX), (90, 34)] {
            let err = encode_sticker(&vec![PathBuf::new(); count], ms, 500_000).unwrap_err();
            assert!(!matches!(err, ConvertError::Read { .. }));
        }
    }
}
