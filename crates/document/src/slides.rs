//! PowerPoint slides as they look: every shape, picture, table and text box where the
//! presentation puts it, with the theme's colours and fonts, the master's and layout's
//! backgrounds and graphics, and text formatted as PowerPoint inherits it (presentation
//! defaults, master text styles, layout and master placeholders, the shape, the paragraph
//! and the run).

use crate::canvas::{
    self, compose, placed, scale, translate, Affine, Align, Anchor, Bullet, Canvas, Graphic, Item,
    LineSpacing, Para, Rgba, Run, Seg, Sheet, Spacing, Tab, TabKind, TextBox,
};
use crate::drawingml::{self, emu, paint, style_ref, symbol, Colors, Fill, Line, Theme};
use crate::fonts::{Face, Family};
use crate::geometry::{self, Geometry, Presets};
use crate::ir::ImageData;
use crate::ooxml::{Package, Relationships};
use crate::xml::{self, Node};
use converter_core::{ConvertError, Result};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

struct Part {
    node: Node,
    rels: Relationships,
}

struct Deck {
    package: RefCell<Package>,
    images: RefCell<HashMap<String, Option<Graphic>>>,
    parts: RefCell<HashMap<String, Rc<Part>>>,
    themes: RefCell<HashMap<String, Rc<Theme>>>,
    presets: Presets,
    default_text: Node,
    table_styles: HashMap<String, Node>,
}

impl Deck {
    fn part(&self, path: &str) -> Option<Rc<Part>> {
        if let Some(p) = self.parts.borrow().get(path) {
            return Some(p.clone());
        }
        let mut package = self.package.borrow_mut();
        let text = package.text(path)?;
        let part = Rc::new(Part {
            node: xml::parse(&text),
            rels: package.relationships(path),
        });
        drop(package);
        self.parts
            .borrow_mut()
            .insert(path.to_string(), part.clone());
        Some(part)
    }

    fn theme(&self, path: Option<&str>) -> Rc<Theme> {
        let Some(path) = path else {
            return Rc::new(Theme::default());
        };
        if let Some(t) = self.themes.borrow().get(path) {
            return t.clone();
        }
        let theme = Rc::new(
            self.package
                .borrow_mut()
                .text(path)
                .map(|t| Theme::parse(&xml::parse(&t)))
                .unwrap_or_default(),
        );
        self.themes
            .borrow_mut()
            .insert(path.to_string(), theme.clone());
        theme
    }

    fn image(&self, part: &Part, rel: &str) -> Option<Graphic> {
        let r = part.rels.get(rel)?;
        if r.external {
            return None;
        }
        if let Some(found) = self.images.borrow().get(&r.target) {
            return found.clone();
        }
        let data = self.package.borrow_mut().bytes(&r.target).and_then(graphic);
        self.images
            .borrow_mut()
            .insert(r.target.clone(), data.clone());
        data
    }
}

/// A picture from its bytes: PNG, JPEG or GIF pixels, or a Windows metafile.
pub fn graphic(bytes: Vec<u8>) -> Option<Graphic> {
    if crate::metafile::is_metafile(&bytes) {
        return crate::metafile::render(&bytes).map(|items| Graphic::Vector(Rc::new(items)));
    }
    ImageData::sniff(bytes).map(|d| Graphic::Bitmap(Rc::new(d)))
}

fn related(part: &Part, folder: &str) -> Option<String> {
    let mut targets: Vec<&str> = part.rels.targets().filter(|t| t.contains(folder)).collect();
    targets.sort();
    targets.first().map(|t| t.to_string())
}

/// What a slide's shapes resolve against.
struct Ctx<'a> {
    deck: &'a Deck,
    theme: &'a Theme,
    colors: Colors<'a>,
    master: &'a Part,
    layout: &'a Part,
    number: usize,
}

pub fn render(input: &[u8]) -> Result<Canvas> {
    let mut package = Package::open(input, "PowerPoint")?;
    let root_rels = package.relationships("");
    let main = root_rels
        .targets()
        .find(|t| t.ends_with("presentation.xml"))
        .map(str::to_string)
        .unwrap_or_else(|| "ppt/presentation.xml".into());
    let pres = xml::parse(&package.required(&main)?);
    let pres_rels = package.relationships(&main);
    let size = pres.get("sldSz");
    let width = emu(size.num("cx").unwrap_or(12_192_000.0));
    let height = emu(size.num("cy").unwrap_or(6_858_000.0));
    let mut table_styles = HashMap::new();
    let styles_path = pres_rels
        .targets()
        .find(|t| t.ends_with("tableStyles.xml"))
        .map(str::to_string);
    if let Some(text) = styles_path.and_then(|p| package.text(&p)) {
        for s in xml::parse(&text).all("tblStyle") {
            if let Some(id) = s.attr("styleId") {
                table_styles.insert(id.to_string(), s.clone());
            }
        }
    }
    let slide_paths: Vec<String> = pres
        .get("sldIdLst")
        .all("sldId")
        .filter_map(|s| pres_rels.get(s.attr("r:id")?).map(|r| r.target.clone()))
        .collect();
    if slide_paths.is_empty() {
        return Err(ConvertError::Decode(
            "the presentation has no slides".into(),
        ));
    }
    let deck = Deck {
        package: RefCell::new(package),
        images: RefCell::new(HashMap::new()),
        parts: RefCell::new(HashMap::new()),
        themes: RefCell::new(HashMap::new()),
        presets: Presets::load(),
        default_text: pres.child("defaultTextStyle").cloned().unwrap_or_default(),
        table_styles,
    };
    let mut canvas = Canvas::default();
    let mut number = 0;
    for path in &slide_paths {
        let Some(slide) = deck.part(path) else {
            continue;
        };
        number += 1;
        if slide.node.flag("show") == Some(false) {
            continue;
        }
        let empty = Rc::new(Part {
            node: Node::default(),
            rels: Relationships::default(),
        });
        let layout = related(&slide, "slideLayouts/")
            .and_then(|p| deck.part(&p))
            .unwrap_or_else(|| empty.clone());
        let master = related(&layout, "slideMasters/")
            .and_then(|p| deck.part(&p))
            .unwrap_or_else(|| empty.clone());
        let theme = deck.theme(related(&master, "theme/").as_deref());
        let mut colors = Colors::with_map(&theme, master.node.child("clrMap"));
        for part in [&layout, &slide] {
            if let Some(map) = part.node.at(&["clrMapOvr", "overrideClrMapping"]) {
                colors = Colors::with_map(&theme, Some(map));
            }
        }
        let ctx = Ctx {
            deck: &deck,
            theme: &theme,
            colors,
            master: &master,
            layout: &layout,
            number,
        };
        let mut items = Vec::new();
        ctx.background(&slide, width, height, &mut items);
        let show_master = slide.node.flag("showMasterSp") != Some(false);
        if show_master {
            if layout.node.flag("showMasterSp") != Some(false) {
                ctx.tree(
                    &master,
                    master.node.at(&["cSld", "spTree"]),
                    &canvas::IDENTITY,
                    true,
                    &mut items,
                );
            }
            ctx.tree(
                &layout,
                layout.node.at(&["cSld", "spTree"]),
                &canvas::IDENTITY,
                true,
                &mut items,
            );
        }
        ctx.tree(
            &slide,
            slide.node.at(&["cSld", "spTree"]),
            &canvas::IDENTITY,
            false,
            &mut items,
        );
        let found = slide_title(&slide.node);
        if canvas.title.is_none() {
            canvas.title.clone_from(&found);
        }
        let title = found.unwrap_or_else(|| format!("{number}"));
        canvas.outline.push((1, title, canvas.sheets.len(), 0.0));
        canvas.sheets.push(Sheet {
            width,
            height,
            items,
        });
    }
    Ok(canvas)
}

