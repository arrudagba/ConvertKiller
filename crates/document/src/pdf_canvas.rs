//! PDF pages as they look: text with its fonts, sizes and colours where the page shows
//! it, vector graphics and pictures, so a PDF can become slides or Word pages that look
//! the same.
//!
//! Text is decoded by `pdf-extract`, which knows the many ways PDF fonts encode
//! characters. A second pass over the same content streams follows what it leaves out:
//! colours, font names, paths and images. Both passes meet at each text-showing
//! operation, which they see in the same order.

use crate::canvas::{
    self, Align, Canvas, Cap, Graphic, Item, Join, LineSpacing, Paint, Para, Rgba, Run, Seg, Sheet,
    Stroke, TextBox,
};
use crate::fonts::{Face, Family, FontFiles, Fonts};
use crate::ir::ImageData;
use converter_core::{ConvertError, Result};
use pdf_extract::{Document, MediaBox, OutputDev, OutputError, Transform};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pdf_extract::{Dictionary, Object, ObjectId};

#[derive(Clone, Debug)]
struct Char {
    x: f32,
    /// Baseline, from the top of the page.
    y: f32,
    size: f32,
    advance: f32,
    text: String,
}

/// Characters by text-showing operation, page by page.
#[derive(Default)]
struct Collector {
    pages: Vec<Vec<Vec<Char>>>,
    current: Vec<Vec<Char>>,
    top: f32,
    left: f32,
}

impl OutputDev for Collector {
    fn begin_page(
        &mut self,
        _: u32,
        media: &MediaBox,
        _: Option<(f64, f64, f64, f64)>,
    ) -> std::result::Result<(), OutputError> {
        self.top = media.ury as f32;
        self.left = media.llx as f32;
        self.current.clear();
        Ok(())
    }

    fn end_page(&mut self) -> std::result::Result<(), OutputError> {
        self.pages.push(std::mem::take(&mut self.current));
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        spacing: f64,
        font_size: f64,
        text: &str,
    ) -> std::result::Result<(), OutputError> {
        let word = match self.current.last_mut() {
            Some(w) => w,
            None => {
                self.current.push(Vec::new());
                self.current.last_mut().unwrap()
            }
        };
        let scale = (trm.m11 * trm.m22 - trm.m12 * trm.m21).abs().sqrt();
        let size = (font_size * scale) as f32;
        // Rotated text is left out.
        let rotated = trm.m12.abs() > trm.m11.abs() * 0.1 || trm.m21.abs() > trm.m22.abs() * 0.1;
        if !size.is_finite() || size <= 0.0 || rotated {
            word.push(Char {
                x: f32::NAN,
                y: 0.0,
                size: 0.0,
                advance: 0.0,
                text: String::new(),
            });
            return Ok(());
        }
        // The advance in text space, scaled to the page like the glyph.
        let advance = ((width * font_size + spacing) * trm.m11.abs()) as f32;
        word.push(Char {
            x: trm.m31 as f32 - self.left,
            y: self.top - trm.m32 as f32,
            size,
            advance: if advance.is_finite() {
                advance
            } else {
                size * 0.5
            },
            text: text.to_string(),
        });
        Ok(())
    }

    fn begin_word(&mut self) -> std::result::Result<(), OutputError> {
        self.current.push(Vec::new());
        Ok(())
    }

    fn end_word(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }
}

/// How text drawn by one text-showing operation looks.
#[derive(Clone, Debug)]
struct TextStyle {
    font: String,
    color: Rgba,
    visible: bool,
}

/// What a page draws, in order.
enum Mark {
    Graphic(Item),
    /// The n-th text-showing operation of the page.
    Text(usize, TextStyle),
}

#[derive(Clone)]
struct State {
    ctm: [f32; 6],
    fill: Rgba,
    stroke: Rgba,
    fill_space: Space,
    stroke_space: Space,
    width: f32,
    dash: Vec<f32>,
    cap: Cap,
    join: Join,
    font: String,
    render: i64,
    fill_alpha: f32,
    stroke_alpha: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// Separation and DeviceN: a tint drawn as grey.
    Tint,
    Pattern,
}

