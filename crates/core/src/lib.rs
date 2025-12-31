// `converter-core` - shared traits and types for the converter monorepo.
// Purpose: define common formats, result types and conversion traits
// used by other crates. Keep this crate minimal and dependency-light.

use anyhow::Result;

/// Represents a generic format category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    Image(String),
    Audio(String),
    Video(String),
    /// For experimental or uncommon formats
    Custom(String),
}

/// Result of a conversion operation.
pub struct ConversionResult {
    /// Raw bytes of the converted file
    pub data: Vec<u8>,
    /// MIME type of the produced data, e.g. "image/png"
    pub mime: String,
}

/// Trait implemented by conversion backends.
/// Implementations should perform conversion purely in-memory.
pub trait Converter {
    /// Convert `input` from `from` format to `to` format.
    fn convert(&self, input: &[u8], from: &Format, to: &Format) -> Result<ConversionResult>;
}

// Keep the crate lightweight: only types and traits here.
