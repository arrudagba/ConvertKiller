//! HEIC/HEIF (HEVC-coded) images, as iPhones and many Android phones save them.
//!
//! `zune-heic` decodes 8-bit images to output identical to libheif's. Images it can't
//! read (10-bit HEVC, rotations stored as derived `iden` items) fall back to
//! `heic-decoder`, which also handles those. Both apply the file's crop, rotation and
//! mirroring, and the color profile is kept.

use crate::decode::Decoded;
use converter_core::{ConvertError, Result};
use image::{DynamicImage, ImageBuffer, Luma, LumaA, Rgb, Rgba};

/// Brands of the `ftyp` box that announce HEVC-coded HEIF.
const BRANDS: [&[u8; 4]; 8] = [
    b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"msf1",
];

/// Whether the bytes are a HEIF file with HEVC images (not AVIF, which shares the
/// container).
pub fn is_heic(input: &[u8]) -> bool {
    if input.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let size = u32::from_be_bytes([input[0], input[1], input[2], input[3]]) as usize;
    let ftyp = &input[8..size.clamp(8, input.len().min(256))];
    // Major brand, minor version (skipped), then the compatible brands.
    let brands: Vec<&[u8; 4]> = ftyp
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .map(|(_, b)| b)
        .collect();
    let hevc = brands.iter().any(|b| BRANDS[..6].contains(b));
    let avif = brands.iter().any(|b| *b == b"avif" || *b == b"avis");
    // `mif1` alone is generic HEIF: assume HEVC unless it says AVIF.
    hevc || (!avif && brands.iter().any(|b| *b == b"mif1" || *b == b"msf1"))
}

pub fn decode(input: &[u8]) -> Result<Decoded> {
    if input.is_empty() {
        return Err(ConvertError::Decode("the file is empty".into()));
    }
    match decode_zune(input) {
        Ok(decoded) => Ok(decoded),
        Err(first) => decode_fallback(input).map_err(|_| first),
    }
}

fn decode_zune(input: &[u8]) -> Result<Decoded> {
    use zune_heic::zune_core::bytestream::ZCursor;
    use zune_heic::zune_core::colorspace::ColorSpace;
    use zune_heic::zune_core::options::DecoderOptions;

    let options = DecoderOptions::default()
        .set_max_width(1 << 15)
        .set_max_height(1 << 15)
        .set_hevc_max_mdat_size(512 << 20);
    let mut decoder = zune_heic::HeifDecoder::new_with_options(ZCursor::new(input), options);
    let err =
        |e: zune_heic::HeicErrors| ConvertError::Decode(format!("not a valid HEIC file ({e:?})"));
    let pixels = decoder.decode().map_err(err)?;
    let (w, h) = (
        decoder.width().unwrap_or(0) as u32,
        decoder.height().unwrap_or(0) as u32,
    );
    let colorspace = decoder.colorspace().unwrap_or(ColorSpace::RGB);
    let premultiplied = decoder.is_alpha_premultiplied();
    let icc_profile = decoder.icc_data().map(|icc| icc.to_vec());
    let bad_size = || ConvertError::Decode("HEIC decoder returned a short buffer".into());
    let mut image = match colorspace {
        ColorSpace::RGBA => DynamicImage::ImageRgba8(
            ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, pixels).ok_or_else(bad_size)?,
        ),
        ColorSpace::Luma => DynamicImage::ImageLuma8(
            ImageBuffer::<Luma<u8>, _>::from_raw(w, h, pixels).ok_or_else(bad_size)?,
        ),
        ColorSpace::LumaA => DynamicImage::ImageLumaA8(
            ImageBuffer::<LumaA<u8>, _>::from_raw(w, h, pixels).ok_or_else(bad_size)?,
        ),
        _ => DynamicImage::ImageRgb8(
            ImageBuffer::<Rgb<u8>, _>::from_raw(w, h, pixels).ok_or_else(bad_size)?,
        ),
    };
    if premultiplied {
        unpremultiply(&mut image);
    }
    Ok(Decoded { image, icc_profile })
}

fn decode_fallback(input: &[u8]) -> Result<Decoded> {
    let err =
        |e: heic_decoder::HeifError| ConvertError::Decode(format!("not a valid HEIC file ({e})"));
    let decoded = heic_decoder::decode(input).map_err(err)?;
    let (w, h) = (decoded.width as u32, decoded.height as u32);
    let bad_size = || ConvertError::Decode("HEIC decoder returned a short buffer".into());
    let high = decoded.bit_depth_luma > 8;
    let premultiplied = decoded.alpha.as_ref().is_some_and(|a| a.premultiplied);
    let mut image = match (decoded.alpha.is_some(), high) {
        (false, false) => DynamicImage::ImageRgb8(
            ImageBuffer::from_raw(w, h, decoded.to_rgb8().map_err(err)?.data.to_vec())
                .ok_or_else(bad_size)?,
        ),
        (true, false) => DynamicImage::ImageRgba8(
            ImageBuffer::from_raw(w, h, decoded.to_rgba8().map_err(err)?.data.to_vec())
                .ok_or_else(bad_size)?,
        ),
        (false, true) => DynamicImage::ImageRgb16(
            ImageBuffer::from_raw(w, h, decoded.to_rgb16().map_err(err)?.data.to_vec())
                .ok_or_else(bad_size)?,
        ),
        (true, true) => DynamicImage::ImageRgba16(
            ImageBuffer::from_raw(w, h, decoded.to_rgba16().map_err(err)?.data.to_vec())
                .ok_or_else(bad_size)?,
        ),
    };
    if premultiplied {
        unpremultiply(&mut image);
    }
    Ok(Decoded {
        image,
        icc_profile: decoded.metadata.icc_profile.clone(),
    })
}

fn unpremultiply(image: &mut DynamicImage) {
    fn run<T: image::Primitive + Into<f32>>(
        data: &mut [T],
        channels: usize,
        max: f32,
        from: fn(f32) -> T,
    ) {
        for p in data.chunks_exact_mut(channels) {
            let a: f32 = p[channels - 1].into();
            if a > 0.0 && a < max {
                for c in &mut p[..channels - 1] {
                    *c = from(((*c).into() * max / a).min(max).round());
                }
            }
        }
    }
    match image {
        DynamicImage::ImageRgba8(i) => run(i, 4, 255.0, |v| v as u8),
        DynamicImage::ImageLumaA8(i) => run(i, 2, 255.0, |v| v as u8),
        DynamicImage::ImageRgba16(i) => run(i, 4, 65535.0, |v| v as u16),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heif_brands_are_told_apart_from_avif() {
        let ftyp = |major: &[u8; 4], compat: &[&[u8; 4]]| {
            let mut b = Vec::new();
            let len = 16 + 4 * compat.len();
            b.extend_from_slice(&(len as u32).to_be_bytes());
            b.extend_from_slice(b"ftyp");
            b.extend_from_slice(major);
            b.extend_from_slice(&[0, 0, 0, 0]);
            for c in compat {
                b.extend_from_slice(*c);
            }
            b
        };
        assert!(is_heic(&ftyp(b"heic", &[b"mif1", b"heic"])));
        assert!(is_heic(&ftyp(b"mif1", &[b"mif1", b"heic"])));
        assert!(!is_heic(&ftyp(b"avif", &[b"mif1", b"avif"])));
        assert!(!is_heic(&ftyp(b"isom", &[b"mp41"])));
        assert!(!is_heic(b"\x89PNG\r\n\x1a\n"));
    }
}
