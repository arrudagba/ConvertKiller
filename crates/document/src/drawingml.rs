//! DrawingML, the graphics language of PowerPoint and Word: theme colours and fonts,
//! colours with their modifiers, fills, gradients and outlines.

use crate::canvas::{self, Affine, Cap, Join, Paint, Rgba, Seg, Stroke};
use crate::xml::Node;
use std::collections::HashMap;

pub const EMU_PER_POINT: f32 = 12700.0;

/// Points from English Metric Units.
pub fn emu(v: f64) -> f32 {
    (v / f64::from(EMU_PER_POINT)) as f32
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub colors: HashMap<String, Rgba>,
    pub major: String,
    pub minor: String,
    pub fills: Vec<Node>,
    pub lines: Vec<Node>,
    pub bg_fills: Vec<Node>,
}

impl Default for Theme {
    /// The Office theme, for files without one.
    fn default() -> Theme {
        let colors = [
            ("dk1", 0x000000),
            ("lt1", 0xFFFFFF),
            ("dk2", 0x44546A),
            ("lt2", 0xE7E6E6),
            ("accent1", 0x4472C4),
            ("accent2", 0xED7D31),
            ("accent3", 0xA5A5A5),
            ("accent4", 0xFFC000),
            ("accent5", 0x5B9BD5),
            ("accent6", 0x70AD47),
            ("hlink", 0x0563C1),
            ("folHlink", 0x954F72),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), Rgba::hex(v)))
        .collect();
        Theme {
            colors,
            major: "Calibri Light".into(),
            minor: "Calibri".into(),
            fills: Vec::new(),
            lines: Vec::new(),
            bg_fills: Vec::new(),
        }
    }
}

impl Theme {
    pub fn parse(root: &Node) -> Theme {
        let mut theme = Theme::default();
        let elements = root.get("themeElements");
        let scheme = elements.get("clrScheme");
        let ctx = Colors::plain(&theme);
        let mut colors = theme.colors.clone();
        for c in &scheme.children {
            if let Some(value) = c.children.first().and_then(|el| color_element(el, &ctx)) {
                colors.insert(c.name.clone(), value);
            }
        }
        theme.colors = colors;
        let fonts = elements.get("fontScheme");
        if let Some(t) = fonts
            .at(&["majorFont", "latin"])
            .and_then(|n| n.attr("typeface"))
        {
            theme.major = t.to_string();
        }
        if let Some(t) = fonts
            .at(&["minorFont", "latin"])
            .and_then(|n| n.attr("typeface"))
        {
            theme.minor = t.to_string();
        }
        let fmt = elements.get("fmtScheme");
        theme.fills = fmt.get("fillStyleLst").children.clone();
        theme.lines = fmt.get("lnStyleLst").children.clone();
        theme.bg_fills = fmt.get("bgFillStyleLst").children.clone();
        theme
    }

    /// A font name with theme references (`+mj-lt`, `+mn-lt`) resolved.
    pub fn font<'a>(&'a self, name: &'a str) -> &'a str {
        match name {
            n if n.starts_with("+mj") => &self.major,
            n if n.starts_with("+mn") => &self.minor,
            n => n,
        }
    }
}

/// What colour references resolve against: the theme, the colour map of the master
/// (`bg1` → `lt1`…) and the colour a style reference stands for (`phClr`).
#[derive(Clone)]
pub struct Colors<'a> {
    pub theme: &'a Theme,
    pub map: HashMap<String, String>,
    pub placeholder: Option<Rgba>,
}

