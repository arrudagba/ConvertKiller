//! Streaming encoders. Each pulls blocks from a [`PcmSource`] so memory stays bounded by
//! the size of the encoded output.

use crate::decode::{Depth, PcmSource};
use crate::resample::Resampler;
use crate::wav::{to_i16, to_i24, WavFormat, WavWriter};
use converter_core::{ConvertError, Progress, Result};
use std::num::{NonZeroU32, NonZeroU8};

/// Largest WAV output produced. Output and input must both fit in the 4 GiB address space
/// of wasm32 and the result is copied once more into JavaScript, so stay well below that.
/// 2 GiB is about 3 hours of 48 kHz stereo 16-bit audio.
pub const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024 * 1024;

/// Converts frames read into progress calls, at most once per percent.
pub struct Tracker<'p, 'q> {
    total: Option<u64>,
    done: u64,
    last: f32,
    progress: &'p mut Progress<'q>,
}

impl<'p, 'q> Tracker<'p, 'q> {
    pub fn new(total: Option<u64>, progress: &'p mut Progress<'q>) -> Self {
        progress(0.0);
        Self {
            total,
            done: 0,
            last: 0.0,
            progress,
        }
    }

    fn advance(&mut self, frames: usize) {
        self.done += frames as u64;
        if let Some(total) = self.total {
            let fraction = (self.done as f64 / total as f64).min(0.99) as f32;
            if fraction - self.last >= 0.01 {
                self.last = fraction;
                (self.progress)(fraction);
            }
        }
    }

    fn finish(self) {
        (self.progress)(1.0);
    }
}

fn too_large() -> ConvertError {
    ConvertError::TooLarge(format!(
        "decoded audio would exceed {} MiB",
        MAX_OUTPUT_BYTES / (1024 * 1024)
    ))
}

fn encode_error(format: &str, err: impl std::fmt::Display) -> ConvertError {
    ConvertError::Encode(format!("{format} encoder: {err}"))
}

pub fn wav(src: &mut dyn PcmSource, progress: &mut Progress<'_>) -> Result<Vec<u8>> {
    let info = src.info().clone();
    let format = match info.depth {
        Depth::Int16 => WavFormat::Int16,
        Depth::Int24 => WavFormat::Int24,
        Depth::Float => WavFormat::Float32,
    };
    let expected = info.total_frames.map(|f| f as usize * info.channels);
    // Fail early instead of running out of memory halfway through.
    if expected.is_some_and(|n| n.saturating_mul(format.bytes_per_sample()) > MAX_OUTPUT_BYTES) {
        return Err(too_large());
    }
    let mut writer = WavWriter::new(info.channels as u16, info.sample_rate, format, expected);
    let mut tracker = Tracker::new(info.total_frames, progress);
    let mut block = Vec::new();
    while src.read(&mut block)? {
        if writer.data_len() + block.len() * format.bytes_per_sample() > MAX_OUTPUT_BYTES {
            return Err(too_large());
        }
        writer.write_samples(&block);
        tracker.advance(block.len() / info.channels);
    }
    tracker.finish();
    Ok(writer.finish())
}

