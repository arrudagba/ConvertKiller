//! Integration tests for every image conversion the app offers.
//!
//! Source images are generated in memory, encoded into each input format, converted into
//! each output format and decoded back to check format, size and pixel content.

use converter_core::{Converter, Format, Options};
use converter_image::{ImageConverter, ICO_SIZES};
use image::codecs::gif::{GifDecoder, GifEncoder};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPDecoder;
use image::{
    AnimationDecoder, DynamicImage, GenericImageView, ImageBuffer, ImageDecoder, ImageEncoder,
    ImageFormat, ImageReader, Luma, LumaA, Rgb, Rgba, RgbaImage,
};
use std::io::Cursor;

const INPUTS: [&str; 7] = ImageConverter::INPUTS;
const W: u32 = 64;
const H: u32 = 48;
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn img_format(id: &str) -> ImageFormat {
    match id {
        "PNG" => ImageFormat::Png,
        "JPG" => ImageFormat::Jpeg,
        "WEBP" => ImageFormat::WebP,
        "BMP" => ImageFormat::Bmp,
        "GIF" => ImageFormat::Gif,
        "ICO" => ImageFormat::Ico,
        "TIFF" => ImageFormat::Tiff,
        "AVIF" => ImageFormat::Avif,
        _ => unreachable!("{id}"),
    }
}

fn fmt(id: &str) -> Format {
    Format::new(id, "image")
}

fn convert(input: &[u8], from: &str, to: &str) -> Vec<u8> {
    ImageConverter
        .convert(input, &fmt(from), &fmt(to))
        .unwrap_or_else(|e| panic!("{from} -> {to} failed: {e}"))
        .data
}

fn convert_q(input: &[u8], from: &str, to: &str, quality: u8) -> Vec<u8> {
    ImageConverter
        .convert_with(
            input,
            &fmt(from),
            &fmt(to),
            &Options::with_quality(quality),
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{from} -> {to} failed: {e}"))
        .data
}

/// Smooth gradient with few distinct colors so palette formats stay close to the source.
fn sample_rgb() -> DynamicImage {
    let img = ImageBuffer::from_fn(W, H, |x, y| {
        Rgb([
            (x * 4) as u8 & 0xf0,
            (y * 5) as u8 & 0xf0,
            ((x + y) * 2) as u8 & 0xf0,
        ])
    });
    DynamicImage::ImageRgb8(img)
}

/// Left half opaque, right half fully transparent.
fn sample_rgba() -> DynamicImage {
    let rgb = sample_rgb().to_rgb8();
    DynamicImage::ImageRgba8(RgbaImage::from_fn(W, H, |x, y| {
        let p = rgb.get_pixel(x, y);
        Rgba([p[0], p[1], p[2], if x < W / 2 { 255 } else { 0 }])
    }))
}

fn encode(img: &DynamicImage, id: &str) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    match id {
        "GIF" => {
            GifEncoder::new(&mut out)
                .encode_frame(image::Frame::new(img.to_rgba8()))
                .unwrap();
        }
        // ICO stores 32-bit RGBA images; JPEG has no alpha channel.
        "ICO" => DynamicImage::ImageRgba8(img.to_rgba8())
            .write_to(&mut out, ImageFormat::Ico)
            .unwrap(),
        "JPG" => DynamicImage::ImageRgb8(img.to_rgb8())
            .write_to(&mut out, ImageFormat::Jpeg)
            .unwrap(),
        _ => img.write_to(&mut out, img_format(id)).unwrap(),
    }
    out.into_inner()
}

fn decode(bytes: &[u8]) -> (ImageFormat, DynamicImage) {
    let format = image::guess_format(bytes).expect("output has a recognizable signature");
    let img = image::load_from_memory_with_format(bytes, format).expect("output decodes");
    (format, img)
}

