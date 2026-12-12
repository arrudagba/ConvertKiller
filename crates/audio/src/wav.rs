//! Minimal streaming writer for 16-bit PCM WAV files.
//!
//! Samples are appended straight into the output buffer as they are decoded, so the
//! converter never holds a separate copy of the whole PCM stream.

/// Size of the canonical RIFF/WAVE header written by [`WavWriter`].
pub const HEADER_LEN: usize = 44;

pub struct WavWriter {
    buf: Vec<u8>,
    channels: u16,
    sample_rate: u32,
}

impl WavWriter {
    /// Creates a writer, reserving room for `expected_samples` interleaved samples if known.
    pub fn new(channels: u16, sample_rate: u32, expected_samples: Option<usize>) -> Self {
        let capacity = HEADER_LEN + expected_samples.unwrap_or(0).saturating_mul(2);
        let mut buf = Vec::with_capacity(capacity);
        buf.resize(HEADER_LEN, 0);
        Self {
            buf,
            channels,
            sample_rate,
        }
    }

    /// Appends interleaved samples.
    pub fn write_samples(&mut self, samples: &[i16]) {
        self.buf.reserve(samples.len() * 2);
        for s in samples {
            self.buf.extend_from_slice(&s.to_le_bytes());
        }
    }

    /// Number of bytes of PCM data written so far.
    pub fn data_len(&self) -> usize {
        self.buf.len() - HEADER_LEN
    }

    /// Writes the header and returns the complete file.
    pub fn finish(mut self) -> Vec<u8> {
        let data_len = self.data_len() as u32;
        let block_align = self.channels * 2;
        let byte_rate = self.sample_rate * u32::from(block_align);

        let mut h = Vec::with_capacity(HEADER_LEN);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + data_len).to_le_bytes());
        h.extend_from_slice(b"WAVE");
        h.extend_from_slice(b"fmt ");
        h.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
        h.extend_from_slice(&1u16.to_le_bytes()); // PCM
        h.extend_from_slice(&self.channels.to_le_bytes());
        h.extend_from_slice(&self.sample_rate.to_le_bytes());
        h.extend_from_slice(&byte_rate.to_le_bytes());
        h.extend_from_slice(&block_align.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        h.extend_from_slice(b"data");
        h.extend_from_slice(&data_len.to_le_bytes());

        self.buf[..HEADER_LEN].copy_from_slice(&h);
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_valid_header_and_little_endian_samples() {
        let mut w = WavWriter::new(2, 8000, Some(4));
        w.write_samples(&[1, -1]);
        w.write_samples(&[i16::MAX, i16::MIN]);
        let out = w.finish();

        assert_eq!(out.len(), HEADER_LEN + 8);
        assert_eq!(&out[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(&out[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([out[22], out[23]]), 2); // channels
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 8000);
        assert_eq!(
            u32::from_le_bytes(out[28..32].try_into().unwrap()),
            8000 * 4
        );
        assert_eq!(&out[36..40], b"data");
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 8);
        assert_eq!(&out[44..], &[1, 0, 0xff, 0xff, 0xff, 0x7f, 0x00, 0x80]);
    }

    #[test]
    fn empty_stream_is_still_a_valid_file() {
        let out = WavWriter::new(1, 44100, None).finish();
        assert_eq!(out.len(), HEADER_LEN);
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 0);
    }
}