fn slide_title(slide: &Node) -> Option<String> {
    let tree = slide.at(&["cSld", "spTree"])?;
    tree.all("sp").find_map(|sp| {
        let ph = sp.at(&["nvSpPr", "nvPr", "ph"])?;
        if !matches!(ph.attr("type"), Some("title" | "ctrTitle")) {
            return None;
        }
        let text: Vec<String> = sp.get("txBody").all("p").map(|p| p.deep_text()).collect();
        let t = text.join(" ").trim().to_string();
        (!t.is_empty()).then_some(t)
    })
}

/// A shape's position: its box in its parent's coordinates and how it is turned.
#[derive(Clone, Copy, Debug, Default)]
struct Xfrm {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rot: f32,
    flip_h: bool,
    flip_v: bool,
}

fn xfrm(node: Option<&Node>) -> Option<Xfrm> {
    let n = node?;
    let off = n.child("off");
    let ext = n.child("ext");
    if off.is_none() && ext.is_none() {
        return None;
    }
    Some(Xfrm {
        x: off.and_then(|o| o.num("x")).map_or(0.0, emu),
        y: off.and_then(|o| o.num("y")).map_or(0.0, emu),
        w: ext.and_then(|o| o.num("cx")).map_or(0.0, emu),
        h: ext.and_then(|o| o.num("cy")).map_or(0.0, emu),
        rot: n.num("rot").unwrap_or(0.0) as f32 / 60000.0,
        flip_h: n.flag("flipH") == Some(true),
        flip_v: n.flag("flipV") == Some(true),
    })
}

/// A placeholder and the layout and master shapes it inherits from.
struct Placeholder<'a> {
    kind: String,
    sources: Vec<&'a Node>,
}

fn ph_of(sp: &Node) -> Option<&Node> {
    [
        "nvSpPr",
        "nvPicPr",
        "nvGraphicFramePr",
        "nvGrpSpPr",
        "nvCxnSpPr",
    ]
    .iter()
    .find_map(|n| sp.at(&[n, "nvPr", "ph"]))
}

fn find_ph<'a>(part: &'a Part, kind: &str, idx: Option<&str>) -> Option<&'a Node> {
    let tree = part.node.at(&["cSld", "spTree"])?;
    let shapes: Vec<&Node> = tree
        .children
        .iter()
        .filter(|c| ph_of(c).is_some())
        .collect();
    let ph_kind = |n: &Node| {
        ph_of(n)
            .and_then(|p| p.attr("type"))
            .unwrap_or("obj")
            .to_string()
    };
    if let Some(i) = idx {
        if let Some(found) = shapes
            .iter()
            .find(|n| ph_of(n).and_then(|p| p.attr("idx")) == Some(i))
        {
            return Some(found);
        }
    }
    let same = |a: &str, b: &str| {
        a == b || (matches!(a, "title" | "ctrTitle") && matches!(b, "title" | "ctrTitle"))
    };
    shapes.iter().find(|n| same(&ph_kind(n), kind)).copied()
}

fn master_kind(kind: &str) -> &str {
    match kind {
        "title" | "ctrTitle" => "title",
        "dt" | "ftr" | "sldNum" | "hdr" => kind,
        _ => "body",
    }
}

/// Paragraph properties as they pile up along the inheritance chain.
#[derive(Clone, Default)]
struct ParaStyle {
    align: Option<Align>,
    mar_l: Option<f32>,
    mar_r: Option<f32>,
    indent: Option<f32>,
    line: Option<LineSpacing>,
    before: Option<Spacing>,
    after: Option<Spacing>,
    bullet: Option<BulletKind>,
    bu_font: Option<Option<String>>,
    bu_color: Option<Option<Rgba>>,
    bu_size: Option<BuSize>,
    tabs: Option<Vec<Tab>>,
    def_tab: Option<f32>,
    run: RunStyle,
}

#[derive(Clone)]
enum BulletKind {
    None,
    Char(String),
    Auto(String, u32),
}

#[derive(Clone, Copy)]
enum BuSize {
    Pct(f32),
    Pts(f32),
    Text,
}

#[derive(Clone, Default)]
struct RunStyle {
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<Rgba>,
    latin: Option<String>,
    baseline: Option<f32>,
    caps: Option<bool>,
    spacing: Option<f32>,
    highlight: Option<Rgba>,
}

fn spacing(n: &Node) -> Option<Spacing> {
    if let Some(p) = n.child("spcPts") {
        return Some(Spacing::Points(p.num("val")? as f32 / 100.0));
    }
    let p = n.child("spcPct")?;
    Some(Spacing::Lines(p.num("val")? as f32 / 100_000.0))
}

impl ParaStyle {
    fn merge(&mut self, n: &Node, colors: &Colors) {
        if let Some(a) = n.attr("algn") {
            self.align = Some(match a {
                "ctr" => Align::Center,
                "r" => Align::Right,
                "just" | "dist" | "justLow" | "thaiDist" => Align::Justify,
                _ => Align::Left,
            });
        }
        if let Some(v) = n.num("marL") {
            self.mar_l = Some(emu(v));
        }
        if let Some(v) = n.num("marR") {
            self.mar_r = Some(emu(v));
        }
        if let Some(v) = n.num("indent") {
            self.indent = Some(emu(v));
        }
        if let Some(v) = n.num("defTabSz") {
            self.def_tab = Some(emu(v));
        }
        for c in &n.children {
            match c.name.as_str() {
                "lnSpc" => {
                    if let Some(p) = c.child("spcPct").and_then(|p| p.num("val")) {
                        self.line = Some(LineSpacing::Multiple(p as f32 / 100_000.0));
                    } else if let Some(p) = c.child("spcPts").and_then(|p| p.num("val")) {
                        self.line = Some(LineSpacing::Exact(p as f32 / 100.0));
                    }
                }
                "spcBef" => self.before = spacing(c).or(self.before),
                "spcAft" => self.after = spacing(c).or(self.after),
                "buNone" => self.bullet = Some(BulletKind::None),
                "buChar" => {
                    self.bullet = Some(BulletKind::Char(c.attr("char").unwrap_or("•").to_string()))
                }
                "buAutoNum" => {
                    self.bullet = Some(BulletKind::Auto(
                        c.attr("type").unwrap_or("arabicPeriod").to_string(),
                        c.num("startAt").unwrap_or(1.0).max(1.0) as u32,
                    ))
                }
                "buBlip" => self.bullet = Some(BulletKind::Char("•".into())),
                "buFontTx" => self.bu_font = Some(None),
                "buFont" => self.bu_font = Some(c.attr("typeface").map(str::to_string)),
                "buClrTx" => self.bu_color = Some(None),
                "buClr" => self.bu_color = Some(drawingml::color(c, colors)),
                "buSzTx" => self.bu_size = Some(BuSize::Text),
                "buSzPct" => self.bu_size = c.num("val").map(|v| BuSize::Pct(v as f32 / 100_000.0)),
                "buSzPts" => self.bu_size = c.num("val").map(|v| BuSize::Pts(v as f32 / 100.0)),
                "tabLst" => {
                    self.tabs = Some(
                        c.all("tab")
                            .filter_map(|t| {
                                Some(Tab {
                                    pos: emu(t.num("pos")?),
                                    kind: match t.attr("algn") {
                                        Some("ctr") => TabKind::Center,
                                        Some("r") => TabKind::Right,
                                        Some("dec") => TabKind::Decimal,
                                        _ => TabKind::Left,
                                    },
                                    leader: None,
                                })
                            })
                            .collect(),
                    )
                }
                "defRPr" => self.run.merge(c, colors),
                _ => {}
            }
        }
    }
}

