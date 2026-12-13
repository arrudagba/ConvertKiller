//! Pages written as PowerPoint slides or Word pages that look the same: every shape,
//! picture and text box placed where it is on the page, as editable DrawingML. Text keeps
//! its fonts, sizes, colours and styles; lines broken by the layout stay broken where they
//! were.

use crate::canvas::{
    self, apply, Affine, Align, Anchor, Canvas, Glyphs, Graphic, Item, LineSpacing, Paint, Para,
    Rgba, Seg, Stroke, TextBox,
};
use crate::fonts::{Face, Family, FontFiles, Fonts};
use crate::ir::ImageData;
use crate::ooxml::escape;
use converter_core::Result;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

const EMU: f32 = 12700.0;

fn emu(v: f32) -> i64 {
    (v * EMU).round() as i64
}

fn font_name(f: Family) -> &'static str {
    match f {
        Family::Sans => "Arial",
        Family::Serif => "Times New Roman",
        Family::Mono => "Courier New",
        Family::Carlito => "Calibri",
        Family::Caladea => "Cambria",
        Family::Emoji => "Segoe UI Emoji",
    }
}

/// A box as Office places it: unrotated top left, size, clockwise rotation and flips.
#[derive(Clone, Copy, Debug)]
struct Placement {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rot: f32,
    flip_h: bool,
    flip_v: bool,
}

/// How a transform places a `w`×`h` box.
fn placement(m: &Affine, w: f32, h: f32) -> Placement {
    let [a, b, c, d, ..] = *m;
    let sx = (a * a + b * b).sqrt();
    let sy = (c * c + d * d).sqrt();
    let det = a * d - b * c;
    let rot = b.atan2(a).to_degrees();
    let (cx, cy) = apply(m, w / 2.0, h / 2.0);
    let (bw, bh) = (w * sx, h * sy);
    let mut rot = rot.rem_euclid(360.0);
    let mut flip_v = det < 0.0;
    let mut flip_h = false;
    // A box turned half a turn and mirrored vertically is mirrored horizontally.
    if flip_v && (rot - 180.0).abs() < 0.5 {
        rot = 0.0;
        flip_v = false;
        flip_h = true;
    }
    if rot.abs() < 0.01 || (360.0 - rot).abs() < 0.01 {
        rot = 0.0;
    }
    Placement {
        x: cx - bw / 2.0,
        y: cy - bh / 2.0,
        w: bw,
        h: bh,
        rot,
        flip_h,
        flip_v,
    }
}

fn xfrm(p: &Placement, prefix: &str) -> String {
    let mut attrs = String::new();
    if p.rot != 0.0 {
        let _ = write!(attrs, " rot=\"{}\"", (p.rot * 60000.0).round() as i64);
    }
    if p.flip_h {
        attrs.push_str(" flipH=\"1\"");
    }
    if p.flip_v {
        attrs.push_str(" flipV=\"1\"");
    }
    format!(
        "<{prefix}:xfrm{attrs}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></{prefix}:xfrm>",
        emu(p.x),
        emu(p.y),
        emu(p.w).max(1),
        emu(p.h).max(1)
    )
}

fn color(c: Rgba) -> String {
    if c.a < 0.999 {
        format!(
            "<a:srgbClr val=\"{}\"><a:alpha val=\"{}\"/></a:srgbClr>",
            c.to_hex(),
            (c.a.clamp(0.0, 1.0) * 100_000.0).round() as i64
        )
    } else {
        format!("<a:srgbClr val=\"{}\"/>", c.to_hex())
    }
}

fn fill_xml(fill: Option<&Paint>, bounds: (f32, f32, f32, f32)) -> String {
    let stops = |s: &[(f32, Rgba)]| -> String {
        s.iter()
            .map(|(p, c)| {
                format!(
                    "<a:gs pos=\"{}\">{}</a:gs>",
                    (p.clamp(0.0, 1.0) * 100_000.0).round() as i64,
                    color(*c)
                )
            })
            .collect()
    };
    match fill {
        None => "<a:noFill/>".into(),
        Some(Paint::Solid(c)) => format!("<a:solidFill>{}</a:solidFill>", color(*c)),
        Some(Paint::Linear { from, to, stops: s }) => {
            let ang = (to.1 - from.1)
                .atan2(to.0 - from.0)
                .to_degrees()
                .rem_euclid(360.0);
            format!(
                "<a:gradFill rotWithShape=\"1\"><a:gsLst>{}</a:gsLst><a:lin ang=\"{}\" scaled=\"0\"/></a:gradFill>",
                stops(s),
                (ang * 60000.0).round() as i64
            )
        }
        Some(Paint::Radial {
            center, stops: s, ..
        }) => {
            let (x0, y0, x1, y1) = bounds;
            let fx = if x1 > x0 {
                (center.0 - x0) / (x1 - x0)
            } else {
                0.5
            };
            let fy = if y1 > y0 {
                (center.1 - y0) / (y1 - y0)
            } else {
                0.5
            };
            let p = |v: f32| (v.clamp(0.0, 1.0) * 100_000.0).round() as i64;
            format!(
                "<a:gradFill rotWithShape=\"1\"><a:gsLst>{}</a:gsLst><a:path path=\"circle\"><a:fillToRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/></a:path></a:gradFill>",
                stops(s),
                p(fx),
                p(fy),
                p(1.0 - fx),
                p(1.0 - fy)
            )
        }
    }
}

