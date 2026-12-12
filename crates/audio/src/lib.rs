//! Audio conversion backend.
//!
//! Input: MP3, WAV, FLAC, OGG (Vorbis or Opus), AAC (ADTS), M4A (AAC/ALAC), OPUS.
//! Output: WAV, FLAC, OGG (Vorbis), OPUS.
//!
//! Decoding uses Symphonia, plus `opus-pure` for Opus. Encoding is pure Rust:
//! `flacenc`, `vorbis-enc` (an aoTuV port) and `opus-pure`. Lossless outputs keep the
//! source bit depth (16-bit, 24-bit or float). Damaged packets are skipped.

mod decode;
mod encode;
mod resample;
mod wav;

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};

pub use encode::{AacStream, MAX_OUTPUT_BYTES};
pub use resample::Resampler;
pub use wav::{WavFormat, WavWriter};

pub struct AudioConverter;

impl AudioConverter {
    /// Format ids accepted as input.
    pub const INPUTS: [&'static str; 7] = ["MP3", "WAV", "FLAC", "OGG", "AAC", "M4A", "OPUS"];
    /// Format ids produced as output.
    pub const OUTPUTS: [&'static str; 7] = ["MP3", "WAV", "FLAC", "OGG", "OPUS", "AAC", "M4A"];

    fn is_input(format: &str) -> bool {
        Self::INPUTS.contains(&format.to_uppercase().as_str())
    }

    fn is_output(format: &str) -> bool {
        Self::OUTPUTS.contains(&format.to_uppercase().as_str())
    }

    pub fn mime_type(format: &str) -> &'static str {
        match format.to_uppercase().as_str() {
            "WAV" => "audio/wav",
            "FLAC" => "audio/flac",
            "OGG" => "audio/ogg",
            "OPUS" => "audio/ogg; codecs=opus",
            "MP3" => "audio/mpeg",
            "AAC" => "audio/aac",
            "M4A" => "audio/mp4",
            _ => "application/octet-stream",
        }
    }
}

impl Converter for AudioConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        match (from, to) {
            (Format::Audio(src), Format::Audio(dst)) => Self::is_input(src) && Self::is_output(dst),
            _ => false,
        }
    }

    fn convert_with(
        &self,
        input: &[u8],
        from: &Format,
        to: &Format,
        options: &Options,
        mut progress: Progress<'_>,
    ) -> Result<ConversionResult> {
        if !self.supports(from, to) {
            return Err(ConvertError::Unsupported(format!(
                "cannot convert {from} to {to}"
            )));
        }
        let mut source = decode::open(input, from.as_str())?;
        let src = source.as_mut();
        let data = match to.as_str() {
            "WAV" => encode::wav(src, &mut progress)?,
            "FLAC" => encode::flac(src, &mut progress)?,
            "OGG" => encode::vorbis(src, options.quality, &mut progress)?,
            "OPUS" => encode::opus(src, options.quality, &mut progress)?,
            "MP3" => encode::mp3(src, options.quality, &mut progress)?,
            "AAC" => encode::aac(src, options.quality, &mut progress)?,
            "M4A" => encode::m4a(src, options.quality, &mut progress)?,
            _ => unreachable!("checked by supports"),
        };
        Ok(ConversionResult {
            data,
            mime: Self::mime_type(to.as_str()).to_string(),
        })
    }
}