/// Mean absolute difference over the RGB channels of opaque pixels.
fn mean_rgb_diff(a: &DynamicImage, b: &DynamicImage) -> f64 {
    let (a, b) = (a.to_rgba8(), b.to_rgba8());
    let mut total = 0u64;
    let mut count = 0u64;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        if pa[3] == 255 {
            total += (0..3).map(|c| pa[c].abs_diff(pb[c]) as u64).sum::<u64>();
            count += 3;
        }
    }
    total as f64 / count.max(1) as f64
}

fn is_lossless(id: &str) -> bool {
    matches!(id, "PNG" | "BMP" | "TIFF" | "WEBP")
}

/// ICO outputs are square and hold the largest standard size that fits the source.
fn expected_dims(dst: &str) -> (u32, u32) {
    if dst == "ICO" {
        let side = ICO_SIZES
            .iter()
            .copied()
            .filter(|&s| s <= W.max(H))
            .max()
            .unwrap();
        (side, side)
    } else {
        (W, H)
    }
}

#[test]
fn every_format_pair_converts_and_round_trips() {
    let source = sample_rgb();
    for src in INPUTS {
        let input = encode(&source, src);
        let (_, decoded_input) = decode(&input);
        for dst in INPUTS {
            let result = ImageConverter
                .convert(&input, &fmt(src), &fmt(dst))
                .unwrap_or_else(|e| panic!("{src} -> {dst} failed: {e}"));

            let (format, out) = decode(&result.data);
            assert_eq!(
                format,
                img_format(dst),
                "{src} -> {dst}: wrong output format"
            );
            assert_eq!(
                out.dimensions(),
                expected_dims(dst),
                "{src} -> {dst}: wrong size"
            );
            assert_eq!(result.mime, ImageConverter::mime_type(dst));

            if dst != "ICO" {
                let diff = mean_rgb_diff(&decoded_input, &out);
                let max = if is_lossless(dst) { 0.0 } else { 12.0 };
                assert!(
                    diff <= max,
                    "{src} -> {dst}: mean pixel error {diff:.2} > {max}"
                );
            }
        }
    }
}

#[test]
fn every_color_type_converts_to_every_format() {
    let rgb = sample_rgb();
    let gray = DynamicImage::ImageLuma8(ImageBuffer::from_fn(W, H, |x, _| Luma([(x * 4) as u8])));
    let gray_alpha = DynamicImage::ImageLumaA8(ImageBuffer::from_fn(W, H, |x, _| {
        LumaA([(x * 4) as u8, 200])
    }));
    let sources = [
        ("rgb8", rgb.clone()),
        ("rgba8", sample_rgba()),
        ("l8", gray.clone()),
        ("la8", gray_alpha.clone()),
        ("rgb16", DynamicImage::ImageRgb16(rgb.to_rgb16())),
        (
            "rgba16",
            DynamicImage::ImageRgba16(sample_rgba().to_rgba16()),
        ),
        ("l16", DynamicImage::ImageLuma16(gray.to_luma16())),
        (
            "la16",
            DynamicImage::ImageLumaA16(gray_alpha.to_luma_alpha16()),
        ),
    ];
    for (name, img) in sources {
        let png = encode(&img, "PNG");
        for dst in INPUTS {
            let (format, out) = decode(&convert(&png, "PNG", dst));
            assert_eq!(format, img_format(dst), "{name} -> {dst}");
            assert_eq!(out.dimensions(), expected_dims(dst), "{name} -> {dst}");
        }
    }
}

#[test]
fn transparency_survives_formats_with_alpha() {
    let png = encode(&sample_rgba(), "PNG");
    for dst in ["PNG", "WEBP", "TIFF", "GIF", "BMP"] {
        let (_, out) = decode(&convert(&png, "PNG", dst));
        let out = out.to_rgba8();
        assert_eq!(out.get_pixel(1, 1)[3], 255, "{dst}: opaque pixel lost");
        assert_eq!(
            out.get_pixel(W - 2, 1)[3],
            0,
            "{dst}: transparent pixel lost"
        );
    }
}

