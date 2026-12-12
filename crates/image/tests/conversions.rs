//! Integration tests for every image conversion the app offers.
//!
//! Source images are generated in memory, encoded into each input format, converted into
//! each output format and decoded back to check format, size and pixel content.

use converter_core::{Converter, Format};
use converter_image::ImageConverter;
use image::codecs::gif::GifEncoder;
use image::{
    DynamicImage, GenericImageView, ImageBuffer, ImageFormat, Luma, LumaA, Rgb, Rgba, RgbaImage,
};
use std::io::Cursor;

const FORMATS: [&str; 7] = ImageConverter::FORMATS;
const W: u32 = 64;
const H: u32 = 48;

fn img_format(id: &str) -> ImageFormat {
    match id {
        "PNG" => ImageFormat::Png,
        "JPG" => ImageFormat::Jpeg,
        "WEBP" => ImageFormat::WebP,
        "BMP" => ImageFormat::Bmp,
        "GIF" => ImageFormat::Gif,
        "ICO" => ImageFormat::Ico,
        "TIFF" => ImageFormat::Tiff,
        _ => unreachable!("{id}"),
    }
}

fn fmt(id: &str) -> Format {
    Format::new(id, "image")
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
    matches!(id, "PNG" | "BMP" | "TIFF" | "WEBP" | "ICO")
}

#[test]
fn every_format_pair_converts_and_round_trips() {
    let source = sample_rgb();
    for src in FORMATS {
        let input = encode(&source, src);
        let (_, decoded_input) = decode(&input);
        for dst in FORMATS {
            let result = ImageConverter
                .convert(&input, &fmt(src), &fmt(dst))
                .unwrap_or_else(|e| panic!("{src} -> {dst} failed: {e}"));

            let (format, out) = decode(&result.data);
            assert_eq!(
                format,
                img_format(dst),
                "{src} -> {dst}: wrong output format"
            );
            assert_eq!(out.dimensions(), (W, H), "{src} -> {dst}: size changed");
            assert_eq!(result.mime, ImageConverter::mime_type(dst));

            let diff = mean_rgb_diff(&decoded_input, &out);
            let max = if is_lossless(dst) { 0.0 } else { 12.0 };
            assert!(
                diff <= max,
                "{src} -> {dst}: mean pixel error {diff:.2} > {max}"
            );
        }
    }
}

#[test]
fn every_color_type_converts_to_every_format() {
    let rgb = sample_rgb();
    let gray = DynamicImage::ImageLuma8(ImageBuffer::from_fn(W, H, |x, _| Luma([(x * 4) as u8])));
    let sources = [
        ("rgb8", rgb.clone()),
        ("rgba8", sample_rgba()),
        ("l8", gray.clone()),
        (
            "la8",
            DynamicImage::ImageLumaA8(ImageBuffer::from_fn(W, H, |x, _| {
                LumaA([(x * 4) as u8, 200])
            })),
        ),
        ("rgb16", DynamicImage::ImageRgb16(rgb.to_rgb16())),
        (
            "rgba16",
            DynamicImage::ImageRgba16(sample_rgba().to_rgba16()),
        ),
        ("l16", DynamicImage::ImageLuma16(gray.to_luma16())),
        (
            "la16",
            DynamicImage::ImageLumaA16(
                DynamicImage::ImageLumaA8(ImageBuffer::from_fn(W, H, |x, _| {
                    LumaA([(x * 4) as u8, 200])
                }))
                .to_luma_alpha16(),
            ),
        ),
    ];
    for (name, img) in sources {
        let png = encode(&img, "PNG");
        for dst in FORMATS {
            let result = ImageConverter
                .convert(&png, &fmt("PNG"), &fmt(dst))
                .unwrap_or_else(|e| panic!("{name} PNG -> {dst} failed: {e}"));
            let (format, out) = decode(&result.data);
            assert_eq!(format, img_format(dst), "{name} -> {dst}");
            assert_eq!(out.dimensions(), (W, H), "{name} -> {dst}");
        }
    }
}

#[test]
fn transparency_survives_formats_with_alpha() {
    let png = encode(&sample_rgba(), "PNG");
    for dst in ["PNG", "WEBP", "TIFF", "ICO", "GIF", "BMP"] {
        let result = ImageConverter
            .convert(&png, &fmt("PNG"), &fmt(dst))
            .unwrap();
        let (_, out) = decode(&result.data);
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
fn jpeg_output_flattens_alpha() {
    let png = encode(&sample_rgba(), "PNG");
    let result = ImageConverter
        .convert(&png, &fmt("PNG"), &fmt("JPG"))
        .unwrap();
    let (_, out) = decode(&result.data);
    assert!(!out.color().has_alpha());
}

#[test]
fn ico_output_is_shrunk_to_256_keeping_aspect_ratio() {
    let big = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(1024, 512, Rgb([10, 20, 30])));
    let png = encode(&big, "PNG");
    let result = ImageConverter
        .convert(&png, &fmt("PNG"), &fmt("ICO"))
        .unwrap();
    let (format, out) = decode(&result.data);
    assert_eq!(format, ImageFormat::Ico);
    assert_eq!(out.dimensions(), (256, 128));

    // Images that already fit are left untouched.
    let small = encode(&sample_rgb(), "PNG");
    let result = ImageConverter
        .convert(&small, &fmt("PNG"), &fmt("ICO"))
        .unwrap();
    assert_eq!(decode(&result.data).1.dimensions(), (W, H));
}

#[test]
fn animated_gif_converts_its_first_frame() {
    let mut out = Cursor::new(Vec::new());
    {
        let mut enc = GifEncoder::new(&mut out);
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            enc.encode_frame(image::Frame::new(RgbaImage::from_pixel(W, H, Rgba(color))))
                .unwrap();
        }
    }
    let result = ImageConverter
        .convert(&out.into_inner(), &fmt("GIF"), &fmt("PNG"))
        .unwrap();
    let px = decode(&result.data).1.to_rgba8().get_pixel(0, 0).0;
    assert!(
        px[0] > 200 && px[2] < 50,
        "expected the red first frame, got {px:?}"
    );
}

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
        .convert_with_progress(&png, &fmt("PNG"), &fmt("WEBP"), &mut |p| seen.push(p))
        .unwrap();
    assert_eq!(seen.first(), Some(&0.0));
    assert_eq!(seen.last(), Some(&1.0));
    assert!(
        seen.windows(2).all(|w| w[0] <= w[1]),
        "not monotonic: {seen:?}"
    );
}

#[test]
fn invalid_input_is_a_decode_error() {
    let png = encode(&sample_rgb(), "PNG");
    let garbage: Vec<u8> = (0..4096u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let cases: [(&str, &[u8], &str); 4] = [
        ("empty", &[], "PNG"),
        ("truncated", &png[..png.len() / 3], "PNG"),
        ("garbage", &garbage, "JPG"),
        ("png named .jpg", &png, "JPG"),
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
        (fmt("PNG"), Format::new("MP3", "audio")),
        (Format::new("MP3", "audio"), fmt("PNG")),
    ];
    for (from, to) in cases {
        assert!(!ImageConverter.supports(&from, &to), "{from} -> {to}");
        let err = ImageConverter.convert(&png, &from, &to).unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED", "{from} -> {to}");
    }
}
