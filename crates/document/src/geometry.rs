//! Shape outlines as DrawingML defines them: guide formulas evaluated for a shape's size,
//! then paths of lines, arcs and curves.
//!
//! The preset shapes are the definitions published with ECMA-376
//! (`presetShapeDefinitions.xml`), kept without their connection sites and handles and
//! compressed in `presets.xml.z`. Custom shapes use the same language.

use crate::canvas::Seg;
use crate::xml::{self, Node};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::io::Read;

const PRESETS: &[u8] = include_bytes!("presets.xml.z");

/// How a path is filled: the shape's fill, a darker or lighter version of it, or not at
/// all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    None,
    Normal,
    Darken,
    DarkenLess,
    Lighten,
    LightenLess,
}

#[derive(Clone, Debug)]
pub struct SubPath {
    pub segs: Vec<Seg>,
    pub fill: Fill,
    pub stroke: bool,
}

#[derive(Clone, Debug)]
pub struct Geometry {
    pub paths: Vec<SubPath>,
    /// Where text goes: left, top, right and bottom.
    pub text: [f32; 4],
}

/// The preset definitions, parsed once per conversion.
pub struct Presets(HashMap<String, Node>);

impl Presets {
    pub fn load() -> Presets {
        let mut xml = String::new();
        let _ = flate2::read::ZlibDecoder::new(PRESETS).read_to_string(&mut xml);
        let root = xml::parse(&xml);
        Presets(
            root.children
                .into_iter()
                .map(|n| (n.name.clone(), n))
                .collect(),
        )
    }

    /// A preset shape at a size, with the adjust values the shape overrides.
    pub fn shape(&self, name: &str, w: f32, h: f32, overrides: Option<&Node>) -> Option<Geometry> {
        let def = self.0.get(name)?;
        Some(build(def, w, h, overrides))
    }
}

/// A rectangle, the shape of anything without geometry of its own.
pub fn rectangle(w: f32, h: f32) -> Geometry {
    Geometry {
        paths: vec![SubPath {
            segs: crate::canvas::rect_path(0.0, 0.0, w, h),
            fill: Fill::Normal,
            stroke: true,
        }],
        text: [0.0, 0.0, w, h],
    }
}

/// A custom shape (`a:custGeom`) at a size.
pub fn custom(def: &Node, w: f32, h: f32) -> Geometry {
    build(def, w, h, None)
}

struct Guides {
    values: HashMap<String, f64>,
}

impl Guides {
    fn new(w: f64, h: f64) -> Guides {
        let mut values = HashMap::new();
        let (ss, ls) = (w.min(h), w.max(h));
        let builtins: [(&str, f64); 41] = [
            ("w", w),
            ("h", h),
            ("l", 0.0),
            ("t", 0.0),
            ("r", w),
            ("b", h),
            ("hc", w / 2.0),
            ("vc", h / 2.0),
            ("wd2", w / 2.0),
            ("wd3", w / 3.0),
            ("wd4", w / 4.0),
            ("wd5", w / 5.0),
            ("wd6", w / 6.0),
            ("wd8", w / 8.0),
            ("wd10", w / 10.0),
            ("wd12", w / 12.0),
            ("wd32", w / 32.0),
            ("hd2", h / 2.0),
            ("hd3", h / 3.0),
            ("hd4", h / 4.0),
            ("hd5", h / 5.0),
            ("hd6", h / 6.0),
            ("hd8", h / 8.0),
            ("hd10", h / 10.0),
            ("ls", ls),
            ("ss", ss),
            ("ssd2", ss / 2.0),
            ("ssd4", ss / 4.0),
            ("ssd6", ss / 6.0),
            ("ssd8", ss / 8.0),
            ("ssd16", ss / 16.0),
            ("ssd32", ss / 32.0),
            ("cd2", 10_800_000.0),
            ("cd4", 5_400_000.0),
            ("cd8", 2_700_000.0),
            ("3cd4", 16_200_000.0),
            ("3cd8", 8_100_000.0),
            ("5cd8", 13_500_000.0),
            ("7cd8", 18_900_000.0),
            ("hd12", h / 12.0),
            ("hd32", h / 32.0),
        ];
        for (k, v) in builtins {
            values.insert(k.to_string(), v);
        }
        Guides { values }
    }

    fn get(&self, token: &str) -> f64 {
        self.values
            .get(token)
            .copied()
            .or_else(|| token.parse().ok())
            .unwrap_or(0.0)
    }

