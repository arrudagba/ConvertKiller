//! SVG rasterization with resvg.
//!
//! WebAssembly has no system fonts, so text is drawn with the fonts registered through
//! [`add_font`]: the web app loads Liberation Sans, Serif and Mono, which have the metrics
//! of Arial, Times New Roman and Courier New, so text keeps its layout.

use crate::decode::Decoded;
use converter_core::{ConvertError, Result};
use image::{DynamicImage, RgbaImage};
use resvg::usvg::{self, FontData, FontFamily, FontKey, FontResolver, FontStyle};
use std::sync::{Arc, Mutex};

/// Largest side rendered. Bigger documents are scaled down to fit.
const MAX_SIDE: u32 = 16_384;
/// Largest number of pixels rendered (~1 GiB of RGBA).
const MAX_PIXELS: u64 = 256_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    Sans,
    Serif,
    Mono,
}

struct Face {
    family: Family,
    bold: bool,
    italic: bool,
    data: Arc<Vec<u8>>,
}

static FACES: Mutex<Vec<Face>> = Mutex::new(Vec::new());

/// Registers a font for SVG text. The style comes from the file name, as in
/// `LiberationSans-BoldItalic.ttf`.
pub fn add_font(name: &str, data: Vec<u8>) {
    let lower = name.to_lowercase();
    let family = if lower.contains("mono") {
        Family::Mono
    } else if lower.contains("serif") && !lower.contains("sans") {
        Family::Serif
    } else {
        Family::Sans
    };
    let face = Face {
        family,
        bold: lower.contains("bold"),
        italic: lower.contains("italic") || lower.contains("oblique"),
        data: Arc::new(data),
    };
    let mut faces = FACES.lock().unwrap_or_else(|e| e.into_inner());
    faces.retain(|f| (f.family, f.bold, f.italic) != (face.family, face.bold, face.italic));
    faces.push(face);
}

/// Whether the document has text, which needs fonts.
pub fn has_text(input: &[u8]) -> bool {
    input.windows(5).any(|w| w == b"<text")
}

/// The generic family that best stands in for a named font.
fn classify(name: &str) -> Family {
    let name = name.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if any(&[
        "mono", "courier", "consol", "menlo", "monaco", "code", "terminal",
    ]) {
        Family::Mono
    } else if !name.contains("sans")
        && any(&[
            "serif", "times", "georgia", "garamond", "roman", "cambria", "book", "palatino",
        ])
    {
        Family::Serif
    } else {
        Family::Sans
    }
}

struct Resolver {
    faces: Vec<(Family, bool, bool, Arc<Vec<u8>>)>,
}

impl FontResolver for Resolver {
    fn select_font(&self, font: &usvg::Font) -> Option<FontKey> {
        // CSS falls back to the browser default, a serif font, when nothing matches.
        let family = font
            .families()
            .iter()
            .map(|f| match f {
                FontFamily::Serif => Family::Serif,
                FontFamily::Monospace => Family::Mono,
                FontFamily::SansSerif | FontFamily::Cursive | FontFamily::Fantasy => Family::Sans,
                FontFamily::Named(name) => classify(name),
            })
            .next()
            .unwrap_or(Family::Serif);
        let bold = font.weight() >= 600;
        let italic = font.style() != FontStyle::Normal;
        // Closest face: same family first, then same weight, then same style.
        let score = |&(f, b, i, _): &(Family, bool, bool, Arc<Vec<u8>>)| {
            u8::from(f == family) * 4 + u8::from(b == bold) * 2 + u8::from(i == italic)
        };
        self.faces
            .iter()
            .enumerate()
            .max_by_key(|(_, face)| score(face))
            .map(|(i, _)| FontKey(i as u64))
    }

    fn select_fallback(&self, _: char, _: &usvg::Font, _: &[FontKey]) -> Option<FontKey> {
        // Every registered face covers the same scripts.
        None
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let data = self.faces.get(usize::try_from(key.0).ok()?)?.3.clone();
        Some(FontData { data, index: 0 })
    }
}

/// Renders the document at its own size, or with its longest side at `fit` pixels.
pub fn decode(input: &[u8], fit: Option<u32>) -> Result<Decoded> {
    if input.is_empty() {
        return Err(ConvertError::Decode("the file is empty".into()));
    }
    let resolver = Resolver {
        faces: FACES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|f| (f.family, f.bold, f.italic, f.data.clone()))
            .collect(),
    };
    let options = usvg::Options::default();
    let resolvers = usvg::Resolvers {
        font: &resolver,
        ..usvg::Resolvers::default()
    };
    let tree = usvg::Tree::from_data(input, &options, &resolvers)
        .map_err(|e| ConvertError::Decode(format!("not a valid SVG file ({e})")))?;

    let size = tree.size();
    let (w, h) = (f64::from(size.width()), f64::from(size.height()));
    let mut scale = match fit {
        Some(side) => f64::from(side) / w.max(h),
        None => 1.0,
    };
    scale = scale.min(f64::from(MAX_SIDE) / w.max(h));
    if w * h * scale * scale > MAX_PIXELS as f64 {
        scale = (MAX_PIXELS as f64 / (w * h)).sqrt();
    }
    let width = ((w * scale).round() as u32).max(1);
    let height = ((h * scale).round() as u32).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| ConvertError::TooLarge(format!("{width}x{height} is too large")))?;
    let transform = resvg::tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // tiny-skia stores premultiplied alpha.
    let mut data = pixmap.take();
    for p in data.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let image = RgbaImage::from_raw(width, height, data).expect("pixmap size");
    Ok(Decoded {
        image: DynamicImage::ImageRgba8(image),
        icc_profile: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_names_map_to_generic_families() {
        assert_eq!(classify("Arial"), Family::Sans);
        assert_eq!(classify("Helvetica Neue"), Family::Sans);
        assert_eq!(classify("Open Sans"), Family::Sans);
        assert_eq!(classify("Times New Roman"), Family::Serif);
        assert_eq!(classify("Georgia"), Family::Serif);
        assert_eq!(classify("Noto Serif"), Family::Serif);
        assert_eq!(classify("PT Sans Serif"), Family::Sans);
        assert_eq!(classify("Courier New"), Family::Mono);
        assert_eq!(classify("Fira Code"), Family::Mono);
    }
}
