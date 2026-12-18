//! Pages with everything in place: what slides are, and what a document becomes once laid
//! out. Readers that know where things go (PowerPoint, Word after layout) build a
//! [`Canvas`]; the PDF writer paints it.
//!
//! Coordinates are points with the origin at the top left of the page and y going down.
//! Text keeps its paragraphs and runs and is broken into lines by [`layout`], with the real
//! advance widths of the fonts it is drawn with.

use crate::fonts::{Face, Fonts};
use crate::ir::ImageData;
use std::rc::Rc;

/// An affine transform `[a, b, c, d, e, f]`: x' = a·x + c·y + e, y' = b·x + d·y + f.
pub type Affine = [f32; 6];

pub const IDENTITY: Affine = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `outer` after `inner`: a point goes through `inner` first.
pub fn compose(outer: &Affine, inner: &Affine) -> Affine {
    let [a, b, c, d, e, f] = *outer;
    let [a2, b2, c2, d2, e2, f2] = *inner;
    [
        a * a2 + c * b2,
        b * a2 + d * b2,
        a * c2 + c * d2,
        b * c2 + d * d2,
        a * e2 + c * f2 + e,
        b * e2 + d * f2 + f,
    ]
}

pub fn apply(m: &Affine, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

pub fn translate(x: f32, y: f32) -> Affine {
    [1.0, 0.0, 0.0, 1.0, x, y]
}

pub fn scale(x: f32, y: f32) -> Affine {
    [x, 0.0, 0.0, y, 0.0, 0.0]
}

/// A clockwise rotation in degrees (y goes down).
pub fn rotate(degrees: f32) -> Affine {
    let (s, c) = degrees.to_radians().sin_cos();
    [c, s, -s, c, 0.0, 0.0]
}

/// A box of `w`×`h` placed at `x`,`y`, turned clockwise about its centre and mirrored.
pub fn placed(x: f32, y: f32, w: f32, h: f32, degrees: f32, flip_h: bool, flip_v: bool) -> Affine {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let mirror = scale(
        if flip_h { -1.0 } else { 1.0 },
        if flip_v { -1.0 } else { 1.0 },
    );
    let m = compose(&rotate(degrees), &compose(&mirror, &translate(-cx, -cy)));
    compose(&translate(x + cx, y + cy), &m)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const BLACK: Rgba = Rgba::rgb(0.0, 0.0, 0.0);
    pub const WHITE: Rgba = Rgba::rgb(1.0, 1.0, 1.0);

    pub const fn rgb(r: f32, g: f32, b: f32) -> Rgba {
        Rgba { r, g, b, a: 1.0 }
    }

    pub fn hex(rgb: u32) -> Rgba {
        Rgba::rgb(
            ((rgb >> 16) & 0xff) as f32 / 255.0,
            ((rgb >> 8) & 0xff) as f32 / 255.0,
            (rgb & 0xff) as f32 / 255.0,
        )
    }

    pub fn parse_hex(text: &str) -> Option<Rgba> {
        let t = text.trim().trim_start_matches('#');
        (t.len() == 6)
            .then(|| u32::from_str_radix(t, 16).ok())
            .flatten()
            .map(Rgba::hex)
    }

    pub fn to_hex(self) -> String {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("{:02X}{:02X}{:02X}", c(self.r), c(self.g), c(self.b))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid(Rgba),
    /// Colour stops along a line, in page coordinates.
    Linear {
        from: (f32, f32),
        to: (f32, f32),
        stops: Vec<(f32, Rgba)>,
    },
    Radial {
        center: (f32, f32),
        radius: f32,
        stops: Vec<(f32, Rgba)>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub color: Rgba,
    pub width: f32,
    /// Dash and gap lengths in points; empty for a solid line.
    pub dash: Vec<f32>,
    pub cap: Cap,
    pub join: Join,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

pub fn transform_path(path: &[Seg], m: &Affine) -> Vec<Seg> {
    path.iter()
        .map(|s| match *s {
            Seg::Move(x, y) => {
                let (x, y) = apply(m, x, y);
                Seg::Move(x, y)
            }
            Seg::Line(x, y) => {
                let (x, y) = apply(m, x, y);
                Seg::Line(x, y)
            }
            Seg::Cubic(x1, y1, x2, y2, x, y) => {
                let (x1, y1) = apply(m, x1, y1);
                let (x2, y2) = apply(m, x2, y2);
                let (x, y) = apply(m, x, y);
                Seg::Cubic(x1, y1, x2, y2, x, y)
            }
            Seg::Close => Seg::Close,
        })
        .collect()
}

/// An item moved by a transform.
pub fn transform_item(item: Item, m: &Affine) -> Item {
    match item {
        Item::Path { path, fill, stroke } => Item::Path {
            path: transform_path(&path, m),
            fill: fill.map(|f| match f {
                Paint::Linear { from, to, stops } => Paint::Linear {
                    from: apply(m, from.0, from.1),
                    to: apply(m, to.0, to.1),
                    stops,
                },
                Paint::Radial {
                    center,
                    radius,
                    stops,
                } => Paint::Radial {
                    center: apply(m, center.0, center.1),
                    radius: radius * (m[0] * m[0] + m[1] * m[1]).sqrt(),
                    stops,
                },
                solid => solid,
            }),
            // Line widths scale with the drawing.
            stroke: stroke.map(|s| {
                let k = ((m[0] * m[3] - m[1] * m[2]).abs()).sqrt();
                Stroke {
                    width: s.width * k,
                    dash: s.dash.iter().map(|d| d * k).collect(),
                    ..s
                }
            }),
        },
        Item::Image {
            data,
            transform,
            clip,
            alpha,
        } => Item::Image {
            data,
            transform: compose(m, &transform),
            clip: clip.map(|c| transform_path(&c, m)),
            alpha,
        },
        Item::Text(mut tb) => {
            tb.transform = compose(m, &tb.transform);
            Item::Text(tb)
        }
        Item::Group { clip, items } => Item::Group {
            clip: clip.map(|c| transform_path(&c, m)),
            items: items.into_iter().map(|i| transform_item(i, m)).collect(),
        },
        Item::Link { rect, url } => {
            let (x0, y0) = apply(m, rect[0], rect[1]);
            let (x1, y1) = apply(m, rect[2], rect[3]);
            Item::Link {
                rect: [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)],
                url,
            }
        }
    }
}

pub fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Vec<Seg> {
    vec![
        Seg::Move(x, y),
        Seg::Line(x + w, y),
        Seg::Line(x + w, y + h),
        Seg::Line(x, y + h),
        Seg::Close,
    ]
}

/// A picture: pixels, or a vector drawing in the unit square (top left at the origin).
#[derive(Clone, Debug, PartialEq)]
pub enum Graphic {
    Bitmap(Rc<ImageData>),
    Vector(Rc<Vec<Item>>),
}

impl Graphic {
    /// The graphic with the unit square mapped by `transform`.
    pub fn place(&self, transform: Affine, clip: Option<Vec<Seg>>, alpha: f32) -> Item {
        match self {
            Graphic::Bitmap(data) => Item::Image {
                data: data.clone(),
                transform,
                clip,
                alpha,
            },
            Graphic::Vector(items) => Item::Group {
                clip,
                items: items
                    .iter()
                    .cloned()
                    .map(|i| transform_item(i, &transform))
                    .collect(),
            },
        }
    }

    /// Size in pixels; drawings count as 96 pixels square.
    pub fn pixels(&self) -> (f32, f32) {
        match self {
            Graphic::Bitmap(d) => (d.width as f32, d.height as f32),
            Graphic::Vector(_) => (96.0, 96.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Path {
        path: Vec<Seg>,
        fill: Option<Paint>,
        stroke: Option<Stroke>,
    },
    /// An image: `transform` maps the unit square, top left at the origin, onto the page.
    Image {
        data: Rc<ImageData>,
        transform: Affine,
        clip: Option<Vec<Seg>>,
        alpha: f32,
    },
    Text(Box<TextBox>),
    /// Items drawn together, inside an outline when there is one.
    Group {
        clip: Option<Vec<Seg>>,
        items: Vec<Item>,
    },
    /// A clickable area going to a web address.
    Link {
        rect: [f32; 4],
        url: String,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub width: f32,
    pub height: f32,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default)]
pub struct Canvas {
    pub title: Option<String>,
    pub sheets: Vec<Sheet>,
    /// Bookmarks: level, title, sheet and y.
    pub outline: Vec<(u8, String, usize, f32)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spacing {
    Points(f32),
    /// A fraction of a line of the paragraph's text.
    Lines(f32),
}

impl Default for Spacing {
    fn default() -> Spacing {
        Spacing::Points(0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineSpacing {
    /// A multiple of the font's natural line height.
    Multiple(f32),
    Exact(f32),
    AtLeast(f32),
}

impl Default for LineSpacing {
    fn default() -> LineSpacing {
        LineSpacing::Multiple(1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TabKind {
    #[default]
    Left,
    Center,
    Right,
    Decimal,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tab {
    /// From the left edge of the text area.
    pub pos: f32,
    pub kind: TabKind,
    pub leader: Option<char>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bullet {
    pub text: String,
    pub face: Face,
    pub size: f32,
    pub color: Rgba,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// `\n` breaks the line, `\t` goes to the next tab stop.
    pub text: String,
    pub face: Face,
    pub size: f32,
    pub color: Rgba,
    pub underline: bool,
    pub strike: bool,
    pub highlight: Option<Rgba>,
    /// Points the text is raised by (negative lowers it).
    pub rise: f32,
    /// Extra space after each character, in points.
    pub spacing: f32,
    pub link: Option<String>,
    /// A picture in the line, with its width and height; the text is ignored.
    pub image: Option<(Graphic, f32, f32)>,
    /// The font the source names, kept for writers whose readers may have it.
    pub font: Option<Rc<str>>,
}

impl Run {
    pub fn new(text: impl Into<String>, face: Face, size: f32, color: Rgba) -> Run {
        Run {
            text: text.into(),
            face,
            size,
            color,
            underline: false,
            strike: false,
            highlight: None,
            rise: 0.0,
            spacing: 0.0,
            link: None,
            image: None,
            font: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Para {
    pub align: Align,
    pub left: f32,
    pub right: f32,
    /// Where the first line starts, from `left`; negative for a hanging indent.
    pub first: f32,
    pub before: Spacing,
    pub after: Spacing,
    pub line: LineSpacing,
    pub bullet: Option<Bullet>,
    pub tabs: Vec<Tab>,
    pub runs: Vec<Run>,
    /// Size and face of an empty paragraph's line.
    pub end_size: f32,
    pub end_face: Face,
    /// Background behind the paragraph's lines.
    pub shading: Option<Rgba>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    /// From the box's own coordinates (0,0 at its top left) to the page.
    pub transform: Affine,
    pub width: f32,
    pub height: f32,
    /// Left, top, right and bottom insets.
    pub insets: [f32; 4],
    pub anchor: Anchor,
    pub wrap: bool,
    pub paragraphs: Vec<Para>,
    pub default_tab: f32,
    /// Shrink-on-overflow values stored by PowerPoint.
    pub font_scale: f32,
    pub line_reduction: f32,
    /// PowerPoint puts the extra room of a spaced line above the text, Word below.
    pub space_above: bool,
    /// Whether space before the first paragraph counts.
    pub first_space: bool,
    /// Only these lines are drawn, from the top of the text area.
    pub lines: Option<(usize, usize)>,
}

impl Default for TextBox {
    fn default() -> TextBox {
        TextBox {
            transform: IDENTITY,
            width: 0.0,
            height: 0.0,
            insets: [0.0; 4],
            anchor: Anchor::Top,
            wrap: true,
            paragraphs: Vec::new(),
            default_tab: 72.0,
            font_scale: 1.0,
            line_reduction: 0.0,
            space_above: true,
            first_space: false,
            lines: None,
        }
    }
}

/// A piece of a line drawn in one style.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyphs {
    pub x: f32,
    pub width: f32,
    pub text: String,
    pub face: Face,
    pub size: f32,
    pub color: Rgba,
    pub underline: bool,
    pub strike: bool,
    pub highlight: Option<Rgba>,
    pub rise: f32,
    pub spacing: f32,
    pub link: Option<String>,
    pub image: Option<(Graphic, f32, f32)>,
    pub font: Option<Rc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// From the top of the text area.
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
    pub ascent: f32,
    pub descent: f32,
    pub pieces: Vec<Glyphs>,
    pub para: usize,
    /// Space before the line (the paragraph's, on its first line).
    pub before: f32,
    pub after: f32,
    /// Ended by a line break rather than by wrapping.
    pub hard_break: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub lines: Vec<Line>,
    pub height: f32,
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F)
}

enum Token {
    Word(Vec<Glyphs>),
    Space(Glyphs),
    Tab(Glyphs),
    Break,
}

/// Width available to the text of a box, or `None` when it does not wrap.
fn text_width(tb: &TextBox) -> f32 {
    (tb.width - tb.insets[0] - tb.insets[2]).max(1.0)
}

/// Breaks the paragraphs of a box into lines.
pub fn layout(fonts: &Fonts, tb: &TextBox) -> Laid {
    let width = text_width(tb);
    let mut lines: Vec<Line> = Vec::new();
    let mut y = 0.0f32;
    let mut counters_first = true;
    for (pi, para) in tb.paragraphs.iter().enumerate() {
        let scale = tb.font_scale;
        let mut laid = layout_paragraph(fonts, tb, para, width, scale);
        let base_size =
            para.runs
                .iter()
                .map(|r| r.size)
                .fold(0.0f32, f32::max)
                .max(if para.runs.is_empty() {
                    para.end_size
                } else {
                    0.0
                })
                * scale;
        let space = |s: Spacing| match s {
            Spacing::Points(p) => p * scale.max(0.5),
            Spacing::Lines(l) => l * base_size * 1.2,
        };
        let before = if counters_first && !tb.first_space {
            0.0
        } else {
            space(para.before)
        };
        counters_first = false;
        let after = space(para.after);
        let n = laid.len();
        for (i, line) in laid.iter_mut().enumerate() {
            if i == 0 {
                y += before;
                line.before = before;
            }
            line.top = y;
            line.baseline += y;
            line.para = pi;
            y += line.height;
            if i + 1 == n {
                line.after = after;
                y += after;
            }
        }
        lines.extend(laid);
    }
    // Space after the last paragraph does not push the text up from the bottom.
    let trailing = lines.last().map_or(0.0, |l| l.after);
    Laid {
        lines,
        height: (y - trailing).max(0.0),
    }
}

fn layout_paragraph(fonts: &Fonts, tb: &TextBox, para: &Para, width: f32, scale: f32) -> Vec<Line> {
    let style = |r: &Run, text: String, w: f32| Glyphs {
        x: 0.0,
        width: w,
        text,
        face: r.face,
        size: r.size * scale,
        color: r.color,
        underline: r.underline,
        strike: r.strike,
        highlight: r.highlight,
        rise: r.rise * scale,
        spacing: r.spacing,
        link: r.link.clone(),
        image: None,
        font: r.font.clone(),
    };
    let measure = |r: &Run, text: &str| {
        fonts.width(r.face, r.size * scale, text) + r.spacing * text.chars().count() as f32
    };
    // Words, spaces, tabs and breaks, across runs.
    let mut tokens: Vec<Token> = Vec::new();
    let mut word: Vec<Glyphs> = Vec::new();
    for run in &para.runs {
        if let Some((data, w, h)) = &run.image {
            // A picture is a word of its own: lines may break on either side of it.
            if !word.is_empty() {
                tokens.push(Token::Word(std::mem::take(&mut word)));
            }
            let mut g = style(run, String::new(), *w * scale);
            g.image = Some((data.clone(), *w * scale, *h * scale));
            tokens.push(Token::Word(vec![g]));
            continue;
        }
        let mut current = String::new();
        let flush = |current: &mut String, word: &mut Vec<Glyphs>| {
            if !current.is_empty() {
                let t = std::mem::take(current);
                let w = measure(run, &t);
                word.push(style(run, t, w));
            }
        };
        for c in run.text.chars() {
            match c {
                ' ' | '\u{3000}' => {
                    flush(&mut current, &mut word);
                    if !word.is_empty() {
                        tokens.push(Token::Word(std::mem::take(&mut word)));
                    }
                    let s = c.to_string();
                    let w = measure(run, &s);
                    tokens.push(Token::Space(style(run, s, w)));
                }
                '\t' => {
                    flush(&mut current, &mut word);
                    if !word.is_empty() {
                        tokens.push(Token::Word(std::mem::take(&mut word)));
                    }
                    tokens.push(Token::Tab(style(run, String::new(), 0.0)));
                }
                '\n' | '\u{b}' => {
                    flush(&mut current, &mut word);
                    if !word.is_empty() {
                        tokens.push(Token::Word(std::mem::take(&mut word)));
                    }
                    tokens.push(Token::Break);
                }
                c if is_cjk(c) => {
                    flush(&mut current, &mut word);
                    if !word.is_empty() {
                        tokens.push(Token::Word(std::mem::take(&mut word)));
                    }
                    let s = c.to_string();
                    let w = measure(run, &s);
                    tokens.push(Token::Word(vec![style(run, s, w)]));
                }
                '-' | '\u{2010}' | '/' => {
                    // A break is allowed after a hyphen or slash.
                    current.push(c);
                    flush(&mut current, &mut word);
                    tokens.push(Token::Word(std::mem::take(&mut word)));
                }
                c => current.push(c),
            }
        }
        flush(&mut current, &mut word);
    }
    if !word.is_empty() {
        tokens.push(Token::Word(word));
    }

    let end_run = Run::new("", para.end_face, para.end_size, Rgba::BLACK);
    let bullet = para.bullet.as_ref().map(|b| {
        let size = b.size * scale;
        let w = fonts.width(b.face, size, &b.text);
        Glyphs {
            color: b.color,
            ..style(
                &Run::new(b.text.clone(), b.face, b.size, b.color),
                b.text.clone(),
                w,
            )
        }
    });

    let mut lines: Vec<Line> = Vec::new();
    let mut pieces: Vec<Glyphs> = Vec::new();
    let mut x;
    let mut first = true;
    // Tab stops that align what follows them: (kind, stop, first piece after it).
    let mut pending_tab: Option<(TabKind, f32, usize, Option<char>, Glyphs)> = None;

    let start_line = |first: bool, pieces: &mut Vec<Glyphs>| -> f32 {
        let start = para.left + if first { para.first } else { 0.0 };
        if first {
            if let Some(b) = &bullet {
                let mut g = b.clone();
                g.x = start;
                let end = start + g.width;
                pieces.push(g);
                // Text starts at the indent, or after the bullet when it runs past it.
                return if para.first < 0.0 && end <= para.left {
                    para.left
                } else {
                    end + b.size * scale * 0.3
                };
            }
        }
        start
    };
    x = start_line(true, &mut pieces);
    let right_edge = if tb.wrap {
        width - para.right
    } else {
        f32::INFINITY
    };

    let finish_tab = |pieces: &mut Vec<Glyphs>,
                      pending: &mut Option<(TabKind, f32, usize, Option<char>, Glyphs)>,
                      x: &mut f32| {
        if let Some((kind, stop, from, leader, tab_style)) = pending.take() {
            let seg_width: f32 = pieces[from..].iter().map(|g| g.width).sum();
            let seg_start = pieces.get(from).map_or(*x, |g| g.x);
            let target = match kind {
                TabKind::Right => stop - seg_width,
                TabKind::Center => stop - seg_width / 2.0,
                TabKind::Decimal => {
                    // Up to the decimal separator.
                    let mut before = 0.0;
                    for g in &pieces[from..] {
                        if let Some(i) = g.text.find(['.', ',']) {
                            before += fonts.width(g.face, g.size, &g.text[..i]);
                            break;
                        }
                        before += g.width;
                    }
                    stop - before
                }
                TabKind::Left => seg_start,
            };
            let shift = (target - seg_start).max(0.0);
            for g in &mut pieces[from..] {
                g.x += shift;
            }
            *x += shift;
            if let Some(l) = leader {
                insert_leader(
                    fonts,
                    pieces,
                    from,
                    seg_start,
                    seg_start + shift,
                    l,
                    &tab_style,
                );
            }
        }
    };

    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Break => {
                finish_tab(&mut pieces, &mut pending_tab, &mut x);
                let mut line = make_line(
                    fonts,
                    para,
                    &end_run,
                    std::mem::take(&mut pieces),
                    scale,
                    tb,
                    x,
                );
                line.hard_break = true;
                lines.push(line);
                first = false;
                x = start_line(false, &mut pieces);
            }
            Token::Space(g) => {
                let mut g = g.clone();
                g.x = x;
                x += g.width;
                pieces.push(g);
            }
            Token::Tab(g) => {
                finish_tab(&mut pieces, &mut pending_tab, &mut x);
                let (stop, kind, leader) = next_tab(para, tb, x);
                if stop > right_edge && !pieces.is_empty() {
                    lines.push(make_line(
                        fonts,
                        para,
                        &end_run,
                        std::mem::take(&mut pieces),
                        scale,
                        tb,
                        x,
                    ));
                    first = false;
                    x = start_line(false, &mut pieces);
                    continue;
                }
                if kind == TabKind::Left {
                    if let Some(l) = leader {
                        let at = pieces.len();
                        insert_leader(fonts, &mut pieces, at, x, stop, l, g);
                    }
                    x = stop;
                } else {
                    pending_tab = Some((kind, stop, pieces.len(), leader, g.clone()));
                }
            }
            Token::Word(parts) => {
                let w: f32 = parts.iter().map(|p| p.width).sum();
                let line_has_text = pieces
                    .iter()
                    .any(|p| !p.text.trim().is_empty() || p.image.is_some())
                    && !(first && bullet.is_some() && pieces.len() == 1);
                if x + w > right_edge + 0.01 && line_has_text {
                    finish_tab(&mut pieces, &mut pending_tab, &mut x);
                    trim_trailing(&mut pieces);
                    lines.push(make_line(
                        fonts,
                        para,
                        &end_run,
                        std::mem::take(&mut pieces),
                        scale,
                        tb,
                        x,
                    ));
                    first = false;
                    x = start_line(false, &mut pieces);
                    continue;
                }
                if x + w > right_edge + 0.01 {
                    // A word wider than the line is broken between characters.
                    let mut rest: Vec<Glyphs> = parts.clone();
                    while !rest.is_empty() {
                        let avail = right_edge - x;
                        let (fit, remainder) = split_to_fit(
                            fonts,
                            rest,
                            avail,
                            x <= para.left + para.first.max(0.0) + 0.01 || pieces.is_empty(),
                        );
                        for mut g in fit {
                            g.x = x;
                            x += g.width;
                            pieces.push(g);
                        }
                        rest = remainder;
                        if !rest.is_empty() {
                            lines.push(make_line(
                                fonts,
                                para,
                                &end_run,
                                std::mem::take(&mut pieces),
                                scale,
                                tb,
                                x,
                            ));
                            first = false;
                            x = start_line(false, &mut pieces);
                        }
                    }
                } else {
                    for p in parts {
                        let mut g = p.clone();
                        g.x = x;
                        x += g.width;
                        pieces.push(g);
                    }
                }
            }
        }
        i += 1;
    }
    finish_tab(&mut pieces, &mut pending_tab, &mut x);
    lines.push(make_line(fonts, para, &end_run, pieces, scale, tb, x));
    // Alignment.
    let count = lines.len();
    for (n, line) in lines.iter_mut().enumerate() {
        trim_trailing(&mut line.pieces);
        let Some(last) = line.pieces.last() else {
            continue;
        };
        let used = last.x + last.width;
        let room = width - para.right - used;
        // Text wider than a box that does not wrap spreads out on both sides.
        let room = if tb.wrap { room.max(0.0) } else { room };
        match para.align {
            Align::Left => {}
            Align::Center => line.pieces.iter_mut().for_each(|g| g.x += room / 2.0),
            Align::Right => line.pieces.iter_mut().for_each(|g| g.x += room),
            Align::Justify => {
                let ends_paragraph = n + 1 == count;
                if !ends_paragraph && !line.hard_break && room > 0.0 {
                    justify(&mut line.pieces, room);
                }
            }
        }
    }
    lines
}

fn insert_leader(
    fonts: &Fonts,
    pieces: &mut Vec<Glyphs>,
    at: usize,
    from: f32,
    to: f32,
    leader: char,
    style: &Glyphs,
) {
    let unit = fonts.width(style.face, style.size, &leader.to_string());
    if unit <= 0.0 || to - from < unit * 2.0 {
        return;
    }
    let count = ((to - from - unit * 0.5) / unit).floor().max(0.0) as usize;
    let text: String = std::iter::repeat_n(leader, count).collect();
    let width = unit * count as f32;
    let g = Glyphs {
        x: to - width - unit * 0.25,
        width,
        text,
        underline: false,
        strike: false,
        link: None,
        highlight: None,
        ..style.clone()
    };
    pieces.insert(at, g);
}

fn next_tab(para: &Para, tb: &TextBox, x: f32) -> (f32, TabKind, Option<char>) {
    // A hanging indent acts as a stop of its own.
    let hanging = (para.first < 0.0 && para.left > x + 0.01).then_some(para.left);
    let explicit = para
        .tabs
        .iter()
        .filter(|t| t.pos > x + 0.01)
        .min_by(|a, b| a.pos.total_cmp(&b.pos));
    match (explicit, hanging) {
        (Some(t), Some(h)) if h < t.pos => (h, TabKind::Left, None),
        (Some(t), _) => (t.pos, t.kind, t.leader),
        (None, Some(h)) => (h, TabKind::Left, None),
        (None, None) => {
            let step = if tb.default_tab > 1.0 {
                tb.default_tab
            } else {
                72.0
            };
            (
                ((x + 0.01) / step).floor() * step + step,
                TabKind::Left,
                None,
            )
        }
    }
}

/// Drops the spaces that end a line: they take no room at the margin.
fn trim_trailing(pieces: &mut Vec<Glyphs>) {
    while let Some(last) = pieces.last_mut() {
        let trimmed = last.text.trim_end_matches([' ', '\u{3000}']);
        if trimmed.len() == last.text.len() {
            break;
        }
        if trimmed.is_empty() {
            pieces.pop();
        } else {
            let removed = last.text.len() - trimmed.len();
            let per = last.width / last.text.chars().count().max(1) as f32;
            last.text.truncate(trimmed.len());
            last.width -= per * removed as f32;
        }
    }
}

/// The characters of a word that fit in `avail`, and the rest. At least one character is
/// taken when `force` is set, so long words always move forward.
fn split_to_fit(
    fonts: &Fonts,
    parts: Vec<Glyphs>,
    avail: f32,
    force: bool,
) -> (Vec<Glyphs>, Vec<Glyphs>) {
    let mut fit = Vec::new();
    let mut used = 0.0;
    let mut parts = parts.into_iter();
    while let Some(part) = parts.next() {
        if used + part.width <= avail + 0.01 || (part.image.is_some() && force && fit.is_empty()) {
            used += part.width;
            fit.push(part);
            continue;
        }
        let mut taken = String::new();
        let mut width = 0.0;
        for c in part.text.chars() {
            let w = fonts.width(part.face, part.size, &c.to_string()) + part.spacing;
            let first_overall = fit.is_empty() && taken.is_empty();
            if used + width + w > avail + 0.01 && !(force && first_overall) {
                break;
            }
            taken.push(c);
            width += w;
        }
        let rest_text = part.text[taken.len()..].to_string();
        if !taken.is_empty() {
            fit.push(Glyphs {
                text: taken,
                width,
                ..part.clone()
            });
        }
        let mut rest = Vec::new();
        if !rest_text.is_empty() {
            let w = fonts.width(part.face, part.size, &rest_text)
                + part.spacing * rest_text.chars().count() as f32;
            rest.push(Glyphs {
                text: rest_text,
                width: w,
                ..part
            });
        }
        rest.extend(parts);
        return (fit, rest);
    }
    (fit, Vec::new())
}

/// Spreads the room left on a line over its spaces.
fn justify(pieces: &mut [Glyphs], room: f32) {
    let spaces = pieces
        .iter()
        .filter(|g| g.text.chars().all(|c| c == ' '))
        .count();
    if spaces == 0 {
        return;
    }
    let extra = room / spaces as f32;
    let mut shift = 0.0;
    for g in pieces.iter_mut() {
        g.x += shift;
        if g.text.chars().all(|c| c == ' ') {
            g.width += extra;
            shift += extra;
        }
    }
}

fn make_line(
    fonts: &Fonts,
    para: &Para,
    end_run: &Run,
    pieces: Vec<Glyphs>,
    scale: f32,
    tb: &TextBox,
    _x: f32,
) -> Line {
    let mut ascent = 0.0f32;
    let mut descent = 0.0f32;
    let mut measured = false;
    // The natural height of the line's text alone: spacing beyond single grows by it,
    // not by the pictures in the line.
    let mut text_height = 0.0f32;
    for g in &pieces {
        if let Some((_, _, h)) = &g.image {
            ascent = ascent.max(*h + g.rise.max(0.0));
            measured = true;
            continue;
        }
        if g.text.is_empty() {
            continue;
        }
        let (a, mut d) = fonts.metrics(g.face);
        // Word lines carry the font's external leading too.
        if !tb.space_above {
            d += fonts.leading(g.face);
        }
        ascent = ascent.max(a * g.size + g.rise.max(0.0));
        descent = descent.max(d * g.size - g.rise.min(0.0));
        text_height = text_height.max((a + d) * g.size);
        measured = true;
    }
    if text_height == 0.0 {
        let (a, mut d) = fonts.metrics(end_run.face);
        if !tb.space_above {
            d += fonts.leading(end_run.face);
        }
        text_height = (a + d) * end_run.size * scale;
    }
    if !measured {
        let size = if para.runs.is_empty() {
            end_run.size
        } else {
            para.runs
                .iter()
                .map(|r| r.size)
                .fold(end_run.size, f32::max)
        } * scale;
        let (a, mut d) = fonts.metrics(end_run.face);
        if !tb.space_above {
            d += fonts.leading(end_run.face);
        }
        ascent = a * size;
        descent = d * size;
    }
    let natural = ascent + descent;
    let (height, baseline) = match para.line {
        LineSpacing::Multiple(m) => {
            let m = (m - tb.line_reduction).max(0.1);
            let h = (natural + (m - 1.0) * text_height.min(natural)).max(natural * 0.1);
            let baseline = if tb.space_above { h - descent } else { ascent };
            (h, baseline)
        }
        LineSpacing::Exact(v) => {
            let v = v * if tb.font_scale < 1.0 {
                tb.font_scale
            } else {
                1.0
            };
            let d = if natural > 0.0 {
                descent * v / natural
            } else {
                0.0
            };
            (v, v - d)
        }
        LineSpacing::AtLeast(v) => {
            let h = natural.max(v);
            (h, h - descent)
        }
    };
    Line {
        top: 0.0,
        height,
        baseline,
        ascent,
        descent,
        pieces,
        para: 0,
        before: 0.0,
        after: 0.0,
        hard_break: false,
    }
}

/// Where the text of a box starts, from the top of the box, for its laid-out height.
pub fn text_top(tb: &TextBox, height: f32) -> f32 {
    let room = tb.height - tb.insets[1] - tb.insets[3];
    tb.insets[1]
        + match tb.anchor {
            Anchor::Top => 0.0,
            Anchor::Middle => (room - height) / 2.0,
            Anchor::Bottom => room - height,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::FontFiles;

    fn para(text: &str) -> Para {
        Para {
            runs: vec![Run::new(text, Face::REGULAR, 10.0, Rgba::BLACK)],
            end_size: 10.0,
            ..Para::default()
        }
    }

    #[test]
    fn text_wraps_to_the_box() {
        let files = FontFiles::load();
        let fonts = Fonts::new(&files);
        let tb = TextBox {
            width: 100.0,
            height: 100.0,
            paragraphs: vec![para("one two three four five six seven eight nine ten")],
            ..TextBox::default()
        };
        let laid = layout(&fonts, &tb);
        assert!(laid.lines.len() >= 3, "{}", laid.lines.len());
        for line in &laid.lines {
            let end = line.pieces.last().map_or(0.0, |g| g.x + g.width);
            assert!(end <= 100.5, "{end}");
        }
    }

    #[test]
    fn centred_text_is_centred_and_tabs_align() {
        let files = FontFiles::load();
        let fonts = Fonts::new(&files);
        let mut p = para("ab");
        p.align = Align::Center;
        let mut t = para("a\tb");
        t.tabs = vec![Tab {
            pos: 50.0,
            kind: TabKind::Right,
            leader: Some('.'),
        }];
        let tb = TextBox {
            width: 100.0,
            height: 100.0,
            paragraphs: vec![p, t],
            ..TextBox::default()
        };
        let laid = layout(&fonts, &tb);
        let g = &laid.lines[0].pieces[0];
        assert!((g.x + g.width / 2.0 - 50.0).abs() < 0.5);
        let last = laid.lines[1].pieces.last().unwrap();
        assert_eq!(last.text, "b");
        assert!((last.x + last.width - 50.0).abs() < 0.5);
        assert!(laid.lines[1]
            .pieces
            .iter()
            .any(|g| g.text.starts_with("..")));
    }
}
