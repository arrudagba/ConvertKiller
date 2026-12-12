//! Decoding: format detection, EXIF orientation, color profiles and animation frames.

use converter_core::{ConvertError, Result};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageError, ImageFormat, ImageReader,
};
use std::io::Cursor;

/// Upper bound for the decoded frames of an animation, in bytes of RGBA pixels.
const MAX_ANIMATION_BYTES: u64 = 1024 * 1024 * 1024;

/// A decoded still image, ready to be encoded.
pub struct Decoded {
    /// Pixels, already rotated/flipped according to the EXIF orientation.
    pub image: DynamicImage,
    /// Embedded ICC color profile, kept so colors stay correct in the output.
    pub icc_profile: Option<Vec<u8>>,
}

pub fn label(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPG",
        ImageFormat::WebP => "WEBP",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Gif => "GIF",
        ImageFormat::Ico => "ICO",
        ImageFormat::Tiff => "TIFF",
        _ => "image",
    }
}

/// The format the bytes actually are. Files are often misnamed (a PNG saved as `.jpg`),
/// so the signature wins over the declared format when it is one we can read.
pub fn detect(input: &[u8], declared: ImageFormat, readable: &[ImageFormat]) -> ImageFormat {
    match image::guess_format(input) {
        Ok(found) if readable.contains(&found) => found,
        _ => declared,
    }
}

pub fn map_decode_error(err: ImageError, format: ImageFormat) -> ConvertError {
    match err {
        ImageError::Limits(e) => ConvertError::TooLarge(e.to_string()),
        ImageError::Unsupported(e) => ConvertError::Unsupported(e.to_string()),
        other => ConvertError::Decode(format!("not a valid {} file ({other})", label(format))),
    }
}

/// Decodes a still image (the first frame of an animation), applying the EXIF orientation.
///
/// EXIF metadata itself is dropped on purpose: it often carries GPS coordinates and camera
/// details, and the orientation is baked into the pixels instead.
pub fn decode(input: &[u8], format: ImageFormat) -> Result<Decoded> {
    if input.is_empty() {
        return Err(ConvertError::Decode("the file is empty".into()));
    }
    let err = |e| map_decode_error(e, format);
    let mut decoder = ImageReader::with_format(Cursor::new(input), format)
        .into_decoder()
        .map_err(err)?;
    // Broken metadata must not prevent reading the pixels.
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let icc_profile = match format {
        // `image` 0.25 drops TIFF tags larger than the pixel buffer once limits are set
        // (always the case through `ImageReader`), which loses most ICC profiles.
        ImageFormat::Tiff => tiff_icc_profile(input),
        _ => decoder.icc_profile().ok().flatten(),
    };
    let mut image = DynamicImage::from_decoder(decoder).map_err(err)?;
    image.apply_orientation(orientation);
    Ok(Decoded { image, icc_profile })
}

fn tiff_icc_profile(input: &[u8]) -> Option<Vec<u8>> {
    tiff::decoder::Decoder::new(Cursor::new(input))
        .ok()?
        .get_tag_u8_vec(tiff::tags::Tag::IccProfile)
        .ok()
}

/// Decodes every frame of an animated GIF or WebP. Returns `None` for still images.
pub fn decode_frames(input: &[u8], format: ImageFormat) -> Result<Option<Vec<Frame>>> {
    let err = |e| map_decode_error(e, format);
    let frames = match format {
        ImageFormat::Gif => GifDecoder::new(Cursor::new(input))
            .map_err(err)?
            .into_frames(),
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(input)).map_err(err)?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            decoder.into_frames()
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(input)).map_err(err)?;
            if !decoder.is_apng().map_err(err)? {
                return Ok(None);
            }
            decoder.apng().map_err(err)?.into_frames()
        }
        _ => return Ok(None),
    };

    let mut out = Vec::new();
    let mut bytes = 0u64;
    for frame in frames {
        let frame = frame.map_err(err)?;
        bytes += u64::from(frame.buffer().width()) * u64::from(frame.buffer().height()) * 4;
        if bytes > MAX_ANIMATION_BYTES {
            return Err(ConvertError::TooLarge(
                "the animation has too many frames".into(),
            ));
        }
        out.push(frame);
    }
    Ok((out.len() > 1).then_some(out))
}
