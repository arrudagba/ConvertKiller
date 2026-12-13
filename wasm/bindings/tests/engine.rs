//! Tests for the engine entry point used by the web worker, including the contract with
//! the format table the web app ships (`apps/convert-killer/src/config/formats.json`).

use converter_core::{ConversionResult, Options};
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
    input: bool,
    output: bool,
    lossy: bool,
    /// What produces this format, when not the category's default module.
    module: Option<String>,
    /// Module needed to read this format, when not the category's default.
    input_module: Option<String>,
    /// Formats of other categories this one converts into.
    also_to: Vec<String>,
}

impl AppFormat {
    /// Video runs in the browser's WebCodecs pipeline, not in the engine.
    fn in_engine(&self) -> bool {
        self.category != "video"
    }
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
            input: f["input"].as_bool().unwrap(),
            output: f["output"].as_bool().unwrap(),
            lossy: f["lossy"].as_bool().unwrap(),
            module: f["module"].as_str().map(String::from),
            input_module: f["inputModule"].as_str().map(String::from),
            also_to: f["alsoTo"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| e.as_str().unwrap().into())
                .collect(),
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
    engine::convert(input, source, target, &Options::default(), &mut |_| {})
        .map_err(|e| e.code().to_string())
}

/// The app offers `src -> dst` exactly when both are in the same category or the source
/// lists the target in `alsoTo`, the target is an output format and they differ. The
/// engine must agree on every single pair.
#[test]
fn app_format_table_matches_engine_capabilities() {
    let formats: Vec<_> = app_formats()
        .into_iter()
        .filter(AppFormat::in_engine)
        .collect();
    for src in &formats {
        // Same-format re-encoding is allowed by the engine but never offered by the app.
        for dst in formats.iter().filter(|d| d.id != src.id) {
            let offered = src.input
                && dst.output
                && (src.category == dst.category || src.also_to.contains(&dst.id));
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
        let result =
            engine::convert(&image_input, "PNG", &f.id, &Options::default(), &mut |_| {}).unwrap();
        assert_eq!(result.mime, f.mime, "{}", f.id);
    }
    for f in app_formats()
        .iter()
        .filter(|f| f.output && (f.category == "document" || f.category == "data"))
    {
        let (source, input): (&str, &[u8]) = if f.category == "document" {
            if f.id == "TXT" {
                ("MD", b"# Hi\n")
            } else {
                ("TXT", b"hi\n")
            }
        } else if f.id == "JSON" {
            ("CSV", b"a,b\n1,2\n")
        } else {
            ("JSON", br#"{"a": 1}"#)
        };
        let result = engine::convert(input, source, &f.id, &Options::default(), &mut |_| {})
            .unwrap_or_else(|e| panic!("{source} -> {}: {e}", f.id));
        assert_eq!(result.mime, f.mime, "{}", f.id);
    }
    let flac = std::fs::read(format!("{AUDIO_FIXTURES}/stereo.flac")).unwrap();
    for wav in app_formats()
        .iter()
        .filter(|f| f.output && f.category == "audio")
    {
        let result =
            engine::convert(&flac, "FLAC", &wav.id, &Options::default(), &mut |_| {}).unwrap();
        assert_eq!(result.mime, wav.mime, "{}", wav.id);
    }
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
    assert!(supports("heif", "jpg"));
    assert!(supports("yml", "json"));
    assert!(supports("htm", "md"));
}

#[test]
fn rejects_unknown_cross_category_and_unimplemented_jobs() {
    let png = png();
    let cases = [
        ("PNG", "PSD"),  // unknown target
        ("XCF", "PNG"),  // unknown source
        ("PNG", "SVG"),  // SVG is input only
        ("PNG", "HEIC"), // HEIC is input only
        ("PNG", "WAV"),  // cross-category
        ("WAV", "PNG"),  // cross-category
        ("MD", "JSON"),  // documents and data are separate categories
        ("TXT", "CSV"),  // only documents with tables become CSV
        ("PDF", "CSV"),  // likewise
        ("AVIF", "PNG"), // AVIF is output only
        ("MP4", "WEBM"), // video runs in the browser, not in the engine
        ("MP4", "MP3"),  // likewise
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
    engine::convert(&png(), "PNG", "BMP", &Options::default(), &mut |p| {
        seen.push(p)
    })
    .unwrap();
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

#[test]
fn app_metadata_is_consistent() {
    let formats = app_formats();
    for f in &formats {
        assert!(f.input || f.output, "{} is neither input nor output", f.id);
        // AVIF needs its own module, video the browser pipeline; HEIC and SVG need their
        // decoder's module, and Word, PowerPoint and PDF the office module. Everything else
        // uses its category's module.
        let module = match f.id.as_str() {
            "AVIF" => Some("avif"),
            "DOCX" | "PPTX" | "PDF" => Some("office"),
            _ if f.category == "video" => Some("video"),
            _ => None,
        };
        assert_eq!(f.module.as_deref(), module, "{}", f.id);
        let input_module = match f.id.as_str() {
            "HEIC" => Some("heic"),
            "SVG" => Some("svg"),
            "DOCX" | "PPTX" | "PDF" => Some("office"),
            _ => None,
        };
        assert_eq!(f.input_module.as_deref(), input_module, "{}", f.id);
    }
    let lossy: Vec<_> = formats
        .iter()
        .filter(|f| f.lossy && f.output)
        .map(|f| f.id.as_str())
        .collect();
    assert_eq!(
        lossy,
        ["JPG", "WEBP", "AVIF", "MP3", "OGG", "OPUS", "AAC", "M4A", "MP4", "WEBM", "MKV", "MOV"]
    );
}

#[test]
fn quality_reaches_the_encoders() {
    let photo = image::RgbImage::from_fn(128, 128, |x, y| {
        image::Rgb([(x * 2) as u8, (y * 2) as u8, (x ^ y) as u8])
    });
    let mut png = Cursor::new(Vec::new());
    photo.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let size = |q| {
        engine::convert(
            png.get_ref(),
            "PNG",
            "JPG",
            &Options::with_quality(q),
            &mut |_| {},
        )
        .unwrap()
        .data
        .len()
    };
    assert!(size(20) < size(95));
}