    fn eval(&self, formula: &str) -> f64 {
        let mut parts = formula.split_whitespace();
        let op = parts.next().unwrap_or("val");
        let args: Vec<f64> = parts.map(|t| self.get(t)).collect();
        let a = |i: usize| args.get(i).copied().unwrap_or(0.0);
        // Angles are in 60000ths of a degree.
        let rad = |v: f64| v / 60000.0 * PI / 180.0;
        match op {
            "val" => a(0),
            "*/" => {
                if a(2) == 0.0 {
                    0.0
                } else {
                    a(0) * a(1) / a(2)
                }
            }
            "+-" => a(0) + a(1) - a(2),
            "+/" => {
                if a(2) == 0.0 {
                    0.0
                } else {
                    (a(0) + a(1)) / a(2)
                }
            }
            "?:" => {
                if a(0) > 0.0 {
                    a(1)
                } else {
                    a(2)
                }
            }
            "abs" => a(0).abs(),
            "at2" => a(1).atan2(a(0)) * 180.0 / PI * 60000.0,
            "cat2" => a(0) * a(2).atan2(a(1)).cos(),
            "sat2" => a(0) * a(2).atan2(a(1)).sin(),
            "cos" => a(0) * rad(a(1)).cos(),
            "sin" => a(0) * rad(a(1)).sin(),
            "tan" => a(0) * rad(a(1)).tan(),
            "max" => a(0).max(a(1)),
            "min" => a(0).min(a(1)),
            "mod" => (a(0) * a(0) + a(1) * a(1) + a(2) * a(2)).sqrt(),
            "pin" => {
                if a(1) < a(0) {
                    a(0)
                } else if a(1) > a(2) {
                    a(2)
                } else {
                    a(1)
                }
            }
            "sqrt" => a(0).max(0.0).sqrt(),
            _ => 0.0,
        }
    }

    fn define(&mut self, list: &Node) {
        for gd in list.all("gd") {
            if let (Some(name), Some(f)) = (gd.attr("name"), gd.attr("fmla")) {
                let v = self.eval(f);
                self.values
                    .insert(name.to_string(), if v.is_finite() { v } else { 0.0 });
            }
        }
    }
}

fn build(def: &Node, w: f32, h: f32, overrides: Option<&Node>) -> Geometry {
    let (w, h) = (f64::from(w.max(0.0)), f64::from(h.max(0.0)));
    let mut g = Guides::new(w, h);
    g.define(def.get("avLst"));
    if let Some(o) = overrides {
        g.define(o);
    }
    g.define(def.get("gdLst"));
    let text = match def.child("rect") {
        Some(r) => {
            let v = |k: &str| r.attr(k).map(|t| g.get(t));
            [
                v("l").unwrap_or(0.0) as f32,
                v("t").unwrap_or(0.0) as f32,
                v("r").unwrap_or(w) as f32,
                v("b").unwrap_or(h) as f32,
            ]
        }
        None => [0.0, 0.0, w as f32, h as f32],
    };
    let mut paths = Vec::new();
    for p in def.get("pathLst").all("path") {
        // A path may use its own coordinate space.
        let pw = p.num("w").filter(|v| *v > 0.0);
        let ph = p.num("h").filter(|v| *v > 0.0);
        let sx = pw.map_or(1.0, |pw| w / pw);
        let sy = ph.map_or(1.0, |ph| h / ph);
        let fill = match p.attr("fill") {
            Some("none") => Fill::None,
            Some("darken") => Fill::Darken,
            Some("darkenLess") => Fill::DarkenLess,
            Some("lighten") => Fill::Lighten,
            Some("lightenLess") => Fill::LightenLess,
            _ => Fill::Normal,
        };
        let stroke = p.flag("stroke") != Some(false);
        let pt = |n: &Node| -> (f64, f64) {
            let x = n.attr("x").map_or(0.0, |t| g.get(t));
            let y = n.attr("y").map_or(0.0, |t| g.get(t));
            (x * sx, y * sy)
        };
        let mut segs = Vec::new();
        let mut cur = (0.0f64, 0.0f64);
        let mut start = (0.0f64, 0.0f64);
        for cmd in &p.children {
            let pts: Vec<(f64, f64)> = cmd.all("pt").map(&pt).collect();
            match cmd.name.as_str() {
                "moveTo" => {
                    if let Some(&q) = pts.first() {
                        segs.push(Seg::Move(q.0 as f32, q.1 as f32));
                        cur = q;
                        start = q;
                    }
                }
                "lnTo" => {
                    if let Some(&q) = pts.first() {
                        segs.push(Seg::Line(q.0 as f32, q.1 as f32));
                        cur = q;
                    }
                }
                "cubicBezTo" if pts.len() >= 3 => {
                    segs.push(Seg::Cubic(
                        pts[0].0 as f32,
                        pts[0].1 as f32,
                        pts[1].0 as f32,
                        pts[1].1 as f32,
                        pts[2].0 as f32,
                        pts[2].1 as f32,
                    ));
                    cur = pts[2];
                }
                "quadBezTo" if pts.len() >= 2 => {
                    let (p0, p1, p2) = (cur, pts[0], pts[1]);
                    let c1 = (
                        p0.0 + 2.0 / 3.0 * (p1.0 - p0.0),
                        p0.1 + 2.0 / 3.0 * (p1.1 - p0.1),
                    );
                    let c2 = (
                        p2.0 + 2.0 / 3.0 * (p1.0 - p2.0),
                        p2.1 + 2.0 / 3.0 * (p1.1 - p2.1),
                    );
                    segs.push(Seg::Cubic(
                        c1.0 as f32,
                        c1.1 as f32,
                        c2.0 as f32,
                        c2.1 as f32,
                        p2.0 as f32,
                        p2.1 as f32,
                    ));
                    cur = p2;
                }
                "arcTo" => {
                    let v = |k: &str| cmd.attr(k).map_or(0.0, |t| g.get(t));
                    let (wr, hr) = (v("wR") * sx, v("hR") * sy);
                    let (st, sw) = (v("stAng") / 60000.0, v("swAng") / 60000.0);
                    if segs.is_empty() {
                        segs.push(Seg::Move(cur.0 as f32, cur.1 as f32));
                    }
                    cur = arc(&mut segs, cur, wr, hr, st, sw);
                }
                "close" => {
                    segs.push(Seg::Close);
                    cur = start;
                }
                _ => {}
            }
        }
        if !segs.is_empty() {
            paths.push(SubPath { segs, fill, stroke });
        }
    }
    Geometry { paths, text }
}

