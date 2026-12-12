//! Animated images: GIF, animated WebP and APNG in, and out.
//!
//! The decoders give every frame composited on the full canvas. The encoders store only
//! the rectangle that changed since the previous frame, which keeps files close to what
//! the source used.

use crate::quantize::quantize;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, Frame, ImageEncoder, ImageError, ImageResult, RgbaImage};
use std::io::Write;

pub struct Animation {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<AnimationFrame>,
}

pub struct AnimationFrame {
    pub image: RgbaImage,
    pub delay_ms: u32,
}

impl Animation {
    pub fn from_frames(frames: Vec<Frame>) -> Option<Self> {
        let first = frames.first()?.buffer();
        let (width, height) = first.dimensions();
        let frames = frames
            .into_iter()
            .map(|frame| {
                let (numer, denom) = frame.delay().numer_denom_ms();
                AnimationFrame {
                    delay_ms: numer.checked_div(denom).unwrap_or(0),
                    image: frame.into_buffer(),
                }
            })
            .filter(|f| f.image.dimensions() == (width, height))
            .collect();
        Some(Self {
            width,
            height,
            frames,
        })
    }

    /// A still image as a one-frame animation.
    pub fn still(image: RgbaImage) -> Self {
        Self {
            width: image.width(),
            height: image.height(),
            frames: vec![AnimationFrame { image, delay_ms: 0 }],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Rect {
    fn full(img: &RgbaImage) -> Self {
        Self {
            x: 0,
            y: 0,
            width: img.width(),
            height: img.height(),
        }
    }
}

/// The smallest rectangle holding every pixel that differs between two frames. An
/// unchanged frame gives a single pixel, since every format needs a non-empty frame.
fn changed(prev: &RgbaImage, cur: &RgbaImage) -> Rect {
    let w = cur.width() as usize;
    let (a, b) = (prev.as_raw(), cur.as_raw());
    let row = |y: usize| a[y * w * 4..(y + 1) * w * 4] != b[y * w * 4..(y + 1) * w * 4];
    let rows = cur.height() as usize;
    let Some(top) = (0..rows).find(|&y| row(y)) else {
        return Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
    };
    let bottom = (top..rows).rev().find(|&y| row(y)).unwrap_or(top);
    let column = |x: usize| {
        (top..=bottom).any(|y| {
            let at = (y * w + x) * 4;
            a[at..at + 4] != b[at..at + 4]
        })
    };
    let left = (0..w).find(|&x| column(x)).unwrap_or(0);
    let right = (left..w).rev().find(|&x| column(x)).unwrap_or(left);
    Rect {
        x: left as u32,
        y: top as u32,
        width: (right - left + 1) as u32,
        height: (bottom - top + 1) as u32,
    }
}

fn crop(img: &RgbaImage, r: Rect) -> RgbaImage {
    image::imageops::crop_imm(img, r.x, r.y, r.width, r.height).to_image()
}

/// Rectangles each frame is stored with, given a function that adjusts a changed area to
/// what the format allows.
fn rects(anim: &Animation, adjust: impl Fn(Rect) -> Rect) -> Vec<Rect> {
    anim.frames
        .iter()
        .enumerate()
        .map(|(i, f)| match i {
            0 => Rect::full(&f.image),
            _ => adjust(changed(&anim.frames[i - 1].image, &f.image)),
        })
        .collect()
}

fn too_large() -> ImageError {
    ImageError::Limits(image::error::LimitError::from_kind(
        image::error::LimitErrorKind::DimensionError,
    ))
}

fn encoding_error(format: image::ImageFormat, e: impl std::fmt::Display) -> ImageError {
    ImageError::Encoding(image::error::EncodingError::new(
        format.into(),
        e.to_string(),
    ))
}

pub fn encode_gif<W: Write>(anim: &Animation, out: W) -> ImageResult<()> {
    let err = |e: gif::EncodingError| encoding_error(image::ImageFormat::Gif, e);
    let (w, h) = (
        u16::try_from(anim.width).map_err(|_| too_large())?,
        u16::try_from(anim.height).map_err(|_| too_large())?,
    );
    let mut encoder = gif::Encoder::new(out, w, h, &[]).map_err(err)?;
    if anim.frames.len() > 1 {
        encoder.set_repeat(gif::Repeat::Infinite).map_err(err)?;
    }
    // Drawing a frame can't make a pixel transparent again; when a frame needs that, every
    // frame is drawn whole on a cleared canvas instead of patching the previous one.
    let clears = anim.frames.windows(2).any(|pair| {
        pair[0]
            .image
            .pixels()
            .zip(pair[1].image.pixels())
            .any(|(a, b)| a[3] >= 128 && b[3] < 128)
    });
    let rects = if clears {
        anim.frames.iter().map(|f| Rect::full(&f.image)).collect()
    } else {
        rects(anim, |r| r)
    };
    for (frame, rect) in anim.frames.iter().zip(rects) {
        let indexed = quantize(&crop(&frame.image, rect));
        let gif_frame = gif::Frame {
            left: rect.x as u16,
            top: rect.y as u16,
            width: rect.width as u16,
            height: rect.height as u16,
            delay: u16::try_from(frame.delay_ms.div_ceil(10)).unwrap_or(u16::MAX),
            dispose: if clears {
                gif::DisposalMethod::Background
            } else {
                gif::DisposalMethod::Keep
            },
            transparent: indexed.transparent,
            palette: Some(indexed.palette),
            buffer: indexed.indices.into(),
            ..gif::Frame::default()
        };
        encoder.write_frame(&gif_frame).map_err(err)?;
    }
    Ok(())
}

/// Lossless animated WebP. Each frame is a VP8L bitstream from the `image` encoder, wrapped
/// in the ANMF chunks of the extended format.
pub fn encode_webp(anim: &Animation) -> ImageResult<Vec<u8>> {
    if anim.width > 1 << 24 || anim.height > 1 << 24 {
        return Err(too_large());
    }
    // Frame offsets are stored halved, so they must be even.
    let rects = rects(anim, |r| {
        let (x, y) = (r.x & !1, r.y & !1);
        Rect {
            x,
            y,
            width: r.width + (r.x - x),
            height: r.height + (r.y - y),
        }
    });
    let has_alpha = anim
        .frames
        .iter()
        .any(|f| f.image.pixels().any(|p| p[3] < 255));

    let mut body = Vec::new();
    // VP8X: animation and alpha flags, then the canvas size minus one.
    let mut vp8x = vec![0x02 | if has_alpha { 0x10 } else { 0 }, 0, 0, 0];
    vp8x.extend_from_slice(&u24(anim.width - 1));
    vp8x.extend_from_slice(&u24(anim.height - 1));
    chunk(&mut body, b"VP8X", &vp8x);
    // ANIM: transparent background, loop forever.
    chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);

    for (frame, rect) in anim.frames.iter().zip(rects) {
        let image = crop(&frame.image, rect);
        let mut still = Vec::new();
        WebPEncoder::new_lossless(&mut still).write_image(
            image.as_raw(),
            rect.width,
            rect.height,
            ExtendedColorType::Rgba8,
        )?;
        let bitstream = find_chunk(&still, b"VP8L")
            .ok_or_else(|| encoding_error(image::ImageFormat::WebP, "no VP8L chunk"))?;
        let mut anmf = Vec::with_capacity(bitstream.len() + 24);
        anmf.extend_from_slice(&u24(rect.x / 2));
        anmf.extend_from_slice(&u24(rect.y / 2));
        anmf.extend_from_slice(&u24(rect.width - 1));
        anmf.extend_from_slice(&u24(rect.height - 1));
        anmf.extend_from_slice(&u24(frame.delay_ms.min(0xFF_FFFF)));
        // Overwrite the area instead of alpha-blending, and keep the canvas afterwards: the
        // frame then fully defines its rectangle, transparency included.
        anmf.push(0x02);
        chunk(&mut anmf, b"VP8L", bitstream);
        chunk(&mut body, b"ANMF", &anmf);
    }

    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32 + 4).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&body);
    Ok(out)
}

