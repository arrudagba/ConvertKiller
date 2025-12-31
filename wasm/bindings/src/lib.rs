// `wasm-bindings` - wasm-bindgen glue to expose conversion functions to JS.
// Purpose: provide lightweight exports that can be called from the web worker.

use wasm_bindgen::prelude::*;
use anyhow::Result;

/// Simple pass-through exported function for demonstration and testing.
/// Accepts bytes and returns the same bytes back to JS as a Uint8Array.
#[wasm_bindgen]
pub fn convert_bytes(input: &[u8]) -> Vec<u8> {
    // Real implementation should dispatch to converters from `converter-core`.
    input.to_vec()
}

// Note: When building, run `wasm-pack` or `cargo build --target wasm32-unknown-unknown`
// and then run `wasm-bindgen` to generate JS glue suitable for consumption by the
// web worker. This crate intentionally keeps logic minimal to simplify initial builds.