/// FLAC, written frame by frame: each block is encoded and serialized right away, so memory
/// holds compressed bytes only (`flacenc`'s `Stream` keeps every frame's residuals until
/// the end, several times the size of the decoded audio).
pub fn flac(src: &mut dyn PcmSource, progress: &mut Progress<'_>) -> Result<Vec<u8>> {
    use flacenc::component::{BitRepr, Stream};
    const HEADER_LEN: usize = 42;
    use flacenc::error::Verify;
    use flacenc::source::{Fill, FrameBuf};

    let info = src.info().clone();
    let channels = info.channels;
    if channels > 8 {
        return Err(ConvertError::Unsupported(
            "FLAC supports up to 8 channels".into(),
        ));
    }
    let err = |e: &dyn std::fmt::Display| encode_error("FLAC", e);
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| err(&e))?;
    let block_size = config.block_size;
    // FLAC has no float samples; 24-bit integers keep float sources' precision.
    let bits = if info.depth == Depth::Int16 { 16 } else { 24 };
    let to_int: fn(f32) -> i32 = if bits == 16 {
        |s| i32::from(to_i16(s))
    } else {
        to_i24
    };

    let mut stream = Stream::new(info.sample_rate as usize, channels, bits).map_err(|e| err(&e))?;
    let mut framebuf = FrameBuf::with_size(channels, block_size).map_err(|e| err(&e))?;
    // "fLaC" + a STREAMINFO block is 42 bytes; it is filled in once the stream is complete,
    // so the frames never have to be copied behind a header. Lossless audio usually
    // compresses to 50-70% of the PCM size, which is a good capacity guess.
    let estimate = info
        .total_frames
        .map_or(0, |f| f as usize * channels * bits / 8 * 7 / 10);
    let mut out = Vec::with_capacity(HEADER_LEN + estimate.min(MAX_OUTPUT_BYTES));
    out.resize(HEADER_LEN, 0);
    let mut tracker = Tracker::new(info.total_frames, progress);
    let (mut carry, mut block, mut ints) = (Vec::new(), Vec::new(), Vec::new());
    let mut ended = false;

    for frame_number in 0.. {
        let wanted = block_size * channels;
        while carry.len() < wanted && !ended {
            if src.read(&mut block)? {
                carry.extend_from_slice(&block);
            } else {
                ended = true;
            }
        }
        let take = wanted.min(carry.len());
        if take == 0 {
            break;
        }
        ints.clear();
        ints.extend(carry.drain(..take).map(to_int));
        framebuf.fill_interleaved(&ints).map_err(|e| err(&e))?;
        let frame = flacenc::encode_fixed_size_frame(
            &config,
            &framebuf,
            frame_number,
            stream.stream_info(),
        )
        .map_err(|e| err(&e))?;
        stream.stream_info_mut().update_frame_info(&frame);
        let mut sink = flacenc::bitsink::ByteSink::new();
        frame.write(&mut sink).map_err(|e| err(&e))?;
        out.extend_from_slice(sink.as_slice());
        tracker.advance(take / channels);
    }

    // The spec excludes the last block from the minimum block size; `flacenc` counts it,
    // and strict decoders (Symphonia) then treat the stream as variable-block.
    stream
        .stream_info_mut()
        .set_block_sizes(block_size, block_size)
        .map_err(|e| err(&e))?;
    let mut header = flacenc::bitsink::ByteSink::new();
    stream.write(&mut header).map_err(|e| err(&e))?; // no frames were added to `stream`
    if header.as_slice().len() != HEADER_LEN {
        return Err(encode_error("FLAC", "unexpected header size"));
    }
    out[..HEADER_LEN].copy_from_slice(header.as_slice());
    tracker.finish();
    Ok(out)
}

pub fn vorbis(
    src: &mut dyn PcmSource,
    quality: Option<u8>,
    progress: &mut Progress<'_>,
) -> Result<Vec<u8>> {
    let info = src.info().clone();
    let channels = NonZeroU8::new(u8::try_from(info.channels).unwrap_or(0))
        .ok_or_else(|| ConvertError::Unsupported("too many channels for Vorbis".into()))?;
    let rate = NonZeroU32::new(info.sample_rate)
        .ok_or_else(|| ConvertError::Decode("invalid sample rate".into()))?;
    // Quality 85 (the app default) maps to Vorbis q5, about 160 kbps for stereo.
    let target_quality = quality.map_or(0.5, |q| ((f32::from(q) - 35.0) / 100.0).clamp(-0.1, 1.0));
    let mut encoder = vorbis_enc::EncoderBuilder::new(rate, channels, Vec::new())
        .bitrate_management_strategy(vorbis_enc::BitrateManagementStrategy::QualityVbr {
            target_quality,
        })
        .build()
        .map_err(|e| encode_error("Vorbis", e))?;

    let mut tracker = Tracker::new(info.total_frames, progress);
    let mut block = Vec::new();
    let mut planar: Vec<Vec<f32>> = vec![Vec::new(); info.channels];
    while src.read(&mut block)? {
        for (c, plane) in planar.iter_mut().enumerate() {
            plane.clear();
            plane.extend(block.iter().skip(c).step_by(info.channels));
        }
        encoder
            .encode_audio_block(&planar)
            .map_err(|e| encode_error("Vorbis", e))?;
        tracker.advance(block.len() / info.channels);
    }
    let ogg = encoder.finish().map_err(|e| encode_error("Vorbis", e))?;
    tracker.finish();
    Ok(ogg)
}