fn u24(v: u32) -> [u8; 3] {
    let b = v.to_le_bytes();
    [b[0], b[1], b[2]]
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

fn find_chunk<'a>(riff: &'a [u8], id: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 12;
    while at + 8 <= riff.len() {
        let len = u32::from_le_bytes(riff[at + 4..at + 8].try_into().ok()?) as usize;
        let data = riff.get(at + 8..at + 8 + len)?;
        if &riff[at..at + 4] == id {
            return Some(data);
        }
        at += 8 + len + len % 2;
    }
    None
}

/// Animated PNG. Viewers without APNG support show the first frame.
pub fn encode_apng<W: Write>(anim: &Animation, out: W) -> ImageResult<()> {
    let err = |e: png::EncodingError| encoding_error(image::ImageFormat::Png, e);
    let mut encoder = png::Encoder::new(out, anim.width, anim.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .set_animated(anim.frames.len() as u32, 0)
        .map_err(err)?;
    let mut writer = encoder.write_header().map_err(err)?;
    let rects = rects(anim, |r| r);
    for (frame, rect) in anim.frames.iter().zip(rects) {
        writer.set_frame_position(0, 0).map_err(err)?;
        writer
            .set_frame_dimension(rect.width, rect.height)
            .map_err(err)?;
        writer.set_frame_position(rect.x, rect.y).map_err(err)?;
        let delay = u16::try_from(frame.delay_ms).unwrap_or(u16::MAX);
        writer.set_frame_delay(delay, 1000).map_err(err)?;
        // Replace the area instead of blending, as for WebP.
        writer.set_blend_op(png::BlendOp::Source).map_err(err)?;
        writer.set_dispose_op(png::DisposeOp::None).map_err(err)?;
        writer
            .write_image_data(crop(&frame.image, rect).as_raw())
            .map_err(err)?;
    }
    writer.finish().map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn changed_area_is_tight() {
        let a = RgbaImage::from_pixel(20, 10, Rgba([1, 2, 3, 255]));
        let mut b = a.clone();
        b.put_pixel(4, 3, Rgba([9, 9, 9, 255]));
        b.put_pixel(7, 6, Rgba([9, 9, 9, 255]));
        assert_eq!(
            changed(&a, &b),
            Rect {
                x: 4,
                y: 3,
                width: 4,
                height: 4
            }
        );
        assert_eq!(changed(&a, &a).width, 1);
    }
}