fn line_xml(stroke: Option<&Stroke>) -> String {
    let Some(s) = stroke else {
        return "<a:ln><a:noFill/></a:ln>".into();
    };
    let cap = match s.cap {
        canvas::Cap::Round => " cap=\"rnd\"",
        canvas::Cap::Square => " cap=\"sq\"",
        canvas::Cap::Butt => " cap=\"flat\"",
    };
    let dash = if s.dash.len() >= 2 && s.width > 0.0 {
        let pairs: String = s
            .dash
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| {
                format!(
                    "<a:ds d=\"{}\" sp=\"{}\"/>",
                    (c[0] / s.width * 100_000.0).round() as i64,
                    (c[1] / s.width * 100_000.0).round() as i64
                )
            })
            .collect();
        format!("<a:custDash>{pairs}</a:custDash>")
    } else {
        String::new()
    };
    let join = match s.join {
        canvas::Join::Round => "<a:round/>",
        canvas::Join::Bevel => "<a:bevel/>",
        canvas::Join::Miter => "<a:miter lim=\"800000\"/>",
    };
    format!(
        "<a:ln w=\"{}\"{cap}><a:solidFill>{}</a:solidFill>{dash}{join}</a:ln>",
        emu(s.width).max(1),
        color(s.color)
    )
}

fn bounds(path: &[Seg]) -> (f32, f32, f32, f32) {
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut add = |x: f32, y: f32| {
        b.0 = b.0.min(x);
        b.1 = b.1.min(y);
        b.2 = b.2.max(x);
        b.3 = b.3.max(y);
    };
    for s in path {
        match *s {
            Seg::Move(x, y) | Seg::Line(x, y) => add(x, y),
            Seg::Cubic(x1, y1, x2, y2, x, y) => {
                add(x1, y1);
                add(x2, y2);
                add(x, y);
            }
            Seg::Close => {}
        }
    }
    if b.0 > b.2 {
        (0.0, 0.0, 0.0, 0.0)
    } else {
        b
    }
}

/// Shape properties for a path drawn on the page: its box and outline relative to it.
fn path_sp_pr(path: &[Seg], fill: Option<&Paint>, stroke: Option<&Stroke>, prefix: &str) -> String {
    let b = bounds(path);
    let (w, h) = ((b.2 - b.0).max(0.01), (b.3 - b.1).max(0.01));
    let p = |x: f32, y: f32| format!("<a:pt x=\"{}\" y=\"{}\"/>", emu(x - b.0), emu(y - b.1));
    let mut d = String::new();
    for s in path {
        match *s {
            Seg::Move(x, y) => {
                let _ = write!(d, "<a:moveTo>{}</a:moveTo>", p(x, y));
            }
            Seg::Line(x, y) => {
                let _ = write!(d, "<a:lnTo>{}</a:lnTo>", p(x, y));
            }
            Seg::Cubic(x1, y1, x2, y2, x, y) => {
                let _ = write!(
                    d,
                    "<a:cubicBezTo>{}{}{}</a:cubicBezTo>",
                    p(x1, y1),
                    p(x2, y2),
                    p(x, y)
                );
            }
            Seg::Close => d.push_str("<a:close/>"),
        }
    }
    let place = Placement {
        x: b.0,
        y: b.1,
        w,
        h,
        rot: 0.0,
        flip_h: false,
        flip_v: false,
    };
    let filled = if fill.is_some() { "" } else { " fill=\"none\"" };
    format!(
        "{}<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l=\"l\" t=\"t\" r=\"r\" b=\"b\"/>\
         <a:pathLst><a:path w=\"{}\" h=\"{}\"{filled}>{d}</a:path></a:pathLst></a:custGeom>{}{}",
        xfrm(&place, prefix),
        emu(w).max(1),
        emu(h).max(1),
        fill_xml(fill, b),
        line_xml(stroke)
    )
}

/// Items with groups opened: Office gets each shape on its own.
fn flatten(items: &[Item], out: &mut Vec<Item>) {
    for item in items {
        match item {
            Item::Group { items, .. } => flatten(items, out),
            other => out.push(other.clone()),
        }
    }
}

/// A run of text with one style, as both writers need it.
#[derive(Clone, Debug)]
struct Span {
    text: String,
    face: Face,
    size: f32,
    color: Rgba,
    underline: bool,
    strike: bool,
    highlight: Option<Rgba>,
    rise: f32,
    spacing: f32,
    link: Option<String>,
    font: Option<Rc<str>>,
}

impl Span {
    fn font_name(&self) -> String {
        self.font
            .as_deref()
            .filter(|f| !f.is_empty())
            .unwrap_or(font_name(self.face.family))
            .to_string()
    }
}

/// A paragraph as written: alignment, indents, spacing and its lines of spans.
#[derive(Clone, Debug)]
struct OutPara {
    align: Align,
    left: f32,
    right: f32,
    first: f32,
    line: LineSpacing,
    before: f32,
    after: f32,
    /// Lines, each a list of spans; lines after the first follow a line break.
    lines: Vec<Vec<Span>>,
    end_size: f32,
}

fn span_of(g: &Glyphs) -> Span {
    Span {
        text: g.text.clone(),
        face: g.face,
        size: g.size,
        color: g.color,
        underline: g.underline,
        strike: g.strike,
        highlight: g.highlight,
        rise: g.rise,
        spacing: g.spacing,
        link: g.link.clone().filter(|l| !l.starts_with('#')),
        font: g.font.clone(),
    }
}

