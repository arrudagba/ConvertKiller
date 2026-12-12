//! Integration tests for every audio conversion the app offers.
//!
//! Compressed fixtures live in `tests/fixtures` (see `generate.sh`): 0.5 s of 44.1 kHz
//! stereo with 440 Hz on the left channel and 660 Hz on the right, so a channel swap or a
//! wrong sample rate is detected. WAV inputs are generated here with `hound`.

use converter_audio::{AudioConverter, MAX_OUTPUT_BYTES};
use converter_core::{Converter, Format};
use std::f64::consts::PI;
use std::io::Cursor;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn fmt(id: &str) -> Format {
    Format::new(id, "audio")
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}/{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

struct Decoded {
    spec: hound::WavSpec,
    /// Samples per channel.
    channels: Vec<Vec<i16>>,
}

impl Decoded {
    fn duration(&self) -> f64 {
        self.channels[0].len() as f64 / f64::from(self.spec.sample_rate)
    }
}

fn read_wav(bytes: &[u8]) -> Decoded {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).expect("output is a valid WAV");
    let spec = reader.spec();
    let n = spec.channels as usize;
    let mut channels = vec![Vec::new(); n];
    for (i, s) in reader.samples::<i16>().enumerate() {
        channels[i % n].push(s.unwrap());
    }
    Decoded { spec, channels }
}

/// Estimates the dominant frequency from zero crossings, skipping the edges where
/// encoders add fades and priming samples.
fn frequency(samples: &[i16], rate: u32) -> f64 {
    let skip = samples.len() / 5;
    let body = &samples[skip..samples.len() - skip];
    let crossings = body.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    crossings as f64 / 2.0 / (body.len() as f64 / f64::from(rate))
}

fn rms(samples: &[i16]) -> f64 {
    (samples.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
}

fn assert_stereo_tones(name: &str, out: &Decoded) {
    assert_eq!(out.spec.channels, 2, "{name}: channels");
    assert_eq!(out.spec.sample_rate, 44_100, "{name}: sample rate");
    assert_eq!(out.spec.bits_per_sample, 16, "{name}: bit depth");
    assert!(
        (out.duration() - 0.5).abs() < 0.06,
        "{name}: duration {:.3}s",
        out.duration()
    );
    for (ch, expected) in [(0, 440.0), (1, 660.0)] {
        let f = frequency(&out.channels[ch], out.spec.sample_rate);
        assert!(
            (f - expected).abs() / expected < 0.05,
            "{name}: channel {ch} is {f:.0} Hz, expected {expected} Hz"
        );
        assert!(
            rms(&out.channels[ch]) > 1000.0,
            "{name}: channel {ch} is silent"
        );
    }
}

/// Builds a WAV file with `hound` in any supported sample format.
fn make_wav(channels: u16, rate: u32, bits: u16, float: bool, seconds: f64) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: bits,
        sample_format: if float {
            hound::SampleFormat::Float
        } else {
            hound::SampleFormat::Int
        },
    };
    let mut out = Cursor::new(Vec::new());
    let mut w = hound::WavWriter::new(&mut out, spec).unwrap();
    let frames = (seconds * f64::from(rate)) as usize;
    for i in 0..frames {
        for ch in 0..channels {
            let freq = 440.0 + 220.0 * f64::from(ch);
            let v = 0.5 * (2.0 * PI * freq * i as f64 / f64::from(rate)).sin();
            match (float, bits) {
                (true, _) => w.write_sample(v as f32).unwrap(),
                (false, 16) => w.write_sample((v * 32767.0) as i16).unwrap(),
                (false, 24) => w.write_sample((v * 8_388_607.0) as i32).unwrap(),
                (false, 32) => w.write_sample((v * 2_147_483_647.0) as i32).unwrap(),
                _ => w.write_sample((v * 127.0) as i8).unwrap(),
            }
        }
    }
    w.finalize().unwrap();
    out.into_inner()
}

#[test]
fn every_compressed_input_converts_to_wav() {
    for (name, src) in [
        ("stereo.mp3", "MP3"),
        ("stereo.flac", "FLAC"),
        ("stereo.ogg", "OGG"),
        ("stereo.aac", "AAC"),
        ("stereo.m4a", "M4A"),
        ("stereo_alac.m4a", "M4A"),
    ] {
        let result = AudioConverter
            .convert(&fixture(name), &fmt(src), &fmt("WAV"))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(result.mime, "audio/wav");
        assert_stereo_tones(name, &read_wav(&result.data));
    }
}

#[test]
fn lossless_inputs_are_bit_exact() {
    let reference = read_wav(
        &AudioConverter
            .convert(&fixture("stereo.flac"), &fmt("FLAC"), &fmt("WAV"))
            .unwrap()
            .data,
    );
    let alac = read_wav(
        &AudioConverter
            .convert(&fixture("stereo_alac.m4a"), &fmt("M4A"), &fmt("WAV"))
            .unwrap()
            .data,
    );
    assert_eq!(
        reference.channels, alac.channels,
        "FLAC and ALAC decode differently"
    );
}