#[test]
fn jpeg_output_flattens_alpha_and_keeps_grayscale() {
    let (_, out) = decode(&convert(&encode(&sample_rgba(), "PNG"), "PNG", "JPG"));
    assert!(!out.color().has_alpha());
    let gray = DynamicImage::ImageLuma8(ImageBuffer::from_pixel(8, 8, Luma([90])));
    let (_, out) = decode(&convert(&encode(&gray, "PNG"), "PNG", "JPG"));
    assert!(!out.color().has_color(), "grayscale JPEG became color");
}

// ---------- EXIF orientation and metadata ----------

/// Minimal big-endian TIFF/EXIF block with an orientation tag and a GPS pointer.
fn exif(orientation: u16) -> Vec<u8> {
    let mut b = b"MM\0\x2a\0\0\0\x08".to_vec();
    b.extend_from_slice(&2u16.to_be_bytes()); // two entries
    b.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]); // Orientation, SHORT, count 1
    b.extend_from_slice(&orientation.to_be_bytes());
    b.extend_from_slice(&[0, 0]);
    b.extend_from_slice(&[0x88, 0x25, 0, 4, 0, 0, 0, 1, 0, 0, 0, 0]); // GPSInfo pointer
    b.extend_from_slice(&[0, 0, 0, 0]); // no next IFD
    b
}

/// 40x20 image: blue, with a red 8x8 marker in the top-left corner.
fn marker_image() -> RgbaImage {
    RgbaImage::from_fn(40, 20, |x, y| {
        if x < 8 && y < 8 {
            Rgba([255, 0, 0, 255])
        } else {
            Rgba([0, 0, 255, 255])
        }
    })
}

/// Output size and where the marker's center lands for each EXIF orientation.
fn expected_marker(orientation: u16) -> ((u32, u32), (u32, u32)) {
    let (w, h, m) = (40, 20, 4); // marker center at (4, 4)
    match orientation {
        1 => ((w, h), (m, m)),
        2 => ((w, h), (w - 1 - m, m)),
        3 => ((w, h), (w - 1 - m, h - 1 - m)),
        4 => ((w, h), (m, h - 1 - m)),
        5 => ((h, w), (m, m)),
        6 => ((h, w), (h - 1 - m, m)),
        7 => ((h, w), (h - 1 - m, w - 1 - m)),
        8 => ((h, w), (m, w - 1 - m)),
        _ => unreachable!(),
    }
}