fn mul(a: &[f32; 6], b: &[f32; 6]) -> [f32; 6] {
    // a then b (row vectors, PDF convention).
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn num(o: &Object) -> f32 {
    match o {
        Object::Integer(i) => *i as f32,
        Object::Real(r) => *r,
        _ => 0.0,
    }
}

fn color_of(space: Space, v: &[f32]) -> Rgba {
    let g = |i: usize| v.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    match space {
        Space::Gray => Rgba::rgb(g(0), g(0), g(0)),
        Space::Rgb => Rgba::rgb(g(0), g(1), g(2)),
        Space::Cmyk => {
            let k = g(3);
            Rgba::rgb(
                (1.0 - g(0)) * (1.0 - k),
                (1.0 - g(1)) * (1.0 - k),
                (1.0 - g(2)) * (1.0 - k),
            )
        }
        Space::Tint => {
            let t = 1.0 - g(0);
            Rgba::rgb(t, t, t)
        }
        Space::Pattern => Rgba::rgb(0.6, 0.6, 0.6),
    }
}

struct Interp<'a> {
    doc: &'a Document,
    /// Page height and left edge, for turning PDF coordinates into the canvas's.
    top: f32,
    left: f32,
    marks: RefCell<Vec<Mark>>,
    shows: Cell<usize>,
    images: RefCell<std::collections::HashMap<ObjectId, Option<Graphic>>>,
    depth: Cell<usize>,
}

impl<'a> Interp<'a> {
    fn deref<'b>(&'b self, o: &'b Object) -> &'b Object {
        self.doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
    }

    fn dict_of<'b>(&'b self, d: &'b Dictionary, key: &[u8]) -> Option<&'b Dictionary> {
        d.get(key)
            .ok()
            .map(|o| self.deref(o))
            .and_then(|o| o.as_dict().ok())
    }

    fn space(&self, resources: &Dictionary, name: &[u8]) -> Space {
        match name {
            b"DeviceGray" | b"G" | b"CalGray" => Space::Gray,
            b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" => Space::Rgb,
            b"DeviceCMYK" | b"CMYK" => Space::Cmyk,
            b"Pattern" => Space::Pattern,
            other => {
                let Some(o) = self
                    .dict_of(resources, b"ColorSpace")
                    .and_then(|d| d.get(other).ok())
                else {
                    return Space::Rgb;
                };
                self.space_object(self.deref(o))
            }
        }
    }

    fn space_object(&self, o: &Object) -> Space {
        match o {
            Object::Name(n) => match n.as_slice() {
                b"DeviceGray" | b"CalGray" => Space::Gray,
                b"DeviceCMYK" => Space::Cmyk,
                b"Pattern" => Space::Pattern,
                _ => Space::Rgb,
            },
            Object::Array(a) => match a.first().and_then(|n| n.as_name().ok()) {
                Some(b"ICCBased") => {
                    let n = a
                        .get(1)
                        .map(|o| self.deref(o))
                        .and_then(|o| o.as_stream().ok())
                        .and_then(|s| s.dict.get(b"N").ok())
                        .and_then(|n| n.as_i64().ok())
                        .unwrap_or(3);
                    match n {
                        1 => Space::Gray,
                        4 => Space::Cmyk,
                        _ => Space::Rgb,
                    }
                }
                Some(b"Separation" | b"DeviceN") => Space::Tint,
                Some(b"Pattern") => Space::Pattern,
                Some(b"CalGray") => Space::Gray,
                Some(b"Indexed") => Space::Rgb,
                _ => Space::Rgb,
            },
            _ => Space::Rgb,
        }
    }

    /// A point of the page in canvas coordinates.
    fn pt(&self, m: &[f32; 6], x: f32, y: f32) -> (f32, f32) {
        let px = x * m[0] + y * m[2] + m[4];
        let py = x * m[1] + y * m[3] + m[5];
        (px - self.left, self.top - py)
    }