impl RunStyle {
    fn merge(&mut self, n: &Node, colors: &Colors) {
        if let Some(v) = n.num("sz") {
            self.size = Some(v as f32 / 100.0);
        }
        if let Some(v) = n.flag("b") {
            self.bold = Some(v);
        }
        if let Some(v) = n.flag("i") {
            self.italic = Some(v);
        }
        if let Some(u) = n.attr("u") {
            self.underline = Some(u != "none");
        }
        if let Some(s) = n.attr("strike") {
            self.strike = Some(s != "noStrike");
        }
        if let Some(v) = n.num("baseline") {
            self.baseline = Some(v as f32 / 100_000.0);
        }
        if let Some(c) = n.attr("cap") {
            self.caps = Some(c != "none");
        }
        if let Some(v) = n.num("spc") {
            self.spacing = Some(v as f32 / 100.0);
        }
        for c in &n.children {
            match c.name.as_str() {
                "solidFill" => self.color = drawingml::color(c, colors).or(self.color),
                "gradFill" => {
                    if let Some(Fill::Gradient { stops, .. }) = drawingml::fill_element(c, colors) {
                        self.color = stops.first().map(|s| s.1);
                    }
                }
                "noFill" => {
                    self.color = Some(Rgba {
                        a: 0.0,
                        ..Rgba::BLACK
                    })
                }
                "latin" => {
                    self.latin = c.attr("typeface").map(str::to_string).or(self.latin.take())
                }
                "highlight" => self.highlight = drawingml::color(c, colors),
                _ => {}
            }
        }
    }
}

fn level(list: &Node, lvl: usize) -> Option<&Node> {
    list.child(&format!("lvl{}pPr", lvl + 1))
}

/// Builds the text of a shape.
struct TextSource<'a> {
    /// List styles from the lowest priority to the highest.
    lists: Vec<&'a Node>,
    /// Text colour and font of the shape's style (`p:style/a:fontRef`).
    font_ref: Option<(Option<String>, Option<Rgba>)>,
}

