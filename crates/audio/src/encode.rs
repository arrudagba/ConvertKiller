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
    let channels = info.channels;
    if channels > 2 {
        return Err(ConvertError::Unsupported(
            "Opus output supports mono and stereo only".into(),
        ));
    }
    let err = |e: opus_pure::Error| encode_error("Opus", e);

    // Opus runs at 8, 12, 16, 24 or 48 kHz; anything else is resampled to 48 kHz.
    let encoder_rate: u32 = if [8_000, 12_000, 16_000, 24_000, 48_000].contains(&info.sample_rate) {
        info.sample_rate
    } else {
        48_000
    };
    let mut resampler = (encoder_rate != info.sample_rate)
        .then(|| Resampler::new(channels, info.sample_rate, encoder_rate));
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

    while src.read(&mut block)? {
        tracker.advance(block.len() / channels);
        let before = pending.len();
        match resampler.as_mut() {
            Some(r) => r.process(&block, &mut pending),
            None => pending.extend_from_slice(&block),
        }
        real_frames += ((pending.len() - before) / channels) as u64;
        encode_ready(&mut pending, &mut held, &mut writer)?;
    }
    if let Some(r) = resampler.as_mut() {
        let before = pending.len();
        r.finish(&mut pending);
        real_frames += ((pending.len() - before) / channels) as u64;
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
