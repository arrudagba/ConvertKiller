// `converter-audio` - audio conversion utilities.
// Purpose: implement audio conversions using `symphonia` for decoding.
// This crate depends on `converter-core` for shared types/traits.

use anyhow::{anyhow, Result};
use converter_core::{ConversionResult, Converter, Format};
use symphonia::core::audio::{AudioBufferRef, Signal};
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use std::io::Cursor;

pub struct AudioConverter;

impl AudioConverter {
    /// Simple WAV encoder (PCM, 16-bit, interleaved)
    fn encode_wav(samples: &[i16], channels: usize, sample_rate: u32) -> Result<Vec<u8>> {
        let num_samples = samples.len();
        let byte_rate = sample_rate * channels as u32 * 2; // 2 bytes per sample
        let block_align = channels as u16 * 2;
        let data_size = (num_samples * 2) as u32;
        let file_size = 36 + data_size;

        let mut output = Vec::with_capacity(44 + num_samples * 2);

        // RIFF header
        output.extend_from_slice(b"RIFF");
        output.extend_from_slice(&file_size.to_le_bytes());
        output.extend_from_slice(b"WAVE");

        // fmt chunk
        output.extend_from_slice(b"fmt ");
        output.extend_from_slice(&16u32.to_le_bytes()); // chunk size
        output.extend_from_slice(&1u16.to_le_bytes()); // audio format (PCM)
        output.extend_from_slice(&(channels as u16).to_le_bytes());
        output.extend_from_slice(&sample_rate.to_le_bytes());
        output.extend_from_slice(&byte_rate.to_le_bytes());
        output.extend_from_slice(&block_align.to_le_bytes());
        output.extend_from_slice(&16u16.to_le_bytes()); // bits per sample

        // data chunk
        output.extend_from_slice(b"data");
        output.extend_from_slice(&data_size.to_le_bytes());

        // Write samples
        for &sample in samples {
            output.extend_from_slice(&sample.to_le_bytes());
        }

        Ok(output)
    }

    /// Decode audio using Symphonia
    fn decode_audio(input: &[u8], format_hint: &str) -> Result<(Vec<i16>, usize, u32)> {
        // Create owned Vec to avoid lifetime issues with MediaSourceStream
        let data = input.to_vec();
        let cursor = Cursor::new(data);
        let mss = MediaSourceStream::new(Box::new(cursor), Default::default());

        let mut hint = Hint::new();
        hint.with_extension(format_hint);

        let format_opts = FormatOptions::default();
        let metadata_opts = MetadataOptions::default();

        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &metadata_opts)
            .map_err(|e| anyhow!("Failed to probe audio format: {}", e))?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| anyhow!("No audio track found"))?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let channels = codec_params.channels.map(|c| c.count()).unwrap_or(2);
        let sample_rate = codec_params.sample_rate.unwrap_or(44100);

        let decoder_opts = DecoderOptions::default();
        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &decoder_opts)
            .map_err(|e| anyhow!("Failed to create decoder: {}", e))?;

        let mut samples = Vec::new();

        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(_) => break,
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(decoded) => {
                    // Convert to i16 samples
                    match decoded {
                        AudioBufferRef::S16(buf) => {
                            samples.extend_from_slice(buf.chan(0));
                            if channels > 1 {
                                for ch in 1..channels {
                                    let ch_samples = buf.chan(ch);
                                    // Interleave channels
                                    for (i, &sample) in ch_samples.iter().enumerate() {
                                        samples.insert(i * channels + ch, sample);
                                    }
                                }
                            }
                        }
                        AudioBufferRef::F32(buf) => {
                            for ch in 0..channels {
                                for &sample in buf.chan(ch) {
                                    samples.push((sample * 32767.0) as i16);
                                }
                            }
                        }
                        _ => {
                            // Convert other formats via f32
                            let spec = *decoded.spec();
                            let duration = decoded.capacity() as u64;
                            let mut buf_f32 =
                                symphonia::core::audio::AudioBuffer::<f32>::new(duration, spec);
                            decoded.convert(&mut buf_f32);

                            for ch in 0..channels {
                                for &sample in buf_f32.chan(ch) {
                                    samples.push((sample * 32767.0) as i16);
                                }
                            }
                        }
                    }
                }
                Err(e) => return Err(anyhow!("Decode error: {}", e)),
            }
        }

        Ok((samples, channels, sample_rate))
    }
}

impl Converter for AudioConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        match (from, to) {
            (Format::Audio(src), Format::Audio(dst)) => {
                let src_upper = src.to_uppercase();
                let dst_upper = dst.to_uppercase();

                // Supported input formats (Symphonia can decode these)
                let can_decode = matches!(
                    src_upper.as_str(),
                    "MP3" | "WAV" | "FLAC" | "OGG" | "AAC" | "M4A"
                );

                // Supported output formats (we can encode these)
                let can_encode = matches!(dst_upper.as_str(), "WAV");

                can_decode && can_encode
            }
            _ => false,
        }
    }

    fn convert(&self, input: &[u8], from: &Format, to: &Format) -> Result<ConversionResult> {
        let (src_format, dst_format) = match (from, to) {
            (Format::Audio(src), Format::Audio(dst)) => (src.as_str(), dst.as_str()),
            _ => return Err(anyhow!("Both formats must be audio")),
        };

        let dst_upper = dst_format.to_uppercase();

        match dst_upper.as_str() {
            "WAV" => {
                // Decode input
                let (samples, channels, sample_rate) = Self::decode_audio(input, src_format)?;

                // Encode to WAV
                let wav_data = Self::encode_wav(&samples, channels, sample_rate)?;

                Ok(ConversionResult {
                    data: wav_data,
                    mime: "audio/wav".to_string(),
                })
            }
            "MP3" => {
                // MP3 encoding requires external library (e.g., lame, ffmpeg)
                // This is a placeholder for future implementation
                Err(anyhow!(
                    "MP3 encoding not yet implemented. Use WAV or wait for FFmpeg integration."
                ))
            }
            _ => Err(anyhow!("Unsupported output format: {}", dst_format)),
        }
    }
}

// NOTE: When targeting WASM, symphonia works well with default features.
// MP3 encoding will require FFmpeg WASM integration in the future.
