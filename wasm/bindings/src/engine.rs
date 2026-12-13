//! Platform-independent entry point of the conversion engine.
//!
//! The WebAssembly exports in `lib.rs` are thin wrappers around this module, which keeps
//! the routing logic testable with a plain `cargo test`. Which converters exist depends
//! on the crate features (`image`, `audio`, `avif`).

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};
use converter_video::VideoConverter;

/// Maps a file extension or format id to its canonical id and category.
pub fn resolve(format: &str) -> Option<(&'static str, &'static str)> {
    let id = match format
        .trim()
        .trim_start_matches('.')
        .to_uppercase()
        .as_str()
    {
        "PNG" | "APNG" => ("PNG", "image"),
        "JPG" | "JPEG" | "JPE" | "JFIF" => ("JPG", "image"),
        "WEBP" => ("WEBP", "image"),
        "BMP" => ("BMP", "image"),
        "GIF" => ("GIF", "image"),
        "ICO" => ("ICO", "image"),
        "TIFF" | "TIF" => ("TIFF", "image"),
        "AVIF" => ("AVIF", "image"),
        "HEIC" | "HEIF" => ("HEIC", "image"),
        "SVG" | "SVGZ" => ("SVG", "image"),
        "MP3" => ("MP3", "audio"),
        "WAV" | "WAVE" => ("WAV", "audio"),
        "FLAC" => ("FLAC", "audio"),
        "OGG" | "OGA" => ("OGG", "audio"),
        "OPUS" => ("OPUS", "audio"),
        "AAC" => ("AAC", "audio"),
        "M4A" => ("M4A", "audio"),
        "MP4" | "M4V" => ("MP4", "video"),
        "WEBM" => ("WEBM", "video"),
        "MKV" => ("MKV", "video"),
        "MOV" | "QT" => ("MOV", "video"),
        "MD" | "MARKDOWN" | "MKD" => ("MD", "document"),
        "HTML" | "HTM" | "XHTML" => ("HTML", "document"),
        "TXT" | "TEXT" => ("TXT", "document"),
        "DOCX" => ("DOCX", "document"),
        "PPTX" => ("PPTX", "document"),
        "PDF" => ("PDF", "document"),
        "JSON" => ("JSON", "data"),
        "YAML" | "YML" => ("YAML", "data"),
        "TOML" => ("TOML", "data"),
        "CSV" => ("CSV", "data"),
        _ => return None,
    };
    Some(id)
}

fn format_of(raw: &str) -> Result<Format> {
    resolve(raw)
        .map(|(id, category)| Format::new(id, category))
        .ok_or_else(|| ConvertError::Unsupported(format!("unknown format {}", raw.to_uppercase())))
}

fn converter_for(format: &Format) -> Option<&'static dyn Converter> {
    match format {
        #[cfg(feature = "image")]
        Format::Image(_) => Some(&converter_image::ImageConverter),
        #[cfg(feature = "audio")]
        Format::Audio(_) => Some(&converter_audio::AudioConverter),
        #[cfg(feature = "document")]
        Format::Document(_) | Format::Data(_) => Some(&converter_document::DocumentConverter),
        Format::Video(_) => Some(&VideoConverter),
        _ => None,
    }
}

/// Whether `source` can be converted into `target`. Accepts extensions and aliases.
pub fn supports(source: &str, target: &str) -> bool {
    match (format_of(source), format_of(target)) {
        (Ok(from), Ok(to)) => converter_for(&from).is_some_and(|c| c.supports(&from, &to)),
        _ => false,
    }
}

/// Converts `input` from `source` to `target`, reporting progress in `0.0..=1.0`.
pub fn convert(
    input: &[u8],
    source: &str,
    target: &str,
    options: &Options,
    progress: Progress<'_>,
) -> Result<ConversionResult> {
    let from = format_of(source)?;
    let to = format_of(target)?;
    let converter = converter_for(&from)
        .filter(|c| c.supports(&from, &to))
        .ok_or_else(|| ConvertError::Unsupported(format!("cannot convert {from} to {to}")))?;
    converter.convert_with(input, &from, &to, options, progress)
}

/// Every format id the engine knows about, in display order.
pub const KNOWN_FORMATS: [&str; 31] = [
    "PNG", "JPG", "WEBP", "BMP", "GIF", "ICO", "TIFF", "AVIF", "HEIC", "SVG", "MP3", "WAV", "FLAC",
    "OGG", "OPUS", "AAC", "M4A", "MP4", "WEBM", "MKV", "MOV", "MD", "HTML", "TXT", "DOCX", "PPTX",
    "PDF", "JSON", "YAML", "TOML", "CSV",
];

/// For each known format, the targets it can be converted into (excluding itself).
pub fn capabilities() -> Vec<(&'static str, Vec<&'static str>)> {
    KNOWN_FORMATS
        .iter()
        .map(|&src| {
            let targets = KNOWN_FORMATS
                .iter()
                .copied()
                .filter(|&dst| dst != src && supports(src, dst))
                .collect();
            (src, targets)
        })
        .collect()
}
