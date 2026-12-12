//! Pull-based decoding: every input format is exposed as a [`PcmSource`] that yields
//! interleaved `f32` blocks on demand, so encoders can stream without holding the whole
//! signal in memory. `f32` is exact for integer sources of up to 24 bits.

use converter_core::{ConvertError, Result};
use opus_pure::{OggOpusReader, OpusDecoder, Trim, MAX_PACKET_SAMPLES};
use std::borrow::Cow;
use std::io::Cursor;
use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::codecs::audio::well_known::CODEC_ID_ALAC;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Precision of the source, used to choose the output bit depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// 16-bit or less, and every lossy codec.
    Int16,
    /// 24 or 32-bit integer PCM (lossless sources only).
    Int24,
    /// Floating-point PCM (WAV float).
    Float,
}

#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub channels: usize,
    pub sample_rate: u32,
    /// Length in frames, when the container says so.
    pub total_frames: Option<u64>,
    pub depth: Depth,
}

pub trait PcmSource {
    fn info(&self) -> &StreamInfo;

    /// Replaces `out` with the next block of interleaved samples.
    /// Returns `false` at the end of the stream.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool>;
}

/// Opens `input` for decoding. `format` is the declared format id, used as a hint only.
pub fn open<'a>(input: &'a [u8], format: &str) -> Result<Box<dyn PcmSource + 'a>> {
    if input.is_empty() {
        return Err(ConvertError::Decode("the file is empty".into()));
    }
    let data: Cow<'a, [u8]> = match repair_ogg_checksums(input) {
        Some(repaired) => Cow::Owned(repaired),
        None => Cow::Borrowed(input),
    };
    if is_ogg_opus(&data) {
        return Ok(Box::new(OpusSource::new(data)?));
    }
    Ok(Box::new(SymphoniaSource::new(data, format)?))
}

/// Symphonia rejects a whole Ogg file at the first damaged page (ffmpeg skips them). This
/// rebuilds the stream so it can be read: pages whose structure is intact but whose
/// checksum is wrong get a corrected checksum (their packets then fail in the codec and are
/// skipped), and pages whose header is broken are dropped up to the next page. Returns
/// `None` when every page is intact, so the common case does not copy the input.
pub fn repair_ogg_checksums(input: &[u8]) -> Option<Vec<u8>> {
    if !input.starts_with(b"OggS") {
        return None;
    }
    let next_page = |from: usize| {
        input[from..]
            .windows(4)
            .position(|w| w == b"OggS")
            .map_or(input.len(), |i| from + i)
    };
    let mut out = Vec::with_capacity(input.len());
    let mut changed = false;
    let mut pos = 0;
    while pos < input.len() {
        let header_ok = pos + 27 <= input.len() && &input[pos..pos + 4] == b"OggS";
        let end = header_ok.then(|| {
            let segments = usize::from(input[pos + 26]);
            let lacing = input.get(pos + 27..pos + 27 + segments)?;
            let body: usize = lacing.iter().map(|&b| usize::from(b)).sum();
            Some(pos + 27 + segments + body)
        });
        match end.flatten() {
            // The page ends exactly where the next one starts (or at the end of the file).
            Some(end)
                if end == input.len()
                    || (end < input.len() && input[end..].starts_with(b"OggS")) =>
            {
                let start = out.len();
                out.extend_from_slice(&input[pos..end]);
                let stored = u32::from_le_bytes(input[pos + 22..pos + 26].try_into().unwrap());
                let actual = ogg_crc(&out[start..], 22);
                if stored != actual {
                    out[start + 22..start + 26].copy_from_slice(&actual.to_le_bytes());
                    changed = true;
                }
                pos = end;
            }
            // Broken header or length: drop everything up to the next page.
            _ => {
                changed = true;
                pos = next_page(pos + 1);
            }
        }
    }
    changed.then_some(out)
}

