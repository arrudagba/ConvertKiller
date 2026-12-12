//! WebAssembly exports used by the web worker.
//!
//! Errors are thrown as JavaScript `Error`s whose message starts with a stable code
//! (`UNSUPPORTED`, `DECODE`, `ENCODE`, `TOO_LARGE`) followed by `: ` and a detail.

pub mod engine;

use wasm_bindgen::prelude::*;

/// Converts `input` from `source` to `target` (format ids or file extensions).
///
/// `on_progress`, when given, is called with a number between 0 and 1.
#[wasm_bindgen]
pub fn convert(
    input: &[u8],
    source: &str,
    target: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<Vec<u8>, JsError> {
    let mut report = |fraction: f32| {
        if let Some(callback) = &on_progress {
            // A throwing callback must not abort the conversion.
            let _ = callback.call1(&JsValue::NULL, &JsValue::from_f64(f64::from(fraction)));
        }
    };
    engine::convert(input, source, target, &mut report)
        .map(|result| result.data)
        .map_err(|err| JsError::new(&err.to_string()))
}

/// Whether `source` can be converted into `target`.
#[wasm_bindgen]
pub fn supports(source: &str, target: &str) -> bool {
    engine::supports(source, target)
}
