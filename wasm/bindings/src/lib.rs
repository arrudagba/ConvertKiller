// `wasm-bindings` - wasm-bindgen glue to expose conversion functions to JS.
// Purpose: provide lightweight exports that can be called from the web worker.

use wasm_bindgen::prelude::*;
use converter_core::{Converter, Format};
use converter_image::ImageConverter;
use converter_audio::AudioConverter;

/// Convert image from one format to another.
/// Returns the converted image as a Vec<u8> (Uint8Array in JS).
///
/// # Arguments
/// * `input` - Input image bytes
/// * `source` - Source format (e.g., "png", "jpg")
/// * `target` - Target format (e.g., "webp", "bmp")
///
/// # Returns
/// Converted image bytes or throws JsValue error
#[wasm_bindgen]
pub fn convert_image(input: &[u8], source: &str, target: &str) -> Result<Vec<u8>, JsValue> {
    let converter = ImageConverter;
    
    let from = Format::from_str(source, "image");
    let to = Format::from_str(target, "image");

    if !converter.supports(&from, &to) {
        return Err(JsValue::from_str(&format!(
            "Unsupported conversion: {} → {}",
            source, target
        )));
    }

    match converter.convert(input, &from, &to) {
        Ok(result) => Ok(result.data),
        Err(e) => Err(JsValue::from_str(&format!("Conversion failed: {}", e))),
    }
}

/// Convert audio from one format to another.
/// Currently supports decoding MP3/WAV/FLAC/OGG and encoding to WAV.
///
/// # Arguments
/// * `input` - Input audio bytes
/// * `source` - Source format (e.g., "mp3", "flac")
/// * `target` - Target format (currently only "wav" supported)
///
/// # Returns
/// Converted audio bytes or throws JsValue error
#[wasm_bindgen]
pub fn convert_audio(input: &[u8], source: &str, target: &str) -> Result<Vec<u8>, JsValue> {
    let converter = AudioConverter;
    
    let from = Format::from_str(source, "audio");
    let to = Format::from_str(target, "audio");

    if !converter.supports(&from, &to) {
        return Err(JsValue::from_str(&format!(
            "Unsupported conversion: {} → {} (Note: only WAV output currently supported)",
            source, target
        )));
    }

    match converter.convert(input, &from, &to) {
        Ok(result) => Ok(result.data),
        Err(e) => Err(JsValue::from_str(&format!("Conversion failed: {}", e))),
    }
}

/// Convert video from one format to another.
/// Currently a placeholder - requires FFmpeg WASM integration.
///
/// # Arguments
/// * `input` - Input video bytes
/// * `source` - Source format
/// * `target` - Target format
///
/// # Returns
/// Error indicating feature not yet implemented
#[wasm_bindgen]
pub fn convert_video(_input: &[u8], source: &str, target: &str) -> Result<Vec<u8>, JsValue> {
    Err(JsValue::from_str(&format!(
        "Video conversion ({} → {}) not yet implemented. Requires FFmpeg WASM integration.",
        source, target
    )))
}

// Note: To build this:
// 1. Install wasm-pack: cargo install wasm-pack
// 2. Build: wasm-pack build --target web --out-dir ../../public/wasm
// 3. This generates .wasm + .js + .d.ts files
// 4. The worker imports: import init, { convert_image } from '/wasm/bindings.js';
// 5. Call await init() before using any functions