impl Ctx<'_> {
    fn background(&self, slide: &Part, w: f32, h: f32, items: &mut Vec<Item>) {
        for part in [slide, self.layout, self.master] {
            let Some(bg) = part.node.at(&["cSld", "bg"]) else {
                continue;
            };
            let fill = if let Some(pr) = bg.child("bgPr") {
                drawingml::fill(pr, &self.colors)
            } else if let Some(r) = bg.child("bgRef") {
                style_ref(self.theme, r, &self.theme.fills, &self.colors).and_then(|(entry, c)| {
                    drawingml::fill_element(entry, &self.colors.with_placeholder(c))
                })
            } else {
                None
            };
            if let Some(fill) = fill {
                self.fill_box(
                    part,
                    &fill,
                    &geometry::rectangle(w, h),
                    &canvas::IDENTITY,
                    w,
                    h,
                    items,
                );
                return;
            }
        }
    }

    /// Fills a geometry placed by `m`.
    #[allow(clippy::too_many_arguments)]
    fn fill_box(
        &self,
        part: &Part,
        fill: &Fill,
        geom: &Geometry,
        m: &Affine,
        w: f32,
        h: f32,
        items: &mut Vec<Item>,
    ) {
        match fill {
            Fill::Picture {
                rel,
                crop,
                alpha,
                tile,
            } => {
                let Some(data) = self.deck.image(part, rel) else {
                    return;
                };
                let outline: Vec<Seg> = geom
                    .paths
                    .iter()
                    .filter(|p| p.fill != geometry::Fill::None)
                    .flat_map(|p| canvas::transform_path(&p.segs, m))
                    .collect();
                match tile {
                    Some((sx, sy)) => {
                        // Natural size at 96 pixels per inch.
                        let (pw, ph) = data.pixels();
                        let tw = (pw * 0.75 * sx).max(1.0);
                        let th = (ph * 0.75 * sy).max(1.0);
                        let (nx, ny) = ((w / tw).ceil() as usize, (h / th).ceil() as usize);
                        if nx * ny > 4000 {
                            items.push(picture(data, *crop, *alpha, w, h, m, Some(outline)));
                            return;
                        }
                        for j in 0..ny {
                            for i in 0..nx {
                                let at = compose(
                                    m,
                                    &compose(
                                        &translate(i as f32 * tw, j as f32 * th),
                                        &scale(tw, th),
                                    ),
                                );
                                items.push(data.place(at, Some(outline.clone()), *alpha));
                            }
                        }
                    }
                    None => items.push(picture(data, *crop, *alpha, w, h, m, Some(outline))),
                }
            }
            _ => {
                for sub in &geom.paths {
                    if sub.fill == geometry::Fill::None {
                        continue;
                    }
                    let mut p = paint(fill, w, h, m);
                    if let (Some(canvas::Paint::Solid(c)), shading) = (&p, sub.fill) {
                        if shading != geometry::Fill::Normal {
                            p = Some(canvas::Paint::Solid(drawingml::shade(*c, shading)));
                        }
                    }
                    if p.is_some() {
                        items.push(Item::Path {
                            path: canvas::transform_path(&sub.segs, m),
                            fill: p,
                            stroke: None,
                        });
                    }
                }
            }
        }
    }

    fn tree(
        &self,
        part: &Part,
        tree: Option<&Node>,
        parent: &Affine,
        skip_ph: bool,
        items: &mut Vec<Item>,
    ) {
        let Some(tree) = tree else { return };
        for child in &tree.children {
            if skip_ph && ph_of(child).is_some() {
                continue;
            }
            let hidden = [
                "nvSpPr",
                "nvPicPr",
                "nvGraphicFramePr",
                "nvGrpSpPr",
                "nvCxnSpPr",
            ]
            .iter()
            .find_map(|n| child.at(&[n, "cNvPr"]))
            .and_then(|c| c.flag("hidden"))
                == Some(true);
            if hidden {
                continue;
            }
            match child.name.as_str() {
                "sp" | "cxnSp" => self.shape(part, child, parent, items),
                "pic" => self.pic(part, child, parent, None, items),
                "grpSp" => {
                    let gp = child.get("grpSpPr");
                    let Some(x) = xfrm(gp.child("xfrm")) else {
                        self.tree(part, Some(child), parent, skip_ph, items);
                        continue;
                    };
                    let xf = gp.get("xfrm");
                    let ch_off = xf.get("chOff");
                    let ch_ext = xf.get("chExt");
                    let (cx, cy) = (
                        ch_off.num("x").map_or(0.0, emu),
                        ch_off.num("y").map_or(0.0, emu),
                    );
                    let (cw, chh) = (
                        ch_ext.num("cx").map_or(x.w, emu),
                        ch_ext.num("cy").map_or(x.h, emu),
                    );
                    let sx = if cw > 0.0 { x.w / cw } else { 1.0 };
                    let sy = if chh > 0.0 { x.h / chh } else { 1.0 };
                    let local = compose(&scale(sx, sy), &translate(-cx, -cy));
                    let m = compose(
                        parent,
                        &compose(
                            &placed(x.x, x.y, x.w, x.h, x.rot, x.flip_h, x.flip_v),
                            &local,
                        ),
                    );
                    self.tree(part, Some(child), &m, skip_ph, items);
                }
                "graphicFrame" => self.frame(part, child, parent, items),
                _ => {}
            }
        }
    }

    fn placeholder<'a>(&'a self, sp: &Node) -> Option<Placeholder<'a>> {
        let ph = ph_of(sp)?;
        let kind = ph.attr("type").unwrap_or("obj").to_string();
        let idx = ph.attr("idx");
        let mut sources = Vec::new();
        let layout_ph = find_ph(self.layout, &kind, idx);
        // The master's matching placeholder, by the layout's type when it has one.
        let layout_kind = layout_ph
            .and_then(ph_of)
            .and_then(|p| p.attr("type"))
            .unwrap_or(&kind)
            .to_string();
        if let Some(m) = find_ph(self.master, master_kind(&layout_kind), None) {
            sources.push(m);
        }
        if let Some(l) = layout_ph {
            if !std::ptr::eq(l, sp) {
                sources.push(l);
            }
        }
        Some(Placeholder { kind, sources })
    }

    fn shape(&self, part: &Part, sp: &Node, parent: &Affine, items: &mut Vec<Item>) {
        let ph = self.placeholder(sp);
        let sources: Vec<&Node> = ph.as_ref().map(|p| p.sources.clone()).unwrap_or_default();
        let sp_pr = sp.get("spPr");
        let Some(x) = xfrm(sp_pr.child("xfrm")).or_else(|| {
            sources
                .iter()
                .rev()
                .find_map(|s| xfrm(s.at(&["spPr", "xfrm"])))
        }) else {
            return;
        };
        let m = compose(
            parent,
            &placed(x.x, x.y, x.w, x.h, x.rot, x.flip_h, x.flip_v),
        );
        let geom = self.geometry(sp_pr, &sources, x.w, x.h);
        let style = sp.child("style");

        // Fill: the shape's own, its style's, then its placeholder's.
        let fill = drawingml::fill(sp_pr, &self.colors)
            .or_else(|| {
                let r = style?.child("fillRef")?;
                let (entry, c) = style_ref(self.theme, r, &self.theme.fills, &self.colors)?;
                drawingml::fill_element(entry, &self.colors.with_placeholder(c))
            })
            .or_else(|| {
                sources
                    .iter()
                    .rev()
                    .find_map(|s| drawingml::fill(s.get("spPr"), &self.colors))
            });
        if let Some(fill) = &fill {
            self.fill_box(part, fill, &geom, &m, x.w, x.h, items);
        }
        // Outline: the placeholders', then the shape's style, then its own.
        let mut line = Line::default();
        for s in &sources {
            if let Some(ln) = s.at(&["spPr", "ln"]) {
                line.merge(ln, &self.colors);
            }
        }
        if let Some(r) = style.and_then(|s| s.child("lnRef")) {
            if let Some((entry, c)) = style_ref(self.theme, r, &self.theme.lines, &self.colors) {
                line.merge(entry, &self.colors.with_placeholder(c));
            }
        }
        if let Some(ln) = sp_pr.child("ln") {
            line.merge(ln, &self.colors);
        }
        self.outline(&geom, &line, &m, items);

        if let Some(body) = sp.child("txBody") {
            let kind = ph.as_ref().map(|p| p.kind.as_str());
            let font_ref = style.and_then(|s| s.child("fontRef")).map(|r| {
                let font = match r.attr("idx") {
                    Some("major") => Some(self.theme.major.clone()),
                    Some("minor") => Some(self.theme.minor.clone()),
                    _ => None,
                };
                (font, drawingml::color(r, &self.colors))
            });
            // Placeholders take the master's text styles; other text the presentation's
            // defaults for new text.
            let txstyles = self.master.node.get("txStyles");
            let mut lists: Vec<&Node> = match kind {
                Some("title" | "ctrTitle") => vec![txstyles.get("titleStyle")],
                Some("dt" | "ftr" | "sldNum" | "hdr") => vec![txstyles.get("otherStyle")],
                Some(_) => vec![txstyles.get("bodyStyle")],
                None => vec![txstyles.get("otherStyle"), &self.deck.default_text],
            };
            for s in &sources {
                lists.push(s.at(&["txBody", "lstStyle"]).unwrap_or(&EMPTY_NODE));
            }
            let source = TextSource { lists, font_ref };
            let bodies: Vec<&Node> = sources
                .iter()
                .filter_map(|s| s.at(&["txBody", "bodyPr"]))
                .chain(std::iter::once(body.get("bodyPr")))
                .collect();
            let text_rect = geom.text;
            if let Some(tb) = self.text_box(part, body, &bodies, &source, &x, text_rect, parent) {
                items.push(Item::Text(Box::new(tb)));
            }
        }
        // A link on the whole shape.
        if let Some(url) = sp
            .at(&["nvSpPr", "cNvPr", "hlinkClick"])
            .and_then(|h| h.attr("r:id"))
            .and_then(|id| part.rels.url(id))
        {
            items.push(Item::Link {
                rect: bounds(&m, x.w, x.h),
                url,
            });
        }
    }

    fn geometry(&self, sp_pr: &Node, sources: &[&Node], w: f32, h: f32) -> Geometry {
        let find = |n: &Node| -> Option<Geometry> {
            if let Some(p) = n.child("prstGeom") {
                return self.deck.presets.shape(
                    p.attr("prst").unwrap_or("rect"),
                    w,
                    h,
                    p.child("avLst"),
                );
            }
            n.child("custGeom").map(|c| geometry::custom(c, w, h))
        };
        find(sp_pr)
            .or_else(|| sources.iter().rev().find_map(|s| find(s.get("spPr"))))
            .unwrap_or_else(|| geometry::rectangle(w, h))
    }

    fn outline(&self, geom: &Geometry, line: &Line, m: &Affine, items: &mut Vec<Item>) {
        drawingml::outline(geom, line, m, items);
    }

    fn pic(
        &self,
        part: &Part,
        pic: &Node,
        parent: &Affine,
        frame: Option<Xfrm>,
        items: &mut Vec<Item>,
    ) {
        let ph = self.placeholder(pic);
        let sources: Vec<&Node> = ph.as_ref().map(|p| p.sources.clone()).unwrap_or_default();
        let sp_pr = pic.get("spPr");
        let Some(x) = xfrm(sp_pr.child("xfrm")).or(frame).or_else(|| {
            sources
                .iter()
                .rev()
                .find_map(|s| xfrm(s.at(&["spPr", "xfrm"])))
        }) else {
            return;
        };
        let m = compose(
            parent,
            &placed(x.x, x.y, x.w, x.h, x.rot, x.flip_h, x.flip_v),
        );
        let geom = self.geometry(sp_pr, &sources, x.w, x.h);
        if let Some(Fill::Picture {
            rel, crop, alpha, ..
        }) = pic
            .child("blipFill")
            .and_then(|b| drawingml::fill_element(b, &self.colors))
        {
            if let Some(data) = self.deck.image(part, &rel) {
                let is_rect = sp_pr
                    .child("prstGeom")
                    .is_none_or(|p| p.attr("prst") == Some("rect"))
                    && sp_pr.child("custGeom").is_none();
                let clip = (!is_rect).then(|| {
                    geom.paths
                        .iter()
                        .filter(|p| p.fill != geometry::Fill::None)
                        .flat_map(|p| canvas::transform_path(&p.segs, &m))
                        .collect()
                });
                items.push(picture(data, crop, alpha, x.w, x.h, &m, clip));
            }
        }
        let mut line = Line::default();
        if let Some(r) = pic.child("style").and_then(|s| s.child("lnRef")) {
            if let Some((entry, c)) = style_ref(self.theme, r, &self.theme.lines, &self.colors) {
                line.merge(entry, &self.colors.with_placeholder(c));
            }
        }
        if let Some(ln) = sp_pr.child("ln") {
            line.merge(ln, &self.colors);
        }
        self.outline(&geom, &line, &m, items);
        if let Some(url) = pic
            .at(&["nvPicPr", "cNvPr", "hlinkClick"])
            .and_then(|h| h.attr("r:id"))
            .and_then(|id| part.rels.url(id))
        {
            items.push(Item::Link {
                rect: bounds(&m, x.w, x.h),
                url,
            });
        }
    }

    fn frame(&self, part: &Part, frame: &Node, parent: &Affine, items: &mut Vec<Item>) {
        let ph = self.placeholder(frame);
        let sources: Vec<&Node> = ph.as_ref().map(|p| p.sources.clone()).unwrap_or_default();
        let Some(x) = xfrm(frame.child("xfrm")).or_else(|| {
            sources
                .iter()
                .rev()
                .find_map(|s| xfrm(s.at(&["spPr", "xfrm"])))
        }) else {
            return;
        };
        let data = frame.at(&["graphic", "graphicData"]);
        let Some(data) = data else { return };
        if let Some(chart) = data.child("chart") {
            let part_chart = chart
                .attr("r:id")
                .and_then(|id| part.rels.get(id))
                .and_then(|r| self.deck.part(&r.target));
            if let Some(c) = part_chart {
                let m = compose(parent, &placed(x.x, x.y, x.w, x.h, x.rot, false, false));
                let drawn = crate::chart::render(&c.node, x.w, x.h, &self.colors, self.theme);
                items.extend(drawn.into_iter().map(|i| canvas::transform_item(i, &m)));
            }
        } else if let Some(tbl) = data.child("tbl") {
            let m = compose(parent, &placed(x.x, x.y, x.w, x.h, x.rot, false, false));
            self.table(part, tbl, &m, items);
        } else if let Some(pic) = data.find("pic") {
            // An embedded object shown by its picture.
            let mut fx = x;
            if let Some(inner) = xfrm(pic.at(&["spPr", "xfrm"])) {
                if inner.w > 0.0 && inner.h > 0.0 {
                    fx = inner;
                }
            }
            let mut copy = pic.clone();
            if let Some(sp_pr) = copy.children.iter_mut().find(|c| c.name == "spPr") {
                sp_pr.children.retain(|c| c.name != "xfrm");
            }
            self.pic(part, &copy, parent, Some(fx), items);
        } else if let Some(ids) = data.child("relIds") {
            self.diagram(part, ids, &x, parent, items);
        }
    }

    /// SmartArt, through the drawing PowerPoint saves with it.
    fn diagram(&self, part: &Part, ids: &Node, x: &Xfrm, parent: &Affine, items: &mut Vec<Item>) {
        let drawing_path = ids
            .attr("r:dm")
            .and_then(|dm| part.rels.get(dm))
            .and_then(|r| self.deck.part(&r.target))
            .and_then(|data| {
                let rel = data.node.find("dataModelExt")?.attr("relId")?.to_string();
                part.rels.get(&rel).map(|r| r.target.clone())
            })
            .or_else(|| related(part, "diagrams/drawing"));
        let Some(drawing) = drawing_path.and_then(|p| self.deck.part(&p)) else {
            return;
        };
        let m = compose(parent, &translate(x.x, x.y));
        let Some(tree) = drawing.node.child("spTree") else {
            return;
        };
        for sp in tree.all("sp") {
            self.shape(&drawing, sp, &m, items);
            // Text of a diagram shape can sit in its own box.
            if let (Some(tx), Some(body)) = (xfrm(sp.child("txXfrm")), sp.child("txBody")) {
                if let Some(Item::Text(tb)) = items.last_mut() {
                    let rot = tx.rot;
                    tb.transform = compose(&m, &placed(tx.x, tx.y, tx.w, tx.h, rot, false, false));
                    tb.width = tx.w;
                    tb.height = tx.h;
                    let _ = body;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text_box(
        &self,
        part: &Part,
        body: &Node,
        bodies: &[&Node],
        source: &TextSource,
        x: &Xfrm,
        rect: [f32; 4],
        parent: &Affine,
    ) -> Option<TextBox> {
        let attr = |name: &str| bodies.iter().rev().find_map(|b| b.attr(name));
        let num = |name: &str, default: f64| {
            bodies
                .iter()
                .rev()
                .find_map(|b| b.num(name))
                .map_or(emu(default), emu)
        };
        let insets = [
            num("lIns", 91440.0),
            num("tIns", 45720.0),
            num("rIns", 91440.0),
            num("bIns", 45720.0),
        ];
        let anchor = match attr("anchor") {
            Some("ctr") => Anchor::Middle,
            Some("b") => Anchor::Bottom,
            _ => Anchor::Top,
        };
        let wrap = attr("wrap") != Some("none");
        let autofit = bodies.iter().rev().find_map(|b| {
            b.children
                .iter()
                .find(|c| matches!(c.name.as_str(), "normAutofit" | "noAutofit" | "spAutoFit"))
        });
        let (font_scale, line_reduction) = match autofit {
            Some(a) if a.name == "normAutofit" => (
                a.num("fontScale").map_or(1.0, |v| v as f32 / 100_000.0),
                a.num("lnSpcReduction")
                    .map_or(0.0, |v| v as f32 / 100_000.0),
            ),
            _ => (1.0, 0.0),
        };
        let text_rot = attr("rot")
            .and_then(|r| r.parse::<f32>().ok())
            .unwrap_or(0.0)
            / 60000.0;
        let vert = attr("vert").unwrap_or("horz");
        let extra = match vert {
            "vert" | "eaVert" | "wordArtVertRtl" => 90.0,
            "vert270" => 270.0,
            _ => 0.0,
        };
        let (l, t, r, b) = (rect[0], rect[1], rect[2], rect[3]);
        let (mut bw, mut bh) = ((r - l).max(1.0), (b - t).max(1.0));
        let (mut bx, mut by) = (x.x + l, x.y + t);
        if extra == 90.0 || extra == 270.0 {
            bx += (bw - bh) / 2.0;
            by += (bh - bw) / 2.0;
            std::mem::swap(&mut bw, &mut bh);
        }
        // Text turns with its shape, but is not mirrored; upside down when flipped.
        let rot = x.rot + text_rot + extra + if x.flip_v { 180.0 } else { 0.0 };
        let transform = compose(parent, &placed(bx, by, bw, bh, rot, false, false));
        let paragraphs = self.paragraphs(part, body, source);
        if paragraphs
            .iter()
            .all(|p| p.runs.iter().all(|r| r.text.trim().is_empty()) && p.bullet.is_none())
        {
            return None;
        }
        let def_tab = source
            .lists
            .iter()
            .rev()
            .find_map(|l| level(l, 0).and_then(|n| n.num("defTabSz")))
            .map_or(72.0, emu);
        Some(TextBox {
            transform,
            width: bw,
            height: bh,
            insets,
            anchor,
            wrap,
            paragraphs,
            default_tab: def_tab,
            font_scale,
            line_reduction,
            space_above: true,
            first_space: false,
            lines: None,
        })
    }

    fn paragraphs(&self, part: &Part, body: &Node, source: &TextSource) -> Vec<Para> {
        let mut out = Vec::new();
        // Automatic numbers by level: scheme and next value.
        let mut numbers: Vec<Option<(String, u32)>> = vec![None; 9];
        let shape_list = body.get("lstStyle");
        for p in body.all("p") {
            let ppr = p.get("pPr");
            let lvl = (ppr.num("lvl").unwrap_or(0.0) as usize).min(8);
            let mut style = ParaStyle::default();
            for list in &source.lists {
                if let Some(d) = list.child("defPPr") {
                    style.merge(d, &self.colors);
                }
                if let Some(n) = level(list, lvl) {
                    style.merge(n, &self.colors);
                }
            }
            if let Some((font, color)) = &source.font_ref {
                if let Some(f) = font {
                    style.run.latin = Some(f.clone());
                }
                if let Some(c) = color {
                    style.run.color = Some(*c);
                }
            }
            if let Some(n) = level(shape_list, lvl) {
                style.merge(n, &self.colors);
            }
            // The paragraph's own properties, without its default run properties.
            let mut own = ppr.clone();
            own.children.retain(|c| c.name != "defRPr");
            style.merge(&own, &self.colors);

            let mut runs: Vec<Run> = Vec::new();
            for r in &p.children {
                match r.name.as_str() {
                    "r" | "fld" => {
                        let mut rs = style.run.clone();
                        if let Some(rpr) = r.child("rPr") {
                            rs.merge(rpr, &self.colors);
                        }
                        let mut text = r.get("t").text.clone();
                        if r.name == "fld" && r.attr("type") == Some("slidenum") {
                            text = self.number.to_string();
                        }
                        let link = r
                            .at(&["rPr", "hlinkClick"])
                            .and_then(|h| h.attr("r:id"))
                            .and_then(|id| part.rels.url(id));
                        if link.is_some() {
                            if r.at(&["rPr", "solidFill"]).is_none() {
                                rs.color = self.colors.scheme("hlink").or(rs.color);
                            }
                            rs.underline = Some(rs.underline.unwrap_or(true));
                        }
                        runs.push(self.run(&rs, text, link));
                    }
                    "br" => {
                        let mut rs = style.run.clone();
                        if let Some(rpr) = r.child("rPr") {
                            rs.merge(rpr, &self.colors);
                        }
                        runs.push(self.run(&rs, "\n".into(), None));
                    }
                    _ => {}
                }
            }
            let mut end = style.run.clone();
            if let Some(e) = p.child("endParaRPr") {
                end.merge(e, &self.colors);
            }
            let end_run = self.run(&end, String::new(), None);
            let has_text = runs.iter().any(|r| !r.text.trim().is_empty());

            // Bullets and numbers.
            let first = runs.iter().find(|r| !r.text.is_empty()).unwrap_or(&end_run);
            let mut bullet = None;
            match &style.bullet {
                Some(BulletKind::Auto(scheme, start)) if has_text => {
                    let n = match &numbers[lvl] {
                        Some((s, next)) if s == scheme => *next,
                        _ => *start,
                    };
                    numbers[lvl] = Some((scheme.clone(), n + 1));
                    for deeper in numbers.iter_mut().skip(lvl + 1) {
                        *deeper = None;
                    }
                    bullet = Some(self.bullet(&style, first, auto_number(scheme, n), None));
                }
                Some(BulletKind::Char(c)) if has_text => {
                    for deeper in numbers.iter_mut().skip(lvl) {
                        *deeper = None;
                    }
                    let font = match &style.bu_font {
                        Some(Some(f)) => Some(f.clone()),
                        _ => None,
                    };
                    let (text, font) = symbol(c, font.as_deref());
                    bullet = Some(self.bullet(&style, first, text, font));
                }
                _ => {
                    if has_text {
                        for deeper in numbers.iter_mut().skip(lvl) {
                            *deeper = None;
                        }
                    }
                }
            }
            let mar_l = style.mar_l.unwrap_or(0.0);
            out.push(Para {
                align: style.align.unwrap_or_default(),
                left: mar_l,
                right: style.mar_r.unwrap_or(0.0),
                first: style.indent.unwrap_or(0.0),
                before: style.before.unwrap_or_default(),
                after: style.after.unwrap_or_default(),
                line: style.line.unwrap_or_default(),
                bullet,
                tabs: style.tabs.clone().unwrap_or_default(),
                runs,
                end_size: end_run.size,
                end_face: end_run.face,
                shading: None,
            });
        }
        out
    }

    fn bullet(&self, style: &ParaStyle, first: &Run, text: String, font: Option<Face>) -> Bullet {
        let size = match style.bu_size {
            Some(BuSize::Pct(p)) => first.size * p,
            Some(BuSize::Pts(p)) => p,
            _ => first.size,
        };
        let color = match style.bu_color {
            Some(Some(c)) => c,
            _ => first.color,
        };
        let face = font.unwrap_or_else(|| match &style.bu_font {
            Some(Some(name)) => Face::new(Family::for_name(self.theme.font(name)), false, false),
            _ => first.face,
        });
        Bullet {
            text,
            face,
            size,
            color,
        }
    }

    fn run(&self, rs: &RunStyle, text: String, link: Option<String>) -> Run {
        let font = rs
            .latin
            .as_deref()
            .map(|f| self.theme.font(f).to_string())
            .unwrap_or_else(|| self.theme.minor.clone());
        let lower = font.to_ascii_lowercase();
        let heavy = ["black", "heavy", "bold"].iter().any(|w| lower.contains(w));
        let face = Face::new(
            Family::for_name(&font),
            rs.bold.unwrap_or(false) || heavy,
            rs.italic.unwrap_or(false),
        );
        let mut size = rs.size.unwrap_or(18.0);
        let mut rise = 0.0;
        if let Some(b) = rs.baseline.filter(|b| *b != 0.0) {
            rise = size * b;
            size *= 0.67;
        }
        let text = if rs.caps == Some(true) {
            text.to_uppercase()
        } else {
            text
        };
        Run {
            text,
            face,
            size,
            color: rs.color.unwrap_or(Rgba::BLACK),
            underline: rs.underline.unwrap_or(false),
            strike: rs.strike.unwrap_or(false),
            highlight: rs.highlight,
            rise,
            spacing: rs.spacing.unwrap_or(0.0),
            link,
            image: None,
            font: Some(Rc::from(font.as_str())),
        }
    }

    fn table(&self, part: &Part, tbl: &Node, m: &Affine, items: &mut Vec<Item>) {
        let widths: Vec<f32> = tbl
            .get("tblGrid")
            .all("gridCol")
            .map(|g| g.num("w").map_or(0.0, emu))
            .collect();
        let rows: Vec<&Node> = tbl.all("tr").collect();
        if widths.is_empty() || rows.is_empty() {
            return;
        }
        let pr = tbl.get("tblPr");
        let style = pr
            .child("tableStyleId")
            .map(|n| n.text.trim().to_string())
            .or_else(|| pr.attr("tableStyleId").map(str::to_string))
            .and_then(|id| {
                self.deck
                    .table_styles
                    .get(&id)
                    .cloned()
                    .or_else(|| builtin_table_style(&id))
            });
        let flags = |k: &str| pr.flag(k) == Some(true);
        let (first_row, last_row, first_col, last_col, band_row, band_col) = (
            flags("firstRow"),
            flags("lastRow"),
            flags("firstCol"),
            flags("lastCol"),
            flags("bandRow"),
            flags("bandCol"),
        );
        let ncols = widths.len();
        let nrows = rows.len();
        let mut xs = vec![0.0f32];
        for w in &widths {
            xs.push(xs.last().unwrap() + w);
        }
        // Parts of the style that apply to a cell, lowest priority first.
        let parts_for = |r: usize, c: usize| -> Vec<&Node> {
            let Some(s) = style.as_ref() else {
                return Vec::new();
            };
            let mut names: Vec<&str> = vec!["wholeTbl"];
            if band_col {
                let i = c - usize::from(first_col);
                if !(first_col && c == 0) && !(last_col && c + 1 == ncols) {
                    names.push(if i.is_multiple_of(2) {
                        "band1V"
                    } else {
                        "band2V"
                    });
                }
            }
            if band_row {
                let i = r.wrapping_sub(usize::from(first_row));
                if !(first_row && r == 0) && !(last_row && r + 1 == nrows) {
                    names.push(if i % 2 == 0 { "band1H" } else { "band2H" });
                }
            }
            if first_col && c == 0 {
                names.push("firstCol");
            }
            if last_col && c + 1 == ncols {
                names.push("lastCol");
            }
            if last_row && r + 1 == nrows {
                names.push("lastRow");
            }
            if first_row && r == 0 {
                names.push("firstRow");
            }
            names.iter().filter_map(|n| s.child(n)).collect()
        };

        // Cells, their spans and their text boxes.
        struct Cell<'n> {
            r: usize,
            c: usize,
            rs: usize,
            cs: usize,
            node: &'n Node,
        }
        let mut cells: Vec<Cell> = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, tc) in row.all("tc").enumerate().take(ncols) {
                if tc.flag("hMerge") == Some(true) || tc.flag("vMerge") == Some(true) {
                    continue;
                }
                let cs = tc.num("gridSpan").unwrap_or(1.0).max(1.0) as usize;
                let rs = tc.num("rowSpan").unwrap_or(1.0).max(1.0) as usize;
                cells.push(Cell {
                    r,
                    c,
                    rs: rs.min(nrows - r),
                    cs: cs.min(ncols - c),
                    node: tc,
                });
            }
        }
        let files = crate::fonts::FontFiles::load();
        let fonts = crate::fonts::Fonts::new(&files);
        let mut heights: Vec<f32> = rows.iter().map(|r| r.num("h").map_or(0.0, emu)).collect();
        let mut boxes: Vec<Option<TextBox>> = Vec::new();
        for cell in &cells {
            let parts = parts_for(cell.r, cell.c);
            let mut run_style = RunStyle::default();
            for p in &parts {
                if let Some(tx) = p.child("tcTxStyle") {
                    if let Some(b) = tx.attr("b") {
                        run_style.bold = Some(b == "on");
                    }
                    if let Some(i) = tx.attr("i") {
                        run_style.italic = Some(i == "on");
                    }
                    if let Some(c) = drawingml::color(tx, &self.colors) {
                        run_style.color = Some(c);
                    } else if let Some(c) = tx
                        .child("fontRef")
                        .and_then(|f| drawingml::color(f, &self.colors))
                    {
                        run_style.color = Some(c);
                    }
                }
            }
            let tc_pr = cell.node.get("tcPr");
            let w = xs[cell.c + cell.cs] - xs[cell.c];
            let ins = |k: &str, d: f64| tc_pr.num(k).map_or(emu(d), emu);
            let insets = [
                ins("marL", 91440.0),
                ins("marT", 45720.0),
                ins("marR", 91440.0),
                ins("marB", 45720.0),
            ];
            let tb = cell.node.child("txBody").map(|body| {
                // Table text starts from the presentation's and master's defaults.
                let mut style_list = Node {
                    name: "lstStyle".into(),
                    ..Node::default()
                };
                let mut lvl = Node {
                    name: "lvl1pPr".into(),
                    ..Node::default()
                };
                let mut def = Node {
                    name: "defRPr".into(),
                    ..Node::default()
                };
                if let Some(b) = run_style.bold {
                    def.attrs
                        .push(("b".into(), if b { "1" } else { "0" }.into()));
                }
                if let Some(i) = run_style.italic {
                    def.attrs
                        .push(("i".into(), if i { "1" } else { "0" }.into()));
                }
                if let Some(c) = run_style.color {
                    def.children.push(Node {
                        name: "solidFill".into(),
                        children: vec![Node {
                            name: "srgbClr".into(),
                            attrs: vec![("val".into(), c.to_hex())],
                            ..Node::default()
                        }],
                        ..Node::default()
                    });
                }
                lvl.children.push(def);
                for n in 1..10 {
                    let mut l = lvl.clone();
                    l.name = format!("lvl{n}pPr");
                    style_list.children.push(l);
                }
                let lists: Vec<&Node> = vec![
                    self.master.node.get("txStyles").get("otherStyle"),
                    &self.deck.default_text,
                    &style_list,
                ];
                let source = TextSource {
                    lists,
                    font_ref: None,
                };
                TextBox {
                    width: w,
                    height: 0.0,
                    insets,
                    anchor: match tc_pr.attr("anchor") {
                        Some("ctr") => Anchor::Middle,
                        Some("b") => Anchor::Bottom,
                        _ => Anchor::Top,
                    },
                    paragraphs: self.paragraphs(part, body, &source),
                    ..TextBox::default()
                }
            });
            if let (Some(tb), 1) = (&tb, cell.rs) {
                let laid = canvas::layout(&fonts, tb);
                let needed = laid.height + insets[1] + insets[3];
                heights[cell.r] = heights[cell.r].max(needed);
            }
            boxes.push(tb);
        }
        let mut ys = vec![0.0f32];
        for h in &heights {
            ys.push(ys.last().unwrap() + h);
        }
        // Fills, then text, then borders.
        let mut borders: Vec<(Vec<Seg>, Line)> = Vec::new();
        let mut texts = Vec::new();
        for (cell, tb) in cells.iter().zip(boxes) {
            let parts = parts_for(cell.r, cell.c);
            let (x0, x1) = (xs[cell.c], xs[cell.c + cell.cs]);
            let (y0, y1) = (ys[cell.r], ys[cell.r + cell.rs]);
            let tc_pr = cell.node.get("tcPr");
            let mut fill: Option<Fill> = None;
            for p in &parts {
                if let Some(ts) = p.child("tcStyle") {
                    if let Some(f) = ts
                        .child("fill")
                        .and_then(|f| drawingml::fill(f, &self.colors))
                    {
                        fill = Some(f);
                    } else if let Some(r) = ts.child("fillRef") {
                        if let Some((entry, c)) =
                            style_ref(self.theme, r, &self.theme.fills, &self.colors)
                        {
                            fill = drawingml::fill_element(entry, &self.colors.with_placeholder(c));
                        }
                    }
                }
            }
            if let Some(f) = drawingml::fill(tc_pr, &self.colors) {
                fill = Some(f);
            }
            let cm = compose(m, &translate(x0, y0));
            if let Some(f) = fill {
                self.fill_box(
                    part,
                    &f,
                    &geometry::rectangle(x1 - x0, y1 - y0),
                    &cm,
                    x1 - x0,
                    y1 - y0,
                    items,
                );
            }
            if let Some(mut tb) = tb {
                tb.transform = cm;
                tb.height = y1 - y0;
                texts.push(Item::Text(Box::new(tb)));
            }
            // Borders: the style's outer or inside edges, then the cell's own.
            let edges = [
                ("lnL", "left", "insideV", cell.c == 0, (x0, y0, x0, y1)),
                (
                    "lnR",
                    "right",
                    "insideV",
                    cell.c + cell.cs == ncols,
                    (x1, y0, x1, y1),
                ),
                ("lnT", "top", "insideH", cell.r == 0, (x0, y0, x1, y0)),
                (
                    "lnB",
                    "bottom",
                    "insideH",
                    cell.r + cell.rs == nrows,
                    (x0, y1, x1, y1),
                ),
            ];
            for (own, outer, inner, at_edge, (ax, ay, bx, by)) in edges {
                let mut line = Line::default();
                let mut set = false;
                for p in &parts {
                    let Some(bdr) = p.at(&["tcStyle", "tcBdr"]) else {
                        continue;
                    };
                    let Some(edge) = bdr.child(if at_edge { outer } else { inner }) else {
                        continue;
                    };
                    if let Some(ln) = edge.child("ln") {
                        line = Line::default();
                        line.merge(ln, &self.colors);
                        set = true;
                    } else if let Some(r) = edge.child("lnRef") {
                        if let Some((entry, c)) =
                            style_ref(self.theme, r, &self.theme.lines, &self.colors)
                        {
                            line = Line::default();
                            line.merge(entry, &self.colors.with_placeholder(c));
                            set = true;
                        }
                    }
                }
                if let Some(ln) = tc_pr.child(own) {
                    line.merge(ln, &self.colors);
                    set = true;
                }
                if set {
                    let path = canvas::transform_path(&[Seg::Move(ax, ay), Seg::Line(bx, by)], m);
                    borders.push((path, line));
                }
            }
        }
        items.extend(texts);
        for (path, line) in borders {
            if let Some(stroke) = line.stroke() {
                items.push(Item::Path {
                    path,
                    fill: None,
                    stroke: Some(stroke),
                });
            }
        }
    }
}

