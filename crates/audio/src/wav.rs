//! Minimal streaming writer for PCM WAV files (16/24-bit integer or 32-bit float).
//!
//! Samples are appended straight into the output buffer as they are decoded, so the
//! converter never holds a separate copy of the whole PCM stream.

/// Size of the canonical RIFF/WAVE header written by [`WavWriter`].
pub const HEADER_LEN: usize = 44;

/// Sample format of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavFormat {
    Int16,
    Int24,
    Float32,
}

impl WavFormat {
    pub fn bytes_per_sample(self) -> usize {
        match self {
            WavFormat::Int16 => 2,
            WavFormat::Int24 => 3,
            WavFormat::Float32 => 4,
        }
    }
}

pub struct WavWriter {
    buf: Vec<u8>,
    channels: u16,
    sample_rate: u32,
    format: WavFormat,
}

impl WavWriter {
    /// Creates a writer, reserving room for `expected_samples` interleaved samples if known.
    pub fn new(
        channels: u16,
        sample_rate: u32,
        format: WavFormat,
        expected_samples: Option<usize>,
    ) -> Self {
        let capacity = HEADER_LEN
            + expected_samples
                .unwrap_or(0)
                .saturating_mul(format.bytes_per_sample());
        let mut buf = Vec::with_capacity(capacity);
        buf.resize(HEADER_LEN, 0);
        Self {
            buf,
            channels,
            sample_rate,
            format,
        }
    }

    /// Appends interleaved samples in `-1.0..=1.0` (values outside are clipped).
    pub fn write_samples(&mut self, samples: &[f32]) {
        self.buf
            .reserve(samples.len() * self.format.bytes_per_sample());
        match self.format {
            WavFormat::Int16 => {
                for &s in samples {
                    self.buf.extend_from_slice(&to_i16(s).to_le_bytes());
                }
            }
            WavFormat::Int24 => {
                for &s in samples {
                    self.buf.extend_from_slice(&to_i24(s).to_le_bytes()[..3]);
                }
            }
            WavFormat::Float32 => {
                for &s in samples {
                    self.buf.extend_from_slice(&s.to_le_bytes());
                }
            }
        }
    }

    /// Number of bytes of audio data written so far.
    pub fn data_len(&self) -> usize {
        self.buf.len() - HEADER_LEN
    }

    /// Writes the header and returns the complete file.
    pub fn finish(mut self) -> Vec<u8> {
        let data_len = self.data_len() as u32;
        let bytes = self.format.bytes_per_sample() as u16;
        let block_align = self.channels * bytes;
        let byte_rate = self.sample_rate * u32::from(block_align);
        let tag: u16 = if self.format == WavFormat::Float32 {
            3
        } else {
            1
        }; // IEEE float / PCM

        let mut h = Vec::with_capacity(HEADER_LEN);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + data_len).to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
        h.extend_from_slice(&tag.to_le_bytes());
        h.extend_from_slice(&self.channels.to_le_bytes());
        h.extend_from_slice(&self.sample_rate.to_le_bytes());
        h.extend_from_slice(&byte_rate.to_le_bytes());
        h.extend_from_slice(&block_align.to_le_bytes());
        h.extend_from_slice(&(bytes * 8).to_le_bytes()); // bits per sample
        h.extend_from_slice(b"data");
        h.extend_from_slice(&data_len.to_le_bytes());

        self.buf[..HEADER_LEN].copy_from_slice(&h);
        self.buf
    }
}

/// Exact inverse of Symphonia's `i16 -> f32` conversion (`s / 32768`). `round_ties_even` is a
/// single WebAssembly instruction, where `round` is a library call.
pub fn to_i16(s: f32) -> i16 {
    (s * 32_768.0).round_ties_even().clamp(-32_768.0, 32_767.0) as i16
}

/// Exact inverse of Symphonia's `i24 -> f32` conversion (`s / 8388608`).
pub fn to_i24(s: f32) -> i32 {
    (s * 8_388_608.0)
        .round_ties_even()
        .clamp(-8_388_608.0, 8_388_607.0) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_valid_16_bit_header_and_samples() {
        let mut w = WavWriter::new(2, 8000, WavFormat::Int16, Some(4));
        w.write_samples(&[1.0 / 32768.0, -1.0 / 32768.0, 1.0, -1.0]);
        let out = w.finish();

        assert_eq!(out.len(), HEADER_LEN + 8);
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(&out[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([out[20], out[21]]), 1); // PCM
        assert_eq!(u16::from_le_bytes([out[22], out[23]]), 2); // channels
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 8000);
        assert_eq!(
            u32::from_le_bytes(out[28..32].try_into().unwrap()),
            8000 * 4
        );
        assert_eq!(u16::from_le_bytes([out[34], out[35]]), 16);
        assert_eq!(&out[36..40], b"data");
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 8);
        assert_eq!(&out[44..], &[1, 0, 0xff, 0xff, 0xff, 0x7f, 0x00, 0x80]);
    }

    #[test]
    fn writes_24_bit_and_float_layouts() {
        let mut w = WavWriter::new(1, 48_000, WavFormat::Int24, None);
        w.write_samples(&[-1.0, 0.5]);
        let out = w.finish();
        assert_eq!(u16::from_le_bytes([out[34], out[35]]), 24);
        assert_eq!(&out[44..], &[0x00, 0x00, 0x80, 0x00, 0x00, 0x40]);

        let mut w = WavWriter::new(1, 48_000, WavFormat::Float32, None);
        w.write_samples(&[0.25]);
        let out = w.finish();
        assert_eq!(u16::from_le_bytes([out[20], out[21]]), 3); // IEEE float
        assert_eq!(&out[44..], &0.25f32.to_le_bytes());
    }

    #[test]
    fn integer_conversion_round_trips_symphonia_scaling() {
        for s in [i16::MIN, -1, 0, 1, 12345, i16::MAX] {
            assert_eq!(to_i16(f32::from(s) / 32_768.0), s);
        }
        for s in [-8_388_608, -1, 0, 1, 4_000_000, 8_388_607] {
            assert_eq!(to_i24(s as f32 / 8_388_608.0), s);
        }
    }

    #[test]
    fn empty_stream_is_still_a_valid_file() {
        let out = WavWriter::new(1, 44_100, WavFormat::Int16, None).finish();
        assert_eq!(out.len(), HEADER_LEN);
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 0);
    }
}
