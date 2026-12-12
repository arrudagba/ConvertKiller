//! Encoding into each output format.

use crate::animation::{self, Animation};
use crate::decode::Decoded;
use converter_core::Options;
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::imageops::{self, FilterType};
use image::{
    DynamicImage, ExtendedColorType, ImageBuffer, ImageEncoder, ImageError, ImageFormat,
    ImageResult, Rgba, RgbaImage,
};
use std::io::{Cursor, Seek, Write};

/// Square sizes written into an ICO file, as used by Windows and browsers.
/// Only sizes up to the source's largest side are included.
pub const ICO_SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];

pub fn encode(
    decoded: &Decoded,
    animation: Option<Animation>,
    target: ImageFormat,
    options: &Options,
) -> ImageResult<Vec<u8>> {
    let img = &decoded.image;
    let icc = decoded.icc_profile.clone();
    let mut out = Cursor::new(Vec::new());
    let (w, h) = (img.width(), img.height());

    if let Some(anim) = animation.filter(|a| a.frames.len() > 1) {
        match target {
            ImageFormat::Gif => animation::encode_gif(&anim, &mut out)?,
            ImageFormat::WebP => return animation::encode_webp(&anim),
            ImageFormat::Png => animation::encode_apng(&anim, &mut out)?,
            _ => unreachable!("animations are only decoded for animated targets"),
        }
        return Ok(out.into_inner());
    }

    match target {
        ImageFormat::Png => {
            let mut enc = PngEncoder::new(&mut out);
            set_icc(&mut enc, icc);
            enc.write_image(img.as_bytes(), w, h, img.color().into())?;
        }
        ImageFormat::Jpeg => encode_jpeg(img, icc, options.quality(), &mut out)?,
        ImageFormat::WebP => {
            // The pure-Rust encoder is lossless only and takes 8-bit RGB(A).
            let rgba = if img.color().has_alpha() {
                DynamicImage::ImageRgba8(img.to_rgba8())
            } else {
                DynamicImage::ImageRgb8(img.to_rgb8())
            };
            let mut enc = WebPEncoder::new_lossless(&mut out);
            set_icc(&mut enc, icc);
            enc.write_image(rgba.as_bytes(), w, h, rgba.color().into())?;
        }
        ImageFormat::Gif => {
            animation::encode_gif(&Animation::still(img.to_rgba8()), &mut out)?;
        }
        ImageFormat::Ico => encode_ico(img, &mut out)?,
        ImageFormat::Tiff => encode_tiff(img, icc, &mut out)?,
        #[cfg(feature = "avif")]
        ImageFormat::Avif => {
            // Speed 10 is the fastest; slower presets only pay off on small images.
            let speed = if u64::from(w) * u64::from(h) <= 2_000_000 {
                8
            } else {
                10
            };
            let rgba = if img.color().has_alpha() {
                DynamicImage::ImageRgba8(img.to_rgba8())
            } else {
                DynamicImage::ImageRgb8(img.to_rgb8())
            };
            let mut enc = image::codecs::avif::AvifEncoder::new_with_speed_quality(
                &mut out,
                speed,
                options.quality(),
            );
            set_icc(&mut enc, icc);
            enc.write_image(rgba.as_bytes(), w, h, rgba.color().into())?;
        }
        _ => img.write_to(&mut out, target)?,
    }
    Ok(out.into_inner())
}

fn set_icc(encoder: &mut impl ImageEncoder, icc: Option<Vec<u8>>) {
    // Not every encoder can embed a profile; the image is still valid without one.
    if let Some(profile) = icc {
        let _ = encoder.set_icc_profile(profile);
    }
}

/// Baseline JPEG with full-resolution chroma: subsampling saves space but blurs colored
/// edges and text.
fn encode_jpeg<W: Write>(
    img: &DynamicImage,
    icc: Option<Vec<u8>>,
    quality: u8,
    out: W,
) -> ImageResult<()> {
    // JPEG has no alpha channel and no 16-bit mode. Transparent areas become white, as
    // they look on a page.
    let flat = if img.color().has_alpha() {
        flatten_on_white(img)
    } else if img.color().has_color() {
        DynamicImage::ImageRgb8(img.to_rgb8())
    } else {
        DynamicImage::ImageLuma8(img.to_luma8())
    };
    let mut encoder = JpegEncoder::new_with_quality(out, quality);
    set_icc(&mut encoder, icc);
    encoder.write_image(
        flat.as_bytes(),
        flat.width(),
        flat.height(),
        flat.color().into(),
    )
}

fn flatten_on_white(img: &DynamicImage) -> DynamicImage {
    let mut rgba = img.to_rgba8();
    for p in rgba.pixels_mut() {
        let a = u16::from(p[3]);
        for c in 0..3 {
            p[c] = ((u16::from(p[c]) * a + 255 * (255 - a) + 127) / 255) as u8;
        }
        p[3] = 255;
    }
    let flat = DynamicImage::ImageRgba8(rgba);
    if img.color().has_color() {
        DynamicImage::ImageRgb8(flat.to_rgb8())
    } else {
        DynamicImage::ImageLuma8(flat.to_luma8())
    }
}

