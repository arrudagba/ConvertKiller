//! Shared types and traits for the ConvertKiller conversion engine.
//!
//! This crate is intentionally dependency-free: it only defines the format model,
//! the error type and the [`Converter`] trait implemented by each backend.

use std::fmt;

/// A file format, tagged with its media category.
///
/// The inner string is the canonical upper-case format id (for example `PNG`, `JPG`, `MP3`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Format {
    Image(String),
    Audio(String),
    Video(String),
    Document(String),
    Data(String),
    /// Formats outside the known categories.
    Custom(String),
}

impl Format {
    /// Builds a format from a raw id and a category name (`image`, `audio`, `video`).
    pub fn new(id: &str, category: &str) -> Self {
        let id = id.trim().to_uppercase();
        match category {
            "image" => Format::Image(id),
            "audio" => Format::Audio(id),
            "video" => Format::Video(id),
            "document" => Format::Document(id),
            "data" => Format::Data(id),
            _ => Format::Custom(id),
        }
    }

    /// The upper-case format id.
    pub fn as_str(&self) -> &str {
        match self {
            Format::Image(s)
            | Format::Audio(s)
            | Format::Video(s)
            | Format::Document(s)
            | Format::Data(s)
            | Format::Custom(s) => s,
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Output of a successful conversion.
#[derive(Debug, Clone)]
pub struct ConversionResult {
    /// Encoded bytes of the converted file.
    pub data: Vec<u8>,
    /// MIME type of `data`, for example `image/png`.
    pub mime: String,
}

/// Why a conversion failed.
///
/// Each variant maps to a stable [`code`](ConvertError::code) that the web app uses to show
/// a meaningful message instead of parsing free-form text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertError {
    /// The format, the codec inside the file, or the requested pair is not supported.
    Unsupported(String),
    /// The input could not be read: corrupted, truncated, or not the declared format.
    Decode(String),
    /// The decoded data could not be written in the target format.
    Encode(String),
    /// The input exceeds what can be processed safely in memory.
    TooLarge(String),
}

impl ConvertError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            ConvertError::Unsupported(_) => "UNSUPPORTED",
            ConvertError::Decode(_) => "DECODE",
            ConvertError::Encode(_) => "ENCODE",
            ConvertError::TooLarge(_) => "TOO_LARGE",
        }
    }

    /// Human-readable detail.
    pub fn detail(&self) -> &str {
        match self {
            ConvertError::Unsupported(s)
            | ConvertError::Decode(s)
            | ConvertError::Encode(s)
            | ConvertError::TooLarge(s) => s,
        }
    }
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.detail())
    }
}

impl std::error::Error for ConvertError {}

pub type Result<T> = std::result::Result<T, ConvertError>;

/// Progress callback, called with a fraction in `0.0..=1.0`.
pub type Progress<'a> = &'a mut dyn FnMut(f32);

/// Encoder settings chosen by the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Quality of lossy encoders, from 1 (smallest) to 100 (best).
    /// `None` uses each encoder's default. Lossless formats ignore it.
    pub quality: Option<u8>,
}

impl Options {
    /// Default quality of lossy encoders.
    pub const DEFAULT_QUALITY: u8 = 85;

    pub fn with_quality(quality: u8) -> Self {
        Self {
            quality: Some(quality),
        }
    }

    /// The requested quality clamped to `1..=100`, or the default.
    pub fn quality(&self) -> u8 {
        self.quality.unwrap_or(Self::DEFAULT_QUALITY).clamp(1, 100)
    }
}

/// A conversion backend. Implementations work purely in memory.
pub trait Converter {
    /// Whether converting `from` into `to` is supported.
    fn supports(&self, from: &Format, to: &Format) -> bool;

    /// Converts `input` with `options`, reporting progress through `progress`.
    fn convert_with(
        &self,
        input: &[u8],
        from: &Format,
        to: &Format,
        options: &Options,
        progress: Progress<'_>,
    ) -> Result<ConversionResult>;

    /// Converts `input` with default options and no progress reporting.
    fn convert(&self, input: &[u8], from: &Format, to: &Format) -> Result<ConversionResult> {
        self.convert_with(input, from, to, &Options::default(), &mut |_| {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_normalizes_id_and_category() {
        assert_eq!(Format::new(" png ", "image"), Format::Image("PNG".into()));
        assert_eq!(Format::new("mp3", "audio"), Format::Audio("MP3".into()));
        assert_eq!(Format::new("mp4", "video"), Format::Video("MP4".into()));
        assert_eq!(Format::new("md", "document"), Format::Document("MD".into()));
        assert_eq!(Format::new("x", "other"), Format::Custom("X".into()));
        assert_eq!(Format::new("jpg", "image").to_string(), "JPG");
    }

    #[test]
    fn quality_is_clamped_and_defaults_to_85() {
        assert_eq!(Options::default().quality(), 85);
        assert_eq!(Options::with_quality(0).quality(), 1);
        assert_eq!(Options::with_quality(200).quality(), 100);
        assert_eq!(Options::with_quality(40).quality(), 40);
    }

    #[test]
    fn error_codes_are_stable() {
        let cases = [
            (ConvertError::Unsupported("x".into()), "UNSUPPORTED"),
            (ConvertError::Decode("x".into()), "DECODE"),
            (ConvertError::Encode("x".into()), "ENCODE"),
            (ConvertError::TooLarge("x".into()), "TOO_LARGE"),
        ];
        for (err, code) in cases {
            assert_eq!(err.code(), code);
            assert_eq!(err.detail(), "x");
            assert_eq!(err.to_string(), format!("{code}: x"));
        }
    }
}
