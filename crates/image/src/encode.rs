//! Encoding into each output format.

use crate::decode::Decoded;
use converter_core::Options;
use image::codecs::gif::{GifEncoder, Repeat};
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::imageops::{self, FilterType};
use image::{
    DynamicImage, ExtendedColorType, Frame, ImageEncoder, ImageError, ImageFormat, ImageResult,
    RgbaImage,
};
use std::io::{Cursor, Seek, Write};

/// GIF quantization speed (1 = best and very slow, 30 = fastest). 10 is the `gif` crate
/// default and about 20x faster than 1 on large images, with little visible difference.
const GIF_SPEED: i32 = 10;

/// Square sizes written into an ICO file, as used by Windows and browsers.
/// Only sizes up to the source's largest side are included.
pub const ICO_SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];

pub fn encode(
    decoded: &Decoded,
    frames: Option<Vec<Frame>>,
    target: ImageFormat,
    options: &Options,
) -> ImageResult<Vec<u8>> {
    let img = &decoded.image;
    let icc = decoded.icc_profile.clone();
    let mut out = Cursor::new(Vec::new());
    let (w, h) = (img.width(), img.height());

    match target {
        ImageFormat::Png => {
            let mut enc = PngEncoder::new(&mut out);
            set_icc(&mut enc, icc);
            enc.write_image(img.as_bytes(), w, h, img.color().into())?;
        }
        ImageFormat::Jpeg => {
            // JPEG has no alpha channel and no 16-bit mode.
            let rgb = if img.color().has_color() {
                DynamicImage::ImageRgb8(img.to_rgb8())
            } else {
                DynamicImage::ImageLuma8(img.to_luma8())
            };
            let mut enc = JpegEncoder::new_with_quality(&mut out, options.quality());
            set_icc(&mut enc, icc);
            enc.write_image(rgb.as_bytes(), w, h, rgb.color().into())?;
        }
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
            let mut enc = GifEncoder::new_with_speed(&mut out, GIF_SPEED);
            match frames {
                Some(frames) => {
                    enc.set_repeat(Repeat::Infinite)?;
                    enc.encode_frames(frames)?;
                }
                // The GIF encoder only takes 8-bit RGBA.
                None => enc.encode_frame(Frame::new(img.to_rgba8()))?,
            }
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

/// Writes every standard icon size up to the source size, each centered on a transparent
/// square so non-square images keep their aspect ratio.
fn encode_ico<W: Write>(img: &DynamicImage, out: W) -> ImageResult<()> {
    let largest = img.width().max(img.height());
    let sizes: Vec<u32> = ICO_SIZES
        .iter()
        .copied()
        .filter(|&s| s <= largest.max(16))
        .collect();
    let pngs = sizes
        .iter()
        .map(|&size| {
            let square = fit_square(img, size);
            IcoFrame::as_png(square.as_raw(), size, size, ExtendedColorType::Rgba8)
        })
        .collect::<ImageResult<Vec<_>>>()?;
    IcoEncoder::new(out).encode_images(&pngs)
}

fn fit_square(img: &DynamicImage, size: u32) -> RgbaImage {
    let filter = if img.width().max(img.height()) > size {
        FilterType::Lanczos3
    } else {
        FilterType::Nearest
    };
    let scaled = img.resize(size, size, filter).to_rgba8();
    let mut canvas = RgbaImage::new(size, size);
    let x = i64::from((size - scaled.width()) / 2);
    let y = i64::from((size - scaled.height()) / 2);
    imageops::overlay(&mut canvas, &scaled, x, y);
    canvas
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