pub fn opus(
    src: &mut dyn PcmSource,
    quality: Option<u8>,
    progress: &mut Progress<'_>,
) -> Result<Vec<u8>> {
    use opus_pure::{Application, OggOpusWriter, OpusEncoder, OpusHead, MAX_PACKET_BYTES};

    let info = src.info().clone();
    // Surround is mixed down to stereo: the encoder handles one or two channels.
    let channels = info.channels.min(2);
    let err = |e: opus_pure::Error| encode_error("Opus", e);

    // Opus runs at 8, 12, 16, 24 or 48 kHz; anything else is resampled to 48 kHz.
    let encoder_rate: u32 = if [8_000, 12_000, 16_000, 24_000, 48_000].contains(&info.sample_rate) {
        info.sample_rate
    } else {
        48_000
    };
    let mut input = Adapted::new(src, channels, encoder_rate);
    let frame = (encoder_rate / 50) as usize; // 20 ms
    let ticks = (48_000 / encoder_rate) as u64; // granule units per encoder sample

    let mut encoder =
        OpusEncoder::new(encoder_rate as i32, channels, Application::Audio).map_err(err)?;
    // Quality 85 (the app default) maps to 128 kbps for stereo, 64 kbps for mono.
    let per_channel = quality.map_or(64_000, |q| 8_000 + i32::from(q) * 660);
    encoder.bitrate_bps = per_channel * channels as i32;
    let head = OpusHead::for_encoder(&encoder, info.sample_rate);
    let pre_skip = u64::from(head.pre_skip);
    let mut writer = OggOpusWriter::new(Vec::new(), head).map_err(err)?;

    let mut tracker = Tracker::new(info.total_frames, progress);
    let mut block = Vec::new();
    let mut pending: Vec<f32> = Vec::new(); // encoder-rate samples not yet encoded
    let mut packet = vec![0u8; MAX_PACKET_BYTES];
    // The last packet must carry the exact end of the stream, so one is always held back.
    let mut held: Option<Vec<u8>> = None;
    let mut real_frames = 0u64;

    let mut encode_ready = |pending: &mut Vec<f32>,
                            held: &mut Option<Vec<u8>>,
                            writer: &mut OggOpusWriter<Vec<u8>>|
     -> Result<()> {
        while pending.len() >= frame * channels {
            let n = encoder
                .encode(&pending[..frame * channels], frame, &mut packet)
                .map_err(err)?;
            if let Some(previous) = held.replace(packet[..n].to_vec()) {
                writer.write_packet(&previous).map_err(err)?;
            }
            pending.drain(..frame * channels);
        }
        Ok(())
    };

    while let Some(consumed) = input.next(&mut block)? {
        tracker.advance(consumed);
        real_frames += (block.len() / channels) as u64;
        pending.extend_from_slice(&block);
        encode_ready(&mut pending, &mut held, &mut writer)?;
    }
    if real_frames == 0 {
        return Err(ConvertError::Decode("no audio data found".into()));
    }

    // Flush the encoder delay with silence and pad to whole frames (RFC 7845 §4.2).
    let lookahead = pre_skip.div_ceil(ticks) as usize;
    let buffered = pending.len() / channels + lookahead;
    pending.resize(buffered.div_ceil(frame) * frame * channels, 0.0);
    encode_ready(&mut pending, &mut held, &mut writer)?;

    let final_granule = pre_skip + real_frames * ticks;
    let last = held.expect("at least one packet was encoded");
    let duration = final_granule.saturating_sub(writer.granule() as u64).max(1);
    writer
        .write_packet_with_duration(&last, duration as u32)
        .map_err(err)?;
    let ogg = writer.finish().map_err(err)?;
    tracker.finish();
    Ok(ogg)
}

/// Blocks of a source brought to the channel count and sample rate an encoder takes.
struct Adapted<'a> {
    src: &'a mut dyn PcmSource,
    from_channels: usize,
    channels: usize,
    mix: Option<Downmix>,
    resampler: Option<Resampler>,
    raw: Vec<f32>,
    mixed: Vec<f32>,
    done: bool,
}

