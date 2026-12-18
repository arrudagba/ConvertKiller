//! Word documents as they print: pages of the size and margins of each section, with
//! paragraphs, lists, tables, pictures, text boxes, headers, footers and footnotes laid
//! out the way Word lays them out, with the formatting Word resolves (document defaults,
//! styles and their bases, numbering, table styles and direct formatting).

use crate::canvas::{
    self, compose, placed, rect_path, transform_item, translate, Align, Anchor, Canvas, Graphic,
    Item, LineSpacing, Para, Rgba, Run, Seg, Sheet, Spacing, Stroke, Tab, TabKind, TextBox,
};
use crate::drawingml::{self, emu, paint, style_ref, symbol, Colors, Line, Theme};
use crate::fonts::{Face, Family, FontFiles, Fonts};
use crate::geometry::{self, Presets};
use crate::ooxml::{Package, Relationships};
use crate::xml::{self, Node};
use converter_core::Result;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Markers standing for fields whose value depends on the page.
const PAGE: &str = "\u{E000}";
const PAGES: &str = "\u{E001}";
/// Automatic text colour: black, or white on a dark background.
const AUTO: Rgba = Rgba {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.9999,
};
/// Links to footnotes: `#fn:` and the note's number.
const NOTE_LINK: &str = "#fn:";

fn twips(v: f64) -> f32 {
    (v / 20.0) as f32
}

fn val(n: &Node) -> Option<&str> {
    n.attr("w:val").or_else(|| n.attr("val"))
}

/// An on/off property: present without a value, or with a true one.
fn on(n: &Node) -> bool {
    !matches!(val(n), Some("0" | "false" | "off" | "none"))
}

fn wnum(n: &Node, key: &str) -> Option<f64> {
    n.attr(&format!("w:{key}"))
        .or_else(|| n.attr(key))?
        .trim()
        .parse()
        .ok()
}

fn wattr<'a>(n: &'a Node, key: &str) -> Option<&'a str> {
    n.attr(&format!("w:{key}")).or_else(|| n.attr(key))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Border {
    width: f32,
    color: Rgba,
    /// Room between the border and the text, in points.
    space: f32,
}

fn border(n: &Node) -> Option<Option<Border>> {
    let v = val(n)?;
    if matches!(v, "none" | "nil") {
        return Some(None);
    }
    let width = (wnum(n, "sz").unwrap_or(4.0) as f32 / 8.0).max(0.25);
    let color = wattr(n, "color")
        .and_then(Rgba::parse_hex)
        .unwrap_or(Rgba::BLACK);
    let width = if v == "double" { width * 2.5 } else { width };
    let space = wnum(n, "space").unwrap_or(0.0) as f32;
    Some(Some(Border {
        width,
        color,
        space,
    }))
}

fn highlight(name: &str) -> Option<Rgba> {
    Some(Rgba::hex(match name {
        "yellow" => 0xFFFF00,
        "green" => 0x00FF00,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "blue" => 0x0000FF,
        "red" => 0xFF0000,
        "darkBlue" => 0x000080,
        "darkCyan" => 0x008080,
        "darkGreen" => 0x008000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xC0C0C0,
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        _ => return None,
    }))
}

/// Run properties as they pile up from defaults to direct formatting.
#[derive(Clone, Default, Debug)]
struct RProps {
    font: Option<String>,
    size: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<Rgba>,
    highlight: Option<Option<Rgba>>,
    valign: Option<i8>,
    caps: Option<bool>,
    small_caps: Option<bool>,
    hidden: Option<bool>,
    spacing: Option<f32>,
    position: Option<f32>,
    style: Option<String>,
}

/// Paragraph properties, likewise.
#[derive(Clone, Default, Debug)]
struct PProps {
    align: Option<Align>,
    left: Option<f32>,
    right: Option<f32>,
    first: Option<f32>,
    before: Option<f32>,
    after: Option<f32>,
    before_auto: Option<bool>,
    after_auto: Option<bool>,
    line: Option<LineSpacing>,
    contextual: Option<bool>,
    keep_next: Option<bool>,
    keep_lines: Option<bool>,
    page_break_before: Option<bool>,
    num: Option<(Option<String>, Option<u8>)>,
    tabs: Vec<(f32, Option<TabKind>, Option<char>)>,
    shading: Option<Option<Rgba>>,
    borders: HashMap<String, Option<Border>>,
    outline: Option<u8>,
    style: Option<String>,
}

impl RProps {
    fn merge(&mut self, n: &Node, ctx: &Ctx) {
        for c in &n.children {
            match c.name.as_str() {
                "rStyle" => self.style = val(c).map(str::to_string),
                "rFonts" => {
                    let theme = wattr(c, "asciiTheme").or_else(|| wattr(c, "hAnsiTheme"));
                    if let Some(t) = theme {
                        self.font = Some(if t.starts_with("major") {
                            ctx.theme.major.clone()
                        } else {
                            ctx.theme.minor.clone()
                        });
                    } else if let Some(f) = wattr(c, "ascii").or_else(|| wattr(c, "hAnsi")) {
                        self.font = Some(f.to_string());
                    }
                }
                "sz" => {
                    if let Some(v) = wnum(c, "val") {
                        self.size = Some(v as f32 / 2.0);
                    }
                }
                "b" => self.bold = Some(on(c)),
                "i" => self.italic = Some(on(c)),
                "u" => self.underline = Some(val(c) != Some("none")),
                "strike" | "dstrike" => self.strike = Some(on(c)),
                "caps" => self.caps = Some(on(c)),
                "smallCaps" => self.small_caps = Some(on(c)),
                "vanish" | "specVanish" => self.hidden = Some(on(c)),
                "color" => {
                    let themed = wattr(c, "themeColor")
                        .and_then(|t| ctx.colors.scheme(t))
                        .map(|base| {
                            let mut col = base;
                            if let Some(tint) =
                                wattr(c, "themeTint").and_then(|v| u8::from_str_radix(v, 16).ok())
                            {
                                let f = f32::from(tint) / 255.0;
                                col = Rgba::rgb(
                                    1.0 - (1.0 - col.r) * f,
                                    1.0 - (1.0 - col.g) * f,
                                    1.0 - (1.0 - col.b) * f,
                                );
                            }
                            if let Some(shade) =
                                wattr(c, "themeShade").and_then(|v| u8::from_str_radix(v, 16).ok())
                            {
                                let f = f32::from(shade) / 255.0;
                                col = Rgba::rgb(col.r * f, col.g * f, col.b * f);
                            }
                            col
                        });
                    // The stored value is what Word shows; the theme colour is used when
                    // there is none.
                    match val(c) {
                        Some("auto") => self.color = themed.or(Some(AUTO)),
                        Some(v) => self.color = Rgba::parse_hex(v).or(themed).or(self.color),
                        None => self.color = themed.or(self.color),
                    }
                }
                "highlight" => self.highlight = Some(val(c).and_then(highlight)),
                "shd" => {
                    if let Some(f) = wattr(c, "fill")
                        .filter(|f| *f != "auto")
                        .and_then(Rgba::parse_hex)
                    {
                        self.highlight = Some(Some(f));
                    }
                }
                "vertAlign" => {
                    self.valign = Some(match val(c) {
                        Some("superscript") => 1,
                        Some("subscript") => -1,
                        _ => 0,
                    })
                }
                "spacing" => self.spacing = wnum(c, "val").map(twips),
                "position" => self.position = wnum(c, "val").map(|v| v as f32 / 2.0),
                _ => {}
            }
        }
    }
}

impl PProps {
    fn merge(&mut self, n: &Node) {
        for c in &n.children {
            match c.name.as_str() {
                "pStyle" => self.style = val(c).map(str::to_string),
                "jc" => {
                    self.align = Some(match val(c) {
                        Some("center") => Align::Center,
                        Some("right" | "end") => Align::Right,
                        Some(
                            "both" | "distribute" | "lowKashida" | "mediumKashida" | "highKashida"
                            | "thaiDistribute",
                        ) => Align::Justify,
                        _ => Align::Left,
                    })
                }
                "ind" => {
                    if let Some(v) = wnum(c, "left").or_else(|| wnum(c, "start")) {
                        self.left = Some(twips(v));
                    }
                    if let Some(v) = wnum(c, "right").or_else(|| wnum(c, "end")) {
                        self.right = Some(twips(v));
                    }
                    if let Some(v) = wnum(c, "hanging") {
                        self.first = Some(-twips(v));
                    } else if let Some(v) = wnum(c, "firstLine") {
                        self.first = Some(twips(v));
                    }
                }
                "spacing" => {
                    if let Some(v) = wnum(c, "before") {
                        self.before = Some(twips(v));
                    }
                    if let Some(v) = wnum(c, "after") {
                        self.after = Some(twips(v));
                    }
                    if let Some(a) = wattr(c, "beforeAutospacing") {
                        self.before_auto = Some(matches!(a, "1" | "true" | "on"));
                    }
                    if let Some(a) = wattr(c, "afterAutospacing") {
                        self.after_auto = Some(matches!(a, "1" | "true" | "on"));
                    }
                    if let Some(v) = wnum(c, "line") {
                        self.line = Some(match wattr(c, "lineRule") {
                            Some("exact") => LineSpacing::Exact(twips(v).abs()),
                            Some("atLeast") => LineSpacing::AtLeast(twips(v)),
                            _ => LineSpacing::Multiple((v / 240.0) as f32),
                        });
                    }
                }
                "contextualSpacing" => self.contextual = Some(on(c)),
                "keepNext" => self.keep_next = Some(on(c)),
                "keepLines" => self.keep_lines = Some(on(c)),
                "pageBreakBefore" => self.page_break_before = Some(on(c)),
                "numPr" => {
                    let id = c.child("numId").and_then(val).map(str::to_string);
                    let lvl = c.child("ilvl").and_then(val).and_then(|v| v.parse().ok());
                    let (old_id, old_lvl) = self.num.clone().unwrap_or((None, None));
                    self.num = Some((id.or(old_id), lvl.or(old_lvl)));
                }
                "tabs" => {
                    for t in c.all("tab") {
                        let Some(pos) = wnum(t, "pos") else { continue };
                        let kind = match val(t) {
                            Some("clear") => None,
                            Some("center") => Some(TabKind::Center),
                            Some("right" | "end") => Some(TabKind::Right),
                            Some("decimal") => Some(TabKind::Decimal),
                            _ => Some(TabKind::Left),
                        };
                        let leader = match wattr(t, "leader") {
                            Some("dot") => Some('.'),
                            Some("hyphen") => Some('-'),
                            Some("underscore" | "heavy") => Some('_'),
                            Some("middleDot") => Some('·'),
                            _ => None,
                        };
                        let pos = twips(pos);
                        self.tabs.retain(|t| (t.0 - pos).abs() > 0.5);
                        self.tabs.push((pos, kind, leader));
                    }
                }
                "shd" => {
                    self.shading = Some(
                        wattr(c, "fill")
                            .filter(|f| *f != "auto")
                            .and_then(Rgba::parse_hex),
                    )
                }
                "pBdr" => {
                    for b in &c.children {
                        if let Some(v) = border(b) {
                            self.borders.insert(b.name.clone(), v);
                        }
                    }
                }
                "outlineLvl" => self.outline = val(c).and_then(|v| v.parse().ok()),
                _ => {}
            }
        }
    }
}

struct Styles {
    by_id: HashMap<String, Node>,
    default_para: Option<String>,
    default_table: Option<String>,
    doc_ppr: Node,
    doc_rpr: Node,
}

impl Styles {
    fn parse(root: &Node) -> Styles {
        let mut by_id = HashMap::new();
        let mut default_para = None;
        let mut default_table = None;
        for s in root.all("style") {
            let Some(id) = wattr(s, "styleId") else {
                continue;
            };
            if matches!(wattr(s, "default"), Some("1" | "true" | "on")) {
                match wattr(s, "type") {
                    Some("paragraph") => default_para = Some(id.to_string()),
                    Some("table") => default_table = Some(id.to_string()),
                    _ => {}
                }
            }
            by_id.insert(id.to_string(), s.clone());
        }
        let defaults = root.get("docDefaults");
        Styles {
            by_id,
            default_para,
            default_table,
            doc_ppr: defaults
                .at(&["pPrDefault", "pPr"])
                .cloned()
                .unwrap_or_default(),
            doc_rpr: defaults
                .at(&["rPrDefault", "rPr"])
                .cloned()
                .unwrap_or_default(),
        }
    }