    fn run(&self, content: &[u8], resources: &Dictionary, base: &State) {
        if self.depth.get() > 12 {
            return;
        }
        self.depth.set(self.depth.get() + 1);
        let Ok(content) = pdf_extract::content::Content::decode(content) else {
            self.depth.set(self.depth.get() - 1);
            return;
        };
        let mut gs = base.clone();
        let mut stack: Vec<State> = Vec::new();
        let mut path: Vec<Seg> = Vec::new();
        let mut start = (0.0f32, 0.0f32);
        let mut cur = (0.0f32, 0.0f32);
        for op in &content.operations {
            let o = &op.operands;
            let n = |i: usize| o.get(i).map(num).unwrap_or(0.0);
            match op.operator.as_str() {
                "q" => stack.push(gs.clone()),
                "Q" => {
                    if let Some(s) = stack.pop() {
                        gs = s;
                    }
                }
                "cm" => {
                    let m = [n(0), n(1), n(2), n(3), n(4), n(5)];
                    gs.ctm = mul(&m, &gs.ctm);
                }
                "w" => gs.width = n(0),
                "J" => {
                    gs.cap = match n(0) as i64 {
                        1 => Cap::Round,
                        2 => Cap::Square,
                        _ => Cap::Butt,
                    }
                }
                "j" => {
                    gs.join = match n(0) as i64 {
                        1 => Join::Round,
                        2 => Join::Bevel,
                        _ => Join::Miter,
                    }
                }
                "d" => {
                    gs.dash = o
                        .first()
                        .and_then(|a| a.as_array().ok())
                        .map(|a| a.iter().map(num).collect())
                        .unwrap_or_default()
                }
                "g" => {
                    gs.fill_space = Space::Gray;
                    gs.fill = color_of(Space::Gray, &[n(0)]);
                }
                "G" => {
                    gs.stroke_space = Space::Gray;
                    gs.stroke = color_of(Space::Gray, &[n(0)]);
                }
                "rg" => {
                    gs.fill_space = Space::Rgb;
                    gs.fill = color_of(Space::Rgb, &[n(0), n(1), n(2)]);
                }
                "RG" => {
                    gs.stroke_space = Space::Rgb;
                    gs.stroke = color_of(Space::Rgb, &[n(0), n(1), n(2)]);
                }
                "k" => {
                    gs.fill_space = Space::Cmyk;
                    gs.fill = color_of(Space::Cmyk, &[n(0), n(1), n(2), n(3)]);
                }
                "K" => {
                    gs.stroke_space = Space::Cmyk;
                    gs.stroke = color_of(Space::Cmyk, &[n(0), n(1), n(2), n(3)]);
                }
                "cs" | "CS" => {
                    let space = o
                        .first()
                        .and_then(|n| n.as_name().ok())
                        .map_or(Space::Rgb, |n| self.space(resources, n));
                    let black = color_of(space, &[0.0, 0.0, 0.0, 1.0]);
                    let initial = if space == Space::Cmyk {
                        black
                    } else {
                        Rgba::BLACK
                    };
                    if op.operator == "cs" {
                        gs.fill_space = space;
                        gs.fill = initial;
                    } else {
                        gs.stroke_space = space;
                        gs.stroke = initial;
                    }
                }
                "sc" | "scn" | "SC" | "SCN" => {
                    let values: Vec<f32> = o
                        .iter()
                        .filter(|v| matches!(v, Object::Integer(_) | Object::Real(_)))
                        .map(num)
                        .collect();
                    if op.operator.starts_with('s') {
                        gs.fill = color_of(gs.fill_space, &values);
                    } else {
                        gs.stroke = color_of(gs.stroke_space, &values);
                    }
                }
                "gs" => {
                    if let Some(state) = o
                        .first()
                        .and_then(|n| n.as_name().ok())
                        .and_then(|name| {
                            self.dict_of(resources, b"ExtGState")
                                .and_then(|d| d.get(name).ok())
                        })
                        .map(|s| self.deref(s))
                        .and_then(|s| s.as_dict().ok())
                    {
                        if let Ok(a) = state.get(b"ca") {
                            gs.fill_alpha = num(a);
                        }
                        if let Ok(a) = state.get(b"CA") {
                            gs.stroke_alpha = num(a);
                        }
                        if let Ok(w) = state.get(b"LW") {
                            gs.width = num(w);
                        }
                    }
                }
                "m" => {
                    let p = self.pt(&gs.ctm, n(0), n(1));
                    path.push(Seg::Move(p.0, p.1));
                    start = p;
                    cur = p;
                }
                "l" => {
                    let p = self.pt(&gs.ctm, n(0), n(1));
                    path.push(Seg::Line(p.0, p.1));
                    cur = p;
                }
                "c" => {
                    let a = self.pt(&gs.ctm, n(0), n(1));
                    let b = self.pt(&gs.ctm, n(2), n(3));
                    let c = self.pt(&gs.ctm, n(4), n(5));
                    path.push(Seg::Cubic(a.0, a.1, b.0, b.1, c.0, c.1));
                    cur = c;
                }
                "v" => {
                    let b = self.pt(&gs.ctm, n(0), n(1));
                    let c = self.pt(&gs.ctm, n(2), n(3));
                    path.push(Seg::Cubic(cur.0, cur.1, b.0, b.1, c.0, c.1));
                    cur = c;
                }
                "y" => {
                    let a = self.pt(&gs.ctm, n(0), n(1));
                    let c = self.pt(&gs.ctm, n(2), n(3));
                    path.push(Seg::Cubic(a.0, a.1, c.0, c.1, c.0, c.1));
                    cur = c;
                }
                "h" => {
                    path.push(Seg::Close);
                    cur = start;
                }
                "re" => {
                    let (x, y, w, h) = (n(0), n(1), n(2), n(3));
                    let pts = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
                        .map(|(a, b)| self.pt(&gs.ctm, a, b));
                    path.push(Seg::Move(pts[0].0, pts[0].1));
                    for p in &pts[1..] {
                        path.push(Seg::Line(p.0, p.1));
                    }
                    path.push(Seg::Close);
                    start = pts[0];
                    cur = start;
                }
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                    if matches!(op.operator.as_str(), "s" | "b" | "b*") {
                        path.push(Seg::Close);
                    }
                    let fill = matches!(
                        op.operator.as_str(),
                        "f" | "F" | "f*" | "B" | "B*" | "b" | "b*"
                    ) && gs.fill_space != Space::Pattern;
                    let stroke =
                        matches!(op.operator.as_str(), "S" | "s" | "B" | "B*" | "b" | "b*");
                    let k = ((gs.ctm[0] * gs.ctm[3] - gs.ctm[1] * gs.ctm[2]).abs()).sqrt();
                    let item = Item::Path {
                        path: std::mem::take(&mut path),
                        fill: fill.then_some(Paint::Solid(Rgba {
                            a: gs.fill_alpha,
                            ..gs.fill
                        })),
                        stroke: stroke.then(|| Stroke {
                            color: Rgba {
                                a: gs.stroke_alpha,
                                ..gs.stroke
                            },
                            width: (gs.width * k).max(0.25),
                            dash: gs.dash.iter().map(|d| d * k).collect(),
                            cap: gs.cap,
                            join: gs.join,
                        }),
                    };
                    self.marks.borrow_mut().push(Mark::Graphic(item));
                }
                "n" => path.clear(),
                "Tf" => {
                    let name = o.first().and_then(|n| n.as_name().ok()).unwrap_or(b"");
                    gs.font = self
                        .dict_of(resources, b"Font")
                        .and_then(|d| d.get(name).ok())
                        .map(|f| self.deref(f))
                        .and_then(|f| f.as_dict().ok())
                        .and_then(|f| f.get(b"BaseFont").ok())
                        .and_then(|b| b.as_name().ok())
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .unwrap_or_default();
                }
                "Tr" => gs.render = n(0) as i64,
                "Tj" => self.show(&gs),
                "TJ" => {
                    if let Some(Object::Array(items)) = o.first() {
                        for item in items {
                            if matches!(item, Object::String(..)) {
                                self.show(&gs);
                            }
                        }
                    }
                }
                "Do" => {
                    let Some(name) = o.first().and_then(|n| n.as_name().ok()) else {
                        continue;
                    };
                    let Some(xobjects) = self.dict_of(resources, b"XObject") else {
                        continue;
                    };
                    let Ok(reference) = xobjects.get(name) else {
                        continue;
                    };
                    let id = reference.as_reference().ok();
                    let Some(stream) = self.deref(reference).as_stream().ok() else {
                        continue;
                    };
                    let subtype = stream
                        .dict
                        .get(b"Subtype")
                        .and_then(|s| s.as_name())
                        .unwrap_or(b"");
                    if subtype == b"Image" {
                        let graphic = match id {
                            Some(id) => {
                                let cached = self.images.borrow().get(&id).cloned();
                                match cached {
                                    Some(g) => g,
                                    None => {
                                        let g = self.image(stream);
                                        self.images.borrow_mut().insert(id, g.clone());
                                        g
                                    }
                                }
                            }
                            None => self.image(stream),
                        };
                        if let Some(g) = graphic {
                            // The unit square, y up, mapped by the CTM; the canvas wants y down.
                            let o0 = self.pt(&gs.ctm, 0.0, 1.0);
                            let ox = self.pt(&gs.ctm, 1.0, 1.0);
                            let oy = self.pt(&gs.ctm, 0.0, 0.0);
                            let m = [
                                ox.0 - o0.0,
                                ox.1 - o0.1,
                                oy.0 - o0.0,
                                oy.1 - o0.1,
                                o0.0,
                                o0.1,
                            ];
                            self.marks.borrow_mut().push(Mark::Graphic(g.place(
                                m,
                                None,
                                gs.fill_alpha,
                            )));
                        }
                    } else {
                        // Forms are drawn with their own resources and matrix; text inside
                        // them counts like any other.
                        let content = stream
                            .decompressed_content()
                            .unwrap_or_else(|_| stream.content.clone());
                        let form_resources = stream
                            .dict
                            .get(b"Resources")
                            .ok()
                            .map(|r| self.deref(r))
                            .and_then(|r| r.as_dict().ok())
                            .unwrap_or(resources);
                        let mut inner = gs.clone();
                        if subtype == b"Form" {
                            if let Ok(Object::Array(m)) = stream.dict.get(b"Matrix") {
                                if m.len() == 6 {
                                    let m = [
                                        num(&m[0]),
                                        num(&m[1]),
                                        num(&m[2]),
                                        num(&m[3]),
                                        num(&m[4]),
                                        num(&m[5]),
                                    ];
                                    inner.ctm = mul(&m, &inner.ctm);
                                }
                            }
                        }
                        let form_resources: Dictionary = form_resources.clone();
                        self.run(&content, &form_resources, &inner);
                    }
                }
                _ => {}
            }
        }
        self.depth.set(self.depth.get() - 1);
    }

    fn show(&self, gs: &State) {
        let style = TextStyle {
            font: gs.font.clone(),
            color: Rgba {
                a: gs.fill_alpha,
                ..gs.fill
            },
            visible: gs.render != 3 && gs.render != 7,
        };
        self.marks
            .borrow_mut()
            .push(Mark::Text(self.shows.get(), style));
        self.shows.set(self.shows.get() + 1);
    }

    /// A picture XObject as pixels the writers can embed.
    fn image(&self, stream: &pdf_extract::Stream) -> Option<Graphic> {
        let d = &stream.dict;
        let filters: Vec<Vec<u8>> = match d.get(b"Filter").ok().map(|f| self.deref(f)) {
            Some(Object::Name(n)) => vec![n.clone()],
            Some(Object::Array(a)) => a
                .iter()
                .filter_map(|f| f.as_name().ok().map(<[u8]>::to_vec))
                .collect(),
            _ => Vec::new(),
        };
        if d.get(b"ImageMask")
            .and_then(|m| m.as_bool())
            .unwrap_or(false)
        {
            return None;
        }
        if filters.last().map(Vec::as_slice) == Some(b"DCTDecode") {
            let bytes = if filters.len() == 1 {
                stream.content.clone()
            } else {
                return None;
            };
            return ImageData::sniff(bytes).map(|i| Graphic::Bitmap(Rc::new(i)));
        }
        if filters.iter().any(|f| {
            matches!(
                f.as_slice(),
                b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"RunLengthDecode"
            )
        }) {
            return None;
        }
        let w = d
            .get(b"Width")
            .ok()
            .map(|o| self.deref(o))
            .and_then(|o| o.as_i64().ok())? as usize;
        let h = d
            .get(b"Height")
            .ok()
            .map(|o| self.deref(o))
            .and_then(|o| o.as_i64().ok())? as usize;
        if w == 0 || h == 0 || w * h > 40_000_000 {
            return None;
        }
        let bpc = d
            .get(b"BitsPerComponent")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(8) as usize;
        let data = stream.decompressed_content().ok()?;
        let cs = d.get(b"ColorSpace").ok().map(|o| self.deref(o));
        // Components, and a palette for indexed images.
        let (comps, palette): (usize, Option<(usize, Vec<u8>)>) = match cs {
            Some(Object::Array(a))
                if a.first().and_then(|n| n.as_name().ok()) == Some(b"Indexed") =>
            {
                let base = a
                    .get(1)
                    .map(|o| self.deref(o))
                    .map(|o| self.space_object(o))
                    .unwrap_or(Space::Rgb);
                let base_n = match base {
                    Space::Gray | Space::Tint => 1,
                    Space::Cmyk => 4,
                    _ => 3,
                };
                let lookup = a.get(3).map(|o| self.deref(o));
                let table = match lookup {
                    Some(Object::String(s, _)) => s.clone(),
                    Some(Object::Stream(s)) => s
                        .decompressed_content()
                        .unwrap_or_else(|_| s.content.clone()),
                    _ => Vec::new(),
                };
                (1, Some((base_n, table)))
            }
            Some(o) => match self.space_object(o) {
                Space::Gray | Space::Tint => (1, None),
                Space::Cmyk => (4, None),
                _ => (3, None),
            },
            None => (1, None),
        };
        let row = (w * comps * bpc).div_ceil(8);
        if data.len() < row * h {
            return None;
        }
        let sample = |line: &[u8], i: usize| -> u8 {
            match bpc {
                8 => line[i],
                16 => line[i * 2],
                1 | 2 | 4 => {
                    let bits = i * bpc;
                    let byte = line[bits / 8];
                    let shift = 8 - bpc - bits % 8;
                    let v = (byte >> shift) & ((1 << bpc) - 1);
                    if palette.is_some() {
                        v
                    } else {
                        (u32::from(v) * 255 / ((1 << bpc) - 1)) as u8
                    }
                }
                _ => 0,
            }
        };
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            let line = &data[y * row..(y + 1) * row];
            for x in 0..w {
                match (&palette, comps) {
                    (Some((n, table)), _) => {
                        let i = usize::from(sample(line, x)) * n;
                        let get = |k: usize| table.get(i + k).copied().unwrap_or(0);
                        match n {
                            1 => rgb.extend_from_slice(&[get(0); 3]),
                            4 => {
                                let c = color_of(
                                    Space::Cmyk,
                                    &[
                                        get(0) as f32 / 255.0,
                                        get(1) as f32 / 255.0,
                                        get(2) as f32 / 255.0,
                                        get(3) as f32 / 255.0,
                                    ],
                                );
                                rgb.extend_from_slice(&[
                                    (c.r * 255.0) as u8,
                                    (c.g * 255.0) as u8,
                                    (c.b * 255.0) as u8,
                                ]);
                            }
                            _ => rgb.extend_from_slice(&[get(0), get(1), get(2)]),
                        }
                    }
                    (None, 1) => rgb.extend_from_slice(&[sample(line, x); 3]),
                    (None, 4) => {
                        let v: Vec<f32> = (0..4)
                            .map(|k| f32::from(sample(line, x * 4 + k)) / 255.0)
                            .collect();
                        let c = color_of(Space::Cmyk, &v);
                        rgb.extend_from_slice(&[
                            (c.r * 255.0) as u8,
                            (c.g * 255.0) as u8,
                            (c.b * 255.0) as u8,
                        ]);
                    }
                    _ => {
                        rgb.extend_from_slice(&[
                            sample(line, x * 3),
                            sample(line, x * 3 + 1),
                            sample(line, x * 3 + 2),
                        ]);
                    }
                }
            }
        }
        // A soft mask is the picture's opacity.
        let alpha: Option<Vec<u8>> = d
            .get(b"SMask")
            .ok()
            .map(|o| self.deref(o))
            .and_then(|o| o.as_stream().ok())
            .and_then(|m| {
                let mw = m.dict.get(b"Width").ok()?.as_i64().ok()? as usize;
                let mh = m.dict.get(b"Height").ok()?.as_i64().ok()? as usize;
                let bits = m
                    .dict
                    .get(b"BitsPerComponent")
                    .ok()
                    .and_then(|b| b.as_i64().ok())
                    .unwrap_or(8);
                if mw != w || mh != h || bits != 8 {
                    return None;
                }
                let a = m.decompressed_content().ok()?;
                (a.len() >= w * h).then(|| a[..w * h].to_vec())
            });
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
            encoder.set_depth(png::BitDepth::Eight);
            match &alpha {
                Some(a) => {
                    encoder.set_color(png::ColorType::Rgba);
                    let mut rgba = Vec::with_capacity(w * h * 4);
                    for (p, a) in rgb.as_chunks::<3>().0.iter().zip(a) {
                        rgba.extend_from_slice(p);
                        rgba.push(*a);
                    }
                    let mut writer = encoder.write_header().ok()?;
                    writer.write_image_data(&rgba).ok()?;
                }
                None => {
                    encoder.set_color(png::ColorType::Rgb);
                    let mut writer = encoder.write_header().ok()?;
                    writer.write_image_data(&rgb).ok()?;
                }
            }
        }
        ImageData::sniff(png_bytes).map(|i| Graphic::Bitmap(Rc::new(i)))
    }
}