impl<'a> Adapted<'a> {
    fn new(src: &'a mut dyn PcmSource, channels: usize, rate: u32) -> Self {
        let info = src.info().clone();
        let channels = channels.min(info.channels);
        Self {
            src,
            from_channels: info.channels,
            channels,
            mix: (channels != info.channels).then(|| Downmix::new(info.channels, channels)),
            resampler: (rate != info.sample_rate)
                .then(|| Resampler::new(channels, info.sample_rate, rate)),
            raw: Vec::new(),
            mixed: Vec::new(),
            done: false,
        }
    }

    /// Replaces `out` with the next block. Returns the source frames it came from, or
    /// `None` once the source and the resampler's tail are exhausted.
    fn next(&mut self, out: &mut Vec<f32>) -> Result<Option<usize>> {
        out.clear();
        if self.done {
            return Ok(None);
        }
        if !self.src.read(&mut self.raw)? {
            self.done = true;
            return Ok(match self.resampler.as_mut() {
                Some(r) => {
                    r.finish(out);
                    Some(0)
                }
                None => None,
            });
        }
        let consumed = self.raw.len() / self.from_channels;
        let block = match &self.mix {
            Some(mix) => {
                mix.apply(&self.raw, &mut self.mixed);
                &self.mixed
            }
            None => &self.raw,
        };
        match self.resampler.as_mut() {
            Some(r) => r.process(block, out),
            None => out.extend_from_slice(block),
        }
        debug_assert_eq!(out.len() % self.channels, 0);
        Ok(Some(consumed))
    }
}

/// Mix of a surround layout down to stereo or mono, with the ITU-R BS.775 weights
/// (center and surrounds at -3 dB, LFE dropped), scaled so a full-scale input can't clip.
/// Channels are in the WAVE/SMPTE order the decoders use: FL FR FC LFE BL BR SL SR.
struct Downmix {
    from: usize,
    /// Weights of each input channel, per output channel.
    weights: Vec<Vec<f32>>,
}

impl Downmix {
    fn new(from: usize, to: usize) -> Self {
        const H: f32 = std::f32::consts::FRAC_1_SQRT_2;
        let (left, right): (Vec<f32>, Vec<f32>) = match from {
            2 => (vec![1.0, 0.0], vec![0.0, 1.0]),
            3 => (vec![1.0, 0.0, H], vec![0.0, 1.0, H]),
            4 => (vec![1.0, 0.0, H, 0.0], vec![0.0, 1.0, 0.0, H]),
            5 => (vec![1.0, 0.0, H, H, 0.0], vec![0.0, 1.0, H, 0.0, H]),
            6 => (
                vec![1.0, 0.0, H, 0.0, H, 0.0],
                vec![0.0, 1.0, H, 0.0, 0.0, H],
            ),
            7 => (
                vec![1.0, 0.0, H, 0.0, 0.5, H, 0.0],
                vec![0.0, 1.0, H, 0.0, 0.5, 0.0, H],
            ),
            8 => (
                vec![1.0, 0.0, H, 0.0, H, 0.0, H, 0.0],
                vec![0.0, 1.0, H, 0.0, 0.0, H, 0.0, H],
            ),
            // Unknown layouts: even channels to the left, odd ones to the right.
            n => (
                (0..n).map(|c| f32::from(u8::from(c % 2 == 0))).collect(),
                (0..n).map(|c| f32::from(u8::from(c % 2 == 1))).collect(),
            ),
        };
        let normalize = |w: Vec<f32>| {
            let sum: f32 = w.iter().sum();
            w.into_iter().map(|x| x / sum).collect::<Vec<_>>()
        };
        let weights = if to == 1 {
            let mono = left.iter().zip(&right).map(|(l, r)| l + r).collect();
            vec![normalize(mono)]
        } else {
            vec![normalize(left), normalize(right)]
        };
        Self { from, weights }
    }

    fn apply(&self, input: &[f32], out: &mut Vec<f32>) {
        out.clear();
        for frame in input.chunks_exact(self.from) {
            for w in &self.weights {
                out.push(frame.iter().zip(w).map(|(x, w)| x * w).sum());
            }
        }
    }
}