/// The paragraphs of a text box with its lines as laid out, so they break where they
/// did on the page.
fn frozen(fonts: &Fonts, tb: &TextBox) -> Vec<OutPara> {
    let laid = canvas::layout(fonts, tb);
    let (start, end) = tb.lines.unwrap_or((0, laid.lines.len()));
    let end = end.min(laid.lines.len());
    let mut out: Vec<(usize, OutPara)> = Vec::new();
    for (i, line) in laid.lines.iter().enumerate().take(end).skip(start) {
        let para = &tb.paragraphs[line.para];
        // Spans in order; gaps (tabs, indents of later pieces) become spaces' worth.
        let mut spans: Vec<Span> = Vec::new();
        for g in &line.pieces {
            if g.image.is_some() {
                continue;
            }
            let s = span_of(g);
            match spans.last_mut() {
                Some(last)
                    if last.face == s.face
                        && last.size == s.size
                        && last.color == s.color
                        && last.underline == s.underline
                        && last.strike == s.strike
                        && last.highlight == s.highlight
                        && last.rise == s.rise
                        && last.link == s.link
                        && last.font == s.font =>
                {
                    last.text.push_str(&s.text);
                }
                _ => spans.push(s),
            }
        }
        let first_line_of_para = i == 0 || laid.lines[i - 1].para != line.para;
        let start_x = line.pieces.first().map_or(para.left, |g| g.x);
        match out.last_mut() {
            Some((p, op)) if *p == line.para => op.lines.push(spans),
            _ => {
                let indent = if first_line_of_para {
                    start_x - para.left
                } else {
                    0.0
                };
                out.push((
                    line.para,
                    OutPara {
                        align: if para.align == Align::Justify {
                            Align::Left
                        } else {
                            para.align
                        },
                        left: para.left,
                        right: para.right,
                        first: if matches!(para.align, Align::Left | Align::Justify) {
                            indent
                        } else {
                            para.first
                        },
                        line: para.line,
                        before: line.before,
                        after: 0.0,
                        lines: vec![spans],
                        end_size: para.end_size * tb.font_scale,
                    },
                ));
            }
        }
        if let Some((_, op)) = out.last_mut() {
            op.after = line.after;
        }
    }
    out.into_iter().map(|(_, p)| p).collect()
}

/// Paragraphs that keep wrapping in the reader's application.
fn flowing(tb: &TextBox) -> Vec<OutPara> {
    tb.paragraphs
        .iter()
        .map(|p: &Para| {
            let mut spans: Vec<Span> = Vec::new();
            if let Some(b) = &p.bullet {
                spans.push(Span {
                    text: format!("{}\t", b.text),
                    face: b.face,
                    size: b.size * tb.font_scale,
                    color: b.color,
                    underline: false,
                    strike: false,
                    highlight: None,
                    rise: 0.0,
                    spacing: 0.0,
                    link: None,
                    font: None,
                });
            }
            let mut lines = vec![];
            let mut current = spans;
            for r in &p.runs {
                for (i, piece) in r.text.split(['\n', '\u{b}']).enumerate() {
                    if i > 0 {
                        lines.push(std::mem::take(&mut current));
                    }
                    if !piece.is_empty() {
                        current.push(Span {
                            text: piece.to_string(),
                            face: r.face,
                            size: r.size * tb.font_scale,
                            color: r.color,
                            underline: r.underline,
                            strike: r.strike,
                            highlight: r.highlight,
                            rise: r.rise * tb.font_scale,
                            spacing: r.spacing,
                            link: r.link.clone().filter(|l| !l.starts_with('#')),
                            font: r.font.clone(),
                        });
                    }
                }
            }
            lines.push(current);
            let space = |s: canvas::Spacing| match s {
                canvas::Spacing::Points(v) => v,
                canvas::Spacing::Lines(l) => l * p.end_size * 1.2,
            };
            OutPara {
                align: p.align,
                left: p.left,
                right: p.right,
                first: p.first,
                line: match p.line {
                    LineSpacing::Multiple(m) => {
                        LineSpacing::Multiple((m - tb.line_reduction).max(0.1))
                    }
                    other => other,
                },
                before: space(p.before),
                after: space(p.after),
                lines,
                end_size: p.end_size * tb.font_scale,
            }
        })
        .collect()
}

/// Where pictures go in the package, named once each.
#[derive(Default)]
struct Media {
    parts: Vec<(String, Vec<u8>)>,
    names: HashMap<*const ImageData, String>,
}

impl Media {
    fn add(&mut self, data: &Rc<ImageData>, folder: &str) -> String {
        let key = Rc::as_ptr(data);
        if let Some(n) = self.names.get(&key) {
            return n.clone();
        }
        let name = format!("image{}.{}", self.parts.len() + 1, data.kind.extension());
        self.parts
            .push((format!("{folder}/{name}"), data.bytes.clone()));
        self.names.insert(key, name.clone());
        name
    }
}

/// Relationships of one part, numbered after the ones it starts with.
struct Rels {
    xml: String,
    next: usize,
    links: HashMap<String, String>,
}

impl Rels {
    fn new(first: usize) -> Rels {
        Rels {
            xml: String::new(),
            next: first,
            links: HashMap::new(),
        }
    }

    fn image(&mut self, target: &str) -> String {
        let id = format!("rId{}", self.next);
        self.next += 1;
        let _ = write!(
            self.xml,
            "<Relationship Id=\"{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"{target}\"/>"
        );
        id
    }

