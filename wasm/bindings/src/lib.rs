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

static PANIC: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Keeps the message of a panic. The module aborts on a panic, which the worker sees as a
/// trap; the message tells a file a parser choked on from memory running out.
#[wasm_bindgen(start)]
fn start() {
    std::panic::set_hook(Box::new(|info| {
        if let Ok(mut slot) = PANIC.lock() {
            *slot = Some(info.to_string());
        }
    }));
}

/// The message of the panic that stopped the last call, if one did.
#[wasm_bindgen(js_name = takePanic)]
pub fn take_panic() -> Option<String> {
    PANIC.lock().ok()?.take()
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

/// Encodes RGBA frames (`width * height * 4` bytes each, back to back) as an animated GIF
/// with the given frame durations.
#[cfg(feature = "image")]
#[wasm_bindgen(js_name = encodeGif)]
pub fn encode_gif(
    width: u32,
    height: u32,
    frames: Vec<u8>,
    delays_ms: &[u32],
) -> Result<Vec<u8>, JsError> {
    converter_image::encode_gif_frames(width, height, frames, delays_ms)
        .map_err(|err| JsError::new(&err.to_string()))
}

/// Whether the image has more than one frame (GIF, animated WebP, APNG).
#[cfg(feature = "image")]
#[wasm_bindgen(js_name = isAnimated)]
pub fn is_animated(input: &[u8], source: &str) -> bool {
    let id = engine::resolve(source).map_or(source, |(id, _)| id);
    converter_image::is_animated(input, id)
}

/// Registers a font, named like `LiberationSans-BoldItalic.ttf`: for text in SVG files,
/// and for PDF output.
#[cfg(any(feature = "svg", feature = "office"))]
#[wasm_bindgen(js_name = addFont)]
pub fn add_font(name: &str, data: Vec<u8>) {
    #[cfg(all(feature = "office", feature = "svg"))]
    converter_document::add_font(name, data.clone());
    #[cfg(all(feature = "office", not(feature = "svg")))]
    converter_document::add_font(name, data);
    #[cfg(feature = "svg")]
    converter_image::add_font(name, data);
}

/// The font files a document conversion draws with (Word and PowerPoint files are scanned
/// for the fonts they name), for the caller to fetch and register with `addFont`.
#[cfg(feature = "office")]
#[wasm_bindgen(js_name = documentFonts)]
pub fn document_fonts(input: &[u8], source: &str, target: &str) -> Vec<String> {
    let id = |f: &str| engine::resolve(f).map_or(f.to_ascii_uppercase(), |(id, _)| id.to_string());
    converter_document::fonts_for(input, &id(source), &id(target))
}

/// Whether an SVG file has text, and so needs fonts.
#[cfg(feature = "svg")]
#[wasm_bindgen(js_name = svgHasText)]
pub fn svg_has_text(input: &[u8]) -> bool {
    converter_image::svg_has_text(input)
}

/// AAC-LC encoder fed in pieces: the video pipeline uses it when the browser has no AAC
/// encoder of its own.
#[cfg(feature = "audio")]
#[wasm_bindgen]
pub struct AacEncoder {
    inner: converter_audio::AacStream,
}

#[cfg(feature = "audio")]
#[wasm_bindgen]
impl AacEncoder {
    /// Whether AAC-LC can be encoded at this rate and channel count.
    pub fn supports(sample_rate: u32, channels: u32) -> bool {
        converter_audio::AacStream::supports(sample_rate, channels as usize)
    }

    /// `bitrate` in bits per second; without it, quality 85 applies.
    #[wasm_bindgen(constructor)]
    pub fn new(
        sample_rate: u32,
        channels: u32,
        bitrate: Option<u32>,
    ) -> Result<AacEncoder, JsError> {
        converter_audio::AacStream::new(sample_rate, channels as usize, bitrate)
            .map(|inner| AacEncoder { inner })
            .map_err(|err| JsError::new(&err.to_string()))
    }

    /// The AudioSpecificConfig, the decoder configuration's `description`.
    #[wasm_bindgen(getter)]
    pub fn description(&self) -> Vec<u8> {
        self.inner.audio_specific_config().to_vec()
    }

    /// Samples per channel the decoded output is delayed by.
    #[wasm_bindgen(getter)]
    pub fn delay(&self) -> u32 {
        self.inner.delay() as u32
    }

    /// Encodes interleaved samples; returns the packets (raw AAC frames) completed so far.
    pub fn encode(&mut self, samples: &[f32]) -> Result<js_sys::Array, JsError> {
        self.inner
            .encode(samples)
            .map(|packets| {
                packets
                    .iter()
                    .map(|p| js_sys::Uint8Array::from(p.as_slice()))
                    .collect()
            })
            .map_err(|err| JsError::new(&err.to_string()))
    }

    /// Ends the stream and returns the last packets.
    pub fn flush(&mut self) -> js_sys::Array {
        self.inner
            .finish()
            .iter()
            .map(|p| js_sys::Uint8Array::from(p.as_slice()))
            .collect()
    }
}
