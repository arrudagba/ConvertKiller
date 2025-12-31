// `converter-image` - image conversion utilities.
// Purpose: provide image conversion implementations using the `image` crate.
// This crate depends on `converter-core` for shared types/traits.

use anyhow::Result;
use converter_core::{ConversionResult, Converter, Format};

/// A placeholder image converter implementation.
/// Real implementations would use `image::ImageDecoder`/`DynamicImage` APIs.
pub struct ImageConverter;

impl Converter for ImageConverter {
    fn convert(&self, input: &[u8], _from: &Format, _to: &Format) -> Result<ConversionResult> {
        // Placeholder: echo input back. Replace with real image processing.
        Ok(ConversionResult { data: input.to_vec(), mime: "application/octet-stream".into() })
    }
}

// NOTE: Prepare this crate to compile for wasm32-unknown-unknown; avoid
// using filesystem or blocking threads in implementations.