    fn link(&mut self, url: &str) -> String {
        if let Some(id) = self.links.get(url) {
            return id.clone();
        }
        let id = format!("rId{}", self.next);
        self.next += 1;
        let _ = write!(
            self.xml,
            "<Relationship Id=\"{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>",
            escape(url)
        );
        self.links.insert(url.to_string(), id.clone());
        id
    }
}

/// Crop of a picture from its clip: the part of the unit square inside the clip's box.
fn crop(transform: &Affine, clip: Option<&Vec<Seg>>) -> ([f32; 4], Affine) {
    let Some(clip) = clip else {
        return ([0.0; 4], *transform);
    };
    let b = bounds(clip);
    let p = placement(transform, 1.0, 1.0);
    if p.rot != 0.0 || p.w <= 0.0 || p.h <= 0.0 {
        return ([0.0; 4], *transform);
    }
    let l = ((b.0 - p.x) / p.w).clamp(0.0, 1.0);
    let t = ((b.1 - p.y) / p.h).clamp(0.0, 1.0);
    let r = ((p.x + p.w - b.2) / p.w).clamp(0.0, 1.0);
    let bt = ((p.y + p.h - b.3) / p.h).clamp(0.0, 1.0);
    if l + r >= 0.999 || t + bt >= 0.999 {
        return ([0.0; 4], *transform);
    }
    let visible = [
        p.w * (1.0 - l - r),
        0.0,
        0.0,
        p.h * (1.0 - t - bt),
        p.x + l * p.w,
        p.y + t * p.h,
    ];
    let visible = if p.flip_h || p.flip_v {
        let mut v = visible;
        if p.flip_h {
            v[0] = -v[0];
            v[4] += p.w * (1.0 - l - r);
        }
        if p.flip_v {
            v[3] = -v[3];
            v[5] += p.h * (1.0 - t - bt);
        }
        v
    } else {
        visible
    };
    ([l, t, r, bt], visible)
}

fn src_rect(c: [f32; 4]) -> String {
    if c.iter().all(|v| *v < 1e-4) {
        return "<a:srcRect/>".into();
    }
    let p = |v: f32| (v * 100_000.0).round() as i64;
    format!(
        "<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>",
        p(c[0]),
        p(c[1]),
        p(c[2]),
        p(c[3])
    )
}

// ---- PowerPoint ----

fn run_props_pptx(s: &Span, rels: &mut Rels) -> String {
    let mut a = format!(
        "<a:rPr lang=\"pt-BR\" sz=\"{}\"",
        (s.size * 100.0).round().max(100.0) as i64
    );
    if s.face.bold {
        a.push_str(" b=\"1\"");
    }
    if s.face.italic {
        a.push_str(" i=\"1\"");
    }
    if s.underline {
        a.push_str(" u=\"sng\"");
    }
    if s.strike {
        a.push_str(" strike=\"sngStrike\"");
    }
    if s.rise.abs() > 0.1 && s.size > 0.0 {
        let _ = write!(
            a,
            " baseline=\"{}\"",
            (s.rise / (s.size / 0.67) * 100_000.0).round() as i64
        );
    }
    if s.spacing.abs() > 0.01 {
        let _ = write!(a, " spc=\"{}\"", (s.spacing * 100.0).round() as i64);
    }
    a.push_str(" dirty=\"0\">");
    let _ = write!(a, "<a:solidFill>{}</a:solidFill>", color(s.color));
    if let Some(h) = s.highlight {
        let _ = write!(a, "<a:highlight>{}</a:highlight>", color(h));
    }
    let name = escape(&s.font_name());
    let _ = write!(
        a,
        "<a:latin typeface=\"{name}\"/><a:cs typeface=\"{name}\"/>"
    );
    if let Some(url) = &s.link {
        let id = rels.link(url);
        let _ = write!(a, "<a:hlinkClick r:id=\"{id}\"/>");
    }
    a.push_str("</a:rPr>");
    a
}

fn paragraphs_pptx(paras: &[OutPara], rels: &mut Rels) -> String {
    let mut out = String::new();
    for p in paras {
        let algn = match p.align {
            Align::Center => "ctr",
            Align::Right => "r",
            Align::Justify => "just",
            Align::Left => "l",
        };
        let _ = write!(
            out,
            "<a:p><a:pPr marL=\"{}\" marR=\"{}\" indent=\"{}\" algn=\"{algn}\">",
            emu(p.left.max(0.0)),
            emu(p.right.max(0.0)),
            emu(p.first)
        );
        match p.line {
            LineSpacing::Multiple(m) => {
                let _ = write!(
                    out,
                    "<a:lnSpc><a:spcPct val=\"{}\"/></a:lnSpc>",
                    (m * 100_000.0).round() as i64
                );
            }
            LineSpacing::Exact(v) | LineSpacing::AtLeast(v) => {
                let _ = write!(
                    out,
                    "<a:lnSpc><a:spcPts val=\"{}\"/></a:lnSpc>",
                    (v * 100.0).round() as i64
                );
            }
        }
        let _ = write!(
            out,
            "<a:spcBef><a:spcPts val=\"{}\"/></a:spcBef><a:spcAft><a:spcPts val=\"{}\"/></a:spcAft><a:buNone/></a:pPr>",
            (p.before * 100.0).round() as i64,
            (p.after * 100.0).round() as i64
        );
        for (i, line) in p.lines.iter().enumerate() {
            if i > 0 {
                let size = line.first().map_or(p.end_size, |s| s.size);
                let _ = write!(
                    out,
                    "<a:br><a:rPr lang=\"pt-BR\" sz=\"{}\" dirty=\"0\"/></a:br>",
                    (size * 100.0).round().max(100.0) as i64
                );
            }
            for s in line {
                let _ = write!(
                    out,
                    "<a:r>{}<a:t>{}</a:t></a:r>",
                    run_props_pptx(s, rels),
                    escape(&s.text)
                );
            }
        }
        let _ = write!(
            out,
            "<a:endParaRPr lang=\"pt-BR\" sz=\"{}\" dirty=\"0\"/></a:p>",
            (p.end_size * 100.0).round().max(100.0) as i64
        );
    }
    if out.is_empty() {
        out.push_str("<a:p><a:endParaRPr lang=\"pt-BR\" dirty=\"0\"/></a:p>");
    }
    out
}