/// A font name without its subset tag, with the face it is drawn with.
fn face_for(base: &str) -> (String, Face) {
    let name = match base.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => rest,
        _ => base,
    };
    let lower = name.to_ascii_lowercase();
    let bold = ["bold", "black", "heavy", "semibold", "demi", ",bd", "-bd"]
        .iter()
        .any(|w| lower.contains(w));
    let italic = ["italic", "oblique", ",it", "-it"]
        .iter()
        .any(|w| lower.contains(w));
    // The family name, without style suffixes: "Arial-BoldMT" is Arial.
    let family = name
        .split([',', '-'])
        .next()
        .unwrap_or(name)
        .trim_end_matches("MT")
        .trim_end_matches("PS")
        .to_string();
    let family = match family.as_str() {
        "TimesNewRomanPS" | "TimesNewRoman" | "Times" => "Times New Roman".to_string(),
        "CourierNewPS" | "CourierNew" => "Courier New".to_string(),
        "ArialMT" => "Arial".to_string(),
        other => {
            // CamelCase names get their spaces back.
            let mut out = String::new();
            for (i, c) in other.chars().enumerate() {
                if i > 0
                    && c.is_ascii_uppercase()
                    && !other[..other.char_indices().nth(i).map_or(0, |x| x.0)]
                        .ends_with(|p: char| p.is_ascii_uppercase())
                {
                    out.push(' ');
                }
                out.push(c);
            }
            out
        }
    };
    let face = Face::new(Family::for_name(&family), bold, italic);
    (family, face)
}

