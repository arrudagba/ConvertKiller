//! Reduction of RGBA images to the 256-color palettes GIF needs.
//!
//! Images that already have at most 256 colors (logos, screenshots, frames of a GIF) keep
//! them exactly. Others get a NeuQuant palette trained on a sample of the pixels and are
//! mapped with Floyd-Steinberg error diffusion, which hides the banding a plain
//! nearest-color mapping leaves in gradients and photos.

use color_quant::NeuQuant;
use image::RgbaImage;
use std::collections::HashMap;

/// Pixels below this alpha become transparent; GIF has no partial transparency.
const ALPHA_THRESHOLD: u8 = 128;
/// Pixels NeuQuant learns from. More barely changes the palette and costs time linearly.
const TRAINING_PIXELS: usize = 100_000;
/// Share of the quantization error passed on, in 1/16ths of a pixel per neighbor weight.
/// Slightly below 1 keeps the noise down in flat areas.
const DIFFUSION: i32 = 7;
const DIFFUSION_DIV: i32 = 8;

pub struct Indexed {
    /// RGB triplets, at most 256.
    pub palette: Vec<u8>,
    pub indices: Vec<u8>,
    pub transparent: Option<u8>,
}

pub fn quantize(img: &RgbaImage) -> Indexed {
    exact(img).unwrap_or_else(|| dithered(img))
}

fn is_transparent(p: &image::Rgba<u8>) -> bool {
    p[3] < ALPHA_THRESHOLD
}

/// The image's own colors, if there are few enough.
fn exact(img: &RgbaImage) -> Option<Indexed> {
    let has_transparent = img.pixels().any(is_transparent);
    let limit = if has_transparent { 255 } else { 256 };
    let mut map: HashMap<[u8; 3], u8> = HashMap::with_capacity(limit);
    let mut palette = Vec::with_capacity(limit * 3);
    let mut indices = Vec::with_capacity(img.width() as usize * img.height() as usize);
    // With transparency there are at most 255 colors, so 255 is free to mark it.
    const PLACEHOLDER: u8 = 255;
    // Neighbors usually share a color, so remember the last lookup.
    let mut last: Option<([u8; 3], u8)> = None;
    for p in img.pixels() {
        if is_transparent(p) {
            indices.push(PLACEHOLDER);
            continue;
        }
        let rgb = [p[0], p[1], p[2]];
        let index = match last {
            Some((color, index)) if color == rgb => index,
            _ => {
                let index = match map.get(&rgb) {
                    Some(&index) => index,
                    None if map.len() == limit => return None,
                    None => {
                        let index = map.len() as u8;
                        map.insert(rgb, index);
                        palette.extend_from_slice(&rgb);
                        index
                    }
                };
                last = Some((rgb, index));
                index
            }
        };
        indices.push(index);
    }
    let transparent = has_transparent.then(|| {
        let index = (palette.len() / 3) as u8;
        palette.extend_from_slice(&[0, 0, 0]);
        if index != PLACEHOLDER {
            indices
                .iter_mut()
                .filter(|i| **i == PLACEHOLDER)
                .for_each(|i| *i = index);
        }
        index
    });
    if palette.is_empty() {
        palette.extend_from_slice(&[0, 0, 0]);
    }
    Some(Indexed {
        palette,
        indices,
        transparent,
    })
}

