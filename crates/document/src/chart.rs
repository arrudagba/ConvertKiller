//! Charts of Office files (`c:chartSpace`) drawn from the values they cache: column, bar,
//! line, area, scatter, pie and doughnut charts, with their title, legend, axes,
//! gridlines and data labels, in the colours of the theme.

use crate::canvas::{
    self, Align, Anchor, Cap, Item, Join, Paint, Para, Rgba, Run, Seg, Stroke, TextBox,
};
use crate::drawingml::{self, Colors, Fill, Theme};
use crate::fonts::{Face, Family};
use crate::xml::Node;
use std::f32::consts::PI;

struct Series {
    name: String,
    values: Vec<Option<f64>>,
    /// X values of a scatter chart.
    xs: Vec<Option<f64>>,
    color: Rgba,
    /// Colours of single points (pie slices).
    points: Vec<(usize, Rgba)>,
    line: bool,
    marker: bool,
}

struct Group {
    kind: String,
    horizontal: bool,
    grouping: String,
    vary: bool,
    gap: f32,
    hole: f32,
    first_angle: f32,
    series: Vec<Series>,
    labels: Labels,
}

#[derive(Clone, Copy, Default)]
struct Labels {
    value: bool,
    percent: bool,
    category: bool,
}

struct Style<'a> {
    colors: &'a Colors<'a>,
    face: Face,
    size: f32,
    text: Rgba,
}

fn val(n: Option<&Node>) -> Option<&str> {
    n?.attr("val")
}

fn cache(n: Option<&Node>) -> Vec<(usize, String)> {
    let Some(n) = n else { return Vec::new() };
    let Some(c) = n
        .find("strCache")
        .or_else(|| n.find("numCache"))
        .or_else(|| n.find("strLit"))
        .or_else(|| n.find("numLit"))
    else {
        return Vec::new();
    };
    c.all("pt")
        .filter_map(|p| Some((p.num("idx")? as usize, p.get("v").text.trim().to_string())))
        .collect()
}

fn numbers(n: Option<&Node>) -> Vec<Option<f64>> {
    let pts = cache(n);
    let len = n
        .and_then(|n| n.find("ptCount"))
        .and_then(|c| c.num("val"))
        .map_or(0, |v| v as usize)
        .max(pts.iter().map(|p| p.0 + 1).max().unwrap_or(0))
        .min(10_000);
    let mut out = vec![None; len];
    for (i, v) in pts {
        if let Some(slot) = out.get_mut(i) {
            *slot = v.parse().ok();
        }
    }
    out
}

/// The colour of the n-th series or point when the file gives none.
fn auto_color(colors: &Colors, n: usize) -> Rgba {
    let base = colors
        .scheme(&format!("accent{}", n % 6 + 1))
        .unwrap_or(Rgba::hex(0x4472C4));
    // Later rounds are darker, then lighter.
    let round = n / 6;
    if round == 0 {
        return base;
    }
    let f = if round % 2 == 1 { 0.6 } else { 1.4 };
    let c = |v: f32| {
        if f < 1.0 {
            v * f
        } else {
            v + (1.0 - v) * (f - 1.0)
        }
    };
    Rgba::rgb(c(base.r), c(base.g), c(base.b))
}

fn sp_color(sp: Option<&Node>, colors: &Colors) -> Option<Rgba> {
    let sp = sp?;
    match drawingml::fill(sp, colors) {
        Some(Fill::Solid(c)) => Some(c),
        Some(Fill::Gradient { stops, .. }) => stops.first().map(|s| s.1),
        Some(Fill::None) => None,
        _ => sp
            .child("ln")
            .and_then(|l| drawingml::fill(l, colors))
            .and_then(|f| match f {
                Fill::Solid(c) => Some(c),
                _ => None,
            }),
    }
}

fn line_color(sp: Option<&Node>, colors: &Colors) -> Option<Rgba> {
    let ln = sp?.child("ln")?;
    match drawingml::fill(ln, colors)? {
        Fill::Solid(c) => Some(c),
        Fill::Gradient { stops, .. } => stops.first().map(|s| s.1),
        _ => None,
    }
}

fn rich_text(n: Option<&Node>) -> Option<String> {
    let rich = n?.find("rich")?;
    let lines: Vec<String> = rich
        .all("p")
        .map(|p| p.all("r").map(|r| r.get("t").text.clone()).collect())
        .collect();
    let t = lines.join("\n");
    (!t.trim().is_empty()).then_some(t)
}

