//! Pictures: turn them the right way up, shrink them, make previews and drop hidden data.
//!
//! Phone photos usually carry GPS coordinates. Photos are encoded again from scratch before they are sent, so the
//! coordinates and everything else that is hidden stay behind.

use std::io::Cursor;

use hubbub_protocol::file::FileKind;
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::{
        gif::GifDecoder,
        jpeg::JpegEncoder,
        webp::{WebPDecoder, WebPEncoder},
    },
    imageops::FilterType,
};

const PHOTO_EDGE: u32 = 2_560;
const PHOTO_THUMB: u32 = 560;
const AVATAR_EDGE: u32 = 512;
const AVATAR_THUMB: u32 = 128;

pub struct Prepared {
    /// `None` keeps the original file (animations).
    pub full: Option<(Vec<u8>, &'static str)>,
    pub thumb: (Vec<u8>, &'static str),
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug)]
pub struct Unreadable;

/// Runs on a separate thread because it is hard work for the processor.
pub fn prepare(bytes: &[u8], kind: FileKind) -> Result<Prepared, Unreadable> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| Unreadable)?;
    let format = reader.format().ok_or(Unreadable)?;
    let mime = match format {
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Png => "image/png",
        ImageFormat::WebP => "image/webp",
        ImageFormat::Gif => "image/gif",
        _ => return Err(Unreadable),
    };
    // A few KB can unpack into gigabytes and hang the server, so set limits before decoding.
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_000);
    limits.max_image_height = Some(16_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(|_| Unreadable)?;
    let orientation = decoder.orientation().map_err(|_| Unreadable)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| Unreadable)?;
    image.apply_orientation(orientation);

    if kind == FileKind::Avatar {
        let edge = image.width().min(image.height());
        let square = image.crop_imm((image.width() - edge) / 2, (image.height() - edge) / 2, edge, edge);
        let full = shrink(&square, AVATAR_EDGE);
        let (bytes, mime) = encode(&full)?;
        return Ok(Prepared {
            thumb: encode(&shrink(&square, AVATAR_THUMB))?,
            width: full.width(),
            height: full.height(),
            full: Some((bytes, mime)),
            mime,
        });
    }

    let thumb = encode(&shrink(&image, PHOTO_THUMB))?;
    if is_animated(bytes, format) {
        return Ok(Prepared { full: None, thumb, mime, width: image.width(), height: image.height() });
    }
    let full = shrink(&image, PHOTO_EDGE);
    let (bytes, mime) = encode(&full)?;
    Ok(Prepared { thumb, width: full.width(), height: full.height(), full: Some((bytes, mime)), mime })
}

fn shrink(image: &DynamicImage, edge: u32) -> DynamicImage {
    if image.width() <= edge && image.height() <= edge {
        return image.clone();
    }
    image.resize(edge, edge, FilterType::Triangle)
}

/// Pictures with transparent parts become WebP, the rest JPEG, which is smaller.
fn encode(image: &DynamicImage) -> Result<(Vec<u8>, &'static str), Unreadable> {
    let mut out = Vec::new();
    let transparent = image.color().has_alpha() && image.to_rgba8().pixels().any(|p| p[3] < 255);
    let result = if transparent {
        image.to_rgba8().write_with_encoder(WebPEncoder::new_lossless(&mut out)).map(|()| "image/webp")
    } else {
        image.to_rgb8().write_with_encoder(JpegEncoder::new_with_quality(&mut out, 86)).map(|()| "image/jpeg")
    };
    result.map(|mime| (out, mime)).map_err(|_| Unreadable)
}

fn is_animated(bytes: &[u8], format: ImageFormat) -> bool {
    match format {
        ImageFormat::Gif => GifDecoder::new(Cursor::new(bytes))
            .is_ok_and(|decoder| decoder.into_frames().take(2).filter(Result::is_ok).count() > 1),
        ImageFormat::WebP => WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|decoder| decoder.has_animation()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;

    fn png(image: impl Into<DynamicImage>) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.into().write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn large_photo_is_scaled_down() {
        let source = png(RgbImage::from_pixel(4_000, 2_000, Rgb([200, 80, 40])));
        let done = prepare(&source, FileKind::Photo).unwrap();
        assert_eq!((done.width, done.height, done.mime), (2_560, 1_280, "image/jpeg"));
        let thumb = image::load_from_memory(&done.thumb.0).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (560, 280));
    }

    #[test]
    fn transparency_survives() {
        let source = png(RgbaImage::from_pixel(40, 20, Rgba([0, 0, 0, 0])));
        let done = prepare(&source, FileKind::Photo).unwrap();
        assert_eq!(done.mime, "image/webp");
        let (full, _) = done.full.unwrap();
        assert_eq!(image::load_from_memory(&full).unwrap().to_rgba8()[(0, 0)][3], 0);
    }

    #[test]
    fn avatar_becomes_a_square() {
        let source = png(RgbImage::from_pixel(300, 100, Rgb([1, 2, 3])));
        let done = prepare(&source, FileKind::Avatar).unwrap();
        assert_eq!((done.width, done.height), (100, 100));
    }

    #[test]
    fn hidden_metadata_is_dropped() {
        // A JPEG with an EXIF block that says "GPS-SECRET".
        let mut jpeg = Vec::new();
        RgbImage::from_pixel(8, 8, Rgb([9, 9, 9])).write_with_encoder(JpegEncoder::new(&mut jpeg)).unwrap();
        let mut exif = b"\xff\xe1\x00\x2cExif\0\0II*\0\x08\0\0\0\0\0\0\0\0\0".to_vec();
        exif.extend(b"GPS-SECRET-1234567890");
        exif.resize(2 + 0x2c, 0);
        let mut tagged = jpeg[..2].to_vec();
        tagged.extend(exif);
        tagged.extend(&jpeg[2..]);
        assert!(tagged.windows(10).any(|w| w == b"GPS-SECRET"));

        let (full, _) = prepare(&tagged, FileKind::Photo).unwrap().full.unwrap();
        assert!(!full.windows(10).any(|w| w == b"GPS-SECRET"));
    }

    #[test]
    fn junk_is_refused() {
        assert!(prepare(b"<svg onload=alert(1)>", FileKind::Photo).is_err());
        assert!(prepare(b"\x89PNG\r\n\x1a\nbroken", FileKind::Photo).is_err());
        assert!(prepare(b"", FileKind::Avatar).is_err());
    }
}