fn with_exif(format: &str, orientation: u16) -> Vec<u8> {
    let img = marker_image();
    let mut out = Vec::new();
    match format {
        "JPG" => {
            let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
            let mut enc = JpegEncoder::new_with_quality(&mut out, 95);
            enc.set_exif_metadata(exif(orientation)).unwrap();
            enc.write_image(rgb.as_raw(), 40, 20, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        "PNG" => {
            let mut enc = PngEncoder::new(&mut out);
            enc.set_exif_metadata(exif(orientation)).unwrap();
            enc.write_image(img.as_raw(), 40, 20, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        _ => unreachable!(),
    }
    out
}

#[test]
fn exif_orientation_is_applied_for_all_eight_values() {
    for src in ["JPG", "PNG"] {
        for orientation in 1..=8 {
            let input = with_exif(src, orientation);
            let (dims, (mx, my)) = expected_marker(orientation);
            let (_, out) = decode(&convert(&input, src, "PNG"));
            assert_eq!(
                out.dimensions(),
                dims,
                "{src} orientation {orientation}: size"
            );
            let px = out.to_rgba8().get_pixel(mx, my).0;
            assert!(
                px[0] > 200 && px[2] < 60,
                "{src} orientation {orientation}: marker not at ({mx}, {my}), found {px:?}"
            );
        }
    }
}

#[test]
fn exif_metadata_is_not_copied_to_the_output() {
    // EXIF can hold GPS coordinates; outputs never carry it, whatever the target.
    let input = with_exif("JPG", 6);
    for dst in ["JPG", "PNG", "WEBP"] {
        let data = convert(&input, "JPG", dst);
        let mut decoder = ImageReader::with_format(Cursor::new(&data), img_format(dst))
            .into_decoder()
            .unwrap();
        assert_eq!(decoder.exif_metadata().unwrap(), None, "{dst} kept EXIF");
        assert_eq!(
            decoder.orientation().unwrap(),
            image::metadata::Orientation::NoTransforms,
            "{dst}: orientation must be baked into the pixels"
        );
    }
}

#[test]
fn icc_color_profile_is_kept_where_the_format_allows() {
    let profile: Vec<u8> = (0..512u32).map(|i| (i * 7 % 251) as u8).collect();
    let mut png = Vec::new();
    let mut enc = PngEncoder::new(&mut png);
    enc.set_icc_profile(profile.clone()).unwrap();
    let img = sample_rgb().to_rgb8();
    enc.write_image(img.as_raw(), W, H, image::ExtendedColorType::Rgb8)
        .unwrap();

    for dst in ["PNG", "JPG", "WEBP", "TIFF"] {
        let data = convert(&png, "PNG", dst);
        let found = if dst == "TIFF" {
            // Read without limits: `image` loses large TIFF tags once limits are applied.
            image::codecs::tiff::TiffDecoder::new(Cursor::new(&data))
                .unwrap()
                .icc_profile()
        } else {
            ImageReader::with_format(Cursor::new(&data), img_format(dst))
                .into_decoder()
                .unwrap()
                .icc_profile()
        };
        assert_eq!(found.unwrap().as_deref(), Some(&profile[..]), "{dst}");
    }

    // A TIFF input keeps its profile too.
    let tiff = convert(&png, "PNG", "TIFF");
    let jpg = convert(&tiff, "TIFF", "JPG");
    let mut decoder = ImageReader::with_format(Cursor::new(&jpg), ImageFormat::Jpeg)
        .into_decoder()
        .unwrap();
    assert_eq!(
        decoder.icc_profile().unwrap().as_deref(),
        Some(&profile[..]),
        "TIFF -> JPG"
    );
}

// ---------- format detection ----------

#[test]
fn misnamed_files_are_detected_from_their_content() {
    let png = encode(&sample_rgb(), "PNG");
    let jpg = encode(&sample_rgb(), "JPG");
    for (bytes, declared) in [(&png, "JPG"), (&png, "BMP"), (&jpg, "PNG"), (&jpg, "TIFF")] {
        let (format, out) = decode(&convert(bytes, declared, "WEBP"));
        assert_eq!(format, ImageFormat::WebP, "declared {declared}");
        assert_eq!(out.dimensions(), (W, H));
    }
}

// ---------- encoder settings ----------

#[test]
fn jpeg_quality_controls_size() {
    let photo = DynamicImage::ImageRgb8(ImageBuffer::from_fn(256, 256, |x, y| {
        let n = (x * 7919 + y * 104_729) % 256;
        Rgb([n as u8, (x as u8).wrapping_mul(3), (y as u8) ^ (n as u8)])
    }));
    let png = encode(&photo, "PNG");
    let low = convert_q(&png, "PNG", "JPG", 20).len();
    let default = convert(&png, "PNG", "JPG").len();
    let high = convert_q(&png, "PNG", "JPG", 100).len();
    assert!(
        low < default && default < high,
        "{low} < {default} < {high}"
    );
    assert_eq!(
        default,
        convert_q(&png, "PNG", "JPG", Options::DEFAULT_QUALITY).len()
    );
}

#[test]
fn tiff_output_is_compressed_and_lossless() {
    for img in [
        sample_rgb(),
        sample_rgba(),
        DynamicImage::ImageRgb16(sample_rgb().to_rgb16()),
    ] {
        let tiff = convert(&encode(&img, "PNG"), "PNG", "TIFF");
        let raw = (W * H) as usize * img.color().bytes_per_pixel() as usize;
        assert!(
            tiff.len() < raw / 2,
            "{:?}: {} bytes is not compressed ({raw} raw)",
            img.color(),
            tiff.len()
        );
        let (_, out) = decode(&tiff);
        assert_eq!(out.color(), img.color(), "bit depth and channels are kept");
        assert_eq!(
            out.as_bytes(),
            img.as_bytes(),
            "{:?}: pixels changed",
            img.color()
        );
    }
}

/// (width, height) of each entry in an ICO directory.
fn ico_entries(data: &[u8]) -> Vec<(u32, u32)> {
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    (0..count)
        .map(|i| {
            let e = &data[6 + i * 16..];
            let side = |b: u8| if b == 0 { 256 } else { u32::from(b) };
            (side(e[0]), side(e[1]))
        })
        .collect()
}

#[test]
fn ico_holds_every_standard_size_up_to_the_source() {
    let big = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(1024, 512, Rgb([10, 20, 30])));
    let data = convert(&encode(&big, "PNG"), "PNG", "ICO");
    let all: Vec<(u32, u32)> = ICO_SIZES.iter().map(|&s| (s, s)).collect();
    assert_eq!(ico_entries(&data), all);

    // The largest entry is decoded; the 2:1 image is letterboxed with transparency.
    let (_, out) = decode(&data);
    let out = out.to_rgba8();
    assert_eq!(out.dimensions(), (256, 256));
    assert_eq!(
        out.get_pixel(128, 10)[3],
        0,
        "letterbox should be transparent"
    );
    assert_eq!(out.get_pixel(128, 128).0, [10, 20, 30, 255]);

    let small = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(40, 40, Rgb([1, 2, 3])));
    let data = convert(&encode(&small, "PNG"), "PNG", "ICO");
    assert_eq!(ico_entries(&data), vec![(16, 16), (32, 32)]);
    let tiny = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(5, 5, Rgb([1, 2, 3])));
    assert_eq!(
        ico_entries(&convert(&encode(&tiny, "PNG"), "PNG", "ICO")),
        vec![(16, 16)]
    );
}

// ---------- animation ----------

fn animated_gif() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    {
        let mut enc = GifEncoder::new(&mut out);
        for color in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
            let frame = image::Frame::from_parts(
                RgbaImage::from_pixel(W, H, Rgba(color)),
                0,
                0,
                image::Delay::from_numer_denom_ms(120, 1),
            );
            enc.encode_frame(frame).unwrap();
        }
    }
    out.into_inner()
}