/// CRC-32 used by Ogg (polynomial 0x04C11DB7, no reflection), with the checksum field
/// at `crc_offset` read as zero.
fn ogg_crc(page: &[u8], crc_offset: usize) -> u32 {
    let mut crc = 0u32;
    for (i, &byte) in page.iter().enumerate() {
        let byte = if (crc_offset..crc_offset + 4).contains(&i) {
            0
        } else {
            byte
        };
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Ogg streams start with a page whose first packet is the codec header.
fn is_ogg_opus(input: &[u8]) -> bool {
    let head = &input[..input.len().min(128)];
    head.starts_with(b"OggS") && head.windows(8).any(|w| w == b"OpusHead")
}

fn decode_error(format: &str, err: SymphoniaError) -> ConvertError {
    match err {
        SymphoniaError::Unsupported(what) => {
            ConvertError::Unsupported(format!("{format} file uses an unsupported {what}"))
        }
        SymphoniaError::LimitError(what) => ConvertError::TooLarge(what.to_string()),
        other => ConvertError::Decode(format!("not a valid {format} file ({other})")),
    }
}

/// Damaged packets are skipped, like media players do, unless most of the file is damaged.
struct DamageBudget {
    good: u64,
    bad: u64,
}

impl DamageBudget {
    fn record_bad(&mut self, format: &str) -> Result<()> {
        self.bad += 1;
        if self.bad > 16 && self.bad > self.good {
            return Err(ConvertError::Decode(format!(
                "the {format} file is too damaged to read"
            )));
        }
        Ok(())
    }
}

struct SymphoniaSource<'a> {
    reader: Box<dyn FormatReader + 'a>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    info: StreamInfo,
    format: String,
    pending: Option<Vec<f32>>,
    damage: DamageBudget,
    /// Bits per sample declared by the codec (FLAC, ALAC and PCM declare it).
    declared_bits: Option<u32>,
}

impl<'a> SymphoniaSource<'a> {
    fn new(input: Cow<'a, [u8]>, format: &str) -> Result<Self> {
        let mss = MediaSourceStream::new(Box::new(Cursor::new(input)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension(&format.to_lowercase());
        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            // No reader recognizing the bytes means the file is not what it claims to be.
            .map_err(|e| match e {
                SymphoniaError::Unsupported(_) => {
                    ConvertError::Decode(format!("not a valid {format} file"))
                }
                other => decode_error(format, other),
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
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| decode_error(format, e))?;

        let mut source = Self {
            reader,
            decoder,
            track_id,
            info: StreamInfo {
                channels: params.channels.as_ref().map(|c| c.count()).unwrap_or(2),
                sample_rate: params.sample_rate.unwrap_or(44_100),
                total_frames,
                depth: Depth::Int16,
            },
            format: format.to_uppercase(),
            pending: None,
            damage: DamageBudget { good: 0, bad: 0 },
            declared_bits: params.bits_per_sample.or_else(|| alac_bit_depth(&params)),
        };
        // Decode the first block now: its layout is authoritative for the whole stream.
        let mut first = Vec::new();
        if !source.next_block(&mut first, true)? {
            return Err(ConvertError::Decode("no audio data found".into()));
        }
        source.pending = Some(first);
        Ok(source)
    }

    fn next_block(&mut self, out: &mut Vec<f32>, first: bool) -> Result<bool> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(packet)) => packet,
                // End of stream, or a read error past which nothing can be recovered.
                Ok(None) | Err(_) => return Ok(false),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    self.damage.good += 1;
                    if first {
                        let spec = decoded.spec();
                        self.info.channels = spec.channels().count();
                        self.info.sample_rate = spec.rate();
                        self.info.depth = depth_of(&decoded, &self.format, self.declared_bits);
                    }
                    decoded.copy_to_vec_interleaved(out);
                    if !out.is_empty() {
                        return Ok(true);
                    }
                }
                Err(SymphoniaError::DecodeError(_)) | Err(SymphoniaError::IoError(_)) => {
                    self.damage.record_bad(&self.format)?;
                }
                Err(e) => return Err(decode_error(&self.format, e)),
            }
        }
    }
}

/// Bit depth from the ALAC magic cookie: the MP4 reader does not declare one and the
/// decoder always produces 32-bit buffers. Layout as parsed by `symphonia-common`.
fn alac_bit_depth(params: &AudioCodecParameters) -> Option<u32> {
    if params.codec != CODEC_ID_ALAC {
        return None;
    }
    let mut cookie = params.extra_data.as_deref()?;
    for atom in [b"frma", b"alac"] {
        if cookie.len() >= 12 && &cookie[4..8] == atom {
            cookie = &cookie[12..];
        }
    }
    cookie.get(5).map(|&bits| u32::from(bits))
}

/// Lossy codecs decode to float but carry no more than 16 bits of real precision.
/// Lossless decoders may use 32-bit buffers for any depth, so the declared depth wins.
fn depth_of(buffer: &GenericAudioBufferRef<'_>, format: &str, declared_bits: Option<u32>) -> Depth {
    let buffer_bits = match buffer {
        GenericAudioBufferRef::F32(_) | GenericAudioBufferRef::F64(_) => {
            return if format == "WAV" {
                Depth::Float
            } else {
                Depth::Int16
            };
        }
        GenericAudioBufferRef::U24(_) | GenericAudioBufferRef::S24(_) => 24,
        GenericAudioBufferRef::U32(_) | GenericAudioBufferRef::S32(_) => 32,
        _ => 16,
    };
    if declared_bits.unwrap_or(buffer_bits) > 16 {
        Depth::Int24
    } else {
        Depth::Int16
    }
}

impl PcmSource for SymphoniaSource<'_> {
    fn info(&self) -> &StreamInfo {
        &self.info
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        if let Some(first) = self.pending.take() {
            *out = first;
            return Ok(true);
        }
        self.next_block(out, false)
    }
}

