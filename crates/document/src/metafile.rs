//! Windows metafiles (WMF and EMF), the vector pictures of older Office files: clip art,
//! logos and equations. The drawing records (lines, polygons, curves, rectangles,
//! ellipses, paths, bitmaps and text) become canvas items in a unit square, which the
//! caller places like a picture. Clipping, raster operations and EMF+ records are not
//! interpreted; EMF+ files carry the same drawing as plain records, which are.

use crate::canvas::{self, Anchor, Cap, Item, Join, Paint, Para, Rgba, Run, Seg, Stroke, TextBox};
use crate::fonts::{Face, Family};
use crate::ir::ImageData;
use std::rc::Rc;

/// Whether some bytes are a metafile.
pub fn is_metafile(b: &[u8]) -> bool {
    b.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A])
        || (b.len() > 44 && b[0..4] == [1, 0, 0, 0] && &b[40..44] == b" EMF")
        || (b.len() > 18
            && matches!(u16::from_le_bytes([b[0], b[1]]), 1 | 2)
            && u16::from_le_bytes([b[2], b[3]]) == 9)
}

/// The drawing of a metafile in the unit square, top left at the origin.
pub fn render(b: &[u8]) -> Option<Vec<Item>> {
    if b.len() > 44 && b[0..4] == [1, 0, 0, 0] && &b[40..44] == b" EMF" {
        emf(b)
    } else {
        wmf(b)
    }
}

#[derive(Clone, Debug)]
enum Object {
    Pen(Option<(Rgba, f32, Vec<f32>)>),
    Brush(Option<Rgba>),
    Font {
        height: f32,
        bold: bool,
        italic: bool,
        family: Family,
        underline: bool,
    },
    Other,
}

#[derive(Clone)]
struct State {
    pen: Option<(Rgba, f32, Vec<f32>)>,
    brush: Option<Rgba>,
    font: (f32, bool, bool, Family, bool),
    text_color: Rgba,
    text_align: u32,
    world: canvas::Affine,
    win_org: (f32, f32),
    win_ext: Option<(f32, f32)>,
    vp_org: (f32, f32),
    vp_ext: Option<(f32, f32)>,
    pos: (f32, f32),
}

impl Default for State {
    fn default() -> State {
        State {
            pen: Some((Rgba::BLACK, 0.0, Vec::new())),
            brush: Some(Rgba::WHITE),
            font: (12.0, false, false, Family::Sans, false),
            text_color: Rgba::BLACK,
            text_align: 0,
            world: canvas::IDENTITY,
            win_org: (0.0, 0.0),
            win_ext: None,
            vp_org: (0.0, 0.0),
            vp_ext: None,
            pos: (0.0, 0.0),
        }
    }
}

/// Draws in device space; the items are mapped to the unit square at the end.
struct Painter {
    state: State,
    saved: Vec<State>,
    objects: Vec<Option<Object>>,
    items: Vec<Item>,
    path: Option<Vec<Seg>>,
    /// Device coordinates, for the line width hairlines get.
    hairline: f32,
}

fn colorref(v: u32) -> Rgba {
    Rgba::rgb(
        (v & 0xff) as f32 / 255.0,
        ((v >> 8) & 0xff) as f32 / 255.0,
        ((v >> 16) & 0xff) as f32 / 255.0,
    )
}

fn pen_dash(style: u32, width: f32) -> Vec<f32> {
    let w = width.max(1.0);
    match style & 0xf {
        1 => vec![3.0 * w, w],
        2 => vec![w, w],
        3 => vec![3.0 * w, w, w, w],
        4 => vec![3.0 * w, w, w, w, w, w],
        _ => Vec::new(),
    }
}

impl Painter {
    fn new() -> Painter {
        Painter {
            state: State::default(),
            saved: Vec::new(),
            objects: Vec::new(),
            items: Vec::new(),
            path: None,
            hairline: 1.0,
        }
    }

    /// Device coordinates of a logical point.
    fn dev(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = canvas::apply(&self.state.world, x, y);
        let s = &self.state;
        let (sx, sy) = match (s.win_ext, s.vp_ext) {
            (Some(w), Some(v)) if w.0 != 0.0 && w.1 != 0.0 => (v.0 / w.0, v.1 / w.1),
            _ => (1.0, 1.0),
        };
        (
            (x - s.win_org.0) * sx + s.vp_org.0,
            (y - s.win_org.1) * sy + s.vp_org.1,
        )
    }

    fn scale(&self) -> f32 {
        let s = &self.state;
        let (sx, sy) = match (s.win_ext, s.vp_ext) {
            (Some(w), Some(v)) if w.0 != 0.0 && w.1 != 0.0 => {
                ((v.0 / w.0).abs(), (v.1 / w.1).abs())
            }
            _ => (1.0, 1.0),
        };
        let m = &s.world;
        let k = ((m[0] * m[3] - m[1] * m[2]).abs()).sqrt();
        ((sx * sy).sqrt() * k).max(1e-6)
    }