fn body_pr(tb: &TextBox, wrap: bool) -> String {
    let anchor = match tb.anchor {
        Anchor::Top => "t",
        Anchor::Middle => "ctr",
        Anchor::Bottom => "b",
    };
    format!(
        "wrap=\"{}\" lIns=\"{}\" tIns=\"{}\" rIns=\"{}\" bIns=\"{}\" anchor=\"{anchor}\" rtlCol=\"0\"",
        if wrap { "square" } else { "none" },
        emu(tb.insets[0]),
        emu(tb.insets[1]),
        emu(tb.insets[2]),
        emu(tb.insets[3])
    )
}

/// Writes a canvas as a presentation, a slide per sheet.
pub fn write_pptx(canvas: &Canvas) -> Result<Vec<u8>> {
    let files = FontFiles::load();
    let fonts = Fonts::new(&files);
    let mut media = Media::default();
    let mut slides = Vec::new();
    let size = canvas
        .sheets
        .first()
        .map_or((960.0, 540.0), |s| (s.width, s.height));
    for sheet in &canvas.sheets {
        let mut rels = Rels::new(2);
        let mut shapes = String::new();
        let mut id = 2;
        let mut items = Vec::new();
        flatten(&sheet.items, &mut items);
        // Sheets of another size are scaled to the presentation's.
        let k = (size.0 / sheet.width.max(1.0)).min(size.1 / sheet.height.max(1.0));
        let fit = canvas::scale(k, k);
        for item in items {
            let item = if (k - 1.0).abs() > 1e-3 {
                canvas::transform_item(item, &fit)
            } else {
                item
            };
            id += 1;
            match &item {
                Item::Path { path, fill, stroke } => {
                    if path.is_empty() {
                        continue;
                    }
                    let _ = write!(
                        shapes,
                        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Shape {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}</p:spPr></p:sp>",
                        path_sp_pr(path, fill.as_ref(), stroke.as_ref(), "a")
                    );
                }
                Item::Image {
                    data,
                    transform,
                    clip,
                    alpha,
                } => {
                    let (c, visible) = crop(transform, clip.as_ref());
                    let p = placement(&visible, 1.0, 1.0);
                    let name = media.add(data, "ppt/media");
                    let rid = rels.image(&format!("../media/{name}"));
                    let alpha = if *alpha < 0.999 {
                        format!(
                            "<a:alphaModFix amt=\"{}\"/>",
                            (alpha * 100_000.0).round() as i64
                        )
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        shapes,
                        "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"Picture {id}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>\
                         <p:blipFill><a:blip r:embed=\"{rid}\">{alpha}</a:blip>{}<a:stretch><a:fillRect/></a:stretch></p:blipFill>\
                         <p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
                        src_rect(c),
                        xfrm(&p, "a")
                    );
                }
                Item::Text(tb) => {
                    let wrap = tb.lines.is_none() && tb.wrap;
                    let paras = if wrap {
                        flowing(tb)
                    } else {
                        frozen(&fonts, tb)
                    };
                    let p = placement(&tb.transform, tb.width, tb.height.max(1.0));
                    let body = paragraphs_pptx(&paras, &mut rels);
                    let _ = write!(
                        shapes,
                        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Text {id}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr>\
                         <p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>\
                         <p:txBody><a:bodyPr {}><a:noAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>",
                        xfrm(&p, "a"),
                        body_pr(tb, wrap)
                    );
                    // Pictures in lines of text go over the box.
                    for g in inline_pictures(&fonts, tb) {
                        shapes.push_str(&picture_pptx(&g, &mut media, &mut rels, &mut id));
                    }
                }
                Item::Link { rect, url } => {
                    let rid = rels.link(url);
                    let p = Placement {
                        x: rect[0],
                        y: rect[1],
                        w: rect[2] - rect[0],
                        h: rect[3] - rect[1],
                        rot: 0.0,
                        flip_h: false,
                        flip_v: false,
                    };
                    let _ = write!(
                        shapes,
                        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Link {id}\"><a:hlinkClick r:id=\"{rid}\"/></p:cNvPr><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
                         <p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
                        xfrm(&p, "a")
                    );
                }
                Item::Group { .. } => {}
            }
        }
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">\
             <p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
             <p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>\
             {shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
        );
        let mut all_rels = String::from(
            "<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>",
        );
        all_rels.push_str(&rels.xml);
        slides.push((xml, all_rels));
    }
    if slides.is_empty() {
        return Err(converter_core::ConvertError::Decode(
            "the document has no pages".into(),
        ));
    }
    crate::pptx::package(
        slides,
        media.parts,
        (emu(size.0), emu(size.1)),
        canvas.title.as_deref().unwrap_or(""),
    )
}

