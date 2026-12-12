//! Image conversion backend built on the `image` crate.
//!
//! Input: PNG, JPG, WEBP, BMP, GIF, ICO, TIFF, plus HEIC with the `heic` feature and SVG
//! with the `svg` feature. Output: PNG, JPG, WEBP, BMP, GIF, ICO, TIFF, plus AVIF with the
//! `avif` feature.
//!
//! - The real format is detected from the file signature, so misnamed files still convert.
//! - EXIF orientation is applied to the pixels; EXIF metadata (GPS, camera details) is not
//!   copied to the output. ICC color profiles are kept where the output format allows.
//! - Animated GIF, WebP and PNG keep their animation when converted to GIF, WebP or PNG;
//!   other formats get the first frame.
//! - WebP output is lossless (the web app produces lossy WebP with the browser's encoder,
//!   from pixels returned by [`decode_rgba`]).

mod animation;
mod decode;
mod encode;
#[cfg(feature = "heic")]
mod heic;
mod quantize;
#[cfg(feature = "svg")]
mod svg;

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};
use decode::Decoded;
use image::{ImageError, ImageFormat};

pub use encode::ICO_SIZES;
#[cfg(feature = "svg")]
pub use svg::{add_font, has_text as svg_has_text};

pub struct ImageConverter;

const READABLE: [ImageFormat; 7] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::WebP,
    ImageFormat::Bmp,
    ImageFormat::Gif,
    ImageFormat::Ico,
    ImageFormat::Tiff,
];

/// Outputs that keep every frame of an animated source (GIF, animated WebP, APNG). The
/// others get its first frame.
const ANIMATED_OUTPUTS: [ImageFormat; 3] = [ImageFormat::Gif, ImageFormat::WebP, ImageFormat::Png];

/// What an input is decoded with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Raster(ImageFormat),
    #[cfg(feature = "heic")]
    Heic,
    #[cfg(feature = "svg")]
    Svg,
}

impl ImageConverter {
    pub const INPUTS: &'static [&'static str] = &[
        "PNG",
        "JPG",
        "WEBP",
        "BMP",
        "GIF",
        "ICO",
        "TIFF",
        #[cfg(feature = "heic")]
        "HEIC",
        #[cfg(feature = "svg")]
        "SVG",
    ];

    pub const OUTPUTS: &'static [&'static str] = &[
        "PNG",
        "JPG",
        "WEBP",
        "BMP",
        "GIF",
        "ICO",
        "TIFF",
        #[cfg(feature = "avif")]
        "AVIF",
    ];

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

    fn input_source(id: &str) -> Option<Source> {
        match id.to_uppercase().as_str() {
            #[cfg(feature = "heic")]
            "HEIC" | "HEIF" => Some(Source::Heic),
            #[cfg(feature = "svg")]
            "SVG" => Some(Source::Svg),
            _ => Self::parse(id)
                .filter(|f| READABLE.contains(f))
                .map(Source::Raster),
        }
    }

    fn output_format(id: &str) -> Option<ImageFormat> {
        Self::parse(id).filter(|&f| f != ImageFormat::Avif || cfg!(feature = "avif"))
    }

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

/// The source the bytes actually are. Files are often misnamed (a PNG saved as `.jpg`),
/// so the signature wins over the declared format when it is one we can read.
fn detect(input: &[u8], declared: Source) -> Source {
    #[cfg(feature = "heic")]
    if heic::is_heic(input) {
        return Source::Heic;
    }
    #[cfg(feature = "svg")]
    if declared == Source::Svg {
        return Source::Svg;
    }
    match declared {
        Source::Raster(format) => Source::Raster(decode::detect(input, format, &READABLE)),
        #[allow(unreachable_patterns)]
        other => match image::guess_format(input) {
            Ok(found) if READABLE.contains(&found) => Source::Raster(found),
            _ => other,
        },
    }
}

/// Decodes the still image (the first frame of an animation). `target` lets vector
/// sources render at the size the output needs.
#[cfg_attr(not(feature = "svg"), allow(unused_variables))]
fn decode_source(input: &[u8], source: Source, target: Option<ImageFormat>) -> Result<Decoded> {
    match source {
        Source::Raster(format) => decode::decode(input, format),
        #[cfg(feature = "heic")]
        Source::Heic => heic::decode(input),
        #[cfg(feature = "svg")]
        Source::Svg => {
            // Icons get every size from one sharp 256-pixel rendering.
            let fit = (target == Some(ImageFormat::Ico)).then_some(256);
            svg::decode(input, fit)
        }
    }
}

/// Whether the input has more than one frame.
pub fn is_animated(input: &[u8], source: &str) -> bool {
    match ImageConverter::input_source(source).map(|s| detect(input, s)) {
        Some(Source::Raster(format)) => {
            matches!(decode::decode_frames(input, format), Ok(Some(_)))
        }
        _ => false,
    }
}

/// Encodes RGBA frames as an animated GIF: `frames` holds `delays_ms.len()` frames of
/// `width * height * 4` bytes, back to back. Used for video to GIF.
pub fn encode_gif_frames(
    width: u32,
    height: u32,
    frames: Vec<u8>,
    delays_ms: &[u32],
) -> Result<Vec<u8>> {
    let size = width as usize * height as usize * 4;
    if size == 0 || frames.len() != size * delays_ms.len() {
        return Err(ConvertError::Encode(
            "frame data does not match the frame size".into(),
        ));
    }
    let frames = frames
        .chunks_exact(size)
        .zip(delays_ms)
        .map(|(data, &delay_ms)| animation::AnimationFrame {
            image: image::RgbaImage::from_raw(width, height, data.to_vec()).expect("frame size"),
            delay_ms,
        })
        .collect();
    let anim = animation::Animation {
        width,
        height,
        frames,
    };
    let mut out = std::io::Cursor::new(Vec::new());
    animation::encode_gif(&anim, &mut out).map_err(|e| match e {
        ImageError::Limits(e) => ConvertError::TooLarge(e.to_string()),
        other => ConvertError::Encode(other.to_string()),
    })?;
    Ok(out.into_inner())
}

pub struct RgbaPixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Decodes an image to 8-bit RGBA, with its orientation applied.
pub fn decode_rgba(input: &[u8], source: &str) -> Result<RgbaPixels> {
    let declared = ImageConverter::input_source(source)
        .ok_or_else(|| ConvertError::Unsupported(format!("cannot read {source} images")))?;
    let image = decode_source(input, detect(input, declared), None)?
        .image
        .into_rgba8();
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
                Self::input_source(src).is_some() && Self::output_format(dst).is_some()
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
        let declared = Self::input_source(from.as_str()).expect("checked by supports");
        let target = Self::output_format(to.as_str()).expect("checked by supports");

        progress(0.0);
        let source = detect(input, declared);
        let decoded = decode_source(input, source, Some(target))?;
        let animation = match source {
            Source::Raster(format) if ANIMATED_OUTPUTS.contains(&target) => {
                decode::decode_frames(input, format)?.and_then(animation::Animation::from_frames)
            }
            _ => None,
        };
        progress(0.5);

        let data = encode::encode(&decoded, animation, target, options).map_err(|e| match e {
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