struct Piece {
    x0: f32,
    x1: f32,
    y: f32,
    size: f32,
    text: String,
    font: String,
    face: Face,
    color: Rgba,
}

/// Reads a PDF as pages of placed text, graphics and pictures.
pub fn render(input: &[u8]) -> Result<Canvas> {
    let mut doc = Document::load_mem(input)
        .map_err(|e| ConvertError::Decode(format!("not a readable PDF file: {e}")))?;
    let mut collector = Collector::default();
    let result = if doc.is_encrypted() {
        pdf_extract::output_doc_encrypted(&mut doc, &mut collector, "")
    } else {
        pdf_extract::output_doc(&doc, &mut collector)
    };
    result.map_err(|e| match e {
        OutputError::PdfError(_) if doc.is_encrypted() => {
            ConvertError::Decode("the PDF is protected by a password".into())
        }
        e => ConvertError::Decode(format!("could not read the PDF: {e:?}")),
    })?;
    let files = FontFiles::load();
    let fonts = Fonts::new(&files);
    let mut canvas = Canvas::default();
    let pages = doc.get_pages();
    for (index, (_, page_id)) in pages.iter().enumerate() {
        let Ok(page) = doc.get_dictionary(*page_id) else {
            continue;
        };
        let inherited = |key: &[u8]| -> Option<&Object> {
            let mut dict = page;
            for _ in 0..32 {
                if let Ok(v) = dict.get(key) {
                    return Some(v);
                }
                let parent = dict.get(b"Parent").ok()?.as_reference().ok()?;
                dict = doc.get_dictionary(parent).ok()?;
            }
            None
        };
        let media: Vec<f32> = inherited(b"MediaBox")
            .map(|o| doc.dereference(o).map(|(_, o)| o).unwrap_or(o))
            .and_then(|o| o.as_array().ok())
            .map(|a| a.iter().map(num).collect())
            .filter(|v: &Vec<f32>| v.len() == 4)
            .unwrap_or_else(|| vec![0.0, 0.0, 612.0, 792.0]);
        let (width, height) = ((media[2] - media[0]).abs(), (media[3] - media[1]).abs());
        let empty = Dictionary::new();
        let resources = inherited(b"Resources")
            .map(|o| doc.dereference(o).map(|(_, o)| o).unwrap_or(o))
            .and_then(|o| o.as_dict().ok())
            .unwrap_or(&empty)
            .clone();
        let interp = Interp {
            doc: &doc,
            top: media[3].max(media[1]),
            left: media[0].min(media[2]),
            marks: RefCell::new(Vec::new()),
            shows: Cell::new(0),
            images: RefCell::new(std::collections::HashMap::new()),
            depth: Cell::new(0),
        };
        let content = doc.get_page_content(*page_id).unwrap_or_default();
        let base = State {
            ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            fill: Rgba::BLACK,
            stroke: Rgba::BLACK,
            fill_space: Space::Gray,
            stroke_space: Space::Gray,
            width: 1.0,
            dash: Vec::new(),
            cap: Cap::Butt,
            join: Join::Miter,
            font: String::new(),
            render: 0,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
        };
        interp.run(&content, &resources, &base);
        let words = collector.pages.get(index).cloned().unwrap_or_default();
        let mut items = Vec::new();
        let mut pieces: Vec<Piece> = Vec::new();
        for mark in interp.marks.take() {
            match mark {
                Mark::Graphic(item) => items.push(item),
                Mark::Text(k, style) => {
                    if !style.visible {
                        continue;
                    }
                    let Some(chars) = words.get(k) else { continue };
                    let (font, face) = face_for(&style.font);
                    for c in chars {
                        if !c.x.is_finite() || c.text.is_empty() {
                            continue;
                        }
                        pieces.push(Piece {
                            x0: c.x,
                            x1: c.x + c.advance.max(0.0),
                            y: c.y,
                            size: c.size,
                            text: c.text.clone(),
                            font: font.clone(),
                            face,
                            color: style.color,
                        });
                    }
                }
            }
        }
        items.extend(text_boxes(&fonts, pieces));
        canvas.sheets.push(Sheet {
            width,
            height,
            items,
        });
    }
    if canvas.sheets.is_empty() {
        return Err(ConvertError::Decode("the PDF has no pages".into()));
    }
    Ok(canvas)
}