    /// A style and the styles it is based on, the most basic first.
    fn chain(&self, id: &str) -> Vec<&Node> {
        let mut out = Vec::new();
        let mut next = Some(id.to_string());
        while let Some(id) = next.take() {
            let Some(s) = self.by_id.get(&id) else { break };
            if out.len() > 16 || out.iter().any(|o: &&Node| std::ptr::eq(*o, s)) {
                break;
            }
            out.push(s);
            next = s.child("basedOn").and_then(val).map(str::to_string);
        }
        out.reverse();
        out
    }

    fn name(&self, id: &str) -> String {
        self.by_id
            .get(id)
            .and_then(|s| s.child("name"))
            .and_then(val)
            .unwrap_or(id)
            .to_ascii_lowercase()
    }
}

struct Level {
    format: String,
    text: String,
    start: u32,
    ppr: Node,
    rpr: Node,
    suffix: String,
}

struct Numbering {
    /// Levels of each abstract definition.
    abstracts: HashMap<String, Vec<Level>>,
    /// Instances: abstract id and start overrides by level.
    nums: HashMap<String, (String, HashMap<u8, u32>)>,
}

impl Numbering {
    fn parse(root: &Node) -> Numbering {
        let mut abstracts = HashMap::new();
        for a in root.all("abstractNum") {
            let Some(id) = wattr(a, "abstractNumId") else {
                continue;
            };
            let levels = a
                .all("lvl")
                .map(|l| Level {
                    format: l
                        .child("numFmt")
                        .and_then(val)
                        .unwrap_or("decimal")
                        .to_string(),
                    text: l.child("lvlText").and_then(val).unwrap_or("").to_string(),
                    start: l
                        .child("start")
                        .and_then(val)
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1),
                    ppr: l.child("pPr").cloned().unwrap_or_default(),
                    rpr: l.child("rPr").cloned().unwrap_or_default(),
                    suffix: l.child("suff").and_then(val).unwrap_or("tab").to_string(),
                })
                .collect();
            abstracts.insert(id.to_string(), levels);
        }
        let mut nums = HashMap::new();
        for n in root.all("num") {
            let Some(id) = wattr(n, "numId") else {
                continue;
            };
            let Some(abs) = n.child("abstractNumId").and_then(val) else {
                continue;
            };
            let overrides = n
                .all("lvlOverride")
                .filter_map(|o| {
                    let lvl: u8 = wattr(o, "ilvl")?.parse().ok()?;
                    let start = o.child("startOverride").and_then(val)?.parse().ok()?;
                    Some((lvl, start))
                })
                .collect();
            nums.insert(id.to_string(), (abs.to_string(), overrides));
        }
        Numbering { abstracts, nums }
    }

    fn level(&self, num: &str, lvl: u8) -> Option<&Level> {
        let (abs, _) = self.nums.get(num)?;
        self.abstracts.get(abs)?.get(usize::from(lvl))
    }
}

fn format_number(format: &str, n: u32) -> String {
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
    let letter = |n: u32| {
        let n = n.max(1);
        let c = char::from(b'a' + ((n - 1) % 26) as u8);
        std::iter::repeat_n(c, ((n - 1) / 26 + 1) as usize).collect::<String>()
    };
    match format {
        "upperRoman" => roman(n).to_uppercase(),
        "lowerRoman" => roman(n),
        "upperLetter" => letter(n).to_uppercase(),
        "lowerLetter" => letter(n),
        "decimalZero" => format!("{n:02}"),
        "ordinal" => {
            let suffix = match (n % 10, n % 100) {
                (1, 11) | (2, 12) | (3, 13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{n}{suffix}")
        }
        "none" => String::new(),
        _ => n.to_string(),
    }
}

/// What everything resolves against.
struct Ctx<'a> {
    theme: &'a Theme,
    colors: Colors<'a>,
}

struct Doc {
    package: RefCell<Package>,
    styles: Styles,
    numbering: Numbering,
    theme: Theme,
    default_tab: f32,
    images: RefCell<HashMap<String, Option<Graphic>>>,
    presets: Presets,
    footnotes: HashMap<String, Node>,
    footnote_rels: Rc<Relationships>,
}

/// A picture or shape placed apart from the text.
#[derive(Clone, Debug)]
struct Float {
    items: Vec<Item>,
    w: f32,
    h: f32,
    /// Horizontal position: from what, and the offset or alignment.
    x: (String, Pos),
    y: (String, Pos),
    /// Text flows above and below it rather than over it.
    wraps: bool,
}

#[derive(Clone, Debug)]
enum Pos {
    Offset(f32),
    Align(String),
}

#[derive(Clone, Debug, Default)]
struct Paragraph {
    props: PProps,
    mark: RProps,
    runs: Vec<Run>,
    floats: Vec<Float>,
    heading: Option<u8>,
    /// Paragraph borders: top, bottom, left, right.
    borders: [Option<Border>; 4],
    /// Text is a page break only.
    page_break: bool,
}

#[derive(Clone, Debug)]
struct Cell {
    blocks: Vec<Block>,
    span: usize,
    /// Rows the cell covers, set once merges are resolved.
    rows: usize,
    merged: bool,
    fill: Option<Rgba>,
    borders: [Option<Option<Border>>; 4],
    valign: Anchor,
    margins: [f32; 4],
}

#[derive(Clone, Debug)]
struct Row {
    cells: Vec<Cell>,
    height: f32,
    exact: bool,
    header: bool,
}

#[derive(Clone, Debug)]
struct TableBlock {
    widths: Vec<f32>,
    rows: Vec<Row>,
    indent: f32,
    align: Align,
}

#[derive(Clone, Debug)]
enum Block {
    Para(Box<Paragraph>),
    Table(Box<TableBlock>),
    /// The end of a section, with the properties of the section it ends.
    Section(Rc<Section>),
}

#[derive(Clone, Debug)]
struct Section {
    width: f32,
    height: f32,
    /// Top, right, bottom, left.
    margins: [f32; 4],
    header: f32,
    footer: f32,
    continuous: bool,
    title_page: bool,
    headers: HashMap<String, Vec<Block>>,
    footers: HashMap<String, Vec<Block>>,
}

impl Default for Section {
    fn default() -> Section {
        Section {
            width: 612.0,
            height: 792.0,
            margins: [72.0; 4],
            header: 36.0,
            footer: 36.0,
            continuous: false,
            title_page: false,
            headers: HashMap::new(),
            footers: HashMap::new(),
        }
    }
}

/// Reads blocks from a part (the body, a header, a footnote), with that part's links.
struct Reader<'a> {
    doc: &'a Doc,
    ctx: &'a Ctx<'a>,
    rels: Rc<Relationships>,
    /// Counters by abstract numbering and level.
    counters: &'a RefCell<HashMap<String, Vec<u32>>>,
    started: &'a RefCell<Vec<String>>,
    notes: &'a RefCell<Vec<String>>,
    /// Number shown by a footnote's own reference mark.
    note_number: Option<usize>,
    table_style: Option<&'a str>,
}

pub fn render(input: &[u8]) -> Result<Canvas> {
    let mut package = Package::open(input, "Word")?;
    let root_rels = package.relationships("");
    let main = root_rels
        .targets()
        .find(|t| t.ends_with(".xml") && t.contains("document"))
        .map(str::to_string)
        .unwrap_or_else(|| "word/document.xml".into());
    let body_xml = package.required(&main)?;
    let rels = package.relationships(&main);
    let find = |suffix: &str| {
        rels.targets()
            .find(|t| t.ends_with(suffix))
            .map(str::to_string)
    };
    let styles = find("styles.xml")
        .and_then(|p| package.text(&p))
        .map(|t| Styles::parse(&xml::parse(&t)))
        .unwrap_or_else(|| Styles::parse(&Node::default()));
    let numbering = find("numbering.xml")
        .and_then(|p| package.text(&p))
        .map(|t| Numbering::parse(&xml::parse(&t)))
        .unwrap_or_else(|| Numbering::parse(&Node::default()));
    let theme = rels
        .targets()
        .find(|t| t.contains("theme/"))
        .map(str::to_string)
        .and_then(|p| package.text(&p))
        .map(|t| Theme::parse(&xml::parse(&t)))
        .unwrap_or_default();
    let settings = find("settings.xml")
        .and_then(|p| package.text(&p))
        .map(|t| xml::parse(&t))
        .unwrap_or_default();
    let default_tab = settings
        .child("defaultTabStop")
        .and_then(|n| wnum(n, "val"))
        .map_or(36.0, twips);
    let notes_path = find("footnotes.xml");
    let mut footnotes = HashMap::new();
    let mut footnote_rels = Rc::new(Relationships::default());
    if let Some(path) = notes_path {
        if let Some(t) = package.text(&path) {
            for n in xml::parse_with(&t, SUPPORTED).all("footnote") {
                if let Some(id) = wattr(n, "id") {
                    footnotes.insert(id.to_string(), n.clone());
                }
            }
            footnote_rels = Rc::new(package.relationships(&path));
        }
    }
    let doc = Doc {
        package: RefCell::new(package),
        styles,
        numbering,
        theme,
        default_tab,
        images: RefCell::new(HashMap::new()),
        presets: Presets::load(),
        footnotes,
        footnote_rels,
    };
    let colors = Colors::with_map(&doc.theme, settings.child("clrSchemeMapping"));
    let ctx = Ctx {
        theme: &doc.theme,
        colors,
    };
    let root = xml::parse_with(&body_xml, SUPPORTED);
    let body = root.get("body");
    let counters = RefCell::new(HashMap::new());
    let started = RefCell::new(Vec::new());
    let notes = RefCell::new(Vec::new());
    let reader = Reader {
        doc: &doc,
        ctx: &ctx,
        rels: Rc::new(rels),
        counters: &counters,
        started: &started,
        notes: &notes,
        note_number: None,
        table_style: None,
    };
    // The page colour or texture, when the document shows it.
    let background = root
        .child("background")
        .filter(|_| settings.child("displayBackgroundShape").is_some())
        .map(|b| {
            let color = wattr(b, "color").and_then(Rgba::parse_hex);
            let image = b
                .find("fill")
                .and_then(|f| f.attr("r:id"))
                .and_then(|id| reader.image(id));
            (color, image)
        });
    let mut blocks = Vec::new();
    reader.blocks(body, &mut blocks);
    let last = body
        .child("sectPr")
        .map(|s| reader.section(s))
        .unwrap_or_default();
    blocks.push(Block::Section(Rc::new(last)));
    // Footnotes, in the order they are referenced.
    let mut note_blocks: HashMap<usize, Vec<Block>> = HashMap::new();
    for (i, id) in notes.borrow().clone().iter().enumerate() {
        if let Some(n) = doc.footnotes.get(id) {
            let note_reader = Reader {
                rels: doc.footnote_rels.clone(),
                note_number: Some(i + 1),
                ..reader.clone_for()
            };
            let mut out = Vec::new();
            note_reader.blocks(n, &mut out);
            note_blocks.insert(i + 1, out);
        }
    }
    let files = FontFiles::load();
    let fonts = Fonts::new(&files);
    let mut flow = Flow::new(&fonts, &doc, note_blocks);
    flow.background = background;
    flow.run(&blocks);
    Ok(flow.finish())
}

/// Markup-compatibility branches the reader understands.
const SUPPORTED: &[&str] = &["wps", "wpg", "wp14", "w14", "w15", "a14", "wpc"];

