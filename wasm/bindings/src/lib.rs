//! WebAssembly exports used by the web worker.
//!
//! Errors are thrown as JavaScript `Error`s whose message starts with a stable code
//! (`UNSUPPORTED`, `DECODE`, `ENCODE`, `TOO_LARGE`) followed by `: ` and a detail.

pub mod engine;

use converter_core::Options;
use wasm_bindgen::prelude::*;

/// Converts `input` from `source` to `target` (format ids or file extensions).
///
/// `quality` (1 to 100) applies to lossy outputs; `on_progress`, when given, is called with
/// a number between 0 and 1.
#[wasm_bindgen]
pub fn convert(
    input: &[u8],
    source: &str,
    target: &str,
    quality: Option<u8>,
    on_progress: Option<js_sys::Function>,
) -> Result<Vec<u8>, JsError> {
    let mut report = |fraction: f32| {
        if let Some(callback) = &on_progress {
            // A throwing callback must not abort the conversion.
            let _ = callback.call1(&JsValue::NULL, &JsValue::from_f64(f64::from(fraction)));
        }
    };
    engine::convert(input, source, target, &Options { quality }, &mut report)
        .map(|result| result.data)
        .map_err(|err| JsError::new(&err.to_string()))
}

/// Whether `source` can be converted into `target`.
#[wasm_bindgen]
pub fn supports(source: &str, target: &str) -> bool {
    engine::supports(source, target)
}

/// Decoded 8-bit RGBA pixels, handed to the browser's own image encoders.
#[cfg(feature = "image")]
#[wasm_bindgen]
pub struct RgbaImage {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

#[cfg(feature = "image")]
#[wasm_bindgen]
impl RgbaImage {
    #[wasm_bindgen(getter)]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[wasm_bindgen(getter)]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Moves the pixels out (`width * height * 4` bytes).
    #[wasm_bindgen(js_name = takeData)]
    pub fn take_data(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.data)
    }
}

/// Decodes an image to RGBA, with its EXIF orientation applied.
#[cfg(feature = "image")]
#[wasm_bindgen(js_name = decodeRgba)]
pub fn decode_rgba(input: &[u8], source: &str) -> Result<RgbaImage, JsError> {
    let id = engine::resolve(source).map_or(source, |(id, _)| id);
    converter_image::decode_rgba(input, id)
        .map(|p| RgbaImage {
            width: p.width,
            height: p.height,
            data: p.data,
        })
        .map_err(|err| JsError::new(&err.to_string()))
}