static EMPTY_NODE: Node = Node {
    name: String::new(),
    attrs: Vec::new(),
    children: Vec::new(),
    text: String::new(),
};

/// The default table style, when a file uses it without saving its definition.
fn builtin_table_style(id: &str) -> Option<Node> {
    if id != "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}" {
        return None;
    }
    let border = "<a:ln w=\"12700\"><a:solidFill><a:schemeClr val=\"lt1\"/></a:solidFill></a:ln>";
    let xml = format!(
        "<a:tblStyle styleId=\"{id}\">\
         <a:wholeTbl><a:tcTxStyle><a:fontRef idx=\"minor\"/><a:schemeClr val=\"dk1\"/></a:tcTxStyle>\
         <a:tcStyle><a:tcBdr><a:left>{border}</a:left><a:right>{border}</a:right><a:top>{border}</a:top>\
         <a:bottom>{border}</a:bottom><a:insideH>{border}</a:insideH><a:insideV>{border}</a:insideV></a:tcBdr>\
         <a:fill><a:solidFill><a:schemeClr val=\"accent1\"><a:tint val=\"20000\"/></a:schemeClr></a:solidFill></a:fill></a:tcStyle></a:wholeTbl>\
         <a:band1H><a:tcStyle><a:fill><a:solidFill><a:schemeClr val=\"accent1\"><a:tint val=\"40000\"/></a:schemeClr></a:solidFill></a:fill></a:tcStyle></a:band1H>\
         <a:band1V><a:tcStyle><a:fill><a:solidFill><a:schemeClr val=\"accent1\"><a:tint val=\"40000\"/></a:schemeClr></a:solidFill></a:fill></a:tcStyle></a:band1V>\
         <a:lastCol><a:tcTxStyle b=\"on\"><a:schemeClr val=\"lt1\"/></a:tcTxStyle><a:tcStyle><a:fill><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill></a:fill></a:tcStyle></a:lastCol>\
         <a:firstCol><a:tcTxStyle b=\"on\"><a:schemeClr val=\"lt1\"/></a:tcTxStyle><a:tcStyle><a:fill><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill></a:fill></a:tcStyle></a:firstCol>\
         <a:lastRow><a:tcTxStyle b=\"on\"><a:schemeClr val=\"lt1\"/></a:tcTxStyle><a:tcStyle><a:fill><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill></a:fill></a:tcStyle></a:lastRow>\
         <a:firstRow><a:tcTxStyle b=\"on\"><a:schemeClr val=\"lt1\"/></a:tcTxStyle><a:tcStyle><a:fill><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill></a:fill></a:tcStyle></a:firstRow>\
         </a:tblStyle>"
    );
    Some(xml::parse(&xml))
}