/// The rate to encode at: the source's if the format allows it, else the closest one above
/// it (or the highest, for sources above every allowed rate). Ties prefer the 44.1 kHz
/// family for 44.1 kHz multiples.
fn pick_rate(source: u32, allowed: &[u32]) -> u32 {
    if allowed.contains(&source) {
        return source;
    }
    let mut sorted = allowed.to_vec();
    sorted.sort_unstable();
    let highest = *sorted.last().expect("allowed rates");
    if source > highest {
        // 88.2 / 176.4 kHz go to the highest 44.1 kHz multiple.
        let family = if source.is_multiple_of(11_025) {
            11_025
        } else {
            8_000
        };
        return sorted
            .iter()
            .rev()
            .copied()
            .find(|r| r % family == 0)
            .unwrap_or(highest);
    }
    sorted.into_iter().find(|&r| r > source).unwrap_or(highest)
}

fn quality_level(quality: Option<u8>) -> u8 {
    quality
        .unwrap_or(converter_core::Options::DEFAULT_QUALITY)
        .min(100)
}

/// MP3 at a variable bitrate, with a Xing/LAME tag that gives players the length and the
/// encoder delay, so the decoded audio lines up with the source sample for sample.
pub fn mp3(
    src: &mut dyn PcmSource,
    quality: Option<u8>,
    progress: &mut Progress<'_>,
) -> Result<Vec<u8>> {
    use chelys_mp3 as mp3;
    let info = src.info().clone();
    let channels = info.channels.min(2);
    let rate = pick_rate(info.sample_rate, &mp3::SAMPLE_RATES);
    let mode = if channels == 1 {
        mp3::ChannelMode::Mono
    } else {
        mp3::ChannelMode::JointStereo {
            ms_stereo: true,
            intensity_stereo: false,
        }
    };
    // Quality 85 (the app default) averages about 200 kbps for stereo music.
    let config = mp3::Config::new(
        rate,
        mode,
        mp3::Rate::Quality {
            level: quality_level(quality),
            min_kbps: None,
            max_kbps: None,
        },
    )
    .info_tag(true);
    let mut encoder = mp3::Encoder::new(config).map_err(|e| encode_error("MP3", e))?;
    let tag_len = encoder.info_tag_len();

    let mut out = Vec::new();
    let mut tracker = Tracker::new(info.total_frames, progress);
    let mut input = Adapted::new(src, channels, rate);
    let mut block = Vec::new();
    let mut frames = 0u64;
    while let Some(consumed) = input.next(&mut block)? {
        tracker.advance(consumed);
        frames += (block.len() / channels) as u64;
        encoder
            .encode_interleaved(&block, &mut out)
            .map_err(|e| encode_error("MP3", e))?;
    }
    if frames == 0 {
        return Err(ConvertError::Decode("no audio data found".into()));
    }
    let finished = encoder.finish(&mut out);
    if let (Some(tag), Some(len)) = (finished.info_tag, tag_len) {
        out[..len].copy_from_slice(&tag);
        fix_lame_crcs(&mut out, len);
    }
    tracker.finish();
    Ok(out)
}

/// chelys 0.0.3 computes the two CRCs of the LAME tag MSB-first. LAME, and the readers that
/// check them (Symphonia), use the reflected CRC-16/ARC; a reader that finds a wrong tag CRC
/// ignores the encoder delay in it, and playback then starts with ~50 ms of silence.
fn fix_lame_crcs(out: &mut [u8], tag_len: usize) {
    let Some(xing) = out[..tag_len]
        .windows(4)
        .position(|w| w == b"Xing" || w == b"Info")
    else {
        return;
    };
    // The Xing header with every optional field is 120 bytes; the LAME extension follows.
    let lame = xing + 120;
    if lame + 36 > tag_len || &out[lame..lame + 4] != b"LAME" {
        return;
    }
    let music = crc16_arc(&out[tag_len..]);
    out[lame + 32..lame + 34].copy_from_slice(&music.to_be_bytes());
    let tag = crc16_arc(&out[..lame + 34]);
    out[lame + 34..lame + 36].copy_from_slice(&tag.to_be_bytes());
}

fn crc16_arc(bytes: &[u8]) -> u16 {
    static TABLE: std::sync::OnceLock<[u16; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [0u16; 256];
        for (i, entry) in table.iter_mut().enumerate() {
            let mut crc = i as u16;
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xA001
                } else {
                    crc >> 1
                };
            }
            *entry = crc;
        }
        table
    });
    bytes.iter().fold(0u16, |crc, &b| {
        (crc >> 8) ^ table[usize::from((crc ^ u16::from(b)) as u8)]
    })
}