    fn stroke(&self) -> Option<Stroke> {
        let (color, width, dash) = self.state.pen.clone()?;
        let w = if width <= 0.0 {
            self.hairline
        } else {
            width * self.scale()
        };
        Some(Stroke {
            color,
            width: w,
            dash: dash.iter().map(|d| d * self.scale()).collect(),
            cap: Cap::Round,
            join: Join::Round,
        })
    }

    fn shape(&mut self, segs: Vec<Seg>, fill: bool, stroke: bool) {
        if let Some(p) = &mut self.path {
            p.extend(segs);
            return;
        }
        let fill = if fill {
            self.state.brush.map(Paint::Solid)
        } else {
            None
        };
        let stroke = if stroke { self.stroke() } else { None };
        if fill.is_none() && stroke.is_none() {
            return;
        }
        self.items.push(Item::Path {
            path: segs,
            fill,
            stroke,
        });
    }

    fn poly(&mut self, points: &[(f32, f32)], close: bool) {
        if points.len() < 2 {
            return;
        }
        let mut segs = Vec::with_capacity(points.len() + 1);
        for (i, &(x, y)) in points.iter().enumerate() {
            let (x, y) = self.dev(x, y);
            segs.push(if i == 0 {
                Seg::Move(x, y)
            } else {
                Seg::Line(x, y)
            });
        }
        if close {
            segs.push(Seg::Close);
        }
        self.shape(segs, close, true);
    }

    fn polys(&mut self, polys: &[Vec<(f32, f32)>], close: bool) {
        let mut segs = Vec::new();
        for p in polys {
            for (i, &(x, y)) in p.iter().enumerate() {
                let (x, y) = self.dev(x, y);
                segs.push(if i == 0 {
                    Seg::Move(x, y)
                } else {
                    Seg::Line(x, y)
                });
            }
            if close {
                segs.push(Seg::Close);
            }
        }
        if !segs.is_empty() {
            self.shape(segs, close, true);
        }
    }

    /// Bézier curves through groups of three points after a start.
    fn bezier(&mut self, start: Option<(f32, f32)>, points: &[(f32, f32)]) {
        let mut segs = Vec::new();
        let (first, rest) = match start {
            Some(s) => (s, points),
            None => match points.split_first() {
                Some((f, r)) => (*f, r),
                None => return,
            },
        };
        let (x, y) = self.dev(first.0, first.1);
        if self.path.as_ref().is_none_or(|p| p.is_empty()) || start.is_none() {
            segs.push(Seg::Move(x, y));
        }
        for c in rest.as_chunks::<3>().0 {
            let a = self.dev(c[0].0, c[0].1);
            let b = self.dev(c[1].0, c[1].1);
            let e = self.dev(c[2].0, c[2].1);
            segs.push(Seg::Cubic(a.0, a.1, b.0, b.1, e.0, e.1));
            self.state.pos = c[2];
        }
        self.shape(segs, false, true);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (a, b) = (self.dev(self.state.pos.0, self.state.pos.1), self.dev(x, y));
        match &mut self.path {
            Some(p) => {
                if p.is_empty() {
                    p.push(Seg::Move(a.0, a.1));
                }
                p.push(Seg::Line(b.0, b.1));
            }
            None => self.shape(vec![Seg::Move(a.0, a.1), Seg::Line(b.0, b.1)], false, true),
        }
        self.state.pos = (x, y);
    }

    fn rect(&mut self, l: f32, t: f32, r: f32, b: f32) {
        let p = [(l, t), (r, t), (r, b), (l, b)];
        self.poly(&p, true);
    }

    fn ellipse(&mut self, l: f32, t: f32, r: f32, b: f32) {
        let (cx, cy, rx, ry) = (
            (l + r) / 2.0,
            (t + b) / 2.0,
            (r - l).abs() / 2.0,
            (b - t).abs() / 2.0,
        );
        let k = 0.552_284_8;
        let pts = [
            (cx + rx, cy),
            (cx + rx, cy + ry * k),
            (cx + rx * k, cy + ry),
            (cx, cy + ry),
            (cx - rx * k, cy + ry),
            (cx - rx, cy + ry * k),
            (cx - rx, cy),
            (cx - rx, cy - ry * k),
            (cx - rx * k, cy - ry),
            (cx, cy - ry),
            (cx + rx * k, cy - ry),
            (cx + rx, cy - ry * k),
            (cx + rx, cy),
        ];
        let d: Vec<(f32, f32)> = pts.iter().map(|p| self.dev(p.0, p.1)).collect();
        let mut segs = vec![Seg::Move(d[0].0, d[0].1)];
        for c in d[1..].as_chunks::<3>().0 {
            segs.push(Seg::Cubic(c[0].0, c[0].1, c[1].0, c[1].1, c[2].0, c[2].1));
        }
        segs.push(Seg::Close);
        self.shape(segs, true, true);
    }