impl<'a> Reader<'a> {
    fn clone_for(&self) -> Reader<'a> {
        Reader {
            doc: self.doc,
            ctx: self.ctx,
            rels: self.rels.clone(),
            counters: self.counters,
            started: self.started,
            notes: self.notes,
            note_number: self.note_number,
            table_style: self.table_style,
        }
    }

    fn image(&self, rel: &str) -> Option<Graphic> {
        let r = self.rels.get(rel)?;
        if r.external {
            return None;
        }
        if let Some(found) = self.doc.images.borrow().get(&r.target) {
            return found.clone();
        }
        let data = self
            .doc
            .package
            .borrow_mut()
            .bytes(&r.target)
            .and_then(crate::slides::graphic);
        self.doc
            .images
            .borrow_mut()
            .insert(r.target.clone(), data.clone());
        data
    }

    fn section(&self, s: &Node) -> Section {
        let mut sec = Section::default();
        if let Some(sz) = s.child("pgSz") {
            if let (Some(w), Some(h)) = (wnum(sz, "w"), wnum(sz, "h")) {
                sec.width = twips(w);
                sec.height = twips(h);
            }
        }
        if let Some(m) = s.child("pgMar") {
            let g = |k: &str, d: f32| wnum(m, k).map_or(d, |v| twips(v).abs());
            sec.margins = [
                g("top", 72.0),
                g("right", 72.0),
                g("bottom", 72.0),
                g("left", 72.0),
            ];
            sec.header = g("header", 36.0);
            sec.footer = g("footer", 36.0);
        }
        sec.continuous = s.child("type").and_then(val) == Some("continuous");
        sec.title_page = s.child("titlePg").is_some_and(on);
        for (list, name) in [
            (&mut sec.headers, "headerReference"),
            (&mut sec.footers, "footerReference"),
        ] {
            for r in s.all(name) {
                let kind = wattr(r, "type").unwrap_or("default").to_string();
                let Some(target) = r
                    .attr("r:id")
                    .and_then(|id| self.rels.get(id))
                    .map(|r| r.target.clone())
                else {
                    continue;
                };
                let text = self.doc.package.borrow_mut().text(&target);
                let rels = self.doc.package.borrow_mut().relationships(&target);
                if let Some(text) = text {
                    let part = xml::parse_with(&text, SUPPORTED);
                    let reader = Reader {
                        rels: Rc::new(rels),
                        ..self.clone_for()
                    };
                    let mut blocks = Vec::new();
                    reader.blocks(&part, &mut blocks);
                    list.insert(kind, blocks);
                }
            }
        }
        sec
    }

    fn blocks(&self, parent: &Node, out: &mut Vec<Block>) {
        for c in &parent.children {
            match c.name.as_str() {
                "p" => self.paragraph(c, out),
                "tbl" => {
                    if let Some(t) = self.table(c) {
                        out.push(Block::Table(Box::new(t)));
                    }
                }
                "sdt" => {
                    if let Some(content) = c.child("sdtContent") {
                        self.blocks(content, out);
                    }
                }
                "customXml" | "smartTag" | "ins" => self.blocks(c, out),
                _ => {}
            }
        }
    }

    /// Paragraph properties from defaults, table style, paragraph style and direct
    /// formatting; run properties of the paragraph mark likewise.
    fn resolve(&self, ppr_node: &Node) -> (PProps, RProps) {
        let styles = &self.doc.styles;
        let mut ppr = PProps::default();
        let mut rpr = RProps::default();
        ppr.merge(&styles.doc_ppr);
        rpr.merge(&styles.doc_rpr, self.ctx);
        if let Some(ts) = self.table_style {
            for s in styles.chain(ts) {
                if let Some(p) = s.child("pPr") {
                    ppr.merge(p);
                }
                if let Some(r) = s.child("rPr") {
                    rpr.merge(r, self.ctx);
                }
            }
        }
        let style_id = ppr_node
            .child("pStyle")
            .and_then(val)
            .map(str::to_string)
            .or_else(|| styles.default_para.clone());
        if let Some(id) = &style_id {
            for s in styles.chain(id) {
                if let Some(p) = s.child("pPr") {
                    ppr.merge(p);
                }
                if let Some(r) = s.child("rPr") {
                    rpr.merge(r, self.ctx);
                }
            }
        }
        // Numbering indents sit between the style and direct formatting.
        let mut direct = PProps::default();
        direct.merge(ppr_node);
        let num = direct.num.clone().or(ppr.num.clone());
        if let Some((Some(id), lvl)) = &num {
            if let Some(level) = self.doc.numbering.level(id, lvl.unwrap_or(0)) {
                ppr.merge(&level.ppr);
            }
        }
        ppr.merge(ppr_node);
        ppr.style = style_id;
        if let Some(mark) = ppr_node.child("rPr") {
            rpr.merge(mark, self.ctx);
        }
        (ppr, rpr)
    }

    fn run_props(&self, base: &RProps, rpr: Option<&Node>) -> RProps {
        let mut out = base.clone();
        // The mark's own formatting does not reach the runs.
        out.hidden = None;
        if let Some(r) = rpr {
            if let Some(id) = r.child("rStyle").and_then(val) {
                for s in self.doc.styles.chain(id) {
                    if let Some(sr) = s.child("rPr") {
                        out.merge(sr, self.ctx);
                    }
                }
            }
            out.merge(r, self.ctx);
        }
        out
    }

    fn make_run(&self, p: &RProps, text: String, link: Option<String>) -> Run {
        let font = p.font.clone().unwrap_or_else(|| "Times New Roman".into());
        let family = Family::for_name(&font);
        let lower = font.to_ascii_lowercase();
        let heavy = ["black", "heavy"].iter().any(|w| lower.contains(w));
        let mut size = p.size.unwrap_or(10.0);
        let mut rise = p.position.unwrap_or(0.0);
        match p.valign {
            Some(1) => {
                rise += size * 0.33;
                size *= 0.65;
            }
            Some(-1) => {
                rise -= size * 0.14;
                size *= 0.65;
            }
            _ => {}
        }
        let mut text = text;
        if p.caps == Some(true) {
            text = text.to_uppercase();
        } else if p.small_caps == Some(true) {
            text = text.to_uppercase();
            size *= 0.8;
        }
        let mut run = Run::new(
            text,
            Face::new(
                family,
                p.bold.unwrap_or(false) || heavy,
                p.italic.unwrap_or(false),
            ),
            size,
            p.color.unwrap_or(AUTO),
        );
        run.underline = p.underline.unwrap_or(false);
        run.strike = p.strike.unwrap_or(false);
        run.highlight = p.highlight.flatten();
        run.rise = rise;
        run.spacing = p.spacing.unwrap_or(0.0);
        run.link = link;
        run.font = Some(Rc::from(font.as_str()));
        run
    }

    fn paragraph(&self, p: &Node, out: &mut Vec<Block>) {
        let ppr_node = p.get("pPr");
        let (props, mark) = self.resolve(ppr_node);
        let mut para = Paragraph {
            props: props.clone(),
            mark: mark.clone(),
            ..Paragraph::default()
        };
        let base = {
            // Runs start from the paragraph style's run properties, not the mark's.
            let mut r = RProps::default();
            r.merge(&self.doc.styles.doc_rpr, self.ctx);
            if let Some(ts) = self.table_style {
                for s in self.doc.styles.chain(ts) {
                    if let Some(sr) = s.child("rPr") {
                        r.merge(sr, self.ctx);
                    }
                }
            }
            if let Some(id) = &props.style {
                for s in self.doc.styles.chain(id) {
                    if let Some(sr) = s.child("rPr") {
                        r.merge(sr, self.ctx);
                    }
                }
            }
            r
        };
        let name = props.style.as_deref().map(|id| self.doc.styles.name(id));
        para.heading = props.outline.filter(|l| *l < 9).map(|l| l + 1).or_else(|| {
            let n = name.as_deref()?;
            let level = n.strip_prefix("heading ")?.trim().parse::<u8>().ok()?;
            Some(level)
        });
        if name.as_deref() == Some("title") {
            para.heading = para.heading.or(Some(1));
        }
        para.borders =
            ["top", "bottom", "left", "right"].map(|k| props.borders.get(k).copied().flatten());
        // List label.
        if let Some((Some(id), lvl)) = &props.num {
            let lvl = lvl.unwrap_or(0);
            if let Some(label) = self.label(id, lvl, &mark) {
                para.runs.extend(label);
            }
        }
        let mut field: Vec<FieldState> = Vec::new();
        self.inlines(p, &base, None, &mut para, &mut field, out);
        let section = ppr_node.child("sectPr").map(|s| self.section(s));
        out.push(Block::Para(Box::new(para)));
        if let Some(s) = section {
            out.push(Block::Section(Rc::new(s)));
        }
    }

    fn label(&self, id: &str, lvl: u8, mark: &RProps) -> Option<Vec<Run>> {
        let (abs, overrides) = self.doc.numbering.nums.get(id)?;
        let levels = self.doc.numbering.abstracts.get(abs)?;
        let level = levels.get(usize::from(lvl))?;
        let mut counters = self.counters.borrow_mut();
        let entry = counters.entry(abs.clone()).or_insert_with(|| vec![0; 9]);
        let first_use = !self.started.borrow().contains(&id.to_string());
        if first_use {
            self.started.borrow_mut().push(id.to_string());
            // An instance with start overrides restarts its list.
            for (l, start) in overrides {
                if let Some(c) = entry.get_mut(usize::from(*l)) {
                    *c = start.saturating_sub(1);
                }
            }
        }
        let l = usize::from(lvl).min(8);
        if entry[l] == 0 && !(first_use && overrides.contains_key(&lvl)) {
            entry[l] = level.start.saturating_sub(1);
        }
        entry[l] += 1;
        for deeper in entry.iter_mut().skip(l + 1) {
            *deeper = 0;
        }
        let mut text = level.text.clone();
        for (i, lv) in levels.iter().enumerate().take(9) {
            let pattern = format!("%{}", i + 1);
            if text.contains(&pattern) {
                let n = if entry[i] == 0 { lv.start } else { entry[i] };
                text = text.replace(&pattern, &format_number(&lv.format, n));
            }
        }
        let mut props = mark.clone();
        props.underline = None;
        props.highlight = None;
        props.merge(&level.rpr, self.ctx);
        let mut face_override = None;
        if level.format == "bullet" {
            let (mapped, face) = symbol(&text, props.font.as_deref());
            text = mapped;
            face_override = face;
        }
        if text.is_empty() && level.format == "none" {
            return None;
        }
        let mut run = self.make_run(&props, text, None);
        if let Some(f) = face_override {
            run.face = Face {
                bold: run.face.bold,
                ..f
            };
        }
        let mut runs = vec![run.clone()];
        match level.suffix.as_str() {
            "space" => runs.push(Run {
                text: " ".into(),
                ..run
            }),
            "nothing" => {}
            _ => runs.push(Run {
                text: "\t".into(),
                ..run
            }),
        }
        Some(runs)
    }

    #[allow(clippy::too_many_arguments)]
    fn inlines(
        &self,
        parent: &Node,
        base: &RProps,
        link: Option<&str>,
        para: &mut Paragraph,
        field: &mut Vec<FieldState>,
        out: &mut Vec<Block>,
    ) {
        for c in &parent.children {
            match c.name.as_str() {
                "r" => self.run(c, base, link, para, field, out),
                "hyperlink" => {
                    let url = c.attr("r:id").and_then(|id| self.rels.url(id));
                    self.inlines(c, base, url.as_deref().or(link), para, field, out);
                }
                "fldSimple" => {
                    let instr = wattr(c, "instr").unwrap_or("").trim().to_ascii_uppercase();
                    let kind = instr.split_whitespace().next().unwrap_or("");
                    if kind == "PAGE" || kind == "NUMPAGES" || kind == "SECTIONPAGES" {
                        let props = self.run_props(base, c.at(&["r", "rPr"]));
                        let marker = if kind == "PAGE" { PAGE } else { PAGES };
                        para.runs.push(self.make_run(
                            &props,
                            marker.into(),
                            link.map(str::to_string),
                        ));
                    } else {
                        self.inlines(c, base, link, para, field, out);
                    }
                }
                "ins" | "smartTag" | "customXml" | "bdo" | "dir" => {
                    self.inlines(c, base, link, para, field, out)
                }
                "sdt" => {
                    if let Some(content) = c.child("sdtContent") {
                        self.inlines(content, base, link, para, field, out);
                    }
                }
                _ => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        r: &Node,
        base: &RProps,
        link: Option<&str>,
        para: &mut Paragraph,
        field: &mut Vec<FieldState>,
        out: &mut Vec<Block>,
    ) {
        let props = self.run_props(base, r.child("rPr"));
        if props.hidden == Some(true) {
            return;
        }
        let link = link.map(str::to_string);
        // Inside a field's instructions, or in a page-number field's stale result.
        let skipping = |field: &Vec<FieldState>| field.iter().any(|f| !f.separated || f.dynamic);
        for c in &r.children {
            match c.name.as_str() {
                "fldChar" => match wattr(c, "fldCharType") {
                    Some("begin") => field.push(FieldState::default()),
                    Some("separate") => {
                        if let Some(f) = field.last_mut() {
                            f.separated = true;
                            let kind = f
                                .instr
                                .split_whitespace()
                                .next()
                                .unwrap_or("")
                                .to_ascii_uppercase();
                            if matches!(kind.as_str(), "PAGE" | "NUMPAGES" | "SECTIONPAGES") {
                                f.dynamic = true;
                                let marker = if kind == "PAGE" { PAGE } else { PAGES };
                                para.runs
                                    .push(self.make_run(&props, marker.into(), link.clone()));
                            }
                            if kind == "HYPERLINK" {
                                f.link = hyperlink_target(&f.instr);
                            }
                        }
                    }
                    Some("end") => {
                        if let Some(f) = field.pop() {
                            if !f.separated {
                                let kind = f
                                    .instr
                                    .split_whitespace()
                                    .next()
                                    .unwrap_or("")
                                    .to_ascii_uppercase();
                                if matches!(kind.as_str(), "PAGE" | "NUMPAGES") {
                                    let marker = if kind == "PAGE" { PAGE } else { PAGES };
                                    para.runs.push(self.make_run(
                                        &props,
                                        marker.into(),
                                        link.clone(),
                                    ));
                                }
                            }
                        }
                    }
                    _ => {}
                },
                "instrText" => {
                    if let Some(f) = field.last_mut() {
                        f.instr.push_str(&c.text);
                    }
                }
                _ if skipping(field) => {}
                "t" => {
                    let link = field
                        .iter()
                        .rev()
                        .find_map(|f| f.link.clone())
                        .or(link.clone());
                    para.runs.push(self.make_run(&props, c.text.clone(), link));
                }
                "tab" | "ptab" => para.runs.push(self.make_run(&props, "\t".into(), None)),
                "br" | "cr" => match wattr(c, "type") {
                    Some("page") => {
                        // The text after a page break goes on the next page.
                        let mut first = std::mem::take(para);
                        para.props = first.props.clone();
                        para.mark = first.mark.clone();
                        para.props.before = Some(0.0);
                        first.props.after = Some(0.0);
                        first.props.keep_next = None;
                        out.push(Block::Para(Box::new(first)));
                        out.push(Block::Para(Box::new(Paragraph {
                            page_break: true,
                            ..Paragraph::default()
                        })));
                    }
                    _ => para.runs.push(self.make_run(&props, "\n".into(), None)),
                },
                "noBreakHyphen" => {
                    para.runs
                        .push(self.make_run(&props, "\u{2011}".into(), link.clone()))
                }
                "sym" => {
                    let ch = wattr(c, "char")
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                        .unwrap_or_default();
                    let (text, face) = symbol(&ch, wattr(c, "font"));
                    let mut run = self.make_run(&props, text, link.clone());
                    if let Some(f) = face {
                        run.face = f;
                    }
                    para.runs.push(run);
                }
                "footnoteReference" => {
                    if let Some(id) = wattr(c, "id") {
                        let mut notes = self.notes.borrow_mut();
                        notes.push(id.to_string());
                        let n = notes.len();
                        let mut p = props.clone();
                        p.valign = Some(1);
                        para.runs.push(self.make_run(
                            &p,
                            n.to_string(),
                            Some(format!("{NOTE_LINK}{n}")),
                        ));
                    }
                }
                "footnoteRef" => {
                    if let Some(n) = self.note_number {
                        let mut p = props.clone();
                        p.valign = Some(1);
                        para.runs.push(self.make_run(&p, n.to_string(), None));
                    }
                }
                "drawing" => {
                    for d in &c.children {
                        self.drawing(d, para);
                    }
                }
                "pict" | "object" => {
                    // Old-style pictures: an image in a VML shape.
                    if let Some(img) = c.find("imagedata") {
                        let shape = c.find("shape");
                        let style = shape.and_then(|s| s.attr("style")).unwrap_or("");
                        let (w, h) = (css_length(style, "width"), css_length(style, "height"));
                        if let Some(data) = img.attr("r:id").and_then(|id| self.image(id)) {
                            let (w, h) = match (w, h) {
                                (Some(w), Some(h)) => (w, h),
                                _ => (data.pixels().0 * 0.75, data.pixels().1 * 0.75),
                            };
                            let mut run = Run::new("", Face::REGULAR, 1.0, Rgba::BLACK);
                            run.image = Some((data, w, h));
                            para.runs.push(run);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// A picture or shape, in the line or floating.
    fn drawing(&self, d: &Node, para: &mut Paragraph) {
        let inline = d.name == "inline";
        if !inline && d.name != "anchor" {
            return;
        }
        let ext = d.get("extent");
        let (w, h) = (
            ext.num("cx").map_or(0.0, emu),
            ext.num("cy").map_or(0.0, emu),
        );
        let Some(data) = d.at(&["graphic", "graphicData"]) else {
            return;
        };
        let mut items = Vec::new();
        if let Some(pic) = data.child("pic") {
            if let Some(blip) = pic.at(&["blipFill", "blip"]) {
                if let Some(img) = blip.attr("r:embed").and_then(|id| self.image(id)) {
                    let crop = pic.at(&["blipFill", "srcRect"]).map_or([0.0; 4], |r| {
                        let v = |k: &str| r.num(k).unwrap_or(0.0) as f32 / 100_000.0;
                        [v("l"), v("t"), v("r"), v("b")]
                    });
                    if inline && crop.iter().all(|c| c.abs() < 1e-4) {
                        let mut run = Run::new("", Face::REGULAR, 1.0, Rgba::BLACK);
                        run.image = Some((img, w, h));
                        para.runs.push(run);
                        return;
                    }
                    let [l, t, r, b] = crop;
                    let (fw, fh) = ((1.0 - l - r).max(0.001), (1.0 - t - b).max(0.001));
                    let (full_w, full_h) = (w / fw, h / fh);
                    items.push(img.place(
                        [full_w, 0.0, 0.0, full_h, -l * full_w, -t * full_h],
                        Some(rect_path(0.0, 0.0, w, h)),
                        1.0,
                    ));
                }
            }
        } else if let Some(wsp) = data.child("wsp") {
            self.shape(wsp, w, h, &canvas::IDENTITY, &mut items);
        } else if let Some(group) = data.child("wgp") {
            self.group(group, w, h, &mut items);
        } else if let Some(chart) = data.child("chart") {
            let target = chart
                .attr("r:id")
                .and_then(|id| self.rels.get(id))
                .map(|r| r.target.clone());
            if let Some(text) = target.and_then(|t| self.doc.package.borrow_mut().text(&t)) {
                items = crate::chart::render(
                    &xml::parse(&text),
                    w,
                    h,
                    &self.ctx.colors,
                    self.ctx.theme,
                );
            }
        }
        if items.is_empty() {
            return;
        }
        if inline && w > 0.0 && h > 0.0 {
            // In the line, as a drawing of its own.
            let unit = canvas::scale(1.0 / w, 1.0 / h);
            let drawing: Vec<Item> = items
                .into_iter()
                .map(|i| transform_item(i, &unit))
                .collect();
            let mut run = Run::new("", Face::REGULAR, 1.0, Rgba::BLACK);
            run.image = Some((Graphic::Vector(Rc::new(drawing)), w, h));
            para.runs.push(run);
            return;
        }
        let pos = |axis: &str| -> (String, Pos) {
            let p = d.get(if axis == "h" {
                "positionH"
            } else {
                "positionV"
            });
            let from = p
                .attr("relativeFrom")
                .unwrap_or(if axis == "h" { "column" } else { "paragraph" })
                .to_string();
            let pos = match (p.child("posOffset"), p.child("align")) {
                (Some(o), _) => Pos::Offset(emu(o.text.trim().parse().unwrap_or(0.0))),
                (_, Some(a)) => Pos::Align(a.text.trim().to_string()),
                _ => Pos::Offset(0.0),
            };
            (from, pos)
        };
        let float = Float {
            items,
            w,
            h,
            x: if inline {
                ("character".into(), Pos::Offset(0.0))
            } else {
                pos("h")
            },
            y: if inline {
                ("paragraph".into(), Pos::Offset(0.0))
            } else {
                pos("v")
            },
            wraps: inline
                || d.children.iter().any(|c| {
                    matches!(
                        c.name.as_str(),
                        "wrapTopAndBottom" | "wrapSquare" | "wrapTight" | "wrapThrough"
                    )
                }) && d.flag("behindDoc") != Some(true),
        };
        para.floats.push(float);
    }

    fn group(&self, g: &Node, w: f32, h: f32, items: &mut Vec<Item>) {
        let xf = g.at(&["grpSpPr", "xfrm"]);
        let (cw, ch, cx, cy) = xf.map_or((w, h, 0.0, 0.0), |x| {
            let e = x.get("chExt");
            let o = x.get("chOff");
            (
                e.num("cx").map_or(w, emu),
                e.num("cy").map_or(h, emu),
                o.num("x").map_or(0.0, emu),
                o.num("y").map_or(0.0, emu),
            )
        });
        let sx = if cw > 0.0 { w / cw } else { 1.0 };
        let sy = if ch > 0.0 { h / ch } else { 1.0 };
        let m = compose(&canvas::scale(sx, sy), &translate(-cx, -cy));
        for c in &g.children {
            let xf = c
                .at(&["spPr", "xfrm"])
                .or_else(|| c.at(&["grpSpPr", "xfrm"]));
            let Some(xf) = xf else { continue };
            let off = xf.get("off");
            let ext = xf.get("ext");
            let (x, y) = (off.num("x").map_or(0.0, emu), off.num("y").map_or(0.0, emu));
            let (cw, chh) = (
                ext.num("cx").map_or(0.0, emu),
                ext.num("cy").map_or(0.0, emu),
            );
            let rot = xf.num("rot").unwrap_or(0.0) as f32 / 60000.0;
            let place = compose(
                &m,
                &placed(
                    x,
                    y,
                    cw,
                    chh,
                    rot,
                    xf.flag("flipH") == Some(true),
                    xf.flag("flipV") == Some(true),
                ),
            );
            match c.name.as_str() {
                "wsp" => self.shape(c, cw, chh, &place, items),
                "pic" => {
                    if let Some(img) = c
                        .at(&["blipFill", "blip"])
                        .and_then(|b| b.attr("r:embed"))
                        .and_then(|id| self.image(id))
                    {
                        items.push(img.place(compose(&place, &canvas::scale(cw, chh)), None, 1.0));
                    }
                }
                "grpSp" => {
                    let mut inner = Vec::new();
                    self.group(c, cw, chh, &mut inner);
                    items.extend(inner.into_iter().map(|i| transform_item(i, &place)));
                }
                _ => {}
            }
        }
    }

    /// A Word shape: its outline, fill and text box.
    fn shape(&self, wsp: &Node, w: f32, h: f32, m: &canvas::Affine, items: &mut Vec<Item>) {
        let sp_pr = wsp.get("spPr");
        let geom = sp_pr
            .child("prstGeom")
            .and_then(|p| {
                self.doc
                    .presets
                    .shape(p.attr("prst").unwrap_or("rect"), w, h, p.child("avLst"))
            })
            .or_else(|| sp_pr.child("custGeom").map(|c| geometry::custom(c, w, h)))
            .unwrap_or_else(|| geometry::rectangle(w, h));
        let colors = &self.ctx.colors;
        let style = wsp.child("style");
        let fill = drawingml::fill(sp_pr, colors).or_else(|| {
            let r = style?.child("fillRef")?;
            let (entry, c) = style_ref(self.ctx.theme, r, &self.ctx.theme.fills, colors)?;
            drawingml::fill_element(entry, &colors.with_placeholder(c))
        });
        if let Some(f) = &fill {
            if let Some(p) = paint(f, w, h, m) {
                for sub in geom.paths.iter().filter(|p| p.fill != geometry::Fill::None) {
                    items.push(Item::Path {
                        path: canvas::transform_path(&sub.segs, m),
                        fill: Some(p.clone()),
                        stroke: None,
                    });
                }
            }
        }
        let mut line = Line::default();
        if let Some(r) = style.and_then(|s| s.child("lnRef")) {
            if let Some((entry, c)) = style_ref(self.ctx.theme, r, &self.ctx.theme.lines, colors) {
                line.merge(entry, &colors.with_placeholder(c));
            }
        }
        if let Some(ln) = sp_pr.child("ln") {
            line.merge(ln, colors);
        }
        drawingml::outline(&geom, &line, m, items);
        if let Some(content) = wsp.at(&["txbx", "txbxContent"]) {
            let body = wsp.get("bodyPr");
            let ins = |k: &str, d: f64| body.num(k).map_or(emu(d), emu);
            let insets = [
                ins("lIns", 91440.0),
                ins("tIns", 45720.0),
                ins("rIns", 91440.0),
                ins("bIns", 45720.0),
            ];
            let mut blocks = Vec::new();
            self.blocks(content, &mut blocks);
            let [l, t, r, b] = geom.text;
            let width = (r - l - insets[0] - insets[2]).max(1.0);
            let files = FontFiles::load();
            let fonts = Fonts::new(&files);
            let (inner, height) = stack(&fonts, self.doc, &blocks, width);
            let room = b - t - insets[1] - insets[3];
            let dy = match body.attr("anchor") {
                Some("ctr") => (room - height) / 2.0,
                Some("b") => room - height,
                _ => 0.0,
            };
            let place = compose(m, &translate(l + insets[0], t + insets[1] + dy));
            items.extend(inner.into_iter().map(|i| transform_item(i, &place)));
        }
    }

    fn table(&self, t: &Node) -> Option<TableBlock> {
        let pr = t.get("tblPr");
        let styles = &self.doc.styles;
        let style_id = pr
            .child("tblStyle")
            .and_then(val)
            .map(str::to_string)
            .or_else(|| styles.default_table.clone());
        let chain: Vec<&Node> = style_id
            .as_deref()
            .map(|id| styles.chain(id))
            .unwrap_or_default();
        let mut widths: Vec<f32> = t
            .get("tblGrid")
            .all("gridCol")
            .map(|g| wnum(g, "w").map_or(0.0, twips))
            .collect();
        let look = pr.child("tblLook");
        let look_flag = |attr: &str, bit: u32| -> bool {
            let Some(l) = look else {
                return matches!(attr, "firstRow" | "firstColumn");
            };
            if let Some(v) = wattr(l, attr) {
                return matches!(v, "1" | "true" | "on");
            }
            wattr(l, "val")
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .is_some_and(|v| v & bit != 0)
        };
        let first_row = look_flag("firstRow", 0x20);
        let last_row = look_flag("lastRow", 0x40);
        let first_col = look_flag("firstColumn", 0x80);
        let last_col = look_flag("lastColumn", 0x100);
        let no_hband = look_flag("noHBand", 0x200);
        let no_vband = look_flag("noVBand", 0x400);
        // Table-wide properties from the style, then the table.
        let mut tbl_borders: HashMap<String, Option<Border>> = HashMap::new();
        let mut cell_margins = [0.0, 5.4, 0.0, 5.4];
        let mut tbl_fill: Option<Rgba> = None;
        let apply_tbl =
            |p: &Node, borders: &mut HashMap<String, Option<Border>>, margins: &mut [f32; 4]| {
                if let Some(b) = p.child("tblBorders") {
                    for e in &b.children {
                        if let Some(v) = border(e) {
                            borders.insert(e.name.clone(), v);
                        }
                    }
                }
                if let Some(m) = p.child("tblCellMar") {
                    for (i, k) in ["top", "right", "bottom", "left"].iter().enumerate() {
                        let alt = match *k {
                            "left" => "start",
                            "right" => "end",
                            _ => k,
                        };
                        if let Some(v) = m
                            .child(k)
                            .or_else(|| m.child(alt))
                            .and_then(|n| wnum(n, "w"))
                        {
                            margins[i] = twips(v);
                        }
                    }
                }
            };
        for s in &chain {
            if let Some(p) = s.child("tblPr") {
                apply_tbl(p, &mut tbl_borders, &mut cell_margins);
            }
            if let Some(f) = s
                .at(&["tcPr", "shd"])
                .and_then(|n| wattr(n, "fill"))
                .and_then(Rgba::parse_hex)
            {
                tbl_fill = Some(f);
            }
        }
        apply_tbl(pr, &mut tbl_borders, &mut cell_margins);
        let indent = pr
            .child("tblInd")
            .and_then(|n| wnum(n, "w"))
            .map_or(0.0, twips);
        let align = match pr.child("jc").and_then(val) {
            Some("center") => Align::Center,
            Some("right" | "end") => Align::Right,
            _ => Align::Left,
        };
        let conditional = |kind: &str| -> Vec<&Node> {
            chain
                .iter()
                .flat_map(|s| s.all("tblStylePr"))
                .filter(|c| wattr(c, "type") == Some(kind))
                .collect()
        };
        let rows_xml: Vec<&Node> = t.all("tr").collect();
        let nrows = rows_xml.len();
        let mut rows = Vec::new();
        for (r, tr) in rows_xml.iter().enumerate() {
            let tr_pr = tr.get("trPr");
            let (height, exact) = tr_pr.child("trHeight").map_or((0.0, false), |h| {
                (
                    wnum(h, "val").map_or(0.0, twips),
                    wattr(h, "hRule") == Some("exact"),
                )
            });
            let header = tr_pr.child("tblHeader").is_some_and(on);
            let mut cells = Vec::new();
            let mut col = 0;
            let tcs: Vec<&Node> = tr.all("tc").collect();
            let ncells = tcs.len();
            for (ci, tc) in tcs.iter().enumerate() {
                let tc_pr = tc.get("tcPr");
                let span = tc_pr
                    .child("gridSpan")
                    .and_then(val)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1usize)
                    .max(1);
                let merged = tc_pr
                    .child("vMerge")
                    .is_some_and(|v| val(v) != Some("restart"));
                // Conditional parts that apply, lowest priority first.
                let mut kinds: Vec<&str> = vec![];
                if !no_vband && !(first_col && ci == 0) && !(last_col && ci + 1 == ncells) {
                    let j = col - usize::from(first_col).min(col);
                    kinds.push(if j % 2 == 0 { "band1Vert" } else { "band2Vert" });
                }
                if !no_hband && !(first_row && r == 0) && !(last_row && r + 1 == nrows) {
                    let i = r - usize::from(first_row).min(r);
                    kinds.push(if i % 2 == 0 { "band1Horz" } else { "band2Horz" });
                }
                if first_col && ci == 0 {
                    kinds.push("firstCol");
                }
                if last_col && ci + 1 == ncells {
                    kinds.push("lastCol");
                }
                if last_row && r + 1 == nrows {
                    kinds.push("lastRow");
                }
                if first_row && r == 0 {
                    kinds.push("firstRow");
                }
                if first_row && r == 0 && first_col && ci == 0 {
                    kinds.push("nwCell");
                }
                if first_row && r == 0 && last_col && ci + 1 == ncells {
                    kinds.push("neCell");
                }
                let parts: Vec<&Node> = kinds.iter().flat_map(|k| conditional(k)).collect();
                let mut fill = tbl_fill;
                let mut borders: [Option<Option<Border>>; 4] = [None; 4];
                let mut margins = cell_margins;
                let mut valign = Anchor::Top;
                let apply_tc = |p: &Node,
                                fill: &mut Option<Rgba>,
                                borders: &mut [Option<Option<Border>>; 4],
                                margins: &mut [f32; 4],
                                valign: &mut Anchor| {
                    if let Some(shd) = p.child("shd") {
                        match wattr(shd, "fill") {
                            Some("auto") | None => {}
                            Some(f) => *fill = Rgba::parse_hex(f).or(*fill),
                        }
                    }
                    if let Some(b) = p.child("tcBorders") {
                        for (i, k) in ["top", "right", "bottom", "left"].iter().enumerate() {
                            let alt = match *k {
                                "left" => "start",
                                "right" => "end",
                                _ => k,
                            };
                            if let Some(v) = b.child(k).or_else(|| b.child(alt)).and_then(border) {
                                borders[i] = Some(v);
                            }
                        }
                    }
                    if let Some(m) = p.child("tcMar") {
                        for (i, k) in ["top", "right", "bottom", "left"].iter().enumerate() {
                            if let Some(v) = m.child(k).and_then(|n| wnum(n, "w")) {
                                margins[i] = twips(v);
                            }
                        }
                    }
                    if let Some(v) = p.child("vAlign").and_then(val) {
                        *valign = match v {
                            "center" => Anchor::Middle,
                            "bottom" => Anchor::Bottom,
                            _ => Anchor::Top,
                        };
                    }
                };
                for part in &parts {
                    if let Some(p) = part.child("tcPr") {
                        apply_tc(p, &mut fill, &mut borders, &mut margins, &mut valign);
                    }
                    // Borders a conditional part gives the whole table apply to its cells.
                    if let Some(b) = part.at(&["tblPr", "tblBorders"]) {
                        for (i, k) in ["top", "right", "bottom", "left"].iter().enumerate() {
                            if let Some(v) = b.child(k).and_then(border) {
                                borders[i] = Some(v);
                            }
                        }
                    }
                }
                apply_tc(tc_pr, &mut fill, &mut borders, &mut margins, &mut valign);
                // The cell's text takes the table style and its conditional formatting.
                let mut blocks = Vec::new();
                let cell_reader = Reader {
                    table_style: style_id.as_deref(),
                    ..self.clone_for()
                };
                cell_reader.blocks(tc, &mut blocks);
                for part in &parts {
                    apply_conditional_text(&mut blocks, part, self.ctx);
                }
                cells.push(Cell {
                    blocks,
                    span,
                    rows: 1,
                    merged,
                    fill,
                    borders,
                    valign,
                    margins,
                });
                col += span;
            }
            if widths.len() < col {
                widths.resize(col, 0.0);
            }
            rows.push(Row {
                cells,
                height,
                exact,
                header,
            });
        }
        // Missing grid widths are shared out from the cell widths or evenly.
        if widths.iter().all(|w| *w <= 0.0) {
            let n = widths.len().max(1);
            widths = vec![468.0 / n as f32; n];
        }
        // Vertical merges: a starting cell covers the continuing cells below it.
        let grid_starts = |row: &Row| -> Vec<usize> {
            let mut c = 0;
            row.cells
                .iter()
                .map(|cell| {
                    let s = c;
                    c += cell.span;
                    s
                })
                .collect()
        };
        for r in 0..rows.len() {
            let starts = grid_starts(&rows[r]);
            for (i, start) in starts.iter().enumerate() {
                if rows[r].cells[i].merged {
                    continue;
                }
                let mut span = 1;
                for below in rows.iter().skip(r + 1) {
                    let bs = grid_starts(below);
                    match bs.iter().position(|s| s == start) {
                        Some(j) if below.cells[j].merged => span += 1,
                        _ => break,
                    }
                }
                rows[r].cells[i].rows = span;
            }
        }
        // Table borders fill in for edges cells leave open.
        for (r, row) in rows.iter_mut().enumerate() {
            let starts = grid_starts(row);
            let ncols = widths.len();
            for (i, cell) in row.cells.iter_mut().enumerate() {
                let start = starts[i];
                let end = start + cell.span;
                let last_row_covered = r + cell.rows >= nrows;
                let edge = |outer: &str, inner: &str, at_edge: bool| -> Option<Border> {
                    tbl_borders
                        .get(if at_edge { outer } else { inner })
                        .copied()
                        .flatten()
                };
                let defaults = [
                    edge("top", "insideH", r == 0),
                    edge("right", "insideV", end >= ncols),
                    edge("bottom", "insideH", last_row_covered),
                    edge("left", "insideV", start == 0),
                ];
                for k in 0..4 {
                    if cell.borders[k].is_none() {
                        cell.borders[k] = Some(defaults[k]);
                    }
                }
            }
        }
        Some(TableBlock {
            widths,
            rows,
            indent,
            align,
        })
    }
}

/// Formatting a table style's conditional part gives the text of its cells.
fn apply_conditional_text(blocks: &mut [Block], part: &Node, ctx: &Ctx) {
    let Some(rpr) = part.child("rPr") else { return };
    let mut props = RProps::default();
    props.merge(rpr, ctx);
    for b in blocks {
        if let Block::Para(p) = b {
            for run in &mut p.runs {
                if let Some(bold) = props.bold {
                    run.face.bold = bold;
                }
                if let Some(italic) = props.italic {
                    run.face.italic = italic;
                }
                if let Some(c) = props.color {
                    if run.color == AUTO || run.color == Rgba::BLACK {
                        run.color = c;
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct FieldState {
    instr: String,
    separated: bool,
    /// A page number: its stored result is replaced.
    dynamic: bool,
    link: Option<String>,
}

fn hyperlink_target(instr: &str) -> Option<String> {
    let rest = instr.trim().strip_prefix("HYPERLINK")?.trim();
    if rest.starts_with("\\l") {
        return None;
    }
    let url = rest.trim_matches('"');
    let url = url.split('"').next()?.trim();
    (!url.is_empty()).then(|| url.to_string())
}

/// A length from a CSS style attribute, in points.
fn css_length(style: &str, key: &str) -> Option<f32> {
    style.split(';').find_map(|decl| {
        let (k, v) = decl.split_once(':')?;
        if k.trim() != key {
            return None;
        }
        let v = v.trim();
        let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
        let n: f32 = num.trim().parse().ok()?;
        Some(match unit {
            "in" => n * 72.0,
            "cm" => n * 72.0 / 2.54,
            "mm" => n * 72.0 / 25.4,
            "px" => n * 0.75,
            _ => n,
        })
    })
}

/// Lays blocks out one under the other without breaking pages, for table cells, text
/// boxes, headers and footers. Returns the items, from y = 0, and the height used.
fn stack(fonts: &Fonts, doc: &Doc, blocks: &[Block], width: f32) -> (Vec<Item>, f32) {
    let section = Rc::new(Section {
        width,
        height: f32::MAX / 4.0,
        margins: [0.0; 4],
        ..Section::default()
    });
    stack_on(fonts, doc, blocks, section, 0.0, 0.0, width)
}

/// Like [`stack`], on a page of a section at a place, so that pictures placed from the
/// page or its margins land where they belong.
fn stack_on(
    fonts: &Fonts,
    doc: &Doc,
    blocks: &[Block],
    section: Rc<Section>,
    x: f32,
    y: f32,
    width: f32,
) -> (Vec<Item>, f32) {
    let mut flow = Flow::new(fonts, doc, HashMap::new());
    flow.paginate = false;
    flow.cell = true;
    flow.section = section;
    flow.start_page();
    flow.bottom = f32::MAX / 4.0;
    flow.y = y;
    flow.first_on_page = false;
    flow.blocks(blocks, x, width);
    let height = flow.y - y;
    let items = flow.pages.pop().map(|p| p.items).unwrap_or_default();
    (items, height)
}

/// Which header and footer a page shows: the first page's when the section has one,
/// the even pages' when there are some, or the default.
fn header_kind(sec: &Section, section_page: usize, page_number: usize) -> &'static str {
    if sec.title_page && section_page == 1 {
        "first"
    } else if page_number.is_multiple_of(2) && sec.headers.contains_key("even") {
        "even"
    } else {
        "default"
    }
}

/// The header or footer of a kind; even pages fall back to the default one.
fn pick_part<'h>(list: &'h HashMap<String, Vec<Block>>, kind: &str) -> Option<&'h Vec<Block>> {
    list.get(kind)
        .or_else(|| (kind == "even").then(|| list.get("default")).flatten())
}

struct PageState {
    items: Vec<Item>,
    section: Rc<Section>,
    /// Footnotes on the page, by number.
    notes: Vec<usize>,
}

struct Flow<'a, 'b> {
    fonts: &'a Fonts<'b>,
    doc: &'a Doc,
    pages: Vec<PageState>,
    section: Rc<Section>,
    y: f32,
    bottom: f32,
    paginate: bool,
    first_on_page: bool,
    prev_style: Option<String>,
    prev_after: f32,
    outline: Vec<(u8, String, usize, f32)>,
    notes: HashMap<usize, Vec<Block>>,
    title: Option<String>,
    background: Option<(Option<Rgba>, Option<Graphic>)>,
    /// Laying out a table cell, where automatic spacing stops at the edges.
    cell: bool,
    prev_after_auto: bool,
    /// An open box of paragraph borders: the borders, its page and where it reaches.
    border_run: Option<([Option<Border>; 4], usize, f32)>,
    /// Position of the paragraph being laid out among its blocks.
    edges: (bool, bool),
    /// The section of the last page started and how many of its pages there are.
    section_pages: (Option<*const Section>, usize),
}

impl<'a, 'b> Flow<'a, 'b> {
    fn new(fonts: &'a Fonts<'b>, doc: &'a Doc, notes: HashMap<usize, Vec<Block>>) -> Flow<'a, 'b> {
        Flow {
            fonts,
            doc,
            pages: Vec::new(),
            section: Rc::new(Section::default()),
            y: 0.0,
            bottom: 0.0,
            paginate: true,
            first_on_page: true,
            prev_style: None,
            prev_after: 0.0,
            outline: Vec::new(),
            notes,
            title: None,
            background: None,
            cell: false,
            prev_after_auto: false,
            border_run: None,
            edges: (false, false),
            section_pages: (None, 0),
        }
    }

    fn top(&self) -> f32 {
        self.section.margins[0]
    }

    fn left(&self) -> f32 {
        self.section.margins[3]
    }

    fn width(&self) -> f32 {
        (self.section.width - self.section.margins[1] - self.section.margins[3]).max(36.0)
    }

    fn start_page(&mut self) {
        self.pages.push(PageState {
            items: Vec::new(),
            section: self.section.clone(),
            notes: Vec::new(),
        });
        self.y = self.top();
        self.bottom = self.section.height - self.section.margins[2];
        if self.paginate {
            // A header or footer taller than its margin pushes the body away, as in Word.
            let sec = self.section.clone();
            let ptr = Some(Rc::as_ptr(&sec));
            if self.section_pages.0 != ptr {
                self.section_pages = (ptr, 0);
            }
            self.section_pages.1 += 1;
            let kind = header_kind(&sec, self.section_pages.1, self.pages.len());
            let width = (sec.width - sec.margins[1] - sec.margins[3]).max(36.0);
            if let Some(h) = pick_part(&sec.headers, kind) {
                let (_, hh) = stack(self.fonts, self.doc, h, width);
                self.y = self.y.max(sec.header + hh);
            }
            if let Some(f) = pick_part(&sec.footers, kind) {
                let (_, fh) = stack(self.fonts, self.doc, f, width);
                self.bottom = self.bottom.min(sec.height - sec.footer - fh);
            }
        }
        self.first_on_page = true;
        self.prev_after = 0.0;
        self.prev_after_auto = false;
        self.border_run = None;
    }

    fn new_page(&mut self) {
        if self.paginate {
            self.start_page();
        }
    }

    fn page(&mut self) -> &mut PageState {
        if self.pages.is_empty() {
            self.start_page();
        }
        self.pages.last_mut().unwrap()
    }

    /// Runs the body. A section's properties apply to the blocks before its end; a
    /// continuous section starts on the page where the previous one ends.
    fn run(&mut self, blocks: &[Block]) {
        let mut start = 0;
        for (i, b) in blocks.iter().enumerate() {
            if let Block::Section(s) = b {
                self.section = s.clone();
                match self.pages.last_mut() {
                    Some(page) if s.continuous => page.section = s.clone(),
                    _ => self.start_page(),
                }
                let (x, w) = (self.left(), self.width());
                self.blocks(&blocks[start..i], x, w);
                start = i + 1;
            }
        }
        if self.pages.is_empty() {
            self.start_page();
        }
    }

    fn blocks(&mut self, blocks: &[Block], x: f32, width: f32) {
        for (i, b) in blocks.iter().enumerate() {
            match b {
                Block::Para(p) => {
                    if p.page_break {
                        if self.paginate {
                            self.new_page();
                        }
                        continue;
                    }
                    let next = blocks.get(i + 1);
                    self.edges = (i == 0, i + 1 == blocks.len());
                    self.paragraph(p, next, x, width);
                }
                Block::Table(t) => self.table(t, x, width),
                Block::Section(_) => {}
            }
        }
    }

    fn to_para(&self, p: &Paragraph, page: usize, pages: usize) -> Para {
        let props = &p.props;
        let runs: Vec<Run> = p
            .runs
            .iter()
            .map(|r| {
                let mut r = r.clone();
                if r.text.contains(PAGE) || r.text.contains(PAGES) {
                    r.text = r
                        .text
                        .replace(PAGE, &page.to_string())
                        .replace(PAGES, &pages.to_string());
                }
                r
            })
            .collect();
        let mark = Reader::mark_run(&p.mark);
        Para {
            align: props.align.unwrap_or_default(),
            left: props.left.unwrap_or(0.0),
            right: props.right.unwrap_or(0.0),
            first: props.first.unwrap_or(0.0),
            before: Spacing::Points(0.0),
            after: Spacing::Points(0.0),
            line: props.line.unwrap_or_default(),
            bullet: None,
            tabs: props
                .tabs
                .iter()
                .filter_map(|(pos, kind, leader)| {
                    Some(Tab {
                        pos: *pos,
                        kind: (*kind)?,
                        leader: *leader,
                    })
                })
                .collect(),
            runs,
            end_size: mark.0,
            end_face: mark.1,
            shading: props.shading.flatten(),
        }
    }

    fn text_box(&self, p: &Paragraph, x: f32, y: f32, width: f32, page: usize) -> TextBox {
        TextBox {
            transform: translate(x, y),
            width,
            height: 0.0,
            paragraphs: vec![self.to_para(p, page, 0)],
            default_tab: self.doc.default_tab,
            space_above: false,
            first_space: false,
            ..TextBox::default()
        }
    }

    /// Space before and after a paragraph. Automatic spacing (14 pt, as web pages have)
    /// collapses between paragraphs and stops at the edges of table cells.
    fn spacing(&self, p: &Paragraph) -> (f32, f32) {
        let props = &p.props;
        let before = if props.before_auto == Some(true) {
            if self.prev_after_auto || (self.cell && self.edges.0) {
                0.0
            } else {
                14.0
            }
        } else {
            props.before.unwrap_or(0.0)
        };
        let after = if props.after_auto == Some(true) {
            if self.cell && self.edges.1 {
                0.0
            } else {
                14.0
            }
        } else {
            props.after.unwrap_or(0.0)
        };
        (before, after)
    }

    fn paragraph(&mut self, p: &Paragraph, next: Option<&Block>, x: f32, width: f32) {
        let (mut before, after) = self.spacing(p);
        if p.props.page_break_before == Some(true) && self.paginate && !self.first_on_page {
            self.new_page();
        }
        // Contextual spacing: no space between paragraphs of the same style.
        if p.props.contextual == Some(true)
            && self.prev_style.is_some()
            && self.prev_style == p.props.style
        {
            before = 0.0;
            self.y -= self.prev_after;
        }
        // Word keeps the larger of the space after the paragraph above and the space
        // before this one, rather than adding them up.
        before = (before - self.prev_after).max(0.0);
        if self.first_on_page && self.paginate && self.pages.len() > 1 {
            before = 0.0;
        }
        let page_index = self.pages.len().saturating_sub(1);
        let tb = self.text_box(p, x, 0.0, width, page_index + 1);
        let laid = canvas::layout(self.fonts, &tb);
        let empty = p.runs.is_empty() && p.floats.is_empty();
        let total: f32 = laid.lines.iter().map(|l| l.height).sum();
        // Paragraphs in a row with the same borders share one box: the top border goes
        // over the first, the bottom one under the last.
        let boxed = p.borders.iter().any(Option::is_some);
        let same = |o: &Paragraph| {
            o.borders == p.borders && o.props.left == p.props.left && o.props.right == p.props.right
        };
        let page_now = self.pages.len();
        let joins_prev = boxed
            && self
                .border_run
                .as_ref()
                .is_some_and(|(b, page, _)| *b == p.borders && *page == page_now);
        let joins_next = boxed && matches!(next, Some(Block::Para(n)) if same(n));
        let border_top = match (p.borders[0], joins_prev) {
            (Some(b), false) => b.width + b.space,
            _ => 0.0,
        };
        let border_bottom = match (p.borders[1], joins_next) {
            (Some(b), false) => b.width + b.space,
            _ => 0.0,
        };
        // Keep with next: the paragraph moves when it and the next one's first line do not
        // fit; keep lines together: when the paragraph does not fit.
        if self.paginate && !self.first_on_page {
            let mut needed = before
                + border_top
                + if p.props.keep_lines == Some(true) {
                    total
                } else {
                    laid.lines.first().map_or(0.0, |l| l.height)
                };
            if p.props.keep_next == Some(true) {
                needed = before + total + after;
                if let Some(Block::Para(n)) = next {
                    let ntb = self.text_box(n, x, 0.0, width, page_index + 1);
                    let nl = canvas::layout(self.fonts, &ntb);
                    needed += self.spacing(n).0 + nl.lines.first().map_or(0.0, |l| l.height);
                }
            }
            if self.y + needed > self.bottom && needed < self.bottom - self.top() {
                self.new_page();
                before = 0.0;
            }
        }
        self.y += before + border_top;
        let para_top = self.y;
        // Where the box's sides start: at the previous paragraph's end when it continues.
        let mut box_top = match (&self.border_run, joins_prev) {
            (Some((_, _, y)), true) => *y,
            _ => para_top - border_top + p.borders[0].map_or(0.0, |b| b.width / 2.0),
        };
        let heading_text = p
            .heading
            .map(|_| p.runs.iter().map(|r| r.text.as_str()).collect::<String>());
        if let (Some(level), Some(text)) = (p.heading, heading_text) {
            let t = text.trim().replace(['\t', '\n'], " ");
            if !t.is_empty() && self.paginate {
                let page = self.pages.len().saturating_sub(1);
                self.outline.push((level, t.clone(), page, para_top));
                if self.title.is_none() {
                    self.title = Some(t);
                }
            }
        }
        // Floating pictures anchored here.
        let mut float_room = 0.0f32;
        for f in &p.floats {
            float_room = float_room.max(self.place_float(f, x, width, para_top));
        }
        if float_room > 0.0 && empty {
            self.y += float_room;
        }
        let n = laid.lines.len();
        let mut start = 0;
        let mut segment_top = self.y;
        let mut i = 0;
        while i < n {
            let line = &laid.lines[i];
            let fits = self.y + line.height <= self.bottom + 0.01;
            if !fits && self.paginate && !(self.first_on_page && i == start) {
                // Avoid a single line left at the bottom or carried to the top.
                let mut cut = i;
                if cut > start
                    && cut - start == 1
                    && n > 2
                    && start == 0
                    && p.props.keep_lines != Some(true)
                {
                    cut = start;
                } else if n - cut == 1 && cut - start >= 2 {
                    cut -= 1;
                }
                if cut > start {
                    self.emit_lines(p, x, segment_top, width, start, cut);
                }
                self.draw_borders(
                    p,
                    x,
                    width,
                    box_top,
                    self.y,
                    start == 0 && !joins_prev,
                    false,
                );
                self.new_page();
                box_top = self.y;
                start = cut;
                i = cut;
                segment_top = self.y;
                continue;
            }
            self.collect_notes(line);
            self.y += line.height;
            i += 1;
        }
        if n > start && !(empty && p.floats.iter().any(|f| !f.wraps)) {
            self.emit_lines(p, x, segment_top, width, start, n);
        }
        let box_bottom = if joins_next {
            self.y + after
        } else {
            self.y + border_bottom - p.borders[1].map_or(0.0, |b| b.width / 2.0)
        };
        if boxed {
            self.draw_borders(
                p,
                x,
                width,
                box_top,
                box_bottom,
                start == 0 && !joins_prev,
                !joins_next,
            );
        }
        self.border_run = joins_next.then_some((p.borders, self.pages.len(), box_bottom));
        if !empty && float_room > 0.0 {
            self.y = self.y.max(para_top + float_room);
        }
        self.y += after + border_bottom;
        self.prev_after = after;
        self.prev_after_auto = p.props.after_auto == Some(true);
        self.prev_style = p.props.style.clone();
        self.first_on_page = false;
    }

    fn collect_notes(&mut self, line: &canvas::Line) {
        if !self.paginate {
            return;
        }
        for g in &line.pieces {
            let Some(n) = g.link.as_deref().and_then(|l| l.strip_prefix(NOTE_LINK)) else {
                continue;
            };
            let Ok(n) = n.parse::<usize>() else { continue };
            let Some(blocks) = self.notes.get(&n).cloned() else {
                continue;
            };
            let width = self.width();
            let (_, h) = stack(self.fonts, self.doc, &blocks, width);
            let page = self.page();
            let first = page.notes.is_empty();
            page.notes.push(n);
            self.bottom -= h + if first { 12.0 } else { 0.0 };
        }
    }

    fn emit_lines(
        &mut self,
        p: &Paragraph,
        x: f32,
        top: f32,
        width: f32,
        start: usize,
        end: usize,
    ) {
        let page = self.pages.len();
        let mut tb = self.text_box(p, x, top, width, page);
        tb.lines = Some((start, end));
        tb.height = self.y - top;
        self.page().items.push(Item::Text(Box::new(tb)));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_borders(
        &mut self,
        p: &Paragraph,
        x: f32,
        width: f32,
        top: f32,
        bottom: f32,
        first: bool,
        last: bool,
    ) {
        let left = x + p
            .props
            .left
            .unwrap_or(0.0)
            .min(p.props.left.unwrap_or(0.0) + p.props.first.unwrap_or(0.0))
            - p.borders[2].map_or(4.0, |b| b.space + b.width / 2.0);
        let right = x + width - p.props.right.unwrap_or(0.0)
            + p.borders[3].map_or(4.0, |b| b.space + b.width / 2.0);
        let mut lines = Vec::new();
        if let (Some(b), true) = (p.borders[0], first) {
            lines.push((b, (left, top), (right, top)));
        }
        if let (Some(b), true) = (p.borders[1], last) {
            lines.push((b, (left, bottom), (right, bottom)));
        }
        if let Some(b) = p.borders[2] {
            lines.push((b, (left, top), (left, bottom)));
        }
        if let Some(b) = p.borders[3] {
            lines.push((b, (right, top), (right, bottom)));
        }
        for (b, a, c) in lines {
            self.page().items.push(Item::Path {
                path: vec![Seg::Move(a.0, a.1), Seg::Line(c.0, c.1)],
                fill: None,
                stroke: Some(Stroke {
                    color: b.color,
                    width: b.width,
                    dash: Vec::new(),
                    cap: canvas::Cap::Butt,
                    join: canvas::Join::Miter,
                }),
            });
        }
    }

    /// Places a floating picture; returns the room it takes below the paragraph's top
    /// when text flows around it.
    fn place_float(&mut self, f: &Float, x: f32, width: f32, para_top: f32) -> f32 {
        let sec = self.section.clone();
        let (from_x, pos_x) = &f.x;
        let (base_x, span_x) = match from_x.as_str() {
            "page" => (0.0, sec.width),
            "margin" | "column" => (x, width),
            "leftMargin" => (0.0, sec.margins[3]),
            "rightMargin" => (sec.width - sec.margins[1], sec.margins[1]),
            _ => (x, width),
        };
        let px = match pos_x {
            Pos::Offset(o) => base_x + o,
            Pos::Align(a) => match a.as_str() {
                "center" => base_x + (span_x - f.w) / 2.0,
                "right" | "outside" => base_x + span_x - f.w,
                _ => base_x,
            },
        };
        let (from_y, pos_y) = &f.y;
        let (base_y, span_y) = match from_y.as_str() {
            "page" => (0.0, sec.height),
            "margin" => (sec.margins[0], sec.height - sec.margins[0] - sec.margins[2]),
            "topMargin" => (0.0, sec.margins[0]),
            "bottomMargin" => (sec.height - sec.margins[2], sec.margins[2]),
            _ => (para_top, 0.0),
        };
        let py = match pos_y {
            Pos::Offset(o) => base_y + o,
            Pos::Align(a) => match a.as_str() {
                "center" => base_y + (span_y - f.h) / 2.0,
                "bottom" | "outside" => base_y + span_y - f.h,
                _ => base_y,
            },
        };
        let m = translate(px, py);
        let items: Vec<Item> = f
            .items
            .iter()
            .cloned()
            .map(|i| transform_item(i, &m))
            .collect();
        self.page().items.extend(items);
        if f.wraps && matches!(from_y.as_str(), "paragraph" | "line") {
            (py + f.h - para_top).max(0.0)
        } else {
            0.0
        }
    }

    fn table(&mut self, t: &TableBlock, x: f32, width: f32) {
        let mut widths = t.widths.clone();
        let total: f32 = widths.iter().sum();
        if total > width * 1.02 && total > 0.0 {
            let k = width / total;
            widths.iter_mut().for_each(|w| *w *= k);
        }
        let total: f32 = widths.iter().sum();
        let left = match t.align {
            Align::Center => x + (width - total) / 2.0,
            Align::Right => x + width - total,
            _ => x + t.indent,
        };
        let mut xs = vec![left];
        for w in &widths {
            xs.push(xs.last().unwrap() + w);
        }
        let ncols = widths.len();
        // Contents and heights of each cell.
        let mut laid: Vec<Vec<LaidCell>> = Vec::new();
        let mut heights: Vec<f32> = Vec::new();
        for row in &t.rows {
            let mut col = 0;
            let mut cells = Vec::new();
            let mut h: f32 = row.height;
            for cell in &row.cells {
                let end = (col + cell.span).min(ncols);
                let w = xs[end.max(col + 1).min(ncols)] - xs[col.min(ncols - 1)];
                let inner = (w - cell.margins[1] - cell.margins[3]).max(1.0);
                let (items, ch) = if cell.merged {
                    (Vec::new(), 0.0)
                } else {
                    stack(self.fonts, self.doc, &cell.blocks, inner)
                };
                let need = ch + cell.margins[0] + cell.margins[2];
                if cell.rows == 1 && !cell.merged && !row.exact {
                    h = h.max(need);
                }
                cells.push(LaidCell {
                    items,
                    height: need,
                });
                col += cell.span;
            }
            heights.push(h.max(1.0));
            laid.push(cells);
        }
        // Cells covering several rows stretch the last of them when needed.
        for (r, row) in t.rows.iter().enumerate() {
            for (i, cell) in row.cells.iter().enumerate() {
                if cell.rows > 1 {
                    let end = (r + cell.rows).min(heights.len());
                    let have: f32 = heights[r..end].iter().sum();
                    let need = laid[r][i].height;
                    if need > have {
                        heights[end - 1] += need - have;
                    }
                }
            }
        }
        let header_rows: Vec<usize> = t
            .rows
            .iter()
            .take_while(|r| r.header)
            .enumerate()
            .map(|(i, _)| i)
            .collect();
        let mut r = 0;
        while r < t.rows.len() {
            let span_h: f32 = heights[r];
            // A row taller than a page carries its tallest cell over the pages.
            if self.paginate
                && span_h > self.section.height - self.top() - self.section.margins[2] - 1.0
            {
                self.split_row(&t.rows[r], &laid[r], &xs);
                r += 1;
                continue;
            }
            if self.paginate && self.y + span_h > self.bottom && !self.first_on_page {
                self.new_page();
                // Header rows repeat at the top of each page.
                if !header_rows.is_empty() && r > *header_rows.last().unwrap() {
                    for &h in &header_rows {
                        self.row(t, &laid[h], h, &xs, &heights);
                    }
                }
            }
            self.row(t, &laid[r], r, &xs, &heights);
            r += 1;
        }
        self.first_on_page = false;
        self.prev_after = 0.0;
        self.prev_after_auto = false;
        self.border_run = None;
        self.prev_style = None;
    }

    fn split_row(&mut self, row: &Row, laid: &[LaidCell], xs: &[f32]) {
        let ncols = xs.len() - 1;
        let top = self.y;
        let tallest = laid
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.height.total_cmp(&b.1.height))
            .map_or(0, |(i, _)| i);
        let mut col = 0;
        let mut flowing = None;
        for (i, cell) in row.cells.iter().enumerate() {
            let c0 = col.min(ncols - 1);
            let c1 = (col + cell.span).min(ncols).max(c0 + 1);
            col += cell.span;
            if cell.merged {
                continue;
            }
            let (x0, x1) = (xs[c0], xs[c1]);
            let inner = (x1 - x0 - cell.margins[1] - cell.margins[3]).max(1.0);
            if i == tallest {
                flowing = Some((cell, x0 + cell.margins[3], inner));
            } else {
                let m = translate(x0 + cell.margins[3], top + cell.margins[0]);
                let items: Vec<Item> = laid[i]
                    .items
                    .iter()
                    .cloned()
                    .map(|it| transform_item(it, &m))
                    .collect();
                self.page().items.extend(items);
            }
        }
        if let Some((cell, x, w)) = flowing {
            self.y += cell.margins[0];
            self.blocks(&cell.blocks, x, w);
            self.y += cell.margins[2];
        }
    }

    fn row(&mut self, t: &TableBlock, laid: &[LaidCell], r: usize, xs: &[f32], heights: &[f32]) {
        let row = &t.rows[r];
        let ncols = xs.len() - 1;
        let top = self.y;
        let mut col = 0;
        let mut borders = Vec::new();
        for (i, cell) in row.cells.iter().enumerate() {
            let c0 = col.min(ncols - 1);
            let c1 = (col + cell.span).min(ncols);
            col += cell.span;
            if cell.merged {
                continue;
            }
            let h: f32 = heights[r..(r + cell.rows).min(heights.len())].iter().sum();
            let (x0, x1) = (xs[c0], xs[c1.max(c0 + 1)]);
            if let Some(f) = cell.fill {
                self.page().items.push(Item::Path {
                    path: rect_path(x0, top, x1 - x0, h),
                    fill: Some(canvas::Paint::Solid(f)),
                    stroke: None,
                });
            }
            let content_h = laid[i].height - cell.margins[0] - cell.margins[2];
            let room = h - cell.margins[0] - cell.margins[2];
            let dy = match cell.valign {
                Anchor::Middle => (room - content_h) / 2.0,
                Anchor::Bottom => room - content_h,
                Anchor::Top => 0.0,
            };
            let m = translate(x0 + cell.margins[3], top + cell.margins[0] + dy.max(0.0));
            let dark = cell
                .fill
                .is_some_and(|f| 0.299 * f.r + 0.587 * f.g + 0.114 * f.b < 0.45);
            let items: Vec<Item> = laid[i]
                .items
                .iter()
                .cloned()
                .map(|it| match it {
                    Item::Text(mut tb) if dark => {
                        for p in &mut tb.paragraphs {
                            for r in &mut p.runs {
                                if r.color == AUTO {
                                    r.color = Rgba::WHITE;
                                }
                            }
                        }
                        Item::Text(tb)
                    }
                    other => other,
                })
                .map(|it| transform_item(it, &m))
                .collect();
            self.page().items.extend(items);
            let edges = [
                ((x0, top), (x1, top)),
                ((x1, top), (x1, top + h)),
                ((x0, top + h), (x1, top + h)),
                ((x0, top), (x0, top + h)),
            ];
            for (k, (a, b)) in edges.iter().enumerate() {
                if let Some(Some(bd)) = cell.borders[k] {
                    borders.push((bd, *a, *b));
                }
            }
        }
        for (b, a, c) in borders {
            self.page().items.push(Item::Path {
                path: vec![Seg::Move(a.0, a.1), Seg::Line(c.0, c.1)],
                fill: None,
                stroke: Some(Stroke {
                    color: b.color,
                    width: b.width,
                    dash: Vec::new(),
                    cap: canvas::Cap::Square,
                    join: canvas::Join::Miter,
                }),
            });
        }
        self.y += heights[r];
        self.first_on_page = false;
    }

    fn finish(mut self) -> Canvas {
        let count = self.pages.len();
        let mut sheets = Vec::with_capacity(count);
        let mut section_page = 0;
        let mut last_section: Option<*const Section> = None;
        let pages = std::mem::take(&mut self.pages);
        for (i, page) in pages.into_iter().enumerate() {
            let sec = page.section.clone();
            if last_section != Some(Rc::as_ptr(&sec)) {
                section_page = 0;
                last_section = Some(Rc::as_ptr(&sec));
            }
            section_page += 1;
            let mut items = Vec::new();
            if let Some((color, image)) = &self.background {
                if let Some(c) = color {
                    items.push(Item::Path {
                        path: rect_path(0.0, 0.0, sec.width, sec.height),
                        fill: Some(canvas::Paint::Solid(*c)),
                        stroke: None,
                    });
                }
                if let Some(img) = image {
                    // Tiled at its size at 96 pixels per inch.
                    let (pw, ph) = img.pixels();
                    let (tw, th) = ((pw * 0.75).max(8.0), (ph * 0.75).max(8.0));
                    let (nx, ny) = (
                        (sec.width / tw).ceil() as usize,
                        (sec.height / th).ceil() as usize,
                    );
                    if nx * ny <= 2000 {
                        for j in 0..ny {
                            for k in 0..nx {
                                items.push(img.place(
                                    [tw, 0.0, 0.0, th, k as f32 * tw, j as f32 * th],
                                    None,
                                    1.0,
                                ));
                            }
                        }
                    }
                }
            }
            // Headers and footers: the first page's when the section has one.
            let kind = header_kind(&sec, section_page, i + 1);
            let width = (sec.width - sec.margins[1] - sec.margins[3]).max(36.0);
            let fill_pages = |blocks: &[Block]| -> Vec<Block> {
                blocks
                    .iter()
                    .map(|b| match b {
                        Block::Para(p) => {
                            let mut p = p.clone();
                            for r in &mut p.runs {
                                r.text = r
                                    .text
                                    .replace(PAGE, &(i + 1).to_string())
                                    .replace(PAGES, &count.to_string());
                            }
                            Block::Para(p)
                        }
                        other => other.clone(),
                    })
                    .collect()
            };
            let pick = |list: &HashMap<String, Vec<Block>>| pick_part(list, kind).cloned();
            if let Some(h) = pick(&sec.headers) {
                let (hi, _) = stack_on(
                    self.fonts,
                    self.doc,
                    &fill_pages(&h),
                    sec.clone(),
                    sec.margins[3],
                    sec.header,
                    width,
                );
                items.extend(hi);
            }
            if let Some(f) = pick(&sec.footers) {
                let blocks = fill_pages(&f);
                let (_, fh) = stack(self.fonts, self.doc, &blocks, width);
                let top = sec.height - sec.footer - fh;
                let (fi, _) = stack_on(
                    self.fonts,
                    self.doc,
                    &blocks,
                    sec.clone(),
                    sec.margins[3],
                    top,
                    width,
                );
                items.extend(fi);
            }
            items.extend(page.items.into_iter().map(|it| match it {
                Item::Text(mut tb) => {
                    for p in &mut tb.paragraphs {
                        for r in &mut p.runs {
                            if r.text.contains(PAGES) || r.text.contains(PAGE) {
                                r.text = r
                                    .text
                                    .replace(PAGE, &(i + 1).to_string())
                                    .replace(PAGES, &count.to_string());
                            }
                        }
                    }
                    Item::Text(tb)
                }
                other => other,
            }));
            // Footnotes at the foot of the page.
            if !page.notes.is_empty() {
                let mut blocks = Vec::new();
                for n in &page.notes {
                    if let Some(b) = self.notes.get(n) {
                        blocks.extend(b.iter().cloned());
                    }
                }
                let (ni, nh) = stack(self.fonts, self.doc, &blocks, width);
                let top = sec.height - sec.margins[2] - nh;
                items.push(Item::Path {
                    path: vec![
                        Seg::Move(sec.margins[3], top - 6.0),
                        Seg::Line(sec.margins[3] + 144.0, top - 6.0),
                    ],
                    fill: None,
                    stroke: Some(Stroke {
                        color: Rgba::BLACK,
                        width: 0.5,
                        dash: Vec::new(),
                        cap: canvas::Cap::Butt,
                        join: canvas::Join::Miter,
                    }),
                });
                let m = translate(sec.margins[3], top);
                items.extend(ni.into_iter().map(|it| transform_item(it, &m)));
            }
            sheets.push(Sheet {
                width: sec.width,
                height: sec.height,
                items,
            });
        }
        Canvas {
            title: self.title,
            sheets,
            outline: self.outline,
        }
    }
}

struct LaidCell {
    items: Vec<Item>,
    height: f32,
}

impl Reader<'_> {
    fn mark_run(mark: &RProps) -> (f32, Face) {
        let font = mark
            .font
            .clone()
            .unwrap_or_else(|| "Times New Roman".into());
        (
            mark.size.unwrap_or(10.0),
            Face::new(
                Family::for_name(&font),
                mark.bold.unwrap_or(false),
                mark.italic.unwrap_or(false),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    /// A Word file with this body and header.
    fn docx(body: &str, header: &str) -> Vec<u8> {
        let part = |name: &str, text: String| (name.to_string(), text.into_bytes());
        crate::ooxml::write_package(&[
            part(
                "_rels/.rels",
                format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{R}/officeDocument\" Target=\"word/document.xml\"/></Relationships>"),
            ),
            part(
                "word/_rels/document.xml.rels",
                format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId7\" Type=\"{R}/header\" Target=\"header1.xml\"/></Relationships>"),
            ),
            part(
                "word/document.xml",
                format!("<w:document xmlns:w=\"{W}\" xmlns:r=\"{R}\"><w:body>{body}<w:sectPr><w:headerReference w:type=\"default\" r:id=\"rId7\"/><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\"/></w:sectPr></w:body></w:document>"),
            ),
            part("word/header1.xml", format!("<w:hdr xmlns:w=\"{W}\">{header}</w:hdr>")),
        ])
        .unwrap()
    }

    /// Top of the box holding a text on the first page.
    fn top_of(canvas: &Canvas, text: &str) -> f32 {
        canvas.sheets[0]
            .items
            .iter()
            .find_map(|item| match item {
                Item::Text(tb)
                    if tb
                        .paragraphs
                        .iter()
                        .any(|p| p.runs.iter().any(|r| r.text.contains(text))) =>
                {
                    Some(tb.transform[5])
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text} is on the page"))
    }

    fn para(text: &str, before: u32, after: u32) -> String {
        format!("<w:p><w:pPr><w:spacing w:before=\"{before}\" w:after=\"{after}\"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
    }

    #[test]
    fn a_tall_header_pushes_the_body_down() {
        // The header starts at 36 pt and has 100 pt of space under its line: the body
        // can't start at the 72 pt margin.
        let canvas = render(&docx(&para("Body", 0, 0), &para("Header", 0, 2000))).unwrap();
        let top = top_of(&canvas, "Body");
        assert!(top > 140.0, "body starts at {top}");
        // A short header leaves the body at the margin.
        let canvas = render(&docx(&para("Body", 0, 0), &para("Header", 0, 0))).unwrap();
        assert!((top_of(&canvas, "Body") - 72.0).abs() < 0.5);
    }

    #[test]
    fn the_larger_spacing_between_paragraphs_wins() {
        let gap = |after: u32, before: u32| {
            let body = para("First", 0, after) + &para("Second", before, 0);
            let canvas = render(&docx(&body, "")).unwrap();
            top_of(&canvas, "Second") - top_of(&canvas, "First")
        };
        let single = gap(0, 0);
        // 10 pt after and 10 pt before make 10 pt, not 20.
        assert!((gap(200, 200) - single - 10.0).abs() < 0.01);
        assert!((gap(100, 400) - single - 20.0).abs() < 0.01);
        assert!((gap(400, 100) - single - 20.0).abs() < 0.01);
    }
}