impl<'a> Colors<'a> {
    pub fn plain(theme: &'a Theme) -> Colors<'a> {
        let map = [
            ("bg1", "lt1"),
            ("tx1", "dk1"),
            ("bg2", "lt2"),
            ("tx2", "dk2"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        Colors {
            theme,
            map,
            placeholder: None,
        }
    }

    /// The colour map of a `p:clrMap` or `w:clrSchemeMapping` element.
    pub fn with_map(theme: &'a Theme, node: Option<&Node>) -> Colors<'a> {
        let mut colors = Colors::plain(theme);
        if let Some(n) = node {
            for (k, v) in &n.attrs {
                let k = k.rsplit(':').next().unwrap_or(k);
                colors.map.insert(k.to_string(), v.clone());
            }
        }
        colors
    }

    pub fn with_placeholder(&self, color: Option<Rgba>) -> Colors<'a> {
        Colors {
            placeholder: color,
            ..self.clone()
        }
    }

    pub fn scheme(&self, name: &str) -> Option<Rgba> {
        if name == "phClr" {
            return self.placeholder;
        }
        let mapped = self.map.get(name).map_or(name, String::as_str);
        self.theme.colors.get(mapped).copied().or_else(|| {
            // Word's names for the same slots.
            let alias = match name {
                "dark1" | "text1" => "dk1",
                "light1" | "background1" => "lt1",
                "dark2" | "text2" => "dk2",
                "light2" | "background2" => "lt2",
                "hyperlink" => "hlink",
                "followedHyperlink" => "folHlink",
                _ => return None,
            };
            self.theme.colors.get(alias).copied()
        })
    }
}

/// The colour inside an element such as `a:solidFill`.
pub fn color(parent: &Node, ctx: &Colors) -> Option<Rgba> {
    parent.children.iter().find_map(|c| color_element(c, ctx))
}

fn preset_color(name: &str) -> Option<u32> {
    Some(match name {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "cyan" | "aqua" => 0x00FFFF,
        "magenta" | "fuchsia" => 0xFF00FF,
        "gray" | "grey" => 0x808080,
        "dkGray" | "dkGrey" => 0xA9A9A9,
        "ltGray" | "ltGrey" => 0xD3D3D3,
        "silver" => 0xC0C0C0,
        "orange" => 0xFFA500,
        "purple" => 0x800080,
        "navy" => 0x000080,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "teal" => 0x008080,
        "lime" => 0x00FF00,
        "brown" => 0xA52A2A,
        "pink" => 0xFFC0CB,
        "gold" => 0xFFD700,
        "dkBlue" => 0x00008B,
        "dkRed" => 0x8B0000,
        "dkGreen" => 0x006400,
        "ltBlue" => 0xADD8E6,
        "ltGreen" => 0x90EE90,
        "indigo" => 0x4B0082,
        "violet" => 0xEE82EE,
        "tan" => 0xD2B48C,
        _ => return None,
    })
}

/// A colour element (`a:srgbClr`, `a:schemeClr`…) with its modifiers applied.
pub fn color_element(el: &Node, ctx: &Colors) -> Option<Rgba> {
    let pct = |n: &Node| n.num("val").unwrap_or(0.0) as f32 / 100_000.0;
    let base = match el.name.as_str() {
        "srgbClr" => Rgba::parse_hex(el.attr("val")?)?,
        "schemeClr" => ctx.scheme(el.attr("val")?)?,
        "sysClr" => {
            el.attr("lastClr")
                .and_then(Rgba::parse_hex)
                .or_else(|| match el.attr("val") {
                    Some("window") => Some(Rgba::WHITE),
                    _ => Some(Rgba::BLACK),
                })?
        }
        "prstClr" => Rgba::hex(preset_color(el.attr("val")?)?),
        "scrgbClr" => {
            let v = |k: &str| from_linear(el.num(k).unwrap_or(0.0) as f32 / 100_000.0);
            Rgba::rgb(v("r"), v("g"), v("b"))
        }
        "hslClr" => {
            let h = el.num("hue").unwrap_or(0.0) as f32 / 60000.0;
            let s = el.num("sat").unwrap_or(0.0) as f32 / 100_000.0;
            let l = el.num("lum").unwrap_or(0.0) as f32 / 100_000.0;
            from_hsl(h, s, l, 1.0)
        }
        _ => return None,
    };
    let mut c = base;
    for m in &el.children {
        let v = pct(m);
        match m.name.as_str() {
            "alpha" => c.a = v,
            "alphaMod" => c.a *= v,
            "alphaOff" => c.a = (c.a + v).clamp(0.0, 1.0),
            "lumMod" | "lumOff" | "satMod" | "satOff" | "sat" | "lum" | "hueMod" | "hueOff"
            | "hue" => {
                let (mut h, mut s, mut l) = to_hsl(c);
                match m.name.as_str() {
                    "lumMod" => l *= v,
                    "lumOff" => l += v,
                    "lum" => l = v,
                    "satMod" => s *= v,
                    "satOff" => s += v,
                    "sat" => s = v,
                    "hueMod" => h *= v,
                    "hueOff" => h += m.num("val").unwrap_or(0.0) as f32 / 60000.0,
                    _ => h = m.num("val").unwrap_or(0.0) as f32 / 60000.0,
                }
                c = from_hsl(
                    h.rem_euclid(360.0),
                    s.clamp(0.0, 1.0),
                    l.clamp(0.0, 1.0),
                    c.a,
                );
            }
            "tint" => {
                let f = |x: f32| from_linear(1.0 - (1.0 - to_linear(x)) * v);
                c = Rgba {
                    r: f(c.r),
                    g: f(c.g),
                    b: f(c.b),
                    a: c.a,
                };
            }
            "shade" => {
                let f = |x: f32| from_linear(to_linear(x) * v);
                c = Rgba {
                    r: f(c.r),
                    g: f(c.g),
                    b: f(c.b),
                    a: c.a,
                };
            }
            "inv" => {
                c = Rgba {
                    r: 1.0 - c.r,
                    g: 1.0 - c.g,
                    b: 1.0 - c.b,
                    a: c.a,
                }
            }
            "gray" => {
                let y = 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
                c = Rgba {
                    r: y,
                    g: y,
                    b: y,
                    a: c.a,
                };
            }
            "comp" => {
                let (h, s, l) = to_hsl(c);
                c = from_hsl((h + 180.0).rem_euclid(360.0), s, l, c.a);
            }
            _ => {}
        }
    }
    Some(c)
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn to_hsl(c: Rgba) -> (f32, f32, f32) {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == c.r {
        (c.g - c.b) / d + if c.g < c.b { 6.0 } else { 0.0 }
    } else if max == c.g {
        (c.b - c.r) / d + 2.0
    } else {
        (c.r - c.g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32, a: f32) -> Rgba {
    if s == 0.0 {
        return Rgba {
            r: l,
            g: l,
            b: l,
            a,
        };
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let h = h / 360.0;
    Rgba {
        r: hue(h + 1.0 / 3.0),
        g: hue(h),
        b: hue(h - 1.0 / 3.0),
        a,
    }
}

/// A darker or lighter version of a fill, for the shaded parts of some preset shapes.
pub fn shade(c: Rgba, fill: crate::geometry::Fill) -> Rgba {
    use crate::geometry::Fill;
    let (h, s, l) = to_hsl(c);
    let l = match fill {
        Fill::Darken => l * 0.6,
        Fill::DarkenLess => l * 0.8,
        Fill::Lighten => l + (1.0 - l) * 0.4,
        Fill::LightenLess => l + (1.0 - l) * 0.2,
        _ => l,
    };
    from_hsl(h, s, l, c.a)
}

/// A fill before it is placed on a shape.
#[derive(Clone, Debug)]
pub enum Fill {
    None,
    Solid(Rgba),
    Gradient {
        stops: Vec<(f32, Rgba)>,
        /// Degrees, clockwise; `None` for a radial gradient.
        angle: Option<f32>,
        /// Centre of a radial gradient, as fractions of the box.
        center: (f32, f32),
    },
    /// A picture, by relationship id, with its crop (left, top, right, bottom fractions)
    /// and opacity.
    Picture {
        rel: String,
        crop: [f32; 4],
        alpha: f32,
        /// Repeated at this scale of its natural size, instead of stretched.
        tile: Option<(f32, f32)>,
    },
}

/// The fill an element holds (`a:solidFill`, `a:gradFill`…), if it holds one.
pub fn fill(parent: &Node, ctx: &Colors) -> Option<Fill> {
    parent.children.iter().find_map(|c| fill_element(c, ctx))
}

pub fn fill_element(el: &Node, ctx: &Colors) -> Option<Fill> {
    Some(match el.name.as_str() {
        "noFill" => Fill::None,
        "solidFill" => match color(el, ctx) {
            Some(c) => Fill::Solid(c),
            None => Fill::None,
        },
        "gradFill" => {
            let mut stops: Vec<(f32, Rgba)> = el
                .get("gsLst")
                .all("gs")
                .filter_map(|gs| {
                    Some((
                        gs.num("pos").unwrap_or(0.0) as f32 / 100_000.0,
                        color(gs, ctx)?,
                    ))
                })
                .collect();
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            if stops.is_empty() {
                return Some(Fill::None);
            }
            let radial = el
                .child("path")
                .is_some_and(|p| matches!(p.attr("path"), Some("circle" | "rect" | "shape")));
            let angle = (!radial).then(|| {
                el.child("lin")
                    .and_then(|l| l.num("ang"))
                    .map_or(90.0, |a| a as f32 / 60000.0)
            });
            let center =
                el.child("path")
                    .and_then(|p| p.child("fillToRect"))
                    .map_or((0.5, 0.5), |r| {
                        let v = |k: &str| r.num(k).unwrap_or(0.0) as f32 / 100_000.0;
                        let (l, t, rr, b) = (v("l"), v("t"), v("r"), v("b"));
                        (l + (1.0 - l - rr) / 2.0, t + (1.0 - t - b) / 2.0)
                    });
            Fill::Gradient {
                stops,
                angle,
                center,
            }
        }
        "pattFill" => {
            // A pattern, as the mix of its two colours.
            let fg = el
                .child("fgClr")
                .and_then(|n| color(n, ctx))
                .unwrap_or(Rgba::BLACK);
            let bg = el
                .child("bgClr")
                .and_then(|n| color(n, ctx))
                .unwrap_or(Rgba::WHITE);
            let mix = |a: f32, b: f32| a * 0.4 + b * 0.6;
            Fill::Solid(Rgba {
                r: mix(fg.r, bg.r),
                g: mix(fg.g, bg.g),
                b: mix(fg.b, bg.b),
                a: fg.a.max(bg.a),
            })
        }
        "blipFill" => {
            let blip = el.get("blip");
            let rel = blip.attr("r:embed")?.to_string();
            let crop = el.child("srcRect").map_or([0.0; 4], |r| {
                let v = |k: &str| r.num(k).unwrap_or(0.0) as f32 / 100_000.0;
                [v("l"), v("t"), v("r"), v("b")]
            });
            let alpha = blip
                .child("alphaModFix")
                .and_then(|a| a.num("amt"))
                .map_or(1.0, |a| a as f32 / 100_000.0);
            let tile = el.child("tile").map(|t| {
                let v = |k: &str| t.num(k).map_or(1.0, |v| v as f32 / 100_000.0);
                (v("sx"), v("sy"))
            });
            Fill::Picture {
                rel,
                crop,
                alpha,
                tile,
            }
        }
        "grpFill" => return None,
        _ => return None,
    })
}

/// A style reference (`a:fillRef`, `a:lnRef`, `a:bgRef`): the theme entry it points at and
/// the colour standing in for `phClr`.
pub fn style_ref<'n>(
    theme: &'n Theme,
    r: &Node,
    list: &'n [Node],
    ctx: &Colors,
) -> Option<(&'n Node, Option<Rgba>)> {
    let idx = r.num("idx")? as usize;
    if idx == 0 {
        return None;
    }
    let entry = if idx >= 1001 {
        theme.bg_fills.get(idx - 1001)?
    } else {
        list.get(idx - 1)?
    };
    Some((entry, color(r, ctx)))
}

/// A fill as paint for a box of `w`×`h` placed on the page by `m`.
pub fn paint(fill: &Fill, w: f32, h: f32, m: &Affine) -> Option<Paint> {
    match fill {
        Fill::None | Fill::Picture { .. } => None,
        Fill::Solid(c) => Some(Paint::Solid(*c)),
        Fill::Gradient {
            stops,
            angle,
            center,
        } => {
            if stops.len() == 1 {
                return Some(Paint::Solid(stops[0].1));
            }
            match angle {
                Some(a) => {
                    let (s, c) = a.to_radians().sin_cos();
                    let half = ((w * c).abs() + (h * s).abs()) / 2.0;
                    let (cx, cy) = (w / 2.0, h / 2.0);
                    let from = canvas::apply(m, cx - c * half, cy - s * half);
                    let to = canvas::apply(m, cx + c * half, cy + s * half);
                    Some(Paint::Linear {
                        from,
                        to,
                        stops: stops.clone(),
                    })
                }
                None => {
                    let (cx, cy) = (center.0 * w, center.1 * h);
                    let radius = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
                        .iter()
                        .map(|(x, y)| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt())
                        .fold(0.0f32, f32::max);
                    let scale = (m[0] * m[0] + m[1] * m[1]).sqrt();
                    Some(Paint::Radial {
                        center: canvas::apply(m, cx, cy),
                        radius: radius * scale,
                        stops: stops.clone(),
                    })
                }
            }
        }
    }
}

/// The ends of a line: none, or a head shape with its width and length factors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrow {
    pub kind: ArrowKind,
    pub width: f32,
    pub length: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowKind {
    Triangle,
    Stealth,
    Diamond,
    Oval,
    Open,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub width: Option<f32>,
    /// `Some(None)` when the line is explicitly hidden.
    pub color: Option<Option<Rgba>>,
    pub dash: Option<Vec<f32>>,
    pub cap: Option<Cap>,
    pub join: Option<Join>,
    pub head: Option<Arrow>,
    pub tail: Option<Arrow>,
}

impl Line {
    /// Applies the properties an `a:ln` element sets.
    pub fn merge(&mut self, ln: &Node, ctx: &Colors) {
        if let Some(w) = ln.num("w") {
            self.width = Some(emu(w));
        }
        match ln.attr("cap") {
            Some("rnd") => self.cap = Some(Cap::Round),
            Some("sq") => self.cap = Some(Cap::Square),
            Some("flat") => self.cap = Some(Cap::Butt),
            _ => {}
        }
        for c in &ln.children {
            match c.name.as_str() {
                "noFill" => self.color = Some(None),
                "solidFill" => self.color = Some(color(c, ctx)),
                "gradFill" => {
                    // A gradient outline, drawn in the colour at its middle.
                    if let Some(Fill::Gradient { stops, .. }) = fill_element(c, ctx) {
                        self.color = Some(
                            stops
                                .iter()
                                .min_by(|a, b| (a.0 - 0.5).abs().total_cmp(&(b.0 - 0.5).abs()))
                                .map(|s| s.1),
                        );
                    }
                }
                "pattFill" => {
                    if let Some(Fill::Solid(s)) = fill_element(c, ctx) {
                        self.color = Some(Some(s));
                    }
                }
                "prstDash" => {
                    let pattern: &[f32] = match c.attr("val").unwrap_or("solid") {
                        "dot" => &[1.0, 3.0],
                        "dash" => &[4.0, 3.0],
                        "lgDash" => &[8.0, 3.0],
                        "dashDot" => &[4.0, 3.0, 1.0, 3.0],
                        "lgDashDot" => &[8.0, 3.0, 1.0, 3.0],
                        "lgDashDotDot" => &[8.0, 3.0, 1.0, 3.0, 1.0, 3.0],
                        "sysDash" => &[3.0, 1.0],
                        "sysDot" => &[1.0, 1.0],
                        "sysDashDot" => &[3.0, 1.0, 1.0, 1.0],
                        "sysDashDotDot" => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
                        _ => &[],
                    };
                    self.dash = Some(pattern.to_vec());
                }
                "round" => self.join = Some(Join::Round),
                "bevel" => self.join = Some(Join::Bevel),
                "miter" => self.join = Some(Join::Miter),
                "headEnd" => self.head = arrow(c),
                "tailEnd" => self.tail = arrow(c),
                _ => {}
            }
        }
    }

    pub fn stroke(&self) -> Option<Stroke> {
        let color = self.color.flatten()?;
        let width = self.width.unwrap_or(0.75).max(0.25);
        Some(Stroke {
            color,
            width,
            dash: self
                .dash
                .as_ref()
                .map(|d| d.iter().map(|v| v * width).collect())
                .unwrap_or_default(),
            cap: self.cap.unwrap_or_default(),
            join: self.join.unwrap_or(Join::Round),
        })
    }
}

fn arrow(n: &Node) -> Option<Arrow> {
    let kind = match n.attr("type")? {
        "triangle" => ArrowKind::Triangle,
        "stealth" => ArrowKind::Stealth,
        "diamond" => ArrowKind::Diamond,
        "oval" => ArrowKind::Oval,
        "arrow" => ArrowKind::Open,
        _ => return None,
    };
    let size = |k: &str| match n.attr(k) {
        Some("sm") => 2.0,
        Some("lg") => 5.0,
        _ => 3.0,
    };
    Some(Arrow {
        kind,
        width: size("w"),
        length: size("len"),
    })
}

/// The outline of an arrowhead at `tip`, pointing away from `from`.
pub fn arrowhead(
    a: &Arrow,
    tip: (f32, f32),
    from: (f32, f32),
    line_width: f32,
) -> (Vec<Seg>, bool) {
    // Heads of thin lines are drawn as for a 2 pt line, as PowerPoint does.
    let lw = line_width.max(2.0);
    let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt().max(0.001);
    let (ux, uy) = (dx / len, dy / len);
    let (px, py) = (-uy, ux);
    let (l, w) = (a.length * lw, a.width * lw / 2.0);
    let at = |along: f32, across: f32| {
        (
            tip.0 - ux * along + px * across,
            tip.1 - uy * along + py * across,
        )
    };
    let poly = |pts: &[(f32, f32)], close: bool| {
        let mut segs = vec![Seg::Move(pts[0].0, pts[0].1)];
        segs.extend(pts[1..].iter().map(|p| Seg::Line(p.0, p.1)));
        if close {
            segs.push(Seg::Close);
        }
        segs
    };
    match a.kind {
        ArrowKind::Triangle => (poly(&[tip, at(l, w), at(l, -w)], true), true),
        ArrowKind::Stealth => (
            poly(&[tip, at(l, w), at(l * 0.6, 0.0), at(l, -w)], true),
            true,
        ),
        ArrowKind::Diamond => (
            poly(
                &[at(-l / 2.0, 0.0), at(0.0, w), at(l / 2.0, 0.0), at(0.0, -w)],
                true,
            ),
            true,
        ),
        ArrowKind::Oval => {
            let k = 0.5523;
            let (rx, ry) = (l / 2.0, w);
            let c = tip;
            let pt = |x: f32, y: f32| (c.0 + ux * x + px * y, c.1 + uy * x + py * y);
            let p = [pt(rx, 0.0), pt(0.0, ry), pt(-rx, 0.0), pt(0.0, -ry)];
            let mut segs = vec![Seg::Move(p[0].0, p[0].1)];
            let ctrl = [
                (pt(rx, ry * k), pt(rx * k, ry)),
                (pt(-rx * k, ry), pt(-rx, ry * k)),
                (pt(-rx, -ry * k), pt(-rx * k, -ry)),
                (pt(rx * k, -ry), pt(rx, -ry * k)),
            ];
            for i in 0..4 {
                let e = p[(i + 1) % 4];
                let (c1, c2) = ctrl[i];
                segs.push(Seg::Cubic(c1.0, c1.1, c2.0, c2.1, e.0, e.1));
            }
            segs.push(Seg::Close);
            (segs, true)
        }
        ArrowKind::Open => (poly(&[at(l, w), tip, at(l, -w)], false), false),
    }
}

/// Items drawing the outline of a geometry, with arrowheads at the ends of open paths.
pub fn outline(
    geom: &crate::geometry::Geometry,
    line: &Line,
    m: &Affine,
    items: &mut Vec<crate::canvas::Item>,
) {
    use crate::canvas::Item;
    let Some(stroke) = line.stroke() else { return };
    for sub in geom.paths.iter().filter(|p| p.stroke) {
        let path = canvas::transform_path(&sub.segs, m);
        // Arrowheads at the ends of open paths.
        let open = !path.iter().any(|s| matches!(s, Seg::Close));
        if open {
            let points: Vec<(f32, f32)> = path
                .iter()
                .flat_map(|s| match *s {
                    Seg::Move(x, y) | Seg::Line(x, y) => vec![(x, y)],
                    Seg::Cubic(x1, y1, x2, y2, x, y) => vec![(x1, y1), (x2, y2), (x, y)],
                    Seg::Close => vec![],
                })
                .collect();
            let away = |from: (f32, f32), forward: bool| {
                let far = |p: &&(f32, f32)| (p.0 - from.0).abs() + (p.1 - from.1).abs() > 0.01;
                if forward {
                    points.iter().find(far).copied()
                } else {
                    points.iter().rev().find(far).copied()
                }
            };
            if points.len() >= 2 {
                let (start, end) = (points[0], points[points.len() - 1]);
                let ends = [
                    (line.head, start, away(start, true)),
                    (line.tail, end, away(end, false)),
                ];
                for (arrow, tip, from) in ends {
                    if let (Some(a), Some(from)) = (arrow, from) {
                        let (segs, filled) = arrowhead(&a, tip, from, stroke.width);
                        items.push(Item::Path {
                            path: segs,
                            fill: filled.then_some(canvas::Paint::Solid(stroke.color)),
                            stroke: (!filled).then(|| stroke.clone()),
                        });
                    }
                }
            }
        }
        items.push(Item::Path {
            path,
            fill: None,
            stroke: Some(stroke.clone()),
        });
    }
}

/// A bullet character in a symbol font, as the Unicode character it shows.
pub fn symbol(c: &str, font: Option<&str>) -> (String, Option<crate::fonts::Face>) {
    let font = font.unwrap_or("").to_ascii_lowercase();
    let ch = c.chars().next().unwrap_or('•');
    // Symbol fonts are often written in the private use area.
    let ch = match ch as u32 {
        0xF020..=0xF0FF => char::from_u32(ch as u32 - 0xF000).unwrap_or(ch),
        _ => ch,
    };
    let mapped = if font.starts_with("wingdings") {
        match ch {
            '§' | 'n' => '■',
            'l' => '●',
            'q' | 'o' => '□',
            'v' => '❖',
            'Ø' | 'Ü' | 'à' | 'è' => '➢',
            'ü' => '✓',
            'û' | 'ý' => '✗',
            '¨' => '◻',
            'w' => '⬥',
            'u' => '◆',
            _ if (ch as u32) >= 0xF000 => '•',
            _ => '•',
        }
    } else if font.starts_with("symbol") {
        match ch {
            '·' | '\u{F0B7}' => '•',
            'Þ' => '⇒',
            'à' => '◊',
            _ if (ch as u32) >= 0xF000 => '•',
            c => c,
        }
    } else if (ch as u32) >= 0xF000 && (ch as u32) <= 0xF0FF {
        '•'
    } else {
        ch
    };
    let face = (font.starts_with("wingdings") || font.starts_with("symbol"))
        .then_some(crate::fonts::Face::REGULAR);
    (mapped.to_string(), face)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml;

    #[test]
    fn colours_take_their_modifiers() {
        let theme = Theme::default();
        let ctx = Colors::plain(&theme);
        let n = xml::parse("<a:solidFill><a:schemeClr val=\"tx1\"><a:lumMod val=\"50000\"/><a:lumOff val=\"50000\"/></a:schemeClr></a:solidFill>");
        let c = color(&n, &ctx).unwrap();
        assert!((c.r - 0.5).abs() < 0.01, "{c:?}");
        let n = xml::parse("<a:solidFill><a:srgbClr val=\"4472C4\"><a:alpha val=\"50000\"/></a:srgbClr></a:solidFill>");
        let c = color(&n, &ctx).unwrap();
        assert_eq!(c.to_hex(), "4472C4");
        assert!((c.a - 0.5).abs() < 0.01);
        let n = xml::parse("<a:solidFill><a:schemeClr val=\"accent1\"><a:tint val=\"0\"/></a:schemeClr></a:solidFill>");
        assert_eq!(color(&n, &ctx).unwrap().to_hex(), "FFFFFF");
    }

    #[test]
    fn symbol_bullets_become_unicode() {
        assert_eq!(symbol("§", Some("Wingdings")).0, "■");
        assert_eq!(symbol("\u{F0B7}", Some("Symbol")).0, "•");
        assert_eq!(symbol("•", Some("Arial")).0, "•");
    }
}
