//! Integration tests for every audio conversion the app offers.
//!
//! Compressed fixtures live in `tests/fixtures` (see `generate.sh`): 0.5 s of 44.1 kHz
//! stereo with 440 Hz on the left channel and 660 Hz on the right, so a channel swap or a
//! wrong sample rate is detected. WAV inputs are generated here with `hound`.

use converter_audio::{AudioConverter, MAX_OUTPUT_BYTES};
use converter_core::{Converter, Format, Options};
use std::f64::consts::PI;
use std::io::Cursor;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const COMPRESSED: [(&str, &str); 7] = [
    ("stereo.mp3", "MP3"),
    ("stereo.flac", "FLAC"),
    ("stereo.ogg", "OGG"),
    ("stereo.aac", "AAC"),
    ("stereo.m4a", "M4A"),
    ("stereo_alac.m4a", "M4A"),
    ("opus.ogg", "OPUS"),
];

fn fmt(id: &str) -> Format {
    Format::new(id, "audio")
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}/{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn convert(input: &[u8], from: &str, to: &str) -> Vec<u8> {
    AudioConverter
        .convert(input, &fmt(from), &fmt(to))
        .unwrap_or_else(|e| panic!("{from} -> {to}: {e}"))
        .data
}

fn convert_q(input: &[u8], from: &str, to: &str, quality: u8) -> Vec<u8> {
    AudioConverter
        .convert_with(
            input,
            &fmt(from),
            &fmt(to),
            &Options::with_quality(quality),
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{from} -> {to}: {e}"))
        .data
}

struct Decoded {
    spec: hound::WavSpec,
    /// Samples per channel, as f64 in -1..1.
    channels: Vec<Vec<f64>>,
    /// Raw integer samples per channel (empty for float WAVs).
    ints: Vec<Vec<i32>>,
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
    let mut ints = vec![Vec::new(); n];
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for (i, s) in reader.samples::<f32>().enumerate() {
                channels[i % n].push(f64::from(s.unwrap()));
            }
        }
        hound::SampleFormat::Int => {
            let scale = f64::from(1u32 << (spec.bits_per_sample - 1));
            for (i, s) in reader.samples::<i32>().enumerate() {
                let s = s.unwrap();
                ints[i % n].push(s);
                channels[i % n].push(f64::from(s) / scale);
            }
        }
    }
    Decoded {
        spec,
        channels,
        ints,
    }
}

/// Any output decoded back to WAV with the converter itself.
fn to_wav(bytes: &[u8], format: &str) -> Decoded {
    read_wav(&convert(bytes, format, "WAV"))
}

/// Dominant frequency from zero crossings, skipping the edges where encoders add fades.
fn frequency(samples: &[f64], rate: u32) -> f64 {
    let skip = samples.len() / 5;
    let body = &samples[skip..samples.len() - skip];
    let crossings = body
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    crossings as f64 / 2.0 / (body.len() as f64 / f64::from(rate))
}

fn rms(samples: &[f64]) -> f64 {
    (samples.iter().map(|s| s * s).sum::<f64>() / samples.len() as f64).sqrt()
}

