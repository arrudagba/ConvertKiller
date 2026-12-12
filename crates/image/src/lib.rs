//! Image conversion backend built on the `image` crate.
//!
//! Supported formats (input and output): PNG, JPG, WEBP, BMP, GIF, ICO, TIFF.
//!
//! Known limitations:
//! - Animated GIF/WebP: only the first frame is converted.
//! - WebP output is lossless (the `image` encoder has no lossy mode).

use converter_core::{ConversionResult, ConvertError, Converter, Format, Progress, Result};
use image::codecs::gif::GifEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageError, ImageFormat};
use std::io::Cursor;

/// Largest side an ICO image can have.
const ICO_MAX_SIDE: u32 = 256;

/// GIF quantization speed (1 = best quality and very slow, 30 = fastest).
/// 10 matches the `gif` crate default and is ~20x faster than 1 on large images.
const GIF_SPEED: i32 = 10;

pub struct ImageConverter;

impl ImageConverter {
    /// Format ids accepted as input and output.
    pub const FORMATS: [&'static str; 7] = ["PNG", "JPG", "WEBP", "BMP", "GIF", "ICO", "TIFF"];

    fn parse_format(format: &str) -> Option<ImageFormat> {
        match format.to_uppercase().as_str() {
            "PNG" => Some(ImageFormat::Png),
            "JPG" | "JPEG" => Some(ImageFormat::Jpeg),
            "WEBP" => Some(ImageFormat::WebP),
            "BMP" => Some(ImageFormat::Bmp),
            "GIF" => Some(ImageFormat::Gif),
            "ICO" => Some(ImageFormat::Ico),
            "TIFF" | "TIF" => Some(ImageFormat::Tiff),
            _ => None,
        }
    }

    /// MIME type for a supported format id.
    pub fn mime_type(format: &str) -> &'static str {
        match Self::parse_format(format) {
            Some(ImageFormat::Png) => "image/png",
            Some(ImageFormat::Jpeg) => "image/jpeg",
            Some(ImageFormat::WebP) => "image/webp",
            Some(ImageFormat::Bmp) => "image/bmp",
            Some(ImageFormat::Gif) => "image/gif",
            Some(ImageFormat::Ico) => "image/x-icon",
            Some(ImageFormat::Tiff) => "image/tiff",
            _ => "application/octet-stream",
        }
    }

    fn decode_error(err: ImageError, format: &str) -> ConvertError {
        match err {
            ImageError::Limits(e) => ConvertError::TooLarge(e.to_string()),
            ImageError::Unsupported(e) => ConvertError::Unsupported(e.to_string()),
            other => ConvertError::Decode(format!("not a valid {format} file ({other})")),
        }
    }

    fn encode(img: &DynamicImage, target: ImageFormat) -> std::result::Result<Vec<u8>, ImageError> {
        let mut out = Cursor::new(Vec::new());
        match target {
            ImageFormat::Gif => {
                // The GIF encoder only takes 8-bit RGB(A); normalize gray and 16-bit images.
                let mut encoder = GifEncoder::new_with_speed(&mut out, GIF_SPEED);
                encoder.encode_frame(image::Frame::new(img.to_rgba8()))?;
            }
            ImageFormat::Ico => {
                // ICO is limited to 256x256: shrink larger images, keeping the aspect ratio.
                let rgba = if img.width() > ICO_MAX_SIDE || img.height() > ICO_MAX_SIDE {
                    img.resize(ICO_MAX_SIDE, ICO_MAX_SIDE, FilterType::Lanczos3)
                        .to_rgba8()
                } else {
                    img.to_rgba8()
                };
                DynamicImage::ImageRgba8(rgba).write_to(&mut out, ImageFormat::Ico)?;
            }
            ImageFormat::Tiff if matches!(img, DynamicImage::ImageLumaA8(_)) => {
                // The TIFF encoder has no gray+alpha mode.
                DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, target)?;
            }
            ImageFormat::Tiff if matches!(img, DynamicImage::ImageLumaA16(_)) => {
                DynamicImage::ImageRgba16(img.to_rgba16()).write_to(&mut out, target)?;
            }
            _ => img.write_to(&mut out, target)?,
        }
        Ok(out.into_inner())
    }
}

impl Converter for ImageConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        match (from, to) {
            (Format::Image(src), Format::Image(dst)) => {
                Self::parse_format(src).is_some() && Self::parse_format(dst).is_some()
            }
            _ => false,
        }
    }

    fn convert_with_progress(
        &self,
        input: &[u8],
        from: &Format,
        to: &Format,
        progress: Progress<'_>,
    ) -> Result<ConversionResult> {
        let unsupported = || ConvertError::Unsupported(format!("cannot convert {from} to {to}"));
        let (src, dst) = match (from, to) {
            (Format::Image(src), Format::Image(dst)) => (src.as_str(), dst.as_str()),
            _ => return Err(unsupported()),
        };
        let src_format = Self::parse_format(src).ok_or_else(unsupported)?;
        let dst_format = Self::parse_format(dst).ok_or_else(unsupported)?;

        if input.is_empty() {
            return Err(ConvertError::Decode("the file is empty".into()));
        }

        progress(0.0);
        let img = image::load_from_memory_with_format(input, src_format)
            .map_err(|e| Self::decode_error(e, src))?;
        progress(0.5);

        let data = Self::encode(&img, dst_format).map_err(|e| match e {
            ImageError::Limits(e) => ConvertError::TooLarge(e.to_string()),
            other => ConvertError::Encode(other.to_string()),
        })?;
        progress(1.0);

        Ok(ConversionResult {
            data,
            mime: Self::mime_type(dst).to_string(),
        })
    }
}