    fn round_rect(&mut self, l: f32, t: f32, r: f32, b: f32, w: f32, h: f32) {
        let (rx, ry) = (
            (w / 2.0).min((r - l).abs() / 2.0),
            (h / 2.0).min((b - t).abs() / 2.0),
        );
        let k = 0.552_284_8;
        let p = |x: f32, y: f32| self.dev(x, y);
        let mut segs = Vec::new();
        let a = p(l + rx, t);
        segs.push(Seg::Move(a.0, a.1));
        let corners = [
            (
                (r - rx, t),
                (r - rx + rx * k, t),
                (r, t + ry - ry * k),
                (r, t + ry),
            ),
            (
                (r, b - ry),
                (r, b - ry + ry * k),
                (r - rx + rx * k, b),
                (r - rx, b),
            ),
            (
                (l + rx, b),
                (l + rx - rx * k, b),
                (l, b - ry + ry * k),
                (l, b - ry),
            ),
            (
                (l, t + ry),
                (l, t + ry - ry * k),
                (l + rx - rx * k, t),
                (l + rx, t),
            ),
        ];
        for (start, c1, c2, end) in corners {
            let s = p(start.0, start.1);
            segs.push(Seg::Line(s.0, s.1));
            let (c1, c2, e) = (p(c1.0, c1.1), p(c2.0, c2.1), p(end.0, end.1));
            segs.push(Seg::Cubic(c1.0, c1.1, c2.0, c2.1, e.0, e.1));
        }
        segs.push(Seg::Close);
        self.shape(segs, true, true);
    }

    fn image(&mut self, data: Option<ImageData>, x: f32, y: f32, w: f32, h: f32) {
        let Some(data) = data else { return };
        let a = self.dev(x, y);
        let b = self.dev(x + w, y + h);
        let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
        let (dw, dh) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
        // A bitmap drawn upside down keeps its orientation from the signs.
        let flip_x = (b.0 < a.0) != (w < 0.0);
        let flip_y = (b.1 < a.1) != (h < 0.0);
        let transform = [
            if flip_x { -dw } else { dw },
            0.0,
            0.0,
            if flip_y { -dh } else { dh },
            if flip_x { x0 + dw } else { x0 },
            if flip_y { y0 + dh } else { y0 },
        ];
        self.items.push(Item::Image {
            data: Rc::new(data),
            transform,
            clip: None,
            alpha: 1.0,
        });
    }

    fn text(&mut self, x: f32, y: f32, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let (height, bold, italic, family, underline) = self.state.font;
        let size = (height * self.scale()).max(0.5);
        let mut run = Run::new(
            text,
            Face::new(family, bold, italic),
            size,
            self.state.text_color,
        );
        run.underline = underline;
        let (dx, dy) = self.dev(x, y);
        let align = self.state.text_align;
        let para = Para {
            align: match align & 6 {
                6 => canvas::Align::Center,
                2 => canvas::Align::Right,
                _ => canvas::Align::Left,
            },
            end_size: size,
            runs: vec![run],
            ..Para::default()
        };
        // The box is placed from the reference point: its left, middle or right, and its
        // top, baseline or bottom.
        let width = 100_000.0;
        let x0 = match align & 6 {
            6 => dx - width / 2.0,
            2 => dx - width,
            _ => dx,
        };
        let (anchor, y0, h) = match align & 24 {
            24 => (Anchor::Top, dy - size * 0.9, size * 2.0),
            8 => (Anchor::Bottom, dy - size * 2.0, size * 2.0),
            _ => (Anchor::Top, dy, size * 2.0),
        };
        self.items.push(Item::Text(Box::new(TextBox {
            transform: canvas::translate(x0, y0),
            width,
            height: h,
            anchor,
            wrap: false,
            paragraphs: vec![para],
            space_above: false,
            ..TextBox::default()
        })));
    }

    fn select(&mut self, index: usize) {
        match self.objects.get(index).cloned().flatten() {
            Some(Object::Pen(p)) => self.state.pen = p,
            Some(Object::Brush(b)) => self.state.brush = b,
            Some(Object::Font {
                height,
                bold,
                italic,
                family,
                underline,
            }) => self.state.font = (height, bold, italic, family, underline),
            _ => {}
        }
    }