/// A picture sitting in a line of text, placed on the page.
struct Placed {
    graphic: Graphic,
    transform: Affine,
}

fn inline_pictures(fonts: &Fonts, tb: &TextBox) -> Vec<Placed> {
    if !tb
        .paragraphs
        .iter()
        .any(|p| p.runs.iter().any(|r| r.image.is_some()))
    {
        return Vec::new();
    }
    let laid = canvas::layout(fonts, tb);
    let (start, end) = tb.lines.unwrap_or((0, laid.lines.len()));
    let end = end.min(laid.lines.len());
    if start >= end {
        return Vec::new();
    }
    let shown = &laid.lines[start..end];
    let first_top = shown[0].top - if start > 0 { 0.0 } else { shown[0].before };
    let last = &shown[shown.len() - 1];
    let height = last.top + last.height - first_top;
    let offset = canvas::text_top(
        tb,
        if tb.lines.is_some() {
            height
        } else {
            laid.height
        },
    ) - if tb.lines.is_some() { first_top } else { 0.0 };
    let mut out = Vec::new();
    for line in shown {
        for g in &line.pieces {
            if let Some((graphic, w, h)) = &g.image {
                let x = tb.insets[0] + g.x;
                let y = offset + line.baseline - g.rise - h;
                out.push(Placed {
                    graphic: graphic.clone(),
                    transform: canvas::compose(&tb.transform, &[*w, 0.0, 0.0, *h, x, y]),
                });
            }
        }
    }
    out
}

fn picture_pptx(p: &Placed, media: &mut Media, rels: &mut Rels, id: &mut usize) -> String {
    let mut out = String::new();
    let mut items = Vec::new();
    flatten(&[p.graphic.place(p.transform, None, 1.0)], &mut items);
    for item in items {
        *id += 1;
        let id = *id;
        match &item {
            Item::Image {
                data, transform, ..
            } => {
                let pl = placement(transform, 1.0, 1.0);
                let name = media.add(data, "ppt/media");
                let rid = rels.image(&format!("../media/{name}"));
                let _ = write!(
                    out,
                    "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"Picture {id}\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>\
                     <p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>\
                     <p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
                    xfrm(&pl, "a")
                );
            }
            Item::Path { path, fill, stroke } => {
                let _ = write!(
                    out,
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Shape {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}</p:spPr></p:sp>",
                    path_sp_pr(path, fill.as_ref(), stroke.as_ref(), "a")
                );
            }
            Item::Text(tb) => {
                let paras = frozen_or_flowing(tb);
                let pl = placement(&tb.transform, tb.width, tb.height.max(1.0));
                let body = paragraphs_pptx(&paras, rels);
                let _ = write!(
                    out,
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Text {id}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr>\
                     <p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>\
                     <p:txBody><a:bodyPr {}><a:noAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>",
                    xfrm(&pl, "a"),
                    body_pr(tb, false)
                );
            }
            _ => {}
        }
    }
    out
}

fn frozen_or_flowing(tb: &TextBox) -> Vec<OutPara> {
    if tb.lines.is_none() && tb.wrap {
        flowing(tb)
    } else {
        let files = FontFiles::load();
        let fonts = Fonts::new(&files);
        frozen(&fonts, tb)
    }
}

// ---- Word ----

fn run_props_docx(s: &Span) -> String {
    let name = escape(&s.font_name());
    let mut r = format!("<w:rPr><w:rFonts w:ascii=\"{name}\" w:hAnsi=\"{name}\" w:cs=\"{name}\"/>");
    if s.face.bold {
        r.push_str("<w:b/><w:bCs/>");
    }
    if s.face.italic {
        r.push_str("<w:i/><w:iCs/>");
    }
    if s.strike {
        r.push_str("<w:strike/>");
    }
    let _ = write!(r, "<w:color w:val=\"{}\"/>", s.color.to_hex());
    if s.spacing.abs() > 0.01 {
        let _ = write!(
            r,
            "<w:spacing w:val=\"{}\"/>",
            (s.spacing * 20.0).round() as i64
        );
    }
    if s.rise.abs() > 0.1 {
        let _ = write!(
            r,
            "<w:position w:val=\"{}\"/>",
            (s.rise * 2.0).round() as i64
        );
    }
    let half = (s.size * 2.0).round().max(2.0) as i64;
    let _ = write!(r, "<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>");
    if let Some(h) = s.highlight {
        let _ = write!(
            r,
            "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
            h.to_hex()
        );
    }
    if s.underline {
        r.push_str("<w:u w:val=\"single\"/>");
    }
    r.push_str("</w:rPr>");
    r
}

fn text_docx(text: &str) -> String {
    let mut out = String::new();
    for (i, part) in text.split('\t').enumerate() {
        if i > 0 {
            out.push_str("<w:tab/>");
        }
        if !part.is_empty() {
            let _ = write!(out, "<w:t xml:space=\"preserve\">{}</w:t>", escape(part));
        }
    }
    out
}