#[allow(clippy::too_many_arguments)]
fn text_item(
    style: &Style,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    align: Align,
    anchor: Anchor,
    bold: bool,
) -> Item {
    let width = 2000.0;
    let x0 = match align {
        Align::Center => x - width / 2.0,
        Align::Right => x - width,
        _ => x,
    };
    let height = size * 1.3 * (text.lines().count().max(1) as f32);
    let y0 = match anchor {
        Anchor::Middle => y - height / 2.0,
        Anchor::Bottom => y - height,
        Anchor::Top => y,
    };
    let face = Face { bold, ..style.face };
    Item::Text(Box::new(TextBox {
        transform: canvas::translate(x0, y0),
        width,
        height,
        anchor,
        wrap: false,
        paragraphs: text
            .split('\n')
            .map(|line| Para {
                align,
                runs: vec![Run::new(line, face, size, style.text)],
                end_size: size,
                end_face: face,
                ..Para::default()
            })
            .collect(),
        space_above: false,
        ..TextBox::default()
    }))
}

fn rect(items: &mut Vec<Item>, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
    items.push(Item::Path {
        path: canvas::rect_path(x.min(x + w), y.min(y + h), w.abs(), h.abs()),
        fill: Some(Paint::Solid(color)),
        stroke: None,
    });
}

fn line(items: &mut Vec<Item>, pts: &[(f32, f32)], color: Rgba, width: f32) {
    if pts.len() < 2 {
        return;
    }
    let mut path = vec![Seg::Move(pts[0].0, pts[0].1)];
    path.extend(pts[1..].iter().map(|p| Seg::Line(p.0, p.1)));
    items.push(Item::Path {
        path,
        fill: None,
        stroke: Some(Stroke {
            color,
            width,
            dash: Vec::new(),
            cap: Cap::Round,
            join: Join::Round,
        }),
    });
}

/// A round step for an axis: 1, 2 or 5 times a power of ten.
fn nice_step(range: f64, ticks: f64) -> f64 {
    if range <= 0.0 || !range.is_finite() {
        return 1.0;
    }
    let raw = range / ticks;
    let mag = 10f64.powf(raw.log10().floor());
    let n = raw / mag;
    let nice = if n <= 1.0 {
        1.0
    } else if n <= 2.0 {
        2.0
    } else if n <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

/// A number as an axis or data label shows it, from the Excel format code.
fn format(v: f64, code: &str) -> String {
    let code = code.trim();
    let percent = code.contains('%');
    let v = if percent { v * 100.0 } else { v };
    let decimals = code
        .split('.')
        .nth(1)
        .map(|d| d.chars().take_while(|c| *c == '0' || *c == '#').count())
        .unwrap_or(if code.is_empty() || code == "General" {
            usize::MAX
        } else {
            0
        });
    let mut s = if decimals == usize::MAX {
        let r = (v * 1e6).round() / 1e6;
        let t = format!("{r}");
        if t.contains('e') {
            format!("{r:.2}")
        } else {
            t
        }
    } else {
        // Halves round away from zero, as spreadsheets do.
        let f = 10f64.powi(decimals.min(12) as i32);
        format!("{:.decimals$}", (v * f).round() / f)
    };
    if code.contains(",") && !code.starts_with(',') {
        // Thousands separators.
        let (int, frac) = s.split_once('.').map_or((s.clone(), None), |(a, b)| {
            (a.to_string(), Some(b.to_string()))
        });
        let neg = int.starts_with('-');
        let digits: Vec<char> = int.trim_start_matches('-').chars().collect();
        let mut grouped = String::new();
        for (i, c) in digits.iter().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(*c);
        }
        s = format!(
            "{}{}{}",
            if neg { "-" } else { "" },
            grouped,
            frac.map(|f| format!(".{f}")).unwrap_or_default()
        );
    }
    if let Some(prefix) = code
        .chars()
        .next()
        .filter(|c| matches!(c, '$' | '€' | '£' | '¥'))
    {
        s = format!("{prefix}{s}");
    }
    if percent {
        s.push('%');
    }
    s
}

