//! Video conversion backend (not implemented yet).
//!
//! It exists so the engine has a single place to plug a video pipeline into. Until then it
//! rejects every conversion with [`ConvertError::Unsupported`].

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};

pub struct VideoConverter;

impl Converter for VideoConverter {
    fn supports(&self, _from: &Format, _to: &Format) -> bool {
        false
    }

    fn convert_with(
        &self,
        _input: &[u8],
        from: &Format,
        to: &Format,
        _options: &Options,
        _progress: Progress<'_>,
    ) -> Result<ConversionResult> {
        Err(ConvertError::Unsupported(format!(
            "video conversion ({from} to {to}) is not available yet"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_every_conversion() {
        let (from, to) = (Format::new("mp4", "video"), Format::new("webm", "video"));
        assert!(!VideoConverter.supports(&from, &to));
        let err = VideoConverter.convert(b"data", &from, &to).unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED");
    }
}
