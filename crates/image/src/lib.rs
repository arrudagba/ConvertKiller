// `converter-image` - image conversion utilities.
// Purpose: provide image conversion implementations using the `image` crate.
// This crate depends on `converter-core` for shared types/traits.

use anyhow::{anyhow, Result};
use converter_core::{ConversionResult, Converter, Format};
use image::ImageFormat;
use std::io::Cursor;

/// Real image converter implementation using the `image` crate.
/// Supports: PNG, JPG/JPEG, WEBP, BMP, GIF, ICO, TIFF
pub struct ImageConverter;

impl ImageConverter {
    /// Parse format string to ImageFormat
    fn parse_format(format: &str) -> Result<ImageFormat> {
        match format.to_uppercase().as_str() {
            "PNG" => Ok(ImageFormat::Png),
            "JPG" | "JPEG" => Ok(ImageFormat::Jpeg),
            "WEBP" => Ok(ImageFormat::WebP),
            "BMP" => Ok(ImageFormat::Bmp),
            "GIF" => Ok(ImageFormat::Gif),
            "ICO" => Ok(ImageFormat::Ico),
            "TIFF" | "TIF" => Ok(ImageFormat::Tiff),
            _ => Err(anyhow!("Unsupported image format: {}", format)),
        }
    }

    /// Get MIME type for format
    fn get_mime_type(format: &str) -> &'static str {
        match format.to_uppercase().as_str() {
            "PNG" => "image/png",
            "JPG" | "JPEG" => "image/jpeg",
            "WEBP" => "image/webp",
            "BMP" => "image/bmp",
            "GIF" => "image/gif",
            "ICO" => "image/x-icon",
            "TIFF" | "TIF" => "image/tiff",
            _ => "application/octet-stream",
        }
    }
}

impl Converter for ImageConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        // Only support image-to-image conversions
        match (from, to) {
            (Format::Image(src), Format::Image(dst)) => {
                Self::parse_format(src).is_ok() && Self::parse_format(dst).is_ok()
            }
            _ => false,
        }
    }

    fn convert(&self, input: &[u8], from: &Format, to: &Format) -> Result<ConversionResult> {
        // Extract format strings
        let (src_format, dst_format) = match (from, to) {
            (Format::Image(src), Format::Image(dst)) => (src.as_str(), dst.as_str()),
            _ => return Err(anyhow!("Both formats must be images")),
        };

        // Parse formats
        let src_img_format = Self::parse_format(src_format)?;
        let dst_img_format = Self::parse_format(dst_format)?;

        // Load image from bytes
        let img = image::load_from_memory_with_format(input, src_img_format)
            .map_err(|e| anyhow!("Failed to load image: {}", e))?;

        // Convert to target format
        let mut output = Vec::new();
        let mut cursor = Cursor::new(&mut output);
        
        img.write_to(&mut cursor, dst_img_format)
            .map_err(|e| anyhow!("Failed to encode image: {}", e))?;

        Ok(ConversionResult {
            data: output,
            mime: Self::get_mime_type(dst_format).to_string(),
        })
    }
}

// NOTE: This crate is designed to compile for wasm32-unknown-unknown.
// The `image` crate is WASM-compatible and does not use filesystem or threads.
//
// KNOWN LIMITATIONS:
// - Animated GIFs: Only the first frame is decoded/encoded. Animation is lost.
// - Future work: Use `gif` crate directly for proper animation handling.