pub fn render(root: &Node, w: f32, h: f32, colors: &Colors, theme: &Theme) -> Vec<Item> {
    let chart = root.get("chart");
    let size = root
        .at(&["txPr"])
        .and_then(|t| t.find("defRPr"))
        .and_then(|d| d.num("sz"))
        .map_or(10.0, |v| v as f32 / 100.0);
    let text_color = root
        .at(&["txPr"])
        .and_then(|t| t.find("defRPr"))
        .and_then(|d| d.child("solidFill"))
        .and_then(|f| drawingml::color(f, colors))
        .unwrap_or(Rgba::hex(0x595959));
    let style = Style {
        colors,
        face: Face::new(Family::for_name(&theme.minor), false, false),
        size,
        text: text_color,
    };
    let mut items = Vec::new();
    // The chart's background.
    if let Some(c) = sp_color(root.child("spPr"), colors) {
        rect(&mut items, 0.0, 0.0, w, h, c);
    }
    let plot = chart.get("plotArea");
    let mut groups: Vec<Group> = Vec::new();
    let mut n_series = 0;
    for g in &plot.children {
        let kind = g.name.trim_end_matches("Chart").to_string();
        if !matches!(
            kind.as_str(),
            "bar"
                | "bar3D"
                | "line"
                | "line3D"
                | "area"
                | "area3D"
                | "pie"
                | "pie3D"
                | "doughnut"
                | "scatter"
                | "radar"
                | "ofPie"
        ) {
            continue;
        }
        let kind = kind.trim_end_matches("3D").to_string();
        let dl = g.child("dLbls");
        let flag = |n: Option<&Node>, k: &str| {
            n.and_then(|d| d.child(k)).and_then(|c| c.attr("val")) == Some("1")
        };
        let mut labels = Labels {
            value: flag(dl, "showVal"),
            percent: flag(dl, "showPercent"),
            category: flag(dl, "showCatName"),
        };
        let line_kind = matches!(kind.as_str(), "line" | "scatter" | "radar");
        let series = g
            .all("ser")
            .map(|s| {
                let idx = s
                    .child("idx")
                    .and_then(|i| i.num("val"))
                    .map_or(n_series, |v| v as usize);
                n_series += 1;
                let sdl = s.child("dLbls");
                if flag(sdl, "showVal") {
                    labels.value = true;
                }
                if flag(sdl, "showPercent") {
                    labels.percent = true;
                }
                let color = if line_kind {
                    line_color(s.child("spPr"), colors)
                        .or_else(|| sp_color(s.child("spPr"), colors))
                } else {
                    sp_color(s.child("spPr"), colors)
                }
                .unwrap_or_else(|| auto_color(colors, idx));
                let name = cache(s.child("tx"))
                    .into_iter()
                    .next()
                    .map(|p| p.1)
                    .unwrap_or_else(|| format!("Series {}", idx + 1));
                let points = s
                    .all("dPt")
                    .filter_map(|p| {
                        Some((
                            p.get("idx").num("val")? as usize,
                            sp_color(p.child("spPr"), colors)?,
                        ))
                    })
                    .collect();
                let marker = s.at(&["marker", "symbol"]).and_then(|m| m.attr("val"))
                    != Some("none")
                    && g.child("marker").and_then(|m| m.attr("val")) != Some("0");
                let no_line = s.at(&["spPr", "ln", "noFill"]).is_some();
                Series {
                    name,
                    values: numbers(s.child("val").or_else(|| s.child("yVal"))),
                    xs: numbers(s.child("xVal")),
                    color,
                    points,
                    line: !no_line,
                    marker: marker && kind != "area",
                }
            })
            .collect();
        groups.push(Group {
            horizontal: val(g.child("barDir")) == Some("bar"),
            grouping: val(g.child("grouping")).unwrap_or("clustered").to_string(),
            vary: val(g.child("varyColors")) == Some("1"),
            gap: g
                .child("gapWidth")
                .and_then(|v| v.num("val"))
                .unwrap_or(150.0) as f32
                / 100.0,
            hole: g
                .child("holeSize")
                .and_then(|v| v.num("val"))
                .unwrap_or(50.0) as f32
                / 100.0,
            first_angle: g
                .child("firstSliceAng")
                .and_then(|v| v.num("val"))
                .unwrap_or(0.0) as f32,
            kind,
            series,
            labels,
        });
    }
    let categories: Vec<String> = plot
        .children
        .iter()
        .flat_map(|g| g.all("ser"))
        .find_map(|s| {
            let c = cache(s.child("cat"));
            (!c.is_empty()).then_some(c)
        })
        .map(|c| {
            let len = c.iter().map(|p| p.0 + 1).max().unwrap_or(0);
            let mut out = vec![String::new(); len];
            for (i, v) in c {
                out[i] = v;
            }
            out
        })
        .unwrap_or_default();

    let pad = (w.min(h) * 0.04).max(4.0);
    let mut top = pad;
    let mut bottom = h - pad;
    let mut left = pad;
    let mut right = w - pad;
    // Title.
    let title_node = chart.child("title");
    let auto_deleted = val(chart.child("autoTitleDeleted")) == Some("1");
    let title = rich_text(title_node).or_else(|| {
        (title_node.is_some() && !auto_deleted && n_series == 1)
            .then(|| {
                groups
                    .first()
                    .and_then(|g| g.series.first())
                    .map(|s| s.name.clone())
            })
            .flatten()
    });
    if let Some(t) = &title {
        let ts = title_node
            .and_then(|t| t.find("defRPr").or_else(|| t.find("rPr")))
            .and_then(|r| r.num("sz"))
            .map_or(size * 1.4, |v| v as f32 / 100.0);
        // Titles are bold unless the chart says otherwise.
        let bold = title_node
            .and_then(|t| t.find("defRPr").or_else(|| t.find("rPr")))
            .and_then(|r| r.attr("b"))
            .is_none_or(|b| b == "1");
        items.push(text_item(
            &style,
            t,
            w / 2.0,
            top,
            ts,
            Align::Center,
            Anchor::Top,
            bold,
        ));
        top += ts * 1.3 * t.lines().count() as f32 + pad * 0.5;
    }
    // Legend entries: series, or categories when each point has its colour.
    let pie_like = groups
        .iter()
        .any(|g| matches!(g.kind.as_str(), "pie" | "doughnut" | "ofPie"));
    let mut entries: Vec<(String, Rgba)> = Vec::new();
    for g in &groups {
        if g.vary || matches!(g.kind.as_str(), "pie" | "doughnut" | "ofPie") {
            if let Some(s) = g.series.first() {
                for (i, c) in categories
                    .iter()
                    .enumerate()
                    .take(s.values.len().max(categories.len()))
                {
                    let color = s
                        .points
                        .iter()
                        .find(|p| p.0 == i)
                        .map(|p| p.1)
                        .unwrap_or_else(|| auto_color(colors, i));
                    entries.push((c.clone(), color));
                }
            }
        } else {
            entries.extend(g.series.iter().map(|s| (s.name.clone(), s.color)));
        }
    }
    if let Some(legend) = chart.child("legend") {
        let pos = val(legend.child("legendPos")).unwrap_or("r");
        let ls = legend
            .find("defRPr")
            .and_then(|d| d.num("sz"))
            .map_or(size * 0.9, |v| v as f32 / 100.0);
        let fonts_w = |t: &str| t.chars().count() as f32 * ls * 0.5;
        let key = ls * 0.7;
        match pos {
            "b" | "t" => {
                let total: f32 = entries
                    .iter()
                    .map(|(t, _)| key + 4.0 + fonts_w(t) + ls)
                    .sum();
                let mut x = (w - total) / 2.0;
                let y = if pos == "b" { bottom - ls * 1.2 } else { top };
                for (t, c) in &entries {
                    rect(&mut items, x, y + (ls * 1.2 - key) / 2.0, key, key, *c);
                    items.push(text_item(
                        &style,
                        t,
                        x + key + 4.0,
                        y + ls * 0.6,
                        ls,
                        Align::Left,
                        Anchor::Middle,
                        false,
                    ));
                    x += key + 4.0 + fonts_w(t) + ls;
                }
                if pos == "b" {
                    bottom -= ls * 1.2 + pad * 0.5;
                } else {
                    top += ls * 1.2 + pad * 0.5;
                }
            }
            _ => {
                let widest = entries
                    .iter()
                    .map(|(t, _)| fonts_w(t))
                    .fold(0.0f32, f32::max);
                let block = key + 4.0 + widest;
                let x = if pos == "l" { left } else { right - block };
                let total_h = entries.len() as f32 * ls * 1.4;
                let mut y = top + ((bottom - top) - total_h).max(0.0) / 2.0;
                for (t, c) in &entries {
                    rect(&mut items, x, y + (ls * 1.4 - key) / 2.0, key, key, *c);
                    items.push(text_item(
                        &style,
                        t,
                        x + key + 4.0,
                        y + ls * 0.7,
                        ls,
                        Align::Left,
                        Anchor::Middle,
                        false,
                    ));
                    y += ls * 1.4;
                }
                if pos == "l" {
                    left += block + pad;
                } else {
                    right -= block + pad;
                }
            }
        }
    }

    if pie_like {
        for g in groups
            .iter()
            .filter(|g| matches!(g.kind.as_str(), "pie" | "doughnut" | "ofPie"))
        {
            pie(&mut items, g, &categories, &style, left, top, right, bottom);
        }
        return items;
    }

    // Axes: values on one, categories on the other.
    let any_horizontal = groups.iter().any(|g| g.kind == "bar" && g.horizontal);
    let val_ax = plot.all("valAx").next();
    let cat_deleted = plot
        .all("catAx")
        .next()
        .is_some_and(|a| val(a.child("delete")) == Some("1"));
    let val_deleted = val_ax.is_some_and(|a| val(a.child("delete")) == Some("1"));
    let gridlines = val_ax.is_some_and(|a| a.child("majorGridlines").is_some());
    let fmt = val_ax
        .and_then(|a| a.child("numFmt"))
        .and_then(|f| f.attr("formatCode"))
        .or_else(|| plot.find("formatCode").map(|f| f.text.as_str()))
        .unwrap_or("General")
        .to_string();
    let stacked = |g: &Group| matches!(g.grouping.as_str(), "stacked" | "percentStacked");
    let percent = groups.iter().any(|g| g.grouping == "percentStacked");
    let mut lo = 0.0f64;
    let mut hi = f64::MIN;
    let count = categories
        .len()
        .max(
            groups
                .iter()
                .flat_map(|g| g.series.iter().map(|s| s.values.len()))
                .max()
                .unwrap_or(0),
        )
        .max(1);
    for g in &groups {
        if stacked(g) {
            for i in 0..count {
                let (mut pos, mut neg) = (0.0, 0.0);
                for s in &g.series {
                    let v = s.values.get(i).copied().flatten().unwrap_or(0.0);
                    if v >= 0.0 {
                        pos += v;
                    } else {
                        neg += v;
                    }
                }
                if percent {
                    pos = if pos > 0.0 { 1.0 } else { 0.0 };
                    neg = if neg < 0.0 { -1.0 } else { 0.0 };
                }
                hi = hi.max(pos);
                lo = lo.min(neg);
            }
        } else {
            for s in &g.series {
                for v in s.values.iter().flatten() {
                    hi = hi.max(*v);
                    lo = lo.min(*v);
                }
            }
        }
    }
    if hi == f64::MIN {
        hi = 1.0;
    }
    let scaling = val_ax.map(|a| a.get("scaling"));
    if let Some(min) = scaling
        .and_then(|s| s.child("min"))
        .and_then(|m| m.num("val"))
    {
        lo = min;
    }
    let step = nice_step(hi - lo, 5.0);
    let mut lo_axis = (lo / step).floor() * step;
    let mut hi_axis = (hi / step).ceil() * step;
    if hi_axis <= hi && hi > 0.0 && scaling.and_then(|s| s.child("max")).is_none() {
        hi_axis += 0.0;
    }
    if let Some(max) = scaling
        .and_then(|s| s.child("max"))
        .and_then(|m| m.num("val"))
    {
        hi_axis = max;
    }
    if let Some(min) = scaling
        .and_then(|s| s.child("min"))
        .and_then(|m| m.num("val"))
    {
        lo_axis = min;
    }
    if hi_axis <= lo_axis {
        hi_axis = lo_axis + 1.0;
    }
    let ticks: Vec<f64> = {
        let mut t = Vec::new();
        let mut v = lo_axis;
        while v <= hi_axis + step * 0.001 && t.len() < 50 {
            t.push(v);
            v += step;
        }
        t
    };
    let label_fmt = if percent {
        "0%".to_string()
    } else {
        fmt.clone()
    };
    let tick_w = ticks
        .iter()
        .map(|t| format(*t, &label_fmt).chars().count())
        .max()
        .unwrap_or(1) as f32
        * size
        * 0.55;
    let cat_h = size * 1.5;
    let (px0, py0, px1, py1) = if any_horizontal {
        let widest = categories
            .iter()
            .map(|c| c.chars().count())
            .max()
            .unwrap_or(1) as f32
            * size
            * 0.55;
        (
            left + if cat_deleted { 0.0 } else { widest + 6.0 },
            top,
            right,
            bottom - if val_deleted { 0.0 } else { cat_h },
        )
    } else {
        (
            left + if val_deleted { 0.0 } else { tick_w + 6.0 },
            top + size * 0.5,
            right,
            bottom - if cat_deleted { 0.0 } else { cat_h },
        )
    };
    let grid = Rgba::hex(0xD9D9D9);
    let axis = Rgba::hex(0xBFBFBF);
    let to_v = |v: f64| -> f32 {
        let t = ((v - lo_axis) / (hi_axis - lo_axis)) as f32;
        if any_horizontal {
            px0 + t * (px1 - px0)
        } else {
            py1 - t * (py1 - py0)
        }
    };
    // Gridlines and value labels.
    for t in &ticks {
        let p = to_v(*t);
        if any_horizontal {
            if gridlines {
                line(&mut items, &[(p, py0), (p, py1)], grid, 0.75);
            }
            if !val_deleted {
                items.push(text_item(
                    &style,
                    &format(*t, &label_fmt),
                    p,
                    py1 + 3.0,
                    size,
                    Align::Center,
                    Anchor::Top,
                    false,
                ));
            }
        } else {
            if gridlines {
                line(&mut items, &[(px0, p), (px1, p)], grid, 0.75);
            }
            if !val_deleted {
                items.push(text_item(
                    &style,
                    &format(*t, &label_fmt),
                    px0 - 4.0,
                    p,
                    size,
                    Align::Right,
                    Anchor::Middle,
                    false,
                ));
            }
        }
    }
    let n = count as f32;
    let band = if any_horizontal {
        (py1 - py0) / n
    } else {
        (px1 - px0) / n
    };
    // Category labels.
    if !cat_deleted {
        let every = if any_horizontal {
            1
        } else {
            let widest = categories
                .iter()
                .map(|c| c.chars().count())
                .max()
                .unwrap_or(1) as f32
                * size
                * 0.55;
            ((widest / band.max(1.0)).ceil() as usize).max(1)
        };
        for (i, c) in categories.iter().enumerate().step_by(every) {
            let center = i as f32 * band + band / 2.0;
            if any_horizontal {
                // Bar charts list categories from the bottom up.
                let y = py1 - center;
                items.push(text_item(
                    &style,
                    c,
                    px0 - 4.0,
                    y,
                    size,
                    Align::Right,
                    Anchor::Middle,
                    false,
                ));
            } else {
                items.push(text_item(
                    &style,
                    c,
                    px0 + center,
                    py1 + 3.0,
                    size,
                    Align::Center,
                    Anchor::Top,
                    false,
                ));
            }
        }
    }
    // The axis line at zero (or the low end).
    let zero = to_v(0.0f64.clamp(lo_axis, hi_axis));
    if any_horizontal {
        line(&mut items, &[(zero, py0), (zero, py1)], axis, 0.75);
    } else {
        line(&mut items, &[(px0, zero), (px1, zero)], axis, 0.75);
    }

    let mut value_labels: Vec<Item> = Vec::new();
    for g in &groups {
        match g.kind.as_str() {
            "bar" => {
                let k = g.series.len().max(1) as f32;
                let gap = g.gap.clamp(0.0, 5.0);
                let slots = if stacked(g) { 1.0 } else { k };
                let bar = band / (slots + gap);
                for i in 0..count {
                    let mut pos_acc = 0.0f64;
                    let mut neg_acc = 0.0f64;
                    let total: f64 = g
                        .series
                        .iter()
                        .map(|s| s.values.get(i).copied().flatten().unwrap_or(0.0).abs())
                        .sum();
                    for (si, s) in g.series.iter().enumerate() {
                        let Some(mut v) = s.values.get(i).copied().flatten() else {
                            continue;
                        };
                        if g.grouping == "percentStacked" && total > 0.0 {
                            v /= total;
                        }
                        let (from, to) = if stacked(g) {
                            if v >= 0.0 {
                                pos_acc += v;
                                (pos_acc - v, pos_acc)
                            } else {
                                neg_acc += v;
                                (neg_acc - v, neg_acc)
                            }
                        } else {
                            (0.0, v)
                        };
                        let offset = i as f32 * band
                            + band * gap / (slots + gap) / 2.0
                            + if stacked(g) { 0.0 } else { si as f32 * bar };
                        let color = if g.vary && g.series.len() == 1 {
                            s.points
                                .iter()
                                .find(|p| p.0 == i)
                                .map(|p| p.1)
                                .unwrap_or_else(|| auto_color(colors, i))
                        } else {
                            s.points
                                .iter()
                                .find(|p| p.0 == i)
                                .map(|p| p.1)
                                .unwrap_or(s.color)
                        };
                        let (a, b) = (to_v(from), to_v(to));
                        if g.horizontal {
                            let y = py1 - offset - bar;
                            rect(&mut items, a, y, b - a, bar, color);
                            if g.labels.value {
                                value_labels.push(text_item(
                                    &style,
                                    &format(v, &fmt),
                                    b + 3.0,
                                    y + bar / 2.0,
                                    size * 0.9,
                                    Align::Left,
                                    Anchor::Middle,
                                    false,
                                ));
                            }
                        } else {
                            let x = px0 + offset;
                            rect(&mut items, x, b, bar, a - b, color);
                            if g.labels.value {
                                value_labels.push(text_item(
                                    &style,
                                    &format(v, &fmt),
                                    x + bar / 2.0,
                                    b - 2.0,
                                    size * 0.9,
                                    Align::Center,
                                    Anchor::Bottom,
                                    false,
                                ));
                            }
                        }
                    }
                }
            }
            "line" | "area" | "radar" | "scatter" => {
                let mut acc = vec![0.0f64; count];
                let xs_all: Vec<f64> = g
                    .series
                    .iter()
                    .flat_map(|s| s.xs.iter().flatten().copied())
                    .collect();
                let (xmin, xmax) = xs_all
                    .iter()
                    .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
                for s in &g.series {
                    let mut pts: Vec<(f32, f32)> = Vec::new();
                    let mut base: Vec<(f32, f32)> = Vec::new();
                    for i in 0..s.values.len().min(count.max(s.values.len())) {
                        let Some(mut v) = s.values.get(i).copied().flatten() else {
                            continue;
                        };
                        let before = acc.get(i).copied().unwrap_or(0.0);
                        if stacked(g) {
                            v += before;
                            if let Some(a) = acc.get_mut(i) {
                                *a = v;
                            }
                        }
                        let x = if g.kind == "scatter" && xmax > xmin {
                            let xv = s.xs.get(i).copied().flatten().unwrap_or(i as f64);
                            px0 + ((xv - xmin) / (xmax - xmin)) as f32 * (px1 - px0)
                        } else {
                            px0 + i as f32 * band + band / 2.0
                        };
                        pts.push((x, to_v(v)));
                        base.push((
                            x,
                            to_v(if stacked(g) {
                                before
                            } else {
                                0.0f64.max(lo_axis)
                            }),
                        ));
                    }
                    if g.kind == "area" && pts.len() >= 2 {
                        let mut path = vec![Seg::Move(pts[0].0, pts[0].1)];
                        path.extend(pts[1..].iter().map(|p| Seg::Line(p.0, p.1)));
                        path.extend(base.iter().rev().map(|p| Seg::Line(p.0, p.1)));
                        path.push(Seg::Close);
                        items.push(Item::Path {
                            path,
                            fill: Some(Paint::Solid(s.color)),
                            stroke: None,
                        });
                    } else if s.line {
                        line(&mut items, &pts, s.color, 2.25);
                    }
                    if s.marker {
                        for p in &pts {
                            let r = 2.5;
                            items.push(circle(p.0, p.1, r, s.color));
                        }
                    }
                    if g.labels.value {
                        for (i, p) in pts.iter().enumerate() {
                            if let Some(v) = s.values.get(i).copied().flatten() {
                                value_labels.push(text_item(
                                    &style,
                                    &format(v, &fmt),
                                    p.0,
                                    p.1 - 4.0,
                                    size * 0.9,
                                    Align::Center,
                                    Anchor::Bottom,
                                    false,
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    items.extend(value_labels);
    items
}

fn circle(cx: f32, cy: f32, r: f32, color: Rgba) -> Item {
    let k = 0.552_284_8 * r;
    Item::Path {
        path: vec![
            Seg::Move(cx + r, cy),
            Seg::Cubic(cx + r, cy + k, cx + k, cy + r, cx, cy + r),
            Seg::Cubic(cx - k, cy + r, cx - r, cy + k, cx - r, cy),
            Seg::Cubic(cx - r, cy - k, cx - k, cy - r, cx, cy - r),
            Seg::Cubic(cx + k, cy - r, cx + r, cy - k, cx + r, cy),
            Seg::Close,
        ],
        fill: Some(Paint::Solid(color)),
        stroke: None,
    }
}

/// A wedge of a circle (or ring) between two angles, clockwise from 12 o'clock.
fn wedge(cx: f32, cy: f32, r: f32, inner: f32, a0: f32, a1: f32) -> Vec<Seg> {
    let pt = |rad: f32, a: f32| (cx + rad * a.sin(), cy - rad * a.cos());
    let arc = |segs: &mut Vec<Seg>, rad: f32, from: f32, to: f32| {
        let n = ((to - from).abs() / (PI / 2.0)).ceil().max(1.0) as usize;
        let step = (to - from) / n as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * rad;
        let mut a = from;
        for _ in 0..n {
            let p0 = pt(rad, a);
            let p3 = pt(rad, a + step);
            let c1 = (p0.0 + k * a.cos(), p0.1 + k * a.sin());
            let c2 = (p3.0 - k * (a + step).cos(), p3.1 - k * (a + step).sin());
            segs.push(Seg::Cubic(c1.0, c1.1, c2.0, c2.1, p3.0, p3.1));
            a += step;
        }
    };
    let mut segs = Vec::new();
    let s = pt(r, a0);
    segs.push(Seg::Move(s.0, s.1));
    arc(&mut segs, r, a0, a1);
    if inner > 0.0 {
        let e = pt(inner, a1);
        segs.push(Seg::Line(e.0, e.1));
        arc(&mut segs, inner, a1, a0);
    } else {
        segs.push(Seg::Line(cx, cy));
    }
    segs.push(Seg::Close);
    segs
}

#[allow(clippy::too_many_arguments)]
fn pie(
    items: &mut Vec<Item>,
    g: &Group,
    categories: &[String],
    style: &Style,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
) {
    let Some(s) = g.series.first() else { return };
    let total: f64 = s.values.iter().flatten().map(|v| v.abs()).sum();
    if total <= 0.0 {
        return;
    }
    let r = ((right - left).min(bottom - top) / 2.0 * 0.95).max(1.0);
    let (cx, cy) = ((left + right) / 2.0, (top + bottom) / 2.0);
    let inner = if g.kind == "doughnut" {
        r * g.hole.clamp(0.1, 0.9)
    } else {
        0.0
    };
    let mut angle = g.first_angle.to_radians();
    let mut labels = Vec::new();
    for (i, v) in s.values.iter().enumerate() {
        let Some(v) = v else { continue };
        let sweep = (v.abs() / total) as f32 * 2.0 * PI;
        if sweep <= 0.0 {
            continue;
        }
        let color = s
            .points
            .iter()
            .find(|p| p.0 == i)
            .map(|p| p.1)
            .unwrap_or_else(|| auto_color(style.colors, i));
        items.push(Item::Path {
            path: wedge(cx, cy, r, inner, angle, angle + sweep),
            fill: Some(Paint::Solid(color)),
            stroke: Some(Stroke {
                color: Rgba::WHITE,
                width: 0.75,
                dash: Vec::new(),
                cap: Cap::Butt,
                join: Join::Round,
            }),
        });
        let l = g.labels;
        if l.value || l.percent || l.category {
            let mut parts = Vec::new();
            if l.category {
                parts.push(categories.get(i).cloned().unwrap_or_default());
            }
            if l.value {
                parts.push(format(*v, "General"));
            }
            if l.percent {
                parts.push(format!("{:.0}%", v.abs() / total * 100.0));
            }
            let mid = angle + sweep / 2.0;
            let rr = if inner > 0.0 {
                (r + inner) / 2.0
            } else {
                r * 0.65
            };
            labels.push(text_item(
                style,
                &parts.join("; "),
                cx + rr * mid.sin(),
                cy - rr * mid.cos(),
                style.size,
                Align::Center,
                Anchor::Middle,
                false,
            ));
        }
        angle += sweep;
    }
    items.extend(labels);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml;

    #[test]
    fn axis_labels_follow_the_format() {
        assert_eq!(format(1234.5, "#,##0"), "1,235");
        assert_eq!(format(0.25, "0%"), "25%");
        assert_eq!(format(8.200000000000001, "General"), "8.2");
        assert_eq!(nice_step(9.0, 5.0), 2.0);
    }

    #[test]
    fn bar_charts_draw_a_bar_per_value() {
        let xml = r#"<c:chartSpace><c:chart><c:plotArea><c:barChart><c:barDir val="col"/>
            <c:ser><c:idx val="0"/><c:tx><c:strRef><c:strCache><c:pt idx="0"><c:v>S</c:v></c:pt></c:strCache></c:strRef></c:tx>
            <c:cat><c:strRef><c:strCache><c:pt idx="0"><c:v>a</c:v></c:pt><c:pt idx="1"><c:v>b</c:v></c:pt></c:strCache></c:strRef></c:cat>
            <c:val><c:numRef><c:numCache><c:pt idx="0"><c:v>1</c:v></c:pt><c:pt idx="1"><c:v>3</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>
            </c:barChart><c:catAx/><c:valAx><c:majorGridlines/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
        let theme = Theme::default();
        let colors = Colors::plain(&theme);
        let items = render(&xml::parse(xml), 300.0, 200.0, &colors, &theme);
        let accent = Rgba::hex(0x4472C4);
        let bars = items
            .iter()
            .filter(|i| matches!(i, Item::Path { fill: Some(Paint::Solid(c)), .. } if *c == accent))
            .count();
        assert_eq!(bars, 2);
    }
}