fn gif_frames(data: &[u8]) -> Vec<image::Frame> {
    GifDecoder::new(Cursor::new(data))
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap()
}

#[test]
fn animated_gif_keeps_its_frames_and_timing_when_reencoded_as_gif() {
    let frames = gif_frames(&convert(&animated_gif(), "GIF", "GIF"));
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[1].delay().numer_denom_ms(), (120, 1));
    assert!(
        frames[1].buffer().get_pixel(0, 0)[1] > 200,
        "second frame should be green"
    );
}

#[test]
fn animated_webp_becomes_an_animated_gif() {
    let webp = std::fs::read(format!("{FIXTURES}/animated.webp")).unwrap();
    let source_frames = WebPDecoder::new(Cursor::new(&webp))
        .unwrap()
        .into_frames()
        .collect_frames()
        .unwrap()
        .len();
    assert!(source_frames > 1, "fixture should be animated");
    let frames = gif_frames(&convert(&webp, "WEBP", "GIF"));
    assert_eq!(frames.len(), source_frames);
    assert_ne!(
        frames[0].buffer().get_pixel(16, 16),
        frames[1].buffer().get_pixel(16, 16),
        "frames should differ"
    );
}

#[test]
fn animations_convert_their_first_frame_to_still_formats() {
    let webp = std::fs::read(format!("{FIXTURES}/animated.webp")).unwrap();
    for (input, src) in [(animated_gif(), "GIF"), (webp, "WEBP")] {
        let px = decode(&convert(&input, src, "PNG"))
            .1
            .to_rgba8()
            .get_pixel(0, 0)
            .0;
        assert!(
            px[0] > 200 && px[2] < 50,
            "{src}: expected the red first frame, got {px:?}"
        );
    }
}