/// Ogg Opus, decoded with `opus-pure` at 48 kHz (Symphonia has no Opus decoder).
struct OpusSource<'a> {
    reader: OggOpusReader<Cursor<Cow<'a, [u8]>>>,
    decoder: OpusDecoder,
    trim: Trim,
    block: Vec<f32>,
    info: StreamInfo,
    damage: DamageBudget,
}

impl<'a> OpusSource<'a> {
    const RATE: i32 = 48_000;

    fn new(input: Cow<'a, [u8]>) -> Result<Self> {
        let invalid =
            |e: opus_pure::Error| ConvertError::Decode(format!("not a valid Opus file ({e})"));
        // The last page's granule position is the stream length plus the pre-skip.
        let last_granule = last_granule(&input);
        let reader = OggOpusReader::new(Cursor::new(input)).map_err(invalid)?;
        let head = reader.head().clone();
        let channels = usize::from(head.channel_count);
        let decoder = head.decoder(Self::RATE).map_err(|e| {
            ConvertError::Unsupported(format!("this Opus stream layout is not supported ({e})"))
        })?;
        let trim = Trim::new(&head, Self::RATE, channels).map_err(invalid)?;
        let total_frames = last_granule
            .map(|g| g.saturating_sub(u64::from(head.pre_skip)))
            .filter(|&n| n > 0);
        Ok(Self {
            reader,
            decoder,
            trim,
            block: vec![0.0; MAX_PACKET_SAMPLES * channels],
            info: StreamInfo {
                channels,
                sample_rate: Self::RATE as u32,
                total_frames,
                depth: Depth::Int16,
            },
            damage: DamageBudget { good: 0, bad: 0 },
        })
    }
}

impl PcmSource for OpusSource<'_> {
    fn info(&self) -> &StreamInfo {
        &self.info
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        let channels = self.info.channels;
        loop {
            let packet = match self.reader.read_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(false),
                Err(_) => {
                    self.damage.record_bad("Opus")?;
                    continue;
                }
            };
            let frames =
                match self
                    .decoder
                    .decode(&packet.data, MAX_PACKET_SAMPLES, &mut self.block)
                {
                    Ok(n) => {
                        self.damage.good += 1;
                        n
                    }
                    Err(_) => {
                        self.damage.record_bad("Opus")?;
                        // Packet loss concealment keeps the timeline intact.
                        self.decoder
                            .decode(&[], MAX_PACKET_SAMPLES, &mut self.block)
                            .unwrap_or(0)
                    }
                };
            let kept = self.trim.keep(&packet, &self.block[..frames * channels]);
            if !kept.is_empty() {
                out.clear();
                out.extend_from_slice(kept);
                return Ok(true);
            }
        }
    }
}

/// Granule position of the last Ogg page, found by scanning back from the end.
fn last_granule(input: &[u8]) -> Option<u64> {
    let tail_start = input.len().saturating_sub(64 * 1024);
    let tail = &input[tail_start..];
    (0..tail.len().saturating_sub(14))
        .rev()
        .find(|&i| &tail[i..i + 4] == b"OggS" && tail[i + 4] == 0)
        .map(|i| i64::from_le_bytes(tail[i + 6..i + 14].try_into().unwrap()))
        .filter(|&g| g >= 0)
        .map(|g| g as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/stereo.ogg"
        ))
        .unwrap()
    }

    fn pages(data: &[u8]) -> Vec<usize> {
        (0..data.len() - 4)
            .filter(|&i| &data[i..i + 4] == b"OggS")
            .collect()
    }

    #[test]
    fn intact_ogg_is_not_copied() {
        assert!(repair_ogg_checksums(&fixture()).is_none());
        assert!(repair_ogg_checksums(b"not ogg").is_none());
    }

    #[test]
    fn damaged_page_body_gets_a_valid_checksum() {
        let mut data = fixture();
        let last = *pages(&data).last().unwrap();
        let body = last + 27 + usize::from(data[last + 26]) + 10;
        data[body] ^= 0xff;
        let repaired = repair_ogg_checksums(&data).expect("checksum should be fixed");
        assert_eq!(repaired.len(), data.len());
        assert!(
            repair_ogg_checksums(&repaired).is_none(),
            "repair must be idempotent"
        );
    }

    #[test]
    fn page_with_broken_header_is_dropped() {
        let mut data = fixture();
        let last = *pages(&data).last().unwrap();
        data[last + 26] = 255; // claims far more segments than exist
        let repaired = repair_ogg_checksums(&data).expect("page should be dropped");
        assert_eq!(
            repaired.len(),
            last,
            "everything from the broken page on is dropped"
        );
        assert!(repair_ogg_checksums(&repaired).is_none());
    }
}
