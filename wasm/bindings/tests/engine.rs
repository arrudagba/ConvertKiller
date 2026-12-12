//! Tests for the engine entry point used by the web worker, including the contract with
//! the format table the web app ships (`apps/convert-killer/src/config/formats.json`).

use converter_core::ConversionResult;
use std::collections::BTreeSet;
use std::io::Cursor;
use wasm_bindings::engine::{self, capabilities, resolve, supports, KNOWN_FORMATS};

const APP_FORMATS: &str = include_str!("../../../apps/convert-killer/src/config/formats.json");
const AUDIO_FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/audio/tests/fixtures"
);

struct AppFormat {
    id: String,
    category: String,
    mime: String,
    extensions: Vec<String>,
    output: bool,
}

fn app_formats() -> Vec<AppFormat> {
    let json: serde_json::Value = serde_json::from_str(APP_FORMATS).expect("formats.json parses");
    json["formats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| AppFormat {
            id: f["id"].as_str().unwrap().into(),
            category: f["category"].as_str().unwrap().into(),
            mime: f["mime"].as_str().unwrap().into(),
            extensions: f["extensions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e.as_str().unwrap().into())
                .collect(),
            output: f["output"].as_bool().unwrap(),
        })
        .collect()
}

fn png() -> Vec<u8> {
    let img = image::RgbImage::from_fn(16, 16, |x, y| image::Rgb([x as u8 * 16, y as u8 * 16, 0]));
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn convert(input: &[u8], source: &str, target: &str) -> Result<ConversionResult, String> {
    engine::convert(input, source, target, &mut |_| {}).map_err(|e| e.code().to_string())
}

/// The app offers `src -> dst` exactly when both are in the same category, the target is an
/// output format and they differ. The engine must agree on every single pair.
#[test]
fn app_format_table_matches_engine_capabilities() {
    let formats = app_formats();
    for src in &formats {
        // Same-format re-encoding is allowed by the engine but never offered by the app.
        for dst in formats.iter().filter(|d| d.id != src.id) {
            let offered = src.category == dst.category && dst.output;
            assert_eq!(
                supports(&src.id, &dst.id),
                offered,
                "formats.json and the engine disagree on {} -> {}",
                src.id,
                dst.id
            );
        }
    }
}

#[test]
fn every_app_extension_resolves_to_its_format() {
    for f in app_formats() {
        for ext in &f.extensions {
            let (id, category) = resolve(ext).unwrap_or_else(|| panic!("{ext} is unknown"));
            assert_eq!(id, f.id, "extension {ext}");
            assert_eq!(category, f.category, "extension {ext}");
            assert_eq!(resolve(&ext.to_uppercase()), resolve(ext), "case of {ext}");
            assert_eq!(
                resolve(&format!(".{ext}")),
                resolve(ext),
                "leading dot on {ext}"
            );
        }
    }
}

#[test]
fn app_mime_types_match_engine_output() {
    let image_input = png();
    for f in app_formats()
        .iter()
        .filter(|f| f.output && f.category == "image")
    {
        let result = engine::convert(&image_input, "PNG", &f.id, &mut |_| {}).unwrap();
        assert_eq!(result.mime, f.mime, "{}", f.id);
    }
    let flac = std::fs::read(format!("{AUDIO_FIXTURES}/stereo.flac")).unwrap();
    let wav = app_formats().into_iter().find(|f| f.id == "WAV").unwrap();
    let result = engine::convert(&flac, "FLAC", "WAV", &mut |_| {}).unwrap();
    assert_eq!(result.mime, wav.mime);
}

#[test]
fn every_offered_format_is_known_to_the_engine() {
    let known: BTreeSet<_> = KNOWN_FORMATS.iter().copied().collect();
    for f in app_formats() {
        assert!(
            known.contains(f.id.as_str()),
            "{} is not in KNOWN_FORMATS",
            f.id
        );
    }
}

#[test]
fn capabilities_list_targets_without_the_source_itself() {
    for (src, targets) in capabilities() {
        assert!(!targets.contains(&src), "{src} lists itself");
        for dst in targets {
            assert!(supports(src, dst), "{src} -> {dst}");
        }
    }
}

#[test]
fn routes_image_and_audio_jobs_to_their_converter() {
    let out = convert(&png(), "png", "webp").unwrap();
    assert_eq!(out.mime, "image/webp");
    assert_eq!(
        image::guess_format(&out.data).unwrap(),
        image::ImageFormat::WebP
    );

    let mp3 = std::fs::read(format!("{AUDIO_FIXTURES}/stereo.mp3")).unwrap();
    let out = convert(&mp3, "mp3", "wav").unwrap();
    let reader = hound::WavReader::new(Cursor::new(out.data)).unwrap();
    assert_eq!(reader.spec().channels, 2);
}

#[test]
fn accepts_extensions_and_aliases() {
    assert!(convert(&png(), ".PNG", "jpeg").is_ok());
    assert!(convert(&png(), "png", "tif").is_ok());
    assert!(supports("jfif", "png"));
    assert!(supports("wave", "wav"));
}

#[test]
fn rejects_unknown_cross_category_and_unimplemented_jobs() {
    let png = png();
    let cases = [
        ("PNG", "SVG"),  // unknown target
        ("SVG", "PNG"),  // unknown source
        ("PNG", "WAV"),  // cross-category
        ("WAV", "PNG"),  // cross-category
        ("MP3", "OGG"),  // no audio encoder besides WAV
        ("MP4", "WEBM"), // video is not implemented
        ("TXT", "HTML"), // documents are not implemented
    ];
    for (src, dst) in cases {
        assert!(!supports(src, dst), "{src} -> {dst}");
        assert_eq!(
            convert(&png, src, dst).unwrap_err(),
            "UNSUPPORTED",
            "{src} -> {dst}"
        );
    }
}

#[test]
fn reports_progress_through_the_engine() {
    let mut seen = Vec::new();
    engine::convert(&png(), "PNG", "BMP", &mut |p| seen.push(p)).unwrap();
    assert_eq!(seen.first(), Some(&0.0));
    assert_eq!(seen.last(), Some(&1.0));
}

#[test]
fn surfaces_decode_errors_with_their_code() {
    assert_eq!(
        convert(b"not an image", "PNG", "JPG").unwrap_err(),
        "DECODE"
    );
    assert_eq!(convert(&[], "MP3", "WAV").unwrap_err(), "DECODE");
}
