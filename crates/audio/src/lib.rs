// `converter-audio` - audio conversion utilities.
// Purpose: implement audio conversions using `symphonia` where appropriate.
// This crate depends on `converter-core` for shared types/traits.

use anyhow::Result;
use converter_core::{ConversionResult, Converter, Format};

pub struct AudioConverter;

impl Converter for AudioConverter {
    fn convert(&self, input: &[u8], _from: &Format, _to: &Format) -> Result<ConversionResult> {
        // Placeholder: real implementation should use `symphonia` decoders/encoders.
        Ok(ConversionResult { data: input.to_vec(), mime: "application/octet-stream".into() })
    }
}

// NOTE: When targeting WASM, ensure to enable only features supported in wasm32.