fn paragraphs_docx(paras: &[OutPara], rels: &mut Rels) -> String {
    let mut out = String::new();
    for p in paras {
        let jc = match p.align {
            Align::Center => "center",
            Align::Right => "right",
            Align::Justify => "both",
            Align::Left => "left",
        };
        let (rule, line) = match p.line {
            LineSpacing::Multiple(m) => ("auto", (m * 240.0).round() as i64),
            LineSpacing::Exact(v) => ("exact", (v * 20.0).round() as i64),
            LineSpacing::AtLeast(v) => ("atLeast", (v * 20.0).round() as i64),
        };
        let indent = if p.first < 0.0 {
            format!("w:hanging=\"{}\"", (-p.first * 20.0).round() as i64)
        } else {
            format!("w:firstLine=\"{}\"", (p.first * 20.0).round() as i64)
        };
        let _ = write!(
            out,
            "<w:p><w:pPr><w:spacing w:before=\"{}\" w:after=\"{}\" w:line=\"{line}\" w:lineRule=\"{rule}\"/>\
             <w:ind w:left=\"{}\" w:right=\"{}\" {indent}/><w:jc w:val=\"{jc}\"/>\
             <w:rPr><w:sz w:val=\"{}\"/></w:rPr></w:pPr>",
            (p.before * 20.0).round() as i64,
            (p.after * 20.0).round() as i64,
            (p.left.max(0.0) * 20.0).round() as i64,
            (p.right.max(0.0) * 20.0).round() as i64,
            (p.end_size * 2.0).round().max(2.0) as i64
        );
        for (i, line) in p.lines.iter().enumerate() {
            if i > 0 {
                out.push_str("<w:r><w:br/></w:r>");
            }
            for s in line {
                let run = format!("<w:r>{}{}</w:r>", run_props_docx(s), text_docx(&s.text));
                match &s.link {
                    Some(url) => {
                        let id = rels.link(url);
                        let _ = write!(out, "<w:hyperlink r:id=\"{id}\">{run}</w:hyperlink>");
                    }
                    None => out.push_str(&run),
                }
            }
        }
        out.push_str("</w:p>");
    }
    if out.is_empty() {
        out.push_str("<w:p/>");
    }
    out
}

struct Anchors {
    out: String,
    id: usize,
}

impl Anchors {
    fn anchor(&mut self, p: &Placement, graphic: &str, text_box: bool) {
        self.id += 1;
        let id = self.id;
        let _ = text_box;
        let _ = write!(
            self.out,
            "<w:r><w:drawing><wp:anchor distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\" simplePos=\"0\" relativeHeight=\"{}\" behindDoc=\"0\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"1\">\
             <wp:simplePos x=\"0\" y=\"0\"/><wp:positionH relativeFrom=\"page\"><wp:posOffset>{}</wp:posOffset></wp:positionH>\
             <wp:positionV relativeFrom=\"page\"><wp:posOffset>{}</wp:posOffset></wp:positionV>\
             <wp:extent cx=\"{}\" cy=\"{}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:wrapNone/>\
             <wp:docPr id=\"{id}\" name=\"Shape {id}\"/><wp:cNvGraphicFramePr/>\
             <a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">{graphic}</a:graphic></wp:anchor></w:drawing></w:r>",
            1000 + id,
            emu(p.x),
            emu(p.y),
            emu(p.w).max(1),
            emu(p.h).max(1)
        );
    }

    fn picture(
        &mut self,
        data: &Rc<ImageData>,
        transform: &Affine,
        clip: Option<&Vec<Seg>>,
        media: &mut Media,
        rels: &mut Rels,
    ) {
        let (c, visible) = crop(transform, clip);
        let p = placement(&visible, 1.0, 1.0);
        let name = media.add(data, "word/media");
        let rid = rels.image(&format!("media/{name}"));
        let local = Placement {
            x: 0.0,
            y: 0.0,
            ..p
        };
        let graphic = format!(
            "<a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
             <pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{}\" name=\"{name}\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill><a:blip r:embed=\"{rid}\"/>{}<a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
             <pic:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData>",
            self.id + 1,
            src_rect(c),
            xfrm(&local, "a")
        );
        self.anchor(&p, &graphic, false);
    }

    fn shape(&mut self, path: &[Seg], fill: Option<&Paint>, stroke: Option<&Stroke>) {
        let b = bounds(path);
        let p = Placement {
            x: b.0,
            y: b.1,
            w: (b.2 - b.0).max(0.01),
            h: (b.3 - b.1).max(0.01),
            rot: 0.0,
            flip_h: false,
            flip_v: false,
        };
        // The shape's outline relative to its own box.
        let local: Vec<Seg> = canvas::transform_path(path, &canvas::translate(-b.0, -b.1));
        let sp = path_sp_pr(&local, fill, stroke, "a");
        let graphic = format!(
            "<a:graphicData uri=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\">\
             <wps:wsp><wps:cNvSpPr/><wps:spPr>{sp}</wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData>"
        );
        self.anchor(&p, &graphic, false);
    }

    fn text(&mut self, tb: &TextBox, paras: &[OutPara], rels: &mut Rels, wrap: bool) {
        let p = placement(&tb.transform, tb.width, tb.height.max(1.0));
        let local = Placement {
            x: 0.0,
            y: 0.0,
            ..p
        };
        let content = paragraphs_docx(paras, rels);
        let graphic = format!(
            "<a:graphicData uri=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\">\
             <wps:wsp><wps:cNvSpPr txBox=\"1\"/><wps:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></wps:spPr>\
             <wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx><wps:bodyPr {}><a:noAutofit/></wps:bodyPr></wps:wsp></a:graphicData>",
            xfrm(&local, "a"),
            body_pr(tb, wrap)
        );
        self.anchor(&p, &graphic, true);
    }
}

