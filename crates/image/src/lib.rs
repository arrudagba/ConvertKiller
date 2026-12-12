//! Image conversion backend built on the `image` crate.
//!
//! Input: PNG, JPG, WEBP, BMP, GIF, ICO, TIFF. Output: the same, plus AVIF with the `avif`
//! feature.
//!
//! - The real format is detected from the file signature, so misnamed files still convert.
//! - EXIF orientation is applied to the pixels; EXIF metadata (GPS, camera details) is not
//!   copied to the output. ICC color profiles are kept where the output format allows.
//! - Animated GIF and WebP keep their animation when converted to GIF; other formats get
//!   the first frame.
//! - WebP output is lossless (the web app produces lossy WebP with the browser's encoder,
//!   from pixels returned by [`decode_rgba`]).

mod decode;
mod encode;

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};
use image::{ImageError, ImageFormat};

pub use encode::ICO_SIZES;

pub struct ImageConverter;

/// Formats that can be read.
const READABLE: [ImageFormat; 7] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::WebP,
    ImageFormat::Bmp,
    ImageFormat::Gif,
    ImageFormat::Ico,
    ImageFormat::Tiff,
];

impl ImageConverter {
    /// Format ids accepted as input.
    pub const INPUTS: [&'static str; 7] = ["PNG", "JPG", "WEBP", "BMP", "GIF", "ICO", "TIFF"];

    /// Format ids produced as output.
    #[cfg(not(feature = "avif"))]
    pub const OUTPUTS: &'static [&'static str] =
        &["PNG", "JPG", "WEBP", "BMP", "GIF", "ICO", "TIFF"];
    #[cfg(feature = "avif")]
    pub const OUTPUTS: &'static [&'static str] =
        &["PNG", "JPG", "WEBP", "BMP", "GIF", "ICO", "TIFF", "AVIF"];

    fn parse(format: &str) -> Option<ImageFormat> {
        match format.to_uppercase().as_str() {
            "PNG" => Some(ImageFormat::Png),
            "JPG" | "JPEG" => Some(ImageFormat::Jpeg),
            "WEBP" => Some(ImageFormat::WebP),
            "BMP" => Some(ImageFormat::Bmp),
            "GIF" => Some(ImageFormat::Gif),
            "ICO" => Some(ImageFormat::Ico),
            "TIFF" | "TIF" => Some(ImageFormat::Tiff),
            "AVIF" => Some(ImageFormat::Avif),
            _ => None,
        }
    }

    fn input_format(id: &str) -> Option<ImageFormat> {
        Self::parse(id).filter(|f| READABLE.contains(f))
    }

    fn output_format(id: &str) -> Option<ImageFormat> {
        Self::parse(id).filter(|&f| f != ImageFormat::Avif || cfg!(feature = "avif"))
    }

    /// MIME type for a format id.
    pub fn mime_type(format: &str) -> &'static str {
        match Self::parse(format) {
            Some(ImageFormat::Png) => "image/png",
            Some(ImageFormat::Jpeg) => "image/jpeg",
            Some(ImageFormat::WebP) => "image/webp",
            Some(ImageFormat::Bmp) => "image/bmp",
            Some(ImageFormat::Gif) => "image/gif",
            Some(ImageFormat::Ico) => "image/x-icon",
            Some(ImageFormat::Tiff) => "image/tiff",
            Some(ImageFormat::Avif) => "image/avif",
            _ => "application/octet-stream",
        }
    }
}

/// RGBA pixels of a decoded image, orientation applied.
pub struct RgbaPixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Decodes `input` into 8-bit RGBA, applying the EXIF orientation. Used by the web app to
/// hand pixels to the browser's own encoders.
pub fn decode_rgba(input: &[u8], source: &str) -> Result<RgbaPixels> {
    let declared = ImageConverter::input_format(source)
        .ok_or_else(|| ConvertError::Unsupported(format!("cannot read {source} images")))?;
    let format = decode::detect(input, declared, &READABLE);
    let image = decode::decode(input, format)?.image.into_rgba8();
    Ok(RgbaPixels {
        width: image.width(),
        height: image.height(),
        data: image.into_raw(),
    })
}

impl Converter for ImageConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        match (from, to) {
            (Format::Image(src), Format::Image(dst)) => {
                Self::input_format(src).is_some() && Self::output_format(dst).is_some()
            }
            _ => false,
        }
    }

    fn convert_with(
        &self,
        input: &[u8],
        from: &Format,
        to: &Format,
        options: &Options,
        progress: Progress<'_>,
    ) -> Result<ConversionResult> {
        if !self.supports(from, to) {
            return Err(ConvertError::Unsupported(format!(
                "cannot convert {from} to {to}"
            )));
        }
        let declared = Self::input_format(from.as_str()).expect("checked by supports");
        let target = Self::output_format(to.as_str()).expect("checked by supports");

        progress(0.0);
        let format = decode::detect(input, declared, &READABLE);
        let decoded = decode::decode(input, format)?;
        let frames = if target == ImageFormat::Gif {
            decode::decode_frames(input, format)?
        } else {
            None
        };
        progress(0.5);

        let data = encode::encode(&decoded, frames, target, options).map_err(|e| match e {
            ImageError::Limits(e) => ConvertError::TooLarge(e.to_string()),
            other => ConvertError::Encode(other.to_string()),
        })?;
        progress(1.0);

        Ok(ConversionResult {
            data,
            mime: Self::mime_type(to.as_str()).to_string(),
        })
    }
}