fn bounds(m: &Affine, w: f32, h: f32) -> [f32; 4] {
    let pts = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| canvas::apply(m, x, y));
    [
        pts.iter().map(|p| p.0).fold(f32::MAX, f32::min),
        pts.iter().map(|p| p.1).fold(f32::MAX, f32::min),
        pts.iter().map(|p| p.0).fold(f32::MIN, f32::max),
        pts.iter().map(|p| p.1).fold(f32::MIN, f32::max),
    ]
}

/// A picture stretched over a `w`×`h` box, cropped as the file says.
fn picture(
    data: Graphic,
    crop: [f32; 4],
    alpha: f32,
    w: f32,
    h: f32,
    m: &Affine,
    clip: Option<Vec<Seg>>,
) -> Item {
    let [l, t, r, b] = crop;
    let fw = (1.0 - l - r).max(0.001);
    let fh = (1.0 - t - b).max(0.001);
    let (full_w, full_h) = (w / fw, h / fh);
    let image = compose(
        m,
        &compose(&translate(-l * full_w, -t * full_h), &scale(full_w, full_h)),
    );
    let cropped = crop.iter().any(|v| v.abs() > 0.0001);
    let clip = clip
        .or_else(|| cropped.then(|| canvas::transform_path(&canvas::rect_path(0.0, 0.0, w, h), m)));
    data.place(image, clip, alpha)
}