/// AAC-LC channel counts: mono to 5.1, and 7.1. Others are mixed down to stereo.
fn aac_channels(channels: usize) -> usize {
    match channels {
        1..=6 | 8 => channels,
        _ => 2,
    }
}

/// The encoder configuration and the sample rate it runs at.
fn aac_config(info: &crate::decode::StreamInfo, quality: Option<u8>) -> (chelys_aac::Config, u32) {
    let rate = pick_rate(info.sample_rate, &chelys_aac::SAMPLE_RATES);
    // Quality 85 (the app default) averages about 130 kbps for stereo music.
    let config = chelys_aac::Config::new(
        rate,
        aac_channels(info.channels),
        chelys_aac::Rate::Quality {
            level: quality_level(quality),
        },
    );
    (config, rate)
}

/// AAC-LC encoder fed in pieces, for muxers that write their own container (the web app's
/// video pipeline, where the browser has no AAC encoder). Packets are raw AAC frames of
/// 1024 samples; the first ones carry the encoder delay.
pub struct AacStream {
    encoder: Option<chelys_aac::Encoder>,
    config: Vec<u8>,
    delay: usize,
    channels: usize,
}

impl AacStream {
    /// Whether AAC-LC can be encoded at this rate and channel count.
    pub fn supports(sample_rate: u32, channels: usize) -> bool {
        chelys_aac::SAMPLE_RATES.contains(&sample_rate) && aac_channels(channels) == channels
    }

    /// `bitrate` in bits per second sets a mean rate; without it, quality 85 applies.
    pub fn new(sample_rate: u32, channels: usize, bitrate: Option<u32>) -> Result<Self> {
        if !Self::supports(sample_rate, channels) {
            return Err(ConvertError::Unsupported(format!(
                "AAC can't encode {channels} channels at {sample_rate} Hz"
            )));
        }
        let rate = match bitrate {
            Some(bits_per_second) => chelys_aac::Rate::Mean { bits_per_second },
            None => chelys_aac::Rate::Quality {
                level: quality_level(None),
            },
        };
        let config =
            chelys_aac::Config::new(sample_rate, channels, rate).framing(chelys_aac::Framing::Raw);
        let encoder = chelys_aac::Encoder::new(config).map_err(|e| encode_error("AAC", e))?;
        Ok(Self {
            config: encoder.audio_specific_config(),
            delay: encoder.delay(),
            encoder: Some(encoder),
            channels,
        })
    }

    /// The AudioSpecificConfig that describes the stream to decoders.
    pub fn audio_specific_config(&self) -> &[u8] {
        &self.config
    }

    /// Samples per channel the decoded output is delayed by.
    pub fn delay(&self) -> usize {
        self.delay
    }

    /// Encodes interleaved samples; returns the packets completed so far.
    pub fn encode(&mut self, interleaved: &[f32]) -> Result<Vec<Vec<u8>>> {
        let mut packets = Vec::new();
        if !interleaved.len().is_multiple_of(self.channels) {
            return Err(ConvertError::Encode("AAC: partial frame of samples".into()));
        }
        if let Some(encoder) = &mut self.encoder {
            encoder
                .encode_interleaved(interleaved, &mut |frame: &[u8]| {
                    packets.push(frame.to_vec())
                })
                .map_err(|e| encode_error("AAC", e))?;
        }
        Ok(packets)
    }

    /// Ends the stream and returns the last packets.
    pub fn finish(&mut self) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        if let Some(encoder) = self.encoder.take() {
            encoder.finish(&mut |frame: &[u8]| packets.push(frame.to_vec()));
        }
        packets
    }
}

/// AAC-LC in ADTS frames (`.aac`).
pub fn aac(
    src: &mut dyn PcmSource,
    quality: Option<u8>,
    progress: &mut Progress<'_>,
) -> Result<Vec<u8>> {
    let info = src.info().clone();
    let (config, rate) = aac_config(&info, quality);
    let mut encoder = chelys_aac::Encoder::new(config).map_err(|e| encode_error("AAC", e))?;
    let mut out = Vec::new();
    let mut tracker = Tracker::new(info.total_frames, progress);
    let channels = aac_channels(info.channels);
    let mut input = Adapted::new(src, channels, rate);
    let mut block = Vec::new();
    let mut frames = 0u64;
    while let Some(consumed) = input.next(&mut block)? {
        tracker.advance(consumed);
        frames += (block.len() / channels) as u64;
        encoder
            .encode_interleaved(&block, &mut out)
            .map_err(|e| encode_error("AAC", e))?;
    }
    if frames == 0 {
        return Err(ConvertError::Decode("no audio data found".into()));
    }
    encoder.finish(&mut out);
    tracker.finish();
    Ok(out)
}