/// Characters into lines, and lines into boxes of text placed where the page shows them.
fn text_boxes(fonts: &Fonts, mut pieces: Vec<Piece>) -> Vec<Item> {
    // Lines: characters on one baseline, left to right.
    pieces.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
    let mut lines: Vec<Vec<Piece>> = Vec::new();
    for p in pieces {
        match lines.last_mut() {
            Some(line) if (line[0].y - p.y).abs() < line[0].size.min(p.size) * 0.35 => line.push(p),
            _ => lines.push(vec![p]),
        }
    }
    // Segments: a line split where a wide gap separates columns.
    struct Segment {
        x0: f32,
        x1: f32,
        y: f32,
        size: f32,
        runs: Vec<Run>,
    }
    let mut segments: Vec<Segment> = Vec::new();
    for mut line in lines {
        line.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let mut current: Option<Segment> = None;
        let mut last_x1 = f32::MIN;
        for p in line {
            let gap = p.x0 - last_x1;
            let size = p.size;
            if current.is_some() && gap > size * 1.6 {
                segments.push(current.take().unwrap());
            }
            let seg = current.get_or_insert_with(|| Segment {
                x0: p.x0,
                x1: p.x0,
                y: p.y,
                size,
                runs: Vec::new(),
            });
            let mut text = p.text.clone();
            let last_space = seg.runs.last().is_some_and(|r| r.text.ends_with(' '));
            if !seg.runs.is_empty() && gap > size * 0.18 && !last_space && !text.starts_with(' ') {
                text.insert(0, ' ');
            }
            seg.size = seg.size.max(size);
            seg.x1 = seg.x1.max(p.x1);
            last_x1 = last_x1.max(p.x1);
            let font: Rc<str> = Rc::from(p.font.as_str());
            match seg.runs.last_mut() {
                Some(r)
                    if r.face == p.face
                        && (r.size - p.size).abs() < 0.1
                        && r.color == p.color
                        && r.font.as_deref() == Some(&*font) =>
                {
                    r.text.push_str(&text);
                }
                _ => {
                    let mut r = Run::new(text, p.face, p.size, p.color);
                    // Generated names ("Font0", "F1", "T3Font_2") name no real font.
                    let generic = {
                        let f = p.font.trim_start_matches("T3");
                        let core = f.trim_start_matches("Font").trim_start_matches('F');
                        f.is_empty()
                            || core
                                .trim_start_matches('_')
                                .chars()
                                .all(|c| c.is_ascii_digit())
                    };
                    r.font = (!generic).then_some(font);
                    seg.runs.push(r);
                }
            }
        }
        if let Some(s) = current {
            segments.push(s);
        }
    }
    // Blocks: segments one under the other, aligned on the left, in one size, at an even
    // spacing.
    segments.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut used = vec![false; segments.len()];
    let mut out = Vec::new();
    for i in 0..segments.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut block = vec![i];
        let mut gap: Option<f32> = None;
        loop {
            let last = &segments[*block.last().unwrap()];
            let next = (0..segments.len()).find(|&j| {
                !used[j]
                    && segments[j].y > last.y
                    && (segments[j].x0 - segments[block[0]].x0).abs() < 2.0
                    && (segments[j].size - last.size).abs() < 0.6
                    && {
                        let g = segments[j].y - last.y;
                        g > last.size * 0.9
                            && g < last.size * 2.0
                            && gap.is_none_or(|prev| (g - prev).abs() < 1.5)
                    }
            });
            match next {
                Some(j) => {
                    // Nothing else may sit between the two lines.
                    let g = segments[j].y - last.y;
                    gap = Some(g);
                    used[j] = true;
                    block.push(j);
                }
                None => break,
            }
        }
        let first = &segments[block[0]];
        let size = first.size;
        let x0 = block
            .iter()
            .map(|&k| segments[k].x0)
            .fold(f32::MAX, f32::min);
        let x1 = block
            .iter()
            .map(|&k| segments[k].x1)
            .fold(f32::MIN, f32::max);
        let mut runs: Vec<Run> = Vec::new();
        for (n, &k) in block.iter().enumerate() {
            if n > 0 {
                if let Some(last) = runs.last_mut() {
                    last.text.push('\n');
                }
            }
            runs.extend(segments[k].runs.iter().cloned());
        }
        let face = runs.first().map_or(Face::REGULAR, |r| r.face);
        let (ascent, descent) = fonts.metrics(face);
        let natural = (ascent + descent) * size;
        let line = match gap {
            Some(g) => LineSpacing::Exact(g),
            None => LineSpacing::Multiple(1.0),
        };
        // The box starts above the first baseline by the part of the line above it.
        let above = match line {
            LineSpacing::Exact(v) => {
                v - if natural > 0.0 {
                    descent * size * v / natural
                } else {
                    0.0
                }
            }
            _ => ascent * size,
        };
        let height = match line {
            LineSpacing::Exact(v) => v * block.len() as f32,
            _ => natural,
        };
        out.push(Item::Text(Box::new(TextBox {
            transform: canvas::translate(x0, first.y - above),
            width: (x1 - x0) + size * 0.5,
            height,
            wrap: false,
            paragraphs: vec![Para {
                align: Align::Left,
                line,
                runs,
                end_size: size,
                end_face: face,
                ..Para::default()
            }],
            space_above: false,
            ..TextBox::default()
        })));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_names_lose_subsets_and_styles() {
        let (name, face) = face_for("ABCDEF+Arial-BoldMT");
        assert_eq!(name, "Arial");
        assert!(face.bold && !face.italic);
        let (name, face) = face_for("TimesNewRomanPS-ItalicMT");
        assert_eq!(name, "Times New Roman");
        assert!(face.italic && face.family == Family::Serif);
        let (name, _) = face_for("Calibri");
        assert_eq!(name, "Calibri");
    }
}