fn dithered(img: &RgbaImage) -> Indexed {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let has_transparent = img.pixels().any(is_transparent);
    let colors = if has_transparent { 255 } else { 256 };

    let step = (w * h / TRAINING_PIXELS).max(1);
    let mut sample = Vec::with_capacity((w * h / step + 1) * 4);
    for p in img.pixels().step_by(step).filter(|p| !is_transparent(p)) {
        sample.extend_from_slice(&[p[0], p[1], p[2], 255]);
    }
    let quant = NeuQuant::new(1, colors, &sample);
    let mut palette = quant.color_map_rgb();
    let transparent = has_transparent.then(|| {
        let index = (palette.len() / 3) as u8;
        palette.extend_from_slice(&[0, 0, 0]);
        index
    });

    // Nearest palette entry for each color at 6 bits per channel; the dithering absorbs the
    // difference to the exact color.
    let mut cache = vec![u16::MAX; 1 << 18];
    let mut nearest = |r: i32, g: i32, b: i32| -> usize {
        let key = ((r as usize >> 2) << 12) | ((g as usize >> 2) << 6) | (b as usize >> 2);
        if cache[key] == u16::MAX {
            cache[key] = quant.index_of(&[r as u8, g as u8, b as u8, 255]) as u16;
        }
        cache[key] as usize
    };

    let raw = img.as_raw();
    let mut indices = vec![0u8; w * h];
    // Error carried to the current and next rows, in 1/16ths, with a pixel of margin.
    let mut current = vec![[0i32; 3]; w + 2];
    let mut next = vec![[0i32; 3]; w + 2];
    for y in 0..h {
        let forward = y % 2 == 0; // serpentine scan avoids directional artifacts
        for i in 0..w {
            let x = if forward { i } else { w - 1 - i };
            let at = (y * w + x) * 4;
            if raw[at + 3] < ALPHA_THRESHOLD {
                indices[y * w + x] = transparent.unwrap_or(0);
                continue;
            }
            let carried = current[x + 1];
            let mut wanted = [0i32; 3];
            for c in 0..3 {
                wanted[c] = (i32::from(raw[at + c]) + carried[c] / 16).clamp(0, 255);
            }
            let index = nearest(wanted[0], wanted[1], wanted[2]);
            indices[y * w + x] = index as u8;
            let (ahead, behind) = if forward { (x + 2, x) } else { (x, x + 2) };
            for c in 0..3 {
                let error =
                    (wanted[c] - i32::from(palette[index * 3 + c])) * DIFFUSION / DIFFUSION_DIV;
                current[ahead][c] += error * 7;
                next[behind][c] += error * 3;
                next[x + 1][c] += error * 5;
                next[ahead][c] += error;
            }
        }
        std::mem::swap(&mut current, &mut next);
        next.iter_mut().for_each(|e| *e = [0; 3]);
    }
    Indexed {
        palette,
        indices,
        transparent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn few_colors_are_kept_exactly() {
        let img = RgbaImage::from_fn(40, 30, |x, y| match (x / 10 + y / 10) % 3 {
            0 => Rgba([255, 0, 0, 255]),
            1 => Rgba([1, 2, 3, 255]),
            _ => Rgba([0, 0, 0, 0]),
        });
        let q = quantize(&img);
        assert_eq!(q.palette.len(), 3 * 3);
        let t = q.transparent.expect("has transparency");
        for (p, &i) in img.pixels().zip(&q.indices) {
            if p[3] == 0 {
                assert_eq!(i, t);
            } else {
                assert_eq!(&q.palette[i as usize * 3..i as usize * 3 + 3], &p.0[..3]);
            }
        }
    }

    #[test]
    fn gradients_keep_their_average_color() {
        // 65536 colors: dithering should keep local averages close to the source.
        let img = RgbaImage::from_fn(256, 256, |x, y| Rgba([x as u8, y as u8, 128, 255]));
        let q = quantize(&img);
        assert!(q.palette.len() <= 256 * 3);
        assert!(q.transparent.is_none());
        let (mut worst, mut total, mut n) = (0f64, 0f64, 0f64);
        for by in (0..256).step_by(8) {
            for bx in (0..256).step_by(8) {
                for c in 0..3 {
                    let (mut src, mut out) = (0f64, 0f64);
                    for y in by..by + 8 {
                        for x in bx..bx + 8 {
                            src += f64::from(img.get_pixel(x, y)[c]);
                            let i = q.indices[(y * 256 + x) as usize] as usize;
                            out += f64::from(q.palette[i * 3 + c]);
                        }
                    }
                    let diff = (src - out).abs() / 64.0;
                    worst = worst.max(diff);
                    total += diff;
                    n += 1.0;
                }
            }
        }
        // Blocks at the image corners can sit beyond the palette's extremes.
        assert!(
            total / n < 1.5,
            "8x8 blocks off by {} on average",
            total / n
        );
        assert!(worst < 16.0, "an 8x8 block is off by {worst}");
    }
}