/// AAC-LC in an MP4 file (`.m4a`), with an edit list that trims the encoder delay.
pub fn m4a(
    src: &mut dyn PcmSource,
    quality: Option<u8>,
    progress: &mut Progress<'_>,
) -> Result<Vec<u8>> {
    let info = src.info().clone();
    let (config, rate) = aac_config(&info, quality);
    let mut encoder =
        chelys_mp4::aac::encode::Encoder::new(config).map_err(|e| encode_error("M4A", e))?;
    let mut tracker = Tracker::new(info.total_frames, progress);
    let channels = aac_channels(info.channels);
    let mut input = Adapted::new(src, channels, rate);
    let mut block = Vec::new();
    let mut frames = 0u64;
    while let Some(consumed) = input.next(&mut block)? {
        tracker.advance(consumed);
        frames += (block.len() / channels) as u64;
        encoder
            .encode_interleaved(&block)
            .map_err(|e| encode_error("M4A", e))?;
    }
    if frames == 0 {
        return Err(ConvertError::Decode("no audio data found".into()));
    }
    let mut out = Vec::new();
    encoder
        .finish(&mut out)
        .map_err(|e| encode_error("M4A", e.error()))?;
    tracker.finish();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aac_stream_produces_raw_frames() {
        let mut stream = AacStream::new(48_000, 2, Some(128_000)).unwrap();
        assert_eq!(stream.audio_specific_config().len(), 2);
        let tone: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let s = (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
                [s, s]
            })
            .collect();
        let mut packets = stream.encode(&tone).unwrap();
        packets.extend(stream.finish());
        // One second plus the delay, in frames of 1024 samples.
        let expected = (48_000 + stream.delay()).div_ceil(1024);
        assert!(packets.len() >= expected, "{} < {expected}", packets.len());
        // Raw frames have no ADTS header.
        assert!(packets
            .iter()
            .all(|p| !(p.len() > 1 && p[0] == 0xFF && p[1] & 0xF0 == 0xF0)));
        assert!(!AacStream::supports(37_800, 2));
        assert!(!AacStream::supports(48_000, 7));
    }

    #[test]
    fn crc16_arc_matches_the_reference() {
        // The standard check value of CRC-16/ARC.
        assert_eq!(crc16_arc(b"123456789"), 0xBB3D);
    }

    #[test]
    fn rates_snap_to_what_the_format_allows() {
        let mp3 = chelys_mp3::SAMPLE_RATES;
        assert_eq!(pick_rate(44_100, &mp3), 44_100);
        assert_eq!(pick_rate(96_000, &mp3), 48_000);
        assert_eq!(pick_rate(88_200, &mp3), 44_100);
        assert_eq!(pick_rate(176_400, &mp3), 44_100);
        assert_eq!(pick_rate(37_800, &mp3), 44_100);
        assert_eq!(pick_rate(6_000, &mp3), 8_000);
        assert_eq!(pick_rate(192_000, &chelys_aac::SAMPLE_RATES), 96_000);
    }

    #[test]
    fn downmix_keeps_full_scale_within_range() {
        for from in 3..=8 {
            let mix = Downmix::new(from, 2);
            let mut out = Vec::new();
            mix.apply(&vec![1.0; from], &mut out);
            assert!(
                out.iter().all(|&x| (x - 1.0).abs() < 1e-6),
                "{from}: {out:?}"
            );
            // A signal only in the front left channel stays on the left.
            let mut frame = vec![0.0; from];
            frame[0] = 1.0;
            mix.apply(&frame, &mut out);
            assert!(out[0] > 0.3 && out[1] == 0.0, "{from}: {out:?}");
        }
        let mut out = Vec::new();
        Downmix::new(2, 1).apply(&[1.0, -1.0, 0.5, 0.5], &mut out);
        assert_eq!(out, vec![0.0, 0.5]);
    }
}