/// Writes every standard icon size up to the source size, each centered on a transparent
/// square so non-square images keep their aspect ratio.
fn encode_ico<W: Write>(img: &DynamicImage, out: W) -> ImageResult<()> {
    let largest = img.width().max(img.height());
    let sizes: Vec<u32> = ICO_SIZES
        .iter()
        .copied()
        .filter(|&s| s <= largest.max(16))
        .collect();
    let source = IconSource::new(img);
    let pngs = sizes
        .iter()
        .map(|&size| {
            let square = source.square(size);
            IcoFrame::as_png(square.as_raw(), size, size, ExtendedColorType::Rgba8)
        })
        .collect::<ImageResult<Vec<_>>>()?;
    IcoEncoder::new(out).encode_images(&pngs)
}

/// The source of the icon sizes, with premultiplied alpha so that resampling doesn't pull
/// the color of transparent pixels into the edges (dark or colored halos).
struct IconSource {
    original: RgbaImage,
    /// At most `2 * 256` pixels on its longest side: shrinking a large photo to an icon
    /// with Lanczos directly costs a second or more, and an area average to twice the
    /// largest size first looks the same.
    reduced: ImageBuffer<Rgba<f32>, Vec<f32>>,
}

impl IconSource {
    const WORKING_SIZE: u32 = 2 * 256;

    fn new(img: &DynamicImage) -> Self {
        let original = img.to_rgba8();
        let mut premultiplied = original.clone();
        for p in premultiplied.pixels_mut() {
            let a = u16::from(p[3]);
            for c in 0..3 {
                p[c] = ((u16::from(p[c]) * a + 127) / 255) as u8;
            }
        }
        let (w, h) = premultiplied.dimensions();
        let scale = f64::from(Self::WORKING_SIZE) / f64::from(w.max(h));
        if scale < 1.0 {
            let (tw, th) = scaled(w, h, scale);
            premultiplied = imageops::thumbnail(&premultiplied, tw, th);
        }
        let reduced = DynamicImage::ImageRgba8(premultiplied).into_rgba32f();
        Self { original, reduced }
    }

    fn square(&self, size: u32) -> RgbaImage {
        let (w, h) = self.original.dimensions();
        let scaled_img = if w.max(h) <= size {
            // Small images (pixel art, favicons) are enlarged without smoothing.
            let (tw, th) = scaled(w, h, f64::from(size) / f64::from(w.max(h)));
            imageops::resize(&self.original, tw, th, FilterType::Nearest)
        } else {
            let (rw, rh) = self.reduced.dimensions();
            let (tw, th) = scaled(rw, rh, f64::from(size) / f64::from(rw.max(rh)));
            let resized = imageops::resize(&self.reduced, tw, th, FilterType::Lanczos3);
            unpremultiply(&resized)
        };
        let mut canvas = RgbaImage::new(size, size);
        let x = i64::from((size - scaled_img.width()) / 2);
        let y = i64::from((size - scaled_img.height()) / 2);
        imageops::replace(&mut canvas, &scaled_img, x, y);
        canvas
    }
}

fn scaled(w: u32, h: u32, scale: f64) -> (u32, u32) {
    let fit = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
    (fit(w), fit(h))
}

fn unpremultiply(img: &ImageBuffer<Rgba<f32>, Vec<f32>>) -> RgbaImage {
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = p[3].clamp(0.0, 1.0);
        let channel = |v: f32| {
            let straight = if a > 0.0 { v / a } else { 0.0 };
            (straight.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
        };
        Rgba([
            channel(p[0]),
            channel(p[1]),
            channel(p[2]),
            (a * 255.0).round_ties_even() as u8,
        ])
    })
}

/// TIFF with Deflate compression and a horizontal predictor: lossless and typically 3-10x
/// smaller than the uncompressed TIFF the `image` crate writes.
fn encode_tiff<W: Write + Seek>(
    img: &DynamicImage,
    icc: Option<Vec<u8>>,
    out: W,
) -> ImageResult<()> {
    use tiff::encoder::{
        colortype, compression::DeflateLevel, Compression, Predictor, TiffEncoder,
    };
    use tiff::tags::Tag;

    let tiff_err = |e: tiff::TiffError| ImageError::IoError(std::io::Error::other(e.to_string()));
    let mut enc = TiffEncoder::new(out)
        .map_err(tiff_err)?
        .with_compression(Compression::Deflate(DeflateLevel::Balanced))
        .with_predictor(Predictor::Horizontal);
    let (w, h) = (img.width(), img.height());

    macro_rules! write {
        ($color:ty, $data:expr) => {{
            let mut image = enc.new_image::<$color>(w, h).map_err(tiff_err)?;
            if let Some(profile) = &icc {
                image
                    .encoder()
                    .write_tag(Tag::IccProfile, profile.as_slice())
                    .map_err(tiff_err)?;
            }
            image.write_data($data).map_err(tiff_err)?;
        }};
    }

    match img {
        DynamicImage::ImageLuma8(i) => write!(colortype::Gray8, i.as_raw()),
        DynamicImage::ImageLuma16(i) => write!(colortype::Gray16, i.as_raw()),
        DynamicImage::ImageRgb8(i) => write!(colortype::RGB8, i.as_raw()),
        DynamicImage::ImageRgb16(i) => write!(colortype::RGB16, i.as_raw()),
        DynamicImage::ImageRgba16(i) => write!(colortype::RGBA16, i.as_raw()),
        DynamicImage::ImageLumaA16(_) => write!(colortype::RGBA16, img.to_rgba16().as_raw()),
        // RGBA8, gray+alpha (no TIFF mode) and float images.
        _ => write!(colortype::RGBA8, img.to_rgba8().as_raw()),
    }
    Ok(())
}