    fn stock(&mut self, n: u32) {
        match n {
            0 => self.state.brush = Some(Rgba::WHITE),
            1 => self.state.brush = Some(Rgba::rgb(0.75, 0.75, 0.75)),
            2 => self.state.brush = Some(Rgba::rgb(0.5, 0.5, 0.5)),
            3 => self.state.brush = Some(Rgba::rgb(0.25, 0.25, 0.25)),
            4 => self.state.brush = Some(Rgba::BLACK),
            5 => self.state.brush = None,
            6 => self.state.pen = Some((Rgba::WHITE, 0.0, Vec::new())),
            7 => self.state.pen = Some((Rgba::BLACK, 0.0, Vec::new())),
            8 => self.state.pen = None,
            _ => {}
        }
    }

    /// The items, mapped from the frame onto the unit square.
    fn finish(self, frame: (f32, f32, f32, f32)) -> Option<Vec<Item>> {
        let (l, t, r, b) = frame;
        let (w, h) = (r - l, b - t);
        if w == 0.0 || h == 0.0 || self.items.is_empty() {
            return None;
        }
        let m = canvas::compose(&canvas::scale(1.0 / w, 1.0 / h), &canvas::translate(-l, -t));
        Some(vec![Item::Group {
            clip: None,
            items: self
                .items
                .into_iter()
                .map(|i| canvas::transform_item(i, &m))
                .collect(),
        }])
    }
}

fn font_family(name: &str) -> Family {
    Family::for_name(name)
}

/// A device-independent bitmap as an image every writer can embed.
fn dib(b: &[u8], bits_offset: Option<usize>) -> Option<ImageData> {
    let le32 = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));
    let le16 = |o: usize| Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?));
    let header = le32(0)? as usize;
    let (width, height, bit_count, compression, used) = if header == 12 {
        (i32::from(le16(4)?), i32::from(le16(6)?), le16(10)?, 0, 0)
    } else {
        (
            le32(4)? as i32,
            le32(8)? as i32,
            le16(14)?,
            le32(16)?,
            le32(32)? as usize,
        )
    };
    let (w, top_down) = (width.unsigned_abs() as usize, height < 0);
    let h = height.unsigned_abs() as usize;
    if w == 0 || h == 0 || w * h > 40_000_000 {
        return None;
    }
    let palette_len = if bit_count <= 8 {
        if used == 0 {
            1usize << bit_count
        } else {
            used
        }
    } else {
        0
    };
    let entry = if header == 12 { 3 } else { 4 };
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    let palette_start = header + masks;
    let bits_start = bits_offset.unwrap_or(palette_start + palette_len * entry);
    if compression == 4 || compression == 5 {
        // JPEG or PNG inside.
        return ImageData::sniff(b.get(bits_start..)?.to_vec());
    }
    if compression != 0 && compression != 3 {
        return None;
    }
    let palette: Vec<[u8; 3]> = (0..palette_len)
        .map(|i| {
            let o = palette_start + i * entry;
            b.get(o..o + 3).map_or([0, 0, 0], |p| [p[2], p[1], p[0]])
        })
        .collect();
    let stride = (w * usize::from(bit_count)).div_ceil(32) * 4;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for row in 0..h {
        let src_row = if top_down { row } else { h - 1 - row };
        let start = bits_start + src_row * stride;
        let line = b.get(start..start + stride)?;
        for x in 0..w {
            let px = match bit_count {
                1 => palette
                    .get(usize::from((line[x / 8] >> (7 - x % 8)) & 1))
                    .copied()
                    .unwrap_or([0, 0, 0]),
                4 => palette
                    .get(usize::from(
                        (line[x / 2] >> if x % 2 == 0 { 4 } else { 0 }) & 0xf,
                    ))
                    .copied()
                    .unwrap_or([0, 0, 0]),
                8 => palette
                    .get(usize::from(line[x]))
                    .copied()
                    .unwrap_or([0, 0, 0]),
                16 => {
                    let v = u16::from_le_bytes([line[x * 2], line[x * 2 + 1]]);
                    let c = |s: u16| (((v >> s) & 0x1f) * 255 / 31) as u8;
                    [c(10), c(5), c(0)]
                }
                24 => [line[x * 3 + 2], line[x * 3 + 1], line[x * 3]],
                32 => [line[x * 4 + 2], line[x * 4 + 1], line[x * 4]],
                _ => return None,
            };
            rgb.extend_from_slice(&px);
        }
    }
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
    }
    ImageData::sniff(png_bytes)
}

fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_string()
}

fn ansi(b: &[u8]) -> String {
    b.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| char::from(c))
        .collect()
}