#[cfg(feature = "avif")]
#[test]
fn avif_output_is_a_valid_container_and_follows_quality() {
    for img in [sample_rgb(), sample_rgba()] {
        let data = convert(&encode(&img, "PNG"), "PNG", "AVIF");
        assert_eq!(&data[4..12], b"ftypavif", "missing AVIF file type box");
    }
    let photo = DynamicImage::ImageRgb8(ImageBuffer::from_fn(128, 128, |x, y| {
        Rgb([(x * 2) as u8, (y * 2) as u8, ((x * y) % 256) as u8])
    }));
    let png = encode(&photo, "PNG");
    assert!(convert_q(&png, "PNG", "AVIF", 20).len() < convert_q(&png, "PNG", "AVIF", 95).len());
}

// ---------- misc ----------

#[test]
fn aliases_are_accepted() {
    let jpg = encode(&sample_rgb(), "JPG");
    let tiff = encode(&sample_rgb(), "TIFF");
    assert!(ImageConverter
        .convert(&jpg, &fmt("JPEG"), &fmt("PNG"))
        .is_ok());
    assert!(ImageConverter
        .convert(&tiff, &fmt("TIF"), &fmt("JPEG"))
        .is_ok());
}

#[test]
fn progress_goes_from_zero_to_one() {
    let png = encode(&sample_rgb(), "PNG");
    let mut seen = Vec::new();
    ImageConverter
        .convert_with(
            &png,
            &fmt("PNG"),
            &fmt("WEBP"),
            &Options::default(),
            &mut |p| seen.push(p),
        )
        .unwrap();
    assert_eq!(seen.first(), Some(&0.0));
    assert_eq!(seen.last(), Some(&1.0));
    assert!(
        seen.windows(2).all(|w| w[0] <= w[1]),
        "not monotonic: {seen:?}"
    );
}

#[test]
fn decode_rgba_applies_orientation() {
    let pixels = converter_image::decode_rgba(&with_exif("JPG", 6), "JPG").unwrap();
    assert_eq!((pixels.width, pixels.height), (20, 40));
    assert_eq!(pixels.data.len(), 20 * 40 * 4);
}

#[test]
fn invalid_input_is_a_decode_error() {
    let png = encode(&sample_rgb(), "PNG");
    let garbage: Vec<u8> = (0..4096u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let cases: [(&str, &[u8], &str); 3] = [
        ("empty", &[], "PNG"),
        ("truncated", &png[..png.len() / 3], "PNG"),
        ("garbage", &garbage, "JPG"),
    ];
    for (name, bytes, src) in cases {
        let err = ImageConverter
            .convert(bytes, &fmt(src), &fmt("BMP"))
            .expect_err(name);
        assert_eq!(err.code(), "DECODE", "{name}: {err}");
    }
}

#[test]
fn unsupported_pairs_are_rejected() {
    let png = encode(&sample_rgb(), "PNG");
    let cases = [
        (fmt("PNG"), fmt("SVG")),
        (fmt("SVG"), fmt("PNG")),
        (fmt("AVIF"), fmt("PNG")), // AVIF is output only
        (fmt("PNG"), Format::new("MP3", "audio")),
        (Format::new("MP3", "audio"), fmt("PNG")),
    ];
    for (from, to) in cases {
        assert!(!ImageConverter.supports(&from, &to), "{from} -> {to}");
        let err = ImageConverter.convert(&png, &from, &to).unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED", "{from} -> {to}");
    }
}