/// The text of an automatic number.
fn auto_number(scheme: &str, n: u32) -> String {
    let roman = |mut n: u32| {
        const TABLE: [(u32, &str); 13] = [
            (1000, "m"),
            (900, "cm"),
            (500, "d"),
            (400, "cd"),
            (100, "c"),
            (90, "xc"),
            (50, "l"),
            (40, "xl"),
            (10, "x"),
            (9, "ix"),
            (5, "v"),
            (4, "iv"),
            (1, "i"),
        ];
        let mut s = String::new();
        for (v, t) in TABLE {
            while n >= v {
                s.push_str(t);
                n -= v;
            }
        }
        s
    };
    let alpha = |n: u32| {
        let letter = char::from(b'a' + ((n - 1) % 26) as u8);
        std::iter::repeat_n(letter, ((n - 1) / 26 + 1) as usize).collect::<String>()
    };
    let core = if scheme.starts_with("romanUc") {
        roman(n).to_uppercase()
    } else if scheme.starts_with("romanLc") {
        roman(n)
    } else if scheme.starts_with("alphaUc") {
        alpha(n).to_uppercase()
    } else if scheme.starts_with("alphaLc") {
        alpha(n)
    } else {
        n.to_string()
    };
    if scheme.ends_with("ParenBoth") {
        format!("({core})")
    } else if scheme.ends_with("ParenR") {
        format!("{core})")
    } else if scheme.ends_with("Plain") {
        core
    } else if scheme.ends_with("Minus") {
        format!("- {core} -")
    } else {
        format!("{core}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_their_scheme() {
        assert_eq!(auto_number("arabicPeriod", 3), "3.");
        assert_eq!(auto_number("romanUcPeriod", 4), "IV.");
        assert_eq!(auto_number("alphaLcParenR", 2), "b)");
        assert_eq!(auto_number("arabicParenBoth", 1), "(1)");
    }
}