fn emf(b: &[u8]) -> Option<Vec<Item>> {
    let i32_at =
        |o: usize| -> Option<i32> { Some(i32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    let u32_at =
        |o: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    let f32_at =
        |o: usize| -> Option<f32> { Some(f32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    // The picture frame, in hundredths of a millimetre, in device units.
    let frame = (i32_at(24)?, i32_at(28)?, i32_at(32)?, i32_at(36)?);
    let device = (i32_at(72)?, i32_at(76)?);
    let mm = (i32_at(80)?, i32_at(84)?);
    let bounds = (i32_at(8)?, i32_at(12)?, i32_at(16)?, i32_at(20)?);
    let (px_x, px_y) = if mm.0 > 0 && mm.1 > 0 {
        (
            device.0 as f32 / (mm.0 as f32 * 100.0),
            device.1 as f32 / (mm.1 as f32 * 100.0),
        )
    } else {
        (1.0, 1.0)
    };
    let mut frame_dev = (
        frame.0 as f32 * px_x,
        frame.1 as f32 * px_y,
        frame.2 as f32 * px_x,
        frame.3 as f32 * px_y,
    );
    if frame_dev.2 - frame_dev.0 <= 0.0 || frame_dev.3 - frame_dev.1 <= 0.0 {
        frame_dev = (
            bounds.0 as f32,
            bounds.1 as f32,
            bounds.2 as f32 + 1.0,
            bounds.3 as f32 + 1.0,
        );
    }
    let mut p = Painter::new();
    p.hairline = ((frame_dev.2 - frame_dev.0)
        .abs()
        .max((frame_dev.3 - frame_dev.1).abs())
        / 800.0)
        .max(0.5);
    let mut off = 0usize;
    let mut count = 0;
    while off + 8 <= b.len() && count < 2_000_000 {
        count += 1;
        let kind = u32_at(off)?;
        let size = u32_at(off + 4)? as usize;
        if size < 8 || off + size > b.len() {
            break;
        }
        let r = &b[off..off + size];
        let ri = |o: usize| -> i32 {
            r.get(o..o + 4)
                .map_or(0, |v| i32::from_le_bytes(v.try_into().unwrap()))
        };
        let ru = |o: usize| -> u32 {
            r.get(o..o + 4)
                .map_or(0, |v| u32::from_le_bytes(v.try_into().unwrap()))
        };
        let rs = |o: usize| -> i16 {
            r.get(o..o + 2)
                .map_or(0, |v| i16::from_le_bytes(v.try_into().unwrap()))
        };
        let points32 = |start: usize, n: usize| -> Vec<(f32, f32)> {
            (0..n)
                .map(|i| (ri(start + i * 8) as f32, ri(start + i * 8 + 4) as f32))
                .collect()
        };
        let points16 = |start: usize, n: usize| -> Vec<(f32, f32)> {
            (0..n)
                .map(|i| {
                    (
                        f32::from(rs(start + i * 4)),
                        f32::from(rs(start + i * 4 + 2)),
                    )
                })
                .collect()
        };
        match kind {
            14 => break,
            // Polygons, polylines and curves: bounds (16 bytes), count, points.
            2..=6 | 85..=89 => {
                let n = (ru(24) as usize).min(size / 4);
                let pts = if kind >= 85 {
                    points16(28, n)
                } else {
                    points32(28, n)
                };
                match kind {
                    2 | 85 => p.bezier(None, &pts),
                    3 | 86 => p.poly(&pts, true),
                    4 | 87 => p.poly(&pts, false),
                    5 | 88 => {
                        let start = p.state.pos;
                        p.bezier(Some(start), &pts);
                    }
                    _ => {
                        for pt in pts {
                            p.line_to(pt.0, pt.1);
                        }
                    }
                }
            }
            7 | 8 | 90 | 91 => {
                let polys = (ru(24) as usize).min(size / 4);
                let total = (ru(28) as usize).min(size / 4);
                let counts: Vec<usize> = (0..polys).map(|i| ru(32 + i * 4) as usize).collect();
                let start = 32 + polys * 4;
                let all = if kind >= 90 {
                    points16(start, total)
                } else {
                    points32(start, total)
                };
                let mut groups = Vec::new();
                let mut at = 0;
                for c in counts {
                    let end = (at + c).min(all.len());
                    groups.push(all[at..end].to_vec());
                    at = end;
                }
                p.polys(&groups, kind == 8 || kind == 91);
            }
            9 => p.state.win_ext = Some((ri(8) as f32, ri(12) as f32)),
            10 => p.state.win_org = (ri(8) as f32, ri(12) as f32),
            11 => p.state.vp_ext = Some((ri(8) as f32, ri(12) as f32)),
            12 => p.state.vp_org = (ri(8) as f32, ri(12) as f32),
            22 => p.state.text_align = ru(8),
            24 => p.state.text_color = colorref(ru(8)),
            27 => p.state.pos = (ri(8) as f32, ri(12) as f32),
            33 => p.saved.push(p.state.clone()),
            34 => {
                let n = ri(8);
                let pops = if n < 0 { n.unsigned_abs() as usize } else { 1 };
                for _ in 0..pops {
                    if let Some(s) = p.saved.pop() {
                        p.state = s;
                    }
                }
            }
            35 | 36 => {
                let m = [
                    f32_at(off + 8)?,
                    f32_at(off + 12)?,
                    f32_at(off + 16)?,
                    f32_at(off + 20)?,
                    f32_at(off + 24)?,
                    f32_at(off + 28)?,
                ];
                if kind == 35 {
                    p.state.world = m;
                } else {
                    match ru(32) {
                        1 => p.state.world = canvas::IDENTITY,
                        2 => p.state.world = canvas::compose(&p.state.world, &m),
                        3 => p.state.world = canvas::compose(&m, &p.state.world),
                        4 => p.state.world = m,
                        _ => {}
                    }
                }
            }
            37 => {
                let i = ru(8);
                if i & 0x8000_0000 != 0 {
                    p.stock(i & 0x7fff_ffff);
                } else {
                    p.select(i as usize);
                }
            }
            38 | 95 => {
                let index = ru(8) as usize;
                let (style, width, color) = if kind == 38 {
                    (ru(12), ri(16) as f32, ru(24))
                } else {
                    (ru(28), ru(32) as f32, ru(40))
                };
                let pen =
                    (style & 0xf != 5).then(|| (colorref(color), width, pen_dash(style, width)));
                set(&mut p.objects, index, Object::Pen(pen));
            }
            39 => {
                let index = ru(8) as usize;
                let brush = (ru(12) != 1).then(|| colorref(ru(16)));
                set(&mut p.objects, index, Object::Brush(brush));
            }
            40 => {
                let index = ru(8) as usize;
                if let Some(slot) = p.objects.get_mut(index) {
                    *slot = None;
                }
            }
            82 => {
                let index = ru(8) as usize;
                let height = ri(12) as f32;
                let weight = ri(28);
                let italic = r.get(32).copied().unwrap_or(0) != 0;
                let underline = r.get(33).copied().unwrap_or(0) != 0;
                let face = utf16(r.get(40..104).unwrap_or(&[]));
                let size = if height < 0.0 { -height } else { height * 0.87 };
                set(
                    &mut p.objects,
                    index,
                    Object::Font {
                        height: size,
                        bold: weight >= 600,
                        italic,
                        family: font_family(&face),
                        underline,
                    },
                );
            }
            42 => p.ellipse(ri(8) as f32, ri(12) as f32, ri(16) as f32, ri(20) as f32),
            43 => p.rect(ri(8) as f32, ri(12) as f32, ri(16) as f32, ri(20) as f32),
            44 => p.round_rect(
                ri(8) as f32,
                ri(12) as f32,
                ri(16) as f32,
                ri(20) as f32,
                ri(24) as f32,
                ri(28) as f32,
            ),
            54 => p.line_to(ri(8) as f32, ri(12) as f32),
            59 => p.path = Some(Vec::new()),
            60 => {}
            61 => {
                if let Some(path) = &mut p.path {
                    path.push(Seg::Close);
                }
            }
            62..=64 => {
                // The path drawn: filled, filled and stroked, or stroked.
                let segs = p.path.take().unwrap_or_default();
                if !segs.is_empty() {
                    let fill = if kind != 64 {
                        p.state.brush.map(Paint::Solid)
                    } else {
                        None
                    };
                    let stroke = if kind != 62 { p.stroke() } else { None };
                    if fill.is_some() || stroke.is_some() {
                        p.items.push(Item::Path {
                            path: segs,
                            fill,
                            stroke,
                        });
                    }
                }
            }
            76 => {
                // BitBlt: a bitmap, or the brush over a rectangle.
                let (x, y, w, h) = (ri(24) as f32, ri(28) as f32, ri(32) as f32, ri(36) as f32);
                let (off_bmi, cb_bmi, off_bits) =
                    (ru(84) as usize, ru(88) as usize, ru(92) as usize);
                if cb_bmi > 0 {
                    let img = r
                        .get(off_bmi..)
                        .and_then(|d| dib(d, Some(off_bits.saturating_sub(off_bmi))));
                    p.image(img, x, y, w, h);
                } else if p.state.brush.is_some() {
                    let pen = p.state.pen.take();
                    p.rect(x, y, x + w, y + h);
                    p.state.pen = pen;
                }
            }
            77 | 81 => {
                // StretchBlt and StretchDIBits.
                let (x, y) = (ri(24) as f32, ri(28) as f32);
                let (off_bmi, off_bits, w, h) = if kind == 81 {
                    (
                        ru(48) as usize,
                        ru(56) as usize,
                        ri(72) as f32,
                        ri(76) as f32,
                    )
                } else {
                    (
                        ru(100) as usize,
                        ru(108) as usize,
                        ri(32) as f32,
                        ri(36) as f32,
                    )
                };
                let img = r
                    .get(off_bmi..)
                    .and_then(|d| dib(d, Some(off_bits.saturating_sub(off_bmi))));
                p.image(img, x, y, w, h);
            }
            84 => {
                // ExtTextOutW: reference point, character count and string offset.
                let (x, y) = (ri(36) as f32, ri(40) as f32);
                let n = ru(44) as usize;
                let at = ru(48) as usize;
                let text = r.get(at..at + n * 2).map(utf16).unwrap_or_default();
                p.text(x, y, text);
            }
            83 => {
                let (x, y) = (ri(36) as f32, ri(40) as f32);
                let n = ru(44) as usize;
                let at = ru(48) as usize;
                let text = r.get(at..at + n).map(ansi).unwrap_or_default();
                p.text(x, y, text);
            }
            _ => {}
        }
        off += size;
    }
    p.finish((frame_dev.0, frame_dev.1, frame_dev.2, frame_dev.3))
}

fn set(objects: &mut Vec<Option<Object>>, index: usize, object: Object) {
    if index > 100_000 {
        return;
    }
    if objects.len() <= index {
        objects.resize(index + 1, None);
    }
    objects[index] = Some(object);
}

fn wmf(b: &[u8]) -> Option<Vec<Item>> {
    let u16_at =
        |o: usize| -> Option<u16> { Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?)) };
    let i16_at =
        |o: usize| -> Option<i16> { Some(i16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?)) };
    let mut start = 0;
    let mut bbox = None;
    if b.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        bbox = Some((
            f32::from(i16_at(6)?),
            f32::from(i16_at(8)?),
            f32::from(i16_at(10)?),
            f32::from(i16_at(12)?),
        ));
        start = 22;
    }
    let header_words = usize::from(u16_at(start + 2)?);
    let mut off = start + header_words * 2;
    let mut p = Painter::new();
    let mut count = 0;
    while off + 6 <= b.len() && count < 2_000_000 {
        count += 1;
        let size = u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?) as usize * 2;
        let func = u16_at(off + 4)?;
        if size < 6 || off + size > b.len() {
            break;
        }
        let r = &b[off + 6..off + size];
        let s = |i: usize| -> f32 {
            r.get(i * 2..i * 2 + 2)
                .map_or(0.0, |v| f32::from(i16::from_le_bytes([v[0], v[1]])))
        };
        let w = |i: usize| -> u16 {
            r.get(i * 2..i * 2 + 2)
                .map_or(0, |v| u16::from_le_bytes([v[0], v[1]]))
        };
        let color = |i: usize| colorref(u32::from(w(i)) | (u32::from(w(i + 1)) << 16));
        let points = |at: usize, n: usize| -> Vec<(f32, f32)> {
            (0..n).map(|k| (s(at + k * 2), s(at + k * 2 + 1))).collect()
        };
        // Records that create objects take the lowest free slot.
        let create = |p: &mut Painter, o: Object| {
            let slot = p
                .objects
                .iter()
                .position(Option::is_none)
                .unwrap_or(p.objects.len());
            set(&mut p.objects, slot, o);
        };
        match func {
            0x0000 => break,
            0x020B => p.state.win_org = (s(1), s(0)),
            0x020C => p.state.win_ext = Some((s(1), s(0))),
            0x020D => p.state.vp_org = (s(1), s(0)),
            0x020E => p.state.vp_ext = Some((s(1), s(0))),
            0x0214 => p.state.pos = (s(1), s(0)),
            0x0213 => p.line_to(s(1), s(0)),
            0x041B => p.rect(s(3), s(2), s(1), s(0)),
            0x0418 => p.ellipse(s(3), s(2), s(1), s(0)),
            0x061C => p.round_rect(s(5), s(4), s(3), s(2), s(1), s(0)),
            0x0324 => {
                let n = usize::from(w(0));
                p.poly(&points(1, n), true);
            }
            0x0325 => {
                let n = usize::from(w(0));
                p.poly(&points(1, n), false);
            }
            0x0538 => {
                let n = usize::from(w(0));
                let counts: Vec<usize> = (0..n).map(|i| usize::from(w(1 + i))).collect();
                let mut at = 1 + n;
                let mut groups = Vec::new();
                for c in counts {
                    groups.push(points(at, c));
                    at += c * 2;
                }
                p.polys(&groups, true);
            }
            0x061D => {
                // PatBlt: the brush over a rectangle.
                let (h, wd, y, x) = (s(2), s(3), s(4), s(5));
                let pen = p.state.pen.take();
                p.rect(x, y, x + wd, y + h);
                p.state.pen = pen;
            }
            0x02FA => {
                let style = u32::from(w(0));
                let width = s(1);
                let pen = (style & 0xf != 5).then(|| (color(3), width, pen_dash(style, width)));
                create(&mut p, Object::Pen(pen));
            }
            0x02FC => {
                let brush = (w(0) != 1).then(|| color(1));
                create(&mut p, Object::Brush(brush));
            }
            0x02FB => {
                let height = s(0);
                let weight = s(4);
                let bytes = r.get(10..).unwrap_or(&[]);
                let italic = bytes.first().copied().unwrap_or(0) != 0;
                let underline = bytes.get(1).copied().unwrap_or(0) != 0;
                let face = ansi(r.get(18..50).unwrap_or(&[]));
                let size = if height < 0.0 { -height } else { height * 0.87 };
                create(
                    &mut p,
                    Object::Font {
                        height: size,
                        bold: weight >= 600.0,
                        italic,
                        family: font_family(&face),
                        underline,
                    },
                );
            }
            0x00F7 | 0x01F9 | 0x0142 | 0x06FF => {
                if func == 0x0142 {
                    create(&mut p, Object::Brush(Some(Rgba::rgb(0.5, 0.5, 0.5))));
                } else {
                    create(&mut p, Object::Other);
                }
            }
            0x012D => p.select(usize::from(w(0))),
            0x01F0 => {
                let i = usize::from(w(0));
                if let Some(slot) = p.objects.get_mut(i) {
                    *slot = None;
                }
            }
            0x0209 => p.state.text_color = color(0),
            0x012E => p.state.text_align = u32::from(w(0)),
            0x001E => p.saved.push(p.state.clone()),
            0x0127 => {
                if let Some(st) = p.saved.pop() {
                    p.state = st;
                }
            }
            0x0521 => {
                let n = usize::from(w(0));
                let text = ansi(r.get(2..2 + n).unwrap_or(&[]));
                let at = 1 + n.div_ceil(2);
                p.text(s(at + 1), s(at), text);
            }
            0x0A32 => {
                let (y, x, n, opts) = (s(0), s(1), usize::from(w(2)), w(3));
                let at = 8 + if opts & 6 != 0 { 8 } else { 0 };
                let text = ansi(r.get(at..at + n).unwrap_or(&[]));
                p.text(x, y, text);
            }
            0x0F43 => {
                let (dh, dw, dy, dx) = (s(7), s(8), s(9), s(10));
                let img = r.get(22..).and_then(|d| dib(d, None));
                p.image(img, dx, dy, dw, dh);
            }
            0x0B41 => {
                let (dh, dw, dy, dx) = (s(6), s(7), s(8), s(9));
                if r.len() > 20 {
                    let img = r.get(20..).and_then(|d| dib(d, None));
                    p.image(img, dx, dy, dw, dh);
                }
            }
            _ => {}
        }
        off += size;
    }
    // The picture is the window, mapped through the viewport when there is one; the
    // signs of the extents say which way the axes run.
    let st = &p.state;
    let frame = match (st.win_ext, st.vp_ext) {
        (Some(_), Some(v)) => (
            st.vp_org.0,
            st.vp_org.1,
            st.vp_org.0 + v.0,
            st.vp_org.1 + v.1,
        ),
        // Device coordinates already start at the window's origin.
        (Some(w), None) => (0.0, 0.0, w.0, w.1),
        _ => {
            let b = bbox?;
            let (l, t) = p.dev_frame(b.0, b.1);
            let (r, bottom) = p.dev_frame(b.2, b.3);
            (l, t, r, bottom)
        }
    };
    p.finish(frame)
}