#[test]
fn wav_inputs_of_every_sample_format_are_read() {
    let cases = [
        ("8-bit", make_wav(2, 44_100, 8, false, 0.5)),
        ("16-bit", make_wav(2, 44_100, 16, false, 0.5)),
        ("24-bit", make_wav(2, 44_100, 24, false, 0.5)),
        ("32-bit", make_wav(2, 44_100, 32, false, 0.5)),
        ("float", make_wav(2, 44_100, 32, true, 0.5)),
    ];
    for (name, wav) in cases {
        let out = read_wav(
            &AudioConverter
                .convert(&wav, &fmt("WAV"), &fmt("WAV"))
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .data,
        );
        assert_stereo_tones(name, &out);
    }
}

#[test]
fn sixteen_bit_wav_round_trips_exactly() {
    let wav = make_wav(2, 44_100, 16, false, 0.25);
    let out = AudioConverter
        .convert(&wav, &fmt("WAV"), &fmt("WAV"))
        .unwrap();
    assert_eq!(read_wav(&wav).channels, read_wav(&out.data).channels);
}

#[test]
fn channel_layout_and_sample_rate_are_preserved() {
    for (channels, rate) in [(1, 8_000), (1, 22_050), (2, 48_000), (6, 48_000)] {
        let wav = make_wav(channels, rate, 16, false, 0.2);
        let out = read_wav(
            &AudioConverter
                .convert(&wav, &fmt("WAV"), &fmt("WAV"))
                .unwrap()
                .data,
        );
        assert_eq!(out.spec.channels, channels);
        assert_eq!(out.spec.sample_rate, rate);
        assert_eq!(out.channels[0].len(), (0.2 * f64::from(rate)) as usize);
    }
}

#[test]
fn progress_goes_from_zero_to_one() {
    let mut seen = Vec::new();
    AudioConverter
        .convert_with_progress(
            &fixture("stereo.flac"),
            &fmt("FLAC"),
            &fmt("WAV"),
            &mut |p| seen.push(p),
        )
        .unwrap();
    assert_eq!(seen.first(), Some(&0.0));
    assert_eq!(seen.last(), Some(&1.0));
    assert!(
        seen.len() > 2,
        "expected intermediate updates, got {seen:?}"
    );
    assert!(
        seen.windows(2).all(|w| w[0] <= w[1]),
        "not monotonic: {seen:?}"
    );
}

#[test]
fn invalid_input_is_a_decode_error() {
    let flac = fixture("stereo.flac");
    let garbage: Vec<u8> = (0..8192u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 11) as u8)
        .collect();
    let cases: [(&str, &[u8], &str); 3] = [
        ("empty", &[], "MP3"),
        ("garbage", &garbage, "MP3"),
        ("truncated header", &flac[..20], "FLAC"),
    ];
    for (name, bytes, src) in cases {
        let err = AudioConverter
            .convert(bytes, &fmt(src), &fmt("WAV"))
            .expect_err(name);
        assert_eq!(err.code(), "DECODE", "{name}: {err}");
    }
}

#[test]
fn opus_is_reported_as_unsupported_codec() {
    let err = AudioConverter
        .convert(&fixture("opus.ogg"), &fmt("OGG"), &fmt("WAV"))
        .unwrap_err();
    assert_eq!(err.code(), "UNSUPPORTED", "{err}");
}

#[test]
fn unsupported_pairs_are_rejected() {
    let flac = fixture("stereo.flac");
    let cases = [
        (fmt("FLAC"), fmt("MP3")),
        (fmt("FLAC"), fmt("OGG")),
        (fmt("OPUS"), fmt("WAV")),
        (fmt("FLAC"), Format::new("PNG", "image")),
        (Format::new("PNG", "image"), fmt("WAV")),
    ];
    for (from, to) in cases {
        assert!(!AudioConverter.supports(&from, &to), "{from} -> {to}");
        let err = AudioConverter.convert(&flac, &from, &to).unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED", "{from} -> {to}");
    }
}

#[test]
fn oversized_streams_fail_early_instead_of_running_out_of_memory() {
    // A WAV header whose data chunk claims more audio than the output limit allows.
    let mut wav = make_wav(2, 44_100, 16, false, 0.1);
    let huge = (MAX_OUTPUT_BYTES as u64 + 4096).min(u32::MAX as u64 - 64) as u32;
    wav[4..8].copy_from_slice(&(huge + 36).to_le_bytes());
    wav[40..44].copy_from_slice(&huge.to_le_bytes());
    let err = AudioConverter
        .convert(&wav, &fmt("WAV"), &fmt("WAV"))
        .expect_err("should refuse");
    assert_eq!(err.code(), "TOO_LARGE", "{err}");
}
