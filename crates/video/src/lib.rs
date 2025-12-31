// `converter-video` - placeholder for FFmpeg WASM wrapper.
// Purpose: provide an adapter surface for future FFmpeg WASM integration.
// At the moment this crate contains documented placeholders and types.

use anyhow::Result;
use converter_core::{ConversionResult, Converter, Format};

/// VideoConverter will eventually call into an FFmpeg WASM binary/runtime.
/// For now it acts as a stub to keep the workspace compiling.
pub struct VideoConverter;

impl Converter for VideoConverter {
    fn convert(&self, input: &[u8], _from: &Format, _to: &Format) -> Result<ConversionResult> {
        // Placeholder: FFmpeg WASM integration should be implemented here.
        Ok(ConversionResult { data: input.to_vec(), mime: "application/octet-stream".into() })
    }
}

// Documentation:
// - This crate is intentionally minimal. When integrating an FFmpeg WASM build,
//   expose a small API here that accepts bytes and returns converted bytes.