impl Painter {
    fn dev_frame(&self, x: f32, y: f32) -> (f32, f32) {
        let s = &self.state;
        let (sx, sy) = match (s.win_ext, s.vp_ext) {
            (Some(w), Some(v)) if w.0 != 0.0 && w.1 != 0.0 => (v.0 / w.0, v.1 / w.1),
            _ => (1.0, 1.0),
        };
        (
            (x - s.win_org.0) * sx + s.vp_org.0,
            (y - s.win_org.1) * sy + s.vp_org.1,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeable_wmf_rectangles_fill_the_square() {
        let mut b = vec![0xD7, 0xCD, 0xC6, 0x9A, 0, 0];
        for v in [0i16, 0, 100, 100] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&[0x60, 0x05, 0, 0, 0, 0, 0, 0]);
        // META_HEADER.
        b.extend_from_slice(&[1, 0, 9, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut record = |func: u16, params: &[i16]| {
            b.extend_from_slice(&((3 + params.len()) as u32).to_le_bytes());
            b.extend_from_slice(&func.to_le_bytes());
            for p in params {
                b.extend_from_slice(&p.to_le_bytes());
            }
        };
        record(0x020B, &[0, 0]);
        record(0x020C, &[100, 100]);
        record(0x041B, &[100, 100, 0, 0]);
        record(0x0000, &[]);
        assert!(is_metafile(&b));
        let items = render(&b).unwrap();
        let Item::Group { items, .. } = &items[0] else {
            panic!()
        };
        let Item::Path { path, .. } = &items[0] else {
            panic!()
        };
        assert_eq!(path[2], Seg::Line(1.0, 1.0));
    }
}
