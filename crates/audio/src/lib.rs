//! Audio conversion backend: decodes with Symphonia and writes 16-bit PCM WAV.
//!
//! Supported input: MP3, WAV, FLAC, OGG (Vorbis), AAC (ADTS), M4A (AAC/ALAC).
//! Supported output: WAV.

mod wav;

use converter_core::{ConversionResult, ConvertError, Converter, Format, Progress, Result};
use std::io::Cursor;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub use wav::WavWriter;

/// Largest WAV output produced. Output and input must both fit in the 4 GiB address space
/// of wasm32 and the result is copied once more into JavaScript, so stay well below that.
/// 2 GiB is about 3 hours of 48 kHz stereo audio.
pub const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024 * 1024;

pub struct AudioConverter;

impl AudioConverter {
    /// Format ids accepted as input.
    pub const INPUTS: [&'static str; 6] = ["MP3", "WAV", "FLAC", "OGG", "AAC", "M4A"];
    /// Format ids produced as output.
    pub const OUTPUTS: [&'static str; 1] = ["WAV"];

    fn can_decode(format: &str) -> bool {
        Self::INPUTS.contains(&format.to_uppercase().as_str())
    }

    fn can_encode(format: &str) -> bool {
        Self::OUTPUTS.contains(&format.to_uppercase().as_str())
    }

    fn map_error(err: SymphoniaError, format: &str) -> ConvertError {
        match err {
            SymphoniaError::Unsupported(what) => {
                ConvertError::Unsupported(format!("{format} file uses an unsupported {what}"))
            }
            SymphoniaError::LimitError(what) => ConvertError::TooLarge(what.to_string()),
            other => ConvertError::Decode(format!("not a valid {format} file ({other})")),
        }
    }

    fn too_large() -> ConvertError {
        ConvertError::TooLarge(format!(
            "decoded audio would exceed {} MiB",
            MAX_OUTPUT_BYTES / (1024 * 1024)
        ))
    }

    /// Decodes `input` and streams it into a 16-bit WAV file.
    fn decode_to_wav(input: &[u8], format_hint: &str, progress: Progress<'_>) -> Result<Vec<u8>> {
        if input.is_empty() {
            return Err(ConvertError::Decode("the file is empty".into()));
        }

        // Since Symphonia 0.6 the stream can borrow the input: no copy is needed.
        let mss = MediaSourceStream::new(Box::new(Cursor::new(input)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension(&format_hint.to_lowercase());

        let mut reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            // No reader recognizing the bytes means the file is not what it claims to be.
            .map_err(|e| match e {
                SymphoniaError::Unsupported(_) => {
                    ConvertError::Decode(format!("not a valid {format_hint} file"))
                }
                other => Self::map_error(other, format_hint),
            })?;

        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| ConvertError::Decode("no audio track found".into()))?;
        let track_id = track.id;
        let total_frames = track.num_frames.filter(|&n| n > 0);
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| ConvertError::Decode("no audio track found".into()))?
            .clone();

        // Fail early instead of running out of memory halfway through.
        let channels_hint = params.channels.as_ref().map(|c| c.count()).unwrap_or(2);
        let expected_samples = total_frames.map(|f| f as usize * channels_hint);
        if let Some(samples) = expected_samples {
            if samples.saturating_mul(2) > MAX_OUTPUT_BYTES {
                return Err(Self::too_large());
            }
        }

        let mut decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| Self::map_error(e, format_hint))?;

        let mut writer: Option<WavWriter> = None;
        let mut chunk: Vec<i16> = Vec::new();
        let mut last_reported = 0.0f32;
        progress(0.0);

        // Stops at end of stream (Ok(None)) or on the first read error.
        while let Ok(Some(packet)) = reader.next_packet() {
            if packet.track_id != track_id {
                continue;
            }

            let decoded = decoder
                .decode(&packet)
                .map_err(|e| Self::map_error(e, format_hint))?;

            // The first decoded buffer is authoritative for the stream layout.
            let w = writer.get_or_insert_with(|| {
                let spec = decoded.spec();
                WavWriter::new(
                    spec.channels().count() as u16,
                    spec.rate(),
                    expected_samples,
                )
            });

            decoded.copy_to_vec_interleaved(&mut chunk);
            if w.data_len() + chunk.len() * 2 > MAX_OUTPUT_BYTES {
                return Err(Self::too_large());
            }
            w.write_samples(&chunk);

            if let Some(total) = total_frames {
                let done = packet.pts.get().max(0) as u64 + packet.dur.get();
                let fraction = (done as f64 / total as f64).min(1.0) as f32;
                if fraction - last_reported >= 0.01 {
                    last_reported = fraction;
                    progress(fraction);
                }
            }
        }

        let writer = writer.ok_or_else(|| ConvertError::Decode("no audio data found".into()))?;
        progress(1.0);
        Ok(writer.finish())
    }
}

impl Converter for AudioConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        match (from, to) {
            (Format::Audio(src), Format::Audio(dst)) => {
                Self::can_decode(src) && Self::can_encode(dst)
            }
            _ => false,
        }
    }

    fn convert_with_progress(
        &self,
        input: &[u8],
        from: &Format,
        to: &Format,
        progress: Progress<'_>,
    ) -> Result<ConversionResult> {
        if !self.supports(from, to) {
            return Err(ConvertError::Unsupported(format!(
                "cannot convert {from} to {to}"
            )));
        }
        let data = Self::decode_to_wav(input, from.as_str(), progress)?;
        Ok(ConversionResult {
            data,
            mime: "audio/wav".to_string(),
        })
    }
}