/// Writes a canvas as a Word document: a page per sheet, everything placed on it.
pub fn write_docx(canvas: &Canvas) -> Result<Vec<u8>> {
    let files = FontFiles::load();
    let fonts = Fonts::new(&files);
    let mut media = Media::default();
    let mut rels = Rels::new(10);
    let mut body = String::new();
    let mut anchors = Anchors {
        out: String::new(),
        id: 0,
    };
    let count = canvas.sheets.len();
    for (n, sheet) in canvas.sheets.iter().enumerate() {
        anchors.out.clear();
        let mut items = Vec::new();
        flatten(&sheet.items, &mut items);
        for item in &items {
            match item {
                Item::Path { path, fill, stroke } if !path.is_empty() => {
                    anchors.shape(path, fill.as_ref(), stroke.as_ref())
                }
                Item::Image {
                    data,
                    transform,
                    clip,
                    ..
                } => anchors.picture(data, transform, clip.as_ref(), &mut media, &mut rels),
                Item::Text(tb) => {
                    let wrap = tb.lines.is_none() && tb.wrap;
                    let paras = if wrap {
                        flowing(tb)
                    } else {
                        frozen(&fonts, tb)
                    };
                    anchors.text(tb, &paras, &mut rels, wrap);
                    for placed in inline_pictures(&fonts, tb) {
                        let mut inner = Vec::new();
                        flatten(
                            &[placed.graphic.place(placed.transform, None, 1.0)],
                            &mut inner,
                        );
                        for i in inner {
                            match &i {
                                Item::Image {
                                    data, transform, ..
                                } => anchors.picture(data, transform, None, &mut media, &mut rels),
                                Item::Path { path, fill, stroke } => {
                                    anchors.shape(path, fill.as_ref(), stroke.as_ref())
                                }
                                Item::Text(t) => {
                                    let paras = frozen_or_flowing(t);
                                    anchors.text(t, &paras, &mut rels, false);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let sect = format!(
            "<w:sectPr><w:pgSz w:w=\"{}\" w:h=\"{}\"{}/><w:pgMar w:top=\"0\" w:right=\"0\" w:bottom=\"0\" w:left=\"0\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/></w:sectPr>",
            (sheet.width * 20.0).round() as i64,
            (sheet.height * 20.0).round() as i64,
            if sheet.width > sheet.height { " w:orient=\"landscape\"" } else { "" }
        );
        // A tiny paragraph holds the page's drawings; each page is a section of its size.
        let para_props = "<w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/><w:rPr><w:sz w:val=\"2\"/></w:rPr>";
        if n + 1 < count {
            let _ = write!(
                body,
                "<w:p><w:pPr>{para_props}{sect}</w:pPr>{}</w:p>",
                anchors.out
            );
        } else {
            let _ = write!(
                body,
                "<w:p><w:pPr>{para_props}</w:pPr>{}</w:p>{sect}",
                anchors.out
            );
        }
    }
    if count == 0 {
        body.push_str("<w:p/><w:sectPr/>");
    }
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
         xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
         xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
         xmlns:wps=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\" \
         xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" mc:Ignorable=\"wps\">\
         <w:body>{body}</w:body></w:document>"
    );
    crate::docx::package(
        document,
        rels.xml,
        media.parts,
        canvas.title.as_deref().unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{rect_path, Run, Sheet};

    fn sample() -> Canvas {
        let tb = TextBox {
            transform: canvas::translate(20.0, 30.0),
            width: 200.0,
            height: 40.0,
            paragraphs: vec![Para {
                runs: vec![Run::new(
                    "Olá & adeus",
                    Face::new(Family::Carlito, true, false),
                    14.0,
                    Rgba::hex(0xC00000),
                )],
                end_size: 14.0,
                ..Para::default()
            }],
            ..TextBox::default()
        };
        Canvas {
            title: Some("T".into()),
            sheets: vec![Sheet {
                width: 400.0,
                height: 300.0,
                items: vec![
                    Item::Path {
                        path: rect_path(10.0, 10.0, 100.0, 50.0),
                        fill: Some(Paint::Solid(Rgba::hex(0x4472C4))),
                        stroke: None,
                    },
                    Item::Text(Box::new(tb)),
                ],
            }],
            outline: Vec::new(),
        }
    }

    #[test]
    fn rotated_boxes_keep_their_place() {
        let m = canvas::placed(10.0, 20.0, 100.0, 50.0, 30.0, false, false);
        let p = placement(&m, 100.0, 50.0);
        assert!((p.x - 10.0).abs() < 0.01 && (p.y - 20.0).abs() < 0.01);
        assert!((p.w - 100.0).abs() < 0.01 && (p.rot - 30.0).abs() < 0.01);
    }

    #[test]
    fn canvases_become_slides_and_pages() {
        let pptx = write_pptx(&sample()).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(pptx)).unwrap();
        let mut slide = String::new();
        std::io::Read::read_to_string(
            &mut zip.by_name("ppt/slides/slide1.xml").unwrap(),
            &mut slide,
        )
        .unwrap();
        assert!(
            slide.contains("Olá &amp; adeus")
                && slide.contains("typeface=\"Calibri\"")
                && slide.contains("C00000")
        );
        assert!(slide.contains("<a:custGeom>"));
        let docx = write_docx(&sample()).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
        let mut doc = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut doc)
            .unwrap();
        assert!(
            doc.contains("w:txbxContent")
                && doc.contains("Olá &amp; adeus")
                && doc.contains("w:pgSz w:w=\"8000\"")
        );
    }
}