fn assert_stereo_tones(name: &str, out: &Decoded, rate: u32, duration_tolerance: f64) {
    assert_eq!(out.spec.channels, 2, "{name}: channels");
    assert_eq!(out.spec.sample_rate, rate, "{name}: sample rate");
    assert!(
        (out.duration() - 0.5).abs() <= duration_tolerance,
        "{name}: duration {:.4}s",
        out.duration()
    );
    for (ch, expected) in [(0, 440.0), (1, 660.0)] {
        let f = frequency(&out.channels[ch], out.spec.sample_rate);
        assert!(
            (f - expected).abs() / expected < 0.05,
            "{name}: channel {ch} is {f:.0} Hz, expected {expected} Hz"
        );
        assert!(
            rms(&out.channels[ch]) > 0.05,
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

// ---------- decoding ----------

#[test]
fn every_input_format_converts_to_wav() {
    for (name, src) in COMPRESSED {
        let out = to_wav(&fixture(name), src);
        // Opus always decodes at 48 kHz.
        let rate = if src == "OPUS" { 48_000 } else { 44_100 };
        assert_stereo_tones(name, &out, rate, 0.06);
    }
}

#[test]
fn opus_is_detected_inside_ogg_files() {
    let out = to_wav(&fixture("opus.ogg"), "OGG");
    assert_stereo_tones("opus.ogg as OGG", &out, 48_000, 0.01);
}

#[test]
fn wav_inputs_of_every_sample_format_are_read() {
    for (name, bits, float) in [
        ("8-bit", 8, false),
        ("16-bit", 16, false),
        ("24-bit", 24, false),
        ("32-bit", 32, false),
        ("float", 32, true),
    ] {
        let out = to_wav(&make_wav(2, 44_100, bits, float, 0.5), "WAV");
        assert_stereo_tones(name, &out, 44_100, 0.001);
    }
}

#[test]
fn channel_layout_and_sample_rate_are_preserved() {
    for (channels, rate) in [(1, 8_000), (1, 22_050), (2, 48_000), (6, 48_000)] {
        let out = to_wav(&make_wav(channels, rate, 16, false, 0.2), "WAV");
        assert_eq!(out.spec.channels, channels);
        assert_eq!(out.spec.sample_rate, rate);
        assert_eq!(out.channels[0].len(), (0.2 * f64::from(rate)) as usize);
    }
}

#[test]
fn damaged_packets_are_skipped() {
    for (name, src) in [
        ("stereo.mp3", "MP3"),
        ("stereo.ogg", "OGG"),
        ("opus.ogg", "OPUS"),
    ] {
        let mut data = fixture(name);
        // Scribble over audio data: the body of the last Ogg page (earlier pages hold the
        // codec headers, which no decoder can do without), or past the middle of an MP3.
        let last_page = (0..data.len() - 4)
            .rev()
            .find(|&i| &data[i..i + 4] == b"OggS");
        let start = match last_page {
            Some(page) => page + 27 + usize::from(data[page + 26]) + 50,
            None => data.len() * 3 / 5,
        };
        for (i, b) in data[start..start + 120].iter_mut().enumerate() {
            *b = (i * 37 % 251) as u8;
        }
        let out = to_wav(&data, src);
        assert!(
            out.duration() > 0.3,
            "{name}: only {:.3}s survived",
            out.duration()
        );
    }
}

// ---------- encoding ----------

fn has_signature(data: &[u8], format: &str) -> bool {
    match format {
        "WAV" => data.starts_with(b"RIFF"),
        "FLAC" => data.starts_with(b"fLaC"),
        "OGG" | "OPUS" => data.starts_with(b"OggS"),
        // MPEG audio frame sync.
        "MP3" => data.len() > 2 && data[0] == 0xFF && data[1] & 0xE0 == 0xE0,
        // ADTS sync word, layer 0.
        "AAC" => data.len() > 2 && data[0] == 0xFF && data[1] & 0xF6 == 0xF0,
        "M4A" => data.get(4..8) == Some(b"ftyp"),
        _ => false,
    }
}

#[test]
fn every_input_converts_to_every_output() {
    for (name, src) in COMPRESSED {
        let input = fixture(name);
        for dst in AudioConverter::OUTPUTS {
            let result = AudioConverter
                .convert(&input, &fmt(src), &fmt(dst))
                .unwrap_or_else(|e| panic!("{name} -> {dst}: {e}"));
            assert_eq!(result.mime, AudioConverter::mime_type(dst));
            assert!(
                has_signature(&result.data, dst),
                "{name} -> {dst}: bad signature"
            );
            // Decode the output again and check the tones survived.
            let back = to_wav(&result.data, dst);
            let rate = if dst == "OPUS" || src == "OPUS" {
                48_000
            } else {
                44_100
            };
            assert_stereo_tones(&format!("{name} -> {dst}"), &back, rate, 0.07);
        }
    }
}

#[test]
fn encoded_streams_declare_their_codec() {
    let flac = fixture("stereo.flac");
    let ogg = convert(&flac, "FLAC", "OGG");
    assert!(
        ogg.windows(7).any(|w| w == b"\x01vorbis"),
        "OGG output should be Vorbis"
    );
    let opus = convert(&flac, "FLAC", "OPUS");
    assert!(
        opus.windows(8).any(|w| w == b"OpusHead"),
        "OPUS output should be Ogg Opus"
    );
    let m4a = convert(&flac, "FLAC", "M4A");
    assert!(
        m4a.windows(4).any(|w| w == b"mp4a") && m4a.windows(4).any(|w| w == b"elst"),
        "M4A output should be AAC with an edit list"
    );
    let mp3 = convert(&flac, "FLAC", "MP3");
    assert!(
        mp3.windows(4).any(|w| w == b"Info" || w == b"Xing"),
        "MP3 output should start with a Xing/Info tag"
    );
}

#[test]
fn mp3_output_has_the_exact_length() {
    // The Xing/LAME tag gives the encoder delay and padding, which decoders trim.
    for (channels, rate, seconds) in [(2u16, 44_100u32, 0.5), (1, 22_050, 0.3), (2, 48_000, 0.2)] {
        let wav = make_wav(channels, rate, 16, false, seconds);
        let back = to_wav(&convert(&wav, "WAV", "MP3"), "MP3");
        assert_eq!(back.spec.sample_rate, rate);
        assert_eq!(back.spec.channels, channels);
        assert_eq!(
            back.channels[0].len(),
            (f64::from(rate) * seconds).round() as usize,
            "{channels} ch, {rate} Hz"
        );
    }
}

#[test]
fn rates_a_format_lacks_are_converted() {
    // MP3 stops at 48 kHz; AAC goes to 96 kHz.
    let wav = make_wav(2, 96_000, 24, false, 0.2);
    let mp3 = to_wav(&convert(&wav, "WAV", "MP3"), "MP3");
    assert_eq!(mp3.spec.sample_rate, 48_000);
    assert_eq!(mp3.channels[0].len(), 9_600);
    let aac = to_wav(&convert(&wav, "WAV", "M4A"), "M4A");
    assert_eq!(aac.spec.sample_rate, 96_000);
}

#[test]
fn lossless_chains_are_bit_exact() {
    // 16-bit and 24-bit PCM through FLAC and back.
    for bits in [16u16, 24] {
        let wav = make_wav(2, 44_100, bits, false, 0.3);
        let original = read_wav(&wav);
        let flac = convert(&wav, "WAV", "FLAC");
        // STREAMINFO starts at byte 8; bits per sample minus one spans bytes 20 and 21.
        let declared_bits = (u16::from(flac[20] & 1) << 4 | u16::from(flac[21] >> 4)) + 1;
        assert_eq!(declared_bits, bits, "FLAC header bit depth");
        let back = to_wav(&flac, "FLAC");
        assert_eq!(back.spec.bits_per_sample, bits, "FLAC lost the bit depth");
        assert_eq!(
            back.ints, original.ints,
            "{bits}-bit samples changed through FLAC"
        );

        let wav_again = read_wav(&convert(&wav, "WAV", "WAV"));
        assert_eq!(wav_again.spec.bits_per_sample, bits);
        assert_eq!(
            wav_again.ints, original.ints,
            "{bits}-bit WAV re-encode changed samples"
        );
    }
    // Float WAV stays float.
    let wav = make_wav(1, 48_000, 32, true, 0.1);
    let back = read_wav(&convert(&wav, "WAV", "WAV"));
    assert_eq!(back.spec.sample_format, hound::SampleFormat::Float);
    assert_eq!(back.channels, read_wav(&wav).channels);

    // ALAC (lossless) and FLAC decode to identical samples.
    assert_eq!(
        to_wav(&fixture("stereo.flac"), "FLAC").ints,
        to_wav(&fixture("stereo_alac.m4a"), "M4A").ints
    );
}

#[test]
fn lossy_sources_decode_to_16_bit() {
    for (name, src) in [
        ("stereo.mp3", "MP3"),
        ("stereo.aac", "AAC"),
        ("opus.ogg", "OPUS"),
    ] {
        assert_eq!(
            to_wav(&fixture(name), src).spec.bits_per_sample,
            16,
            "{name}"
        );
    }
}

#[test]
fn opus_output_has_the_exact_length() {
    // 44.1 kHz input is resampled to 48 kHz; the end of the stream must be trimmed exactly.
    let wav = make_wav(2, 44_100, 16, false, 0.5);
    let back = to_wav(&convert(&wav, "WAV", "OPUS"), "OPUS");
    assert_eq!(back.spec.sample_rate, 48_000);
    assert_eq!(back.channels[0].len(), 24_000);
    // Native Opus rates are not resampled.
    let wav = make_wav(1, 16_000, 16, false, 0.25);
    let back = to_wav(&convert(&wav, "WAV", "OPUS"), "OPUS");
    assert_eq!(back.channels[0].len(), 12_000);
}

#[test]
fn quality_controls_lossy_output_size() {
    let wav = make_wav(2, 44_100, 16, false, 2.0);
    for dst in ["OGG", "OPUS", "MP3", "AAC", "M4A"] {
        let low = convert_q(&wav, "WAV", dst, 10).len();
        let high = convert_q(&wav, "WAV", dst, 100).len();
        assert!(low < high, "{dst}: {low} should be < {high}");
    }
}

#[test]
fn surround_is_mixed_down_only_where_the_format_lacks_it() {
    let wav = make_wav(6, 48_000, 16, false, 0.1);
    for (dst, channels) in [("FLAC", 6), ("OGG", 6), ("OPUS", 2), ("MP3", 2)] {
        assert_eq!(
            to_wav(&convert(&wav, "WAV", dst), dst).spec.channels,
            channels,
            "{dst}"
        );
    }
    // Symphonia can't decode 5.1 AAC; read the channel configuration from the ADTS header.
    let aac = convert(&wav, "WAV", "AAC");
    let configuration = (aac[2] & 1) << 2 | aac[3] >> 6;
    assert_eq!(configuration, 6, "AAC keeps 5.1");
}

// ---------- behaviour ----------

#[test]
fn progress_goes_from_zero_to_one_for_every_output() {
    for dst in AudioConverter::OUTPUTS {
        let mut seen = Vec::new();
        AudioConverter
            .convert_with(
                &fixture("stereo.flac"),
                &fmt("FLAC"),
                &fmt(dst),
                &Options::default(),
                &mut |p| seen.push(p),
            )
            .unwrap();
        assert_eq!(seen.first(), Some(&0.0), "{dst}");
        assert_eq!(seen.last(), Some(&1.0), "{dst}");
        assert!(
            seen.len() > 2,
            "{dst}: expected intermediate updates, got {seen:?}"
        );
        assert!(
            seen.windows(2).all(|w| w[0] <= w[1]),
            "{dst}: not monotonic: {seen:?}"
        );
    }
}

#[test]
fn invalid_input_is_a_decode_error() {
    let flac = fixture("stereo.flac");
    let garbage: Vec<u8> = (0..8192u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 11) as u8)
        .collect();
    let cases: [(&str, &[u8], &str); 4] = [
        ("empty", &[], "MP3"),
        ("garbage", &garbage, "MP3"),
        ("garbage opus", &garbage, "OPUS"),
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
fn unsupported_pairs_are_rejected() {
    let flac = fixture("stereo.flac");
    let cases = [
        (fmt("FLAC"), fmt("WMA")),
        (fmt("FLAC"), Format::new("MP4", "video")),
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
fn oversized_wav_output_fails_early_instead_of_running_out_of_memory() {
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