/// The parameter of an ellipse point seen at `angle` degrees from the centre.
fn parametric(angle: f64, wr: f64, hr: f64) -> f64 {
    let a = angle.to_radians();
    (wr * a.sin()).atan2(hr * a.cos())
}

/// An elliptical arc from the current point, as cubic curves of at most 90°.
fn arc(segs: &mut Vec<Seg>, cur: (f64, f64), wr: f64, hr: f64, st: f64, sw: f64) -> (f64, f64) {
    if wr == 0.0 || hr == 0.0 {
        return cur;
    }
    let t0 = parametric(st, wr, hr);
    let t1 = parametric(st + sw, wr, hr);
    // Keep the sweep's direction and full turns.
    let mut sweep = t1 - t0;
    let turns = (sw / 360.0).trunc();
    if sw > 0.0 {
        while sweep <= 0.0 {
            sweep += 2.0 * PI;
        }
    } else if sw < 0.0 {
        while sweep >= 0.0 {
            sweep -= 2.0 * PI;
        }
    }
    if turns.abs() >= 1.0 {
        sweep = sw.to_radians();
    }
    let (cx, cy) = (cur.0 - wr * t0.cos(), cur.1 - hr * t0.sin());
    let n = (sweep.abs() / (PI / 2.0)).ceil().max(1.0) as usize;
    let step = sweep / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let mut t = t0;
    let mut end = cur;
    for _ in 0..n {
        let (s0, c0) = t.sin_cos();
        let (s1, c1) = (t + step).sin_cos();
        let p0 = (cx + wr * c0, cy + hr * s0);
        let p3 = (cx + wr * c1, cy + hr * s1);
        let p1 = (p0.0 - k * wr * s0, p0.1 + k * hr * c0);
        let p2 = (p3.0 + k * wr * s1, p3.1 - k * hr * c1);
        segs.push(Seg::Cubic(
            p1.0 as f32,
            p1.1 as f32,
            p2.0 as f32,
            p2.1 as f32,
            p3.0 as f32,
            p3.1 as f32,
        ));
        t += step;
        end = p3;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_built_for_their_size() {
        let presets = Presets::load();
        assert!(presets.0.len() > 180, "{}", presets.0.len());
        let rect = presets.shape("rect", 100.0, 50.0, None).unwrap();
        assert_eq!(rect.text, [0.0, 0.0, 100.0, 50.0]);
        let ellipse = presets.shape("ellipse", 100.0, 50.0, None).unwrap();
        // The ellipse's text box sits inside it.
        assert!(ellipse.text[0] > 10.0 && ellipse.text[2] < 90.0);
        let curves = ellipse.paths[0]
            .segs
            .iter()
            .filter(|s| matches!(s, Seg::Cubic(..)))
            .count();
        assert_eq!(curves, 4);
        // The rightmost point of the ellipse is at x = 100.
        let max_x = ellipse.paths[0]
            .segs
            .iter()
            .filter_map(|s| match s {
                Seg::Cubic(.., x, _) => Some(*x),
                _ => None,
            })
            .fold(0.0f32, f32::max);
        assert!((max_x - 100.0).abs() < 0.01, "{max_x}");
        let arrow = presets.shape("rightArrow", 200.0, 100.0, None).unwrap();
        assert!(arrow.paths[0].segs.len() >= 7);
        let overrides = xml::parse("<avLst><gd name=\"adj\" fmla=\"val 50000\"/></avLst>");
        let round = presets
            .shape("roundRect", 100.0, 100.0, Some(&overrides))
            .unwrap();
        // Fully rounded corners: the outline starts halfway down the left edge.
        assert!(
            matches!(round.paths[0].segs[0], Seg::Move(x, y) if x == 0.0 && (y - 50.0).abs() < 0.01)
        );
    }
}
