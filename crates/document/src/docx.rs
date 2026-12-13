//! Word documents (.docx): read into the document model and written from it.
//!
//! Reading keeps the structure Word records: heading and title styles (by their built-in
//! names, so localized style ids work), bulleted and numbered lists with their nesting
//! and numbering, quotes, code, tables, links, line breaks and embedded PNG, JPEG and GIF
//! images. Fonts, colours and page layout are not kept.

use crate::ir::{self, Align, Block, Image, ImageData, Inline, Style, Table};
use crate::ooxml::{attr, escape, event_text, local, on, reader, Package, Relationships};
use converter_core::Result;
use quick_xml::events::Event;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

// ---------- reading ----------

#[derive(Default, Clone)]
struct StyleDef {
    name: String,
    based_on: Option<String>,
    outline: Option<u8>,
    num_id: Option<String>,
    bold: bool,
    italic: bool,
    mono: bool,
}

#[derive(Default)]
struct Styles(HashMap<String, StyleDef>);

impl Styles {
    fn parse(xml: &str) -> Styles {
        let mut map = HashMap::new();
        let mut reader = reader(xml);
        let mut current: Option<(String, StyleDef)> = None;
        let mut in_rpr = false;
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => match local(e.name().as_ref()) {
                    b"style" => {
                        current = attr(&e, "w:styleId").map(|id| (id, StyleDef::default()));
                    }
                    b"name" => {
                        if let Some((_, s)) = &mut current {
                            s.name = attr(&e, "w:val").unwrap_or_default().to_lowercase();
                        }
                    }
                    b"basedOn" => {
                        if let Some((_, s)) = &mut current {
                            s.based_on = attr(&e, "w:val");
                        }
                    }
                    b"outlineLvl" => {
                        if let Some((_, s)) = &mut current {
                            s.outline = attr(&e, "w:val").and_then(|v| v.parse().ok());
                        }
                    }
                    b"numId" => {
                        if let Some((_, s)) = &mut current {
                            s.num_id = attr(&e, "w:val");
                        }
                    }
                    b"rPr" => in_rpr = true,
                    b"b" if in_rpr => {
                        if let Some((_, s)) = &mut current {
                            s.bold = on(&e);
                        }
                    }
                    b"i" if in_rpr => {
                        if let Some((_, s)) = &mut current {
                            s.italic = on(&e);
                        }
                    }
                    b"rFonts" if in_rpr => {
                        if let Some((_, s)) = &mut current {
                            s.mono = attr(&e, "w:ascii").is_some_and(|f| is_mono(&f));
                        }
                    }
                    _ => {}
                },
                Ok(Event::End(e)) => match local(e.name().as_ref()) {
                    b"style" => {
                        if let Some((id, s)) = current.take() {
                            map.insert(id, s);
                        }
                    }
                    b"rPr" => in_rpr = false,
                    _ => {}
                },
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        Styles(map)
    }

    /// The style and the ones it is based on, nearest first.
    fn chain<'a>(&'a self, id: &str) -> impl Iterator<Item = &'a StyleDef> {
        let mut next = self.0.get(id);
        let mut depth = 0;
        std::iter::from_fn(move || {
            let current = next?;
            depth += 1;
            next = if depth < 12 {
                current.based_on.as_deref().and_then(|b| self.0.get(b))
            } else {
                None
            };
            Some(current)
        })
    }

    fn heading_level(&self, id: &str) -> Option<u8> {
        for s in self.chain(id) {
            if s.name == "title" {
                return Some(1);
            }
            if let Some(n) = s.name.strip_prefix("heading ") {
                return n.trim().parse().ok().filter(|n| (1..=9).contains(n));
            }
            if let Some(level) = s.outline.filter(|l| *l < 9) {
                return Some(level + 1);
            }
        }
        None
    }

    fn named(&self, id: &str, test: impl Fn(&str) -> bool) -> bool {
        self.chain(id).any(|s| test(&s.name))
    }

    fn num_id(&self, id: &str) -> Option<String> {
        self.chain(id).find_map(|s| s.num_id.clone())
    }

    fn char_style(&self, id: &str) -> (bool, bool, bool) {
        let mut out = (false, false, false);
        for s in self.chain(id) {
            out.0 |= s.bold || s.name == "strong";
            out.1 |= s.italic || s.name == "emphasis";
            out.2 |= s.mono || s.name.contains("code") || s.name.contains("verbatim");
        }
        out
    }
}

fn is_mono(font: &str) -> bool {
    let f = font.to_lowercase();
    [
        "courier",
        "consolas",
        "mono",
        "menlo",
        "monaco",
        "lucida console",
        "source code",
    ]
    .iter()
    .any(|m| f.contains(m))
}

#[derive(Default)]
struct Numbering {
    /// numId → (abstractNumId, start overrides by level).
    nums: HashMap<String, (String, HashMap<u8, u64>)>,
    /// abstractNumId → level → (format, start).
    abstracts: HashMap<String, HashMap<u8, (String, u64)>>,
}

impl Numbering {
    fn parse(xml: &str) -> Numbering {
        let mut n = Numbering::default();
        let mut reader = reader(xml);
        let mut abstract_id: Option<String> = None;
        let mut num_id: Option<String> = None;
        let mut level: Option<u8> = None;
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) => match local(e.name().as_ref()) {
                    b"abstractNum" => abstract_id = attr(&e, "w:abstractNumId"),
                    b"num" => num_id = attr(&e, "w:numId"),
                    b"abstractNumId" => {
                        if let (Some(id), Some(target)) = (&num_id, attr(&e, "w:val")) {
                            n.nums.entry(id.clone()).or_default().0 = target;
                        }
                    }
                    b"lvl" | b"lvlOverride" => {
                        level = attr(&e, "w:ilvl").and_then(|v| v.parse().ok());
                    }
                    b"numFmt" => {
                        if let (Some(a), Some(l), None) = (&abstract_id, level, &num_id) {
                            let entry = n.abstracts.entry(a.clone()).or_default();
                            entry.entry(l).or_insert((String::new(), 1)).0 =
                                attr(&e, "w:val").unwrap_or_default();
                        }
                    }
                    b"start" => {
                        if let (Some(a), Some(l), None) = (&abstract_id, level, &num_id) {
                            let start = attr(&e, "w:val").and_then(|v| v.parse().ok()).unwrap_or(1);
                            let entry = n.abstracts.entry(a.clone()).or_default();
                            entry.entry(l).or_insert((String::new(), 1)).1 = start;
                        }
                    }
                    b"startOverride" => {
                        if let (Some(id), Some(l)) = (&num_id, level) {
                            let start = attr(&e, "w:val").and_then(|v| v.parse().ok()).unwrap_or(1);
                            n.nums.entry(id.clone()).or_default().1.insert(l, start);
                        }
                    }
                    _ => {}
                },
                Ok(Event::End(e)) => match local(e.name().as_ref()) {
                    b"abstractNum" => abstract_id = None,
                    b"num" => num_id = None,
                    _ => {}
                },
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        n
    }

    /// Whether a list level is numbered, and its first number. `None`: not a list.
    fn level(&self, num_id: &str, level: u8) -> Option<(bool, u64)> {
        let (abstract_id, overrides) = self.nums.get(num_id)?;
        let (format, start) = self
            .abstracts
            .get(abstract_id)
            .and_then(|levels| levels.get(&level))
            .cloned()
            .unwrap_or_else(|| ("bullet".into(), 1));
        if format == "none" {
            return None;
        }
        let start = overrides.get(&level).copied().unwrap_or(start);
        Some((format != "bullet", start))
    }
}

/// What a paragraph is, decided from its style and properties.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Normal,
    Heading(u8),
    Code,
    Quote,
    Item {
        level: u8,
        ordered: bool,
        number: u64,
    },
}

enum Piece {
    Para(Kind, Vec<Inline>),
    Block(Block),
}

#[derive(Default)]
struct Para {
    align: Align,
    style: Option<String>,
    num: Option<(String, u8)>,
    outline: Option<u8>,
    inlines: Vec<Inline>,
    runs: usize,
    mono_runs: usize,
}

#[derive(Default)]
struct Run {
    style: Style,
    mono: bool,
}

#[derive(Default)]
struct TableBuilder {
    rows: Vec<Vec<Vec<Inline>>>,
    row: Vec<Vec<Inline>>,
    aligns: Vec<Vec<Align>>,
    row_aligns: Vec<Align>,
    cell_align: Option<Align>,
    cell: Vec<Piece>,
    span: usize,
    merged: bool,
}

struct Field {
    instruction: String,
    link: bool,
}

struct Reader<'a> {
    styles: &'a Styles,
    numbering: &'a Numbering,
    rels: &'a Relationships,
    package: &'a mut Package,
    body: Vec<Piece>,
    paras: Vec<Para>,
    /// Paragraphs found inside another (text boxes), added after it.
    deferred: Vec<Piece>,
    tables: Vec<TableBuilder>,
    run: Run,
    in_ppr: bool,
    in_rpr: bool,
    in_text: bool,
    in_instr: bool,
    links: Vec<Option<String>>,
    fields: Vec<Field>,
    /// Depth inside content that must not be read (deleted text, fallbacks).
    skip: usize,
    alt: String,
    counters: HashMap<(String, u8), u64>,
    images: HashMap<String, Rc<ImageData>>,
}

pub fn read(input: &[u8]) -> Result<Vec<Block>> {
    let mut package = Package::open(input, "Word")?;
    let main = main_part(&mut package);
    let document = package.required(&main)?;
    let styles = package
        .text("word/styles.xml")
        .map(|x| Styles::parse(&x))
        .unwrap_or_default();
    let numbering = package
        .text("word/numbering.xml")
        .map(|x| Numbering::parse(&x))
        .unwrap_or_default();
    let rels = package.relationships(&main);
    let mut r = Reader {
        styles: &styles,
        numbering: &numbering,
        rels: &rels,
        package: &mut package,
        body: Vec::new(),
        paras: Vec::new(),
        deferred: Vec::new(),
        tables: Vec::new(),
        run: Run::default(),
        in_ppr: false,
        in_rpr: false,
        in_text: false,
        in_instr: false,
        links: Vec::new(),
        fields: Vec::new(),
        skip: 0,
        alt: String::new(),
        counters: HashMap::new(),
        images: HashMap::new(),
    };
    r.parse(&document);
    let pieces = std::mem::take(&mut r.body);
    Ok(group(pieces))
}

/// The main document part, from the package relationships.
fn main_part(package: &mut Package) -> String {
    let rels = package.text("_rels/.rels").unwrap_or_default();
    let mut reader = reader(&rels);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if local(e.name().as_ref()) == b"Relationship" => {
                if attr(&e, "Type").is_some_and(|t| t.ends_with("/officeDocument")) {
                    if let Some(target) = attr(&e, "Target") {
                        return target.trim_start_matches('/').to_string();
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    "word/document.xml".into()
}

impl Reader<'_> {
    fn parse(&mut self, xml: &str) {
        let mut reader = reader(xml);
        loop {
            let event = match reader.read_event() {
                Ok(Event::Eof) | Err(_) => break,
                Ok(e) => e,
            };
            match &event {
                Event::Start(e) => {
                    let name = local(e.name().as_ref()).to_vec();
                    if self.skip > 0 {
                        self.skip += 1;
                        continue;
                    }
                    self.start(&name, e);
                }
                Event::End(e) => {
                    if self.skip > 0 {
                        self.skip -= 1;
                        continue;
                    }
                    let name = local(e.name().as_ref()).to_vec();
                    self.end(&name);
                }
                _ => {
                    if self.skip > 0 {
                        continue;
                    }
                    if let Some(text) = event_text(&event) {
                        if self.in_text {
                            self.push_text(&text);
                        } else if self.in_instr {
                            if let Some(f) = self.fields.last_mut() {
                                f.instruction.push_str(&text);
                            }
                        }
                    }
                }
            }
        }
    }

    fn start(&mut self, name: &[u8], e: &quick_xml::events::BytesStart) {
        match name {
            b"del" | b"moveFrom" | b"Fallback" | b"footnoteReference" | b"endnoteReference" => {
                self.skip = 1;
            }
            b"p" => self.paras.push(Para::default()),
            b"pPr" => self.in_ppr = true,
            b"rPr" => self.in_rpr = true,
            b"pStyle" if self.in_ppr && !self.in_rpr => {
                if let Some(p) = self.paras.last_mut() {
                    p.style = attr(e, "w:val");
                }
            }
            b"jc" if self.in_ppr && !self.in_rpr => {
                if let Some(p) = self.paras.last_mut() {
                    p.align = match attr(e, "w:val").as_deref() {
                        Some("center") => Align::Center,
                        Some("right" | "end") => Align::Right,
                        _ => Align::Left,
                    };
                }
            }
            b"outlineLvl" if self.in_ppr && !self.in_rpr => {
                if let Some(p) = self.paras.last_mut() {
                    p.outline = attr(e, "w:val").and_then(|v| v.parse().ok());
                }
            }
            b"numId" if self.in_ppr => {
                if let Some(p) = self.paras.last_mut() {
                    let id = attr(e, "w:val").unwrap_or_default();
                    let level = p.num.as_ref().map_or(0, |n| n.1);
                    p.num = Some((id, level));
                }
            }
            b"ilvl" if self.in_ppr => {
                if let Some(p) = self.paras.last_mut() {
                    let level = attr(e, "w:val").and_then(|v| v.parse().ok()).unwrap_or(0);
                    let id = p.num.take().map(|n| n.0).unwrap_or_default();
                    p.num = Some((id, level));
                }
            }
            b"r" => self.run = Run::default(),
            b"rStyle" if self.in_rpr && !self.in_ppr => {
                if let Some(id) = attr(e, "w:val") {
                    let (bold, italic, mono) = self.styles.char_style(&id);
                    self.run.style.bold |= bold;
                    self.run.style.italic |= italic;
                    self.run.mono |= mono;
                }
            }
            b"b" if self.in_rpr && !self.in_ppr => self.run.style.bold = on(e),
            b"i" if self.in_rpr && !self.in_ppr => self.run.style.italic = on(e),
            b"strike" | b"dstrike" if self.in_rpr && !self.in_ppr => {
                self.run.style.strike = on(e);
            }
            b"rFonts" if self.in_rpr && !self.in_ppr => {
                if attr(e, "w:ascii").is_some_and(|f| is_mono(&f)) {
                    self.run.mono = true;
                }
            }
            b"t" => self.in_text = !self.in_ppr,
            b"instrText" => self.in_instr = true,
            b"tab" if !self.in_ppr => self.push_text("\t"),
            b"noBreakHyphen" => self.push_text("-"),
            b"br" | b"cr" => {
                // Page and column breaks only move text; line breaks are kept.
                if attr(e, "w:type").is_none_or(|t| t == "textWrapping") {
                    if let Some(p) = self.paras.last_mut() {
                        p.inlines.push(Inline::Break);
                    }
                }
            }
            b"hyperlink" => {
                let url = attr(e, "r:id").and_then(|id| self.rels.url(&id));
                self.links.push(url);
            }
            b"fldSimple" => {
                let link = attr(e, "w:instr").and_then(|i| hyperlink_target(&i));
                self.links.push(link);
            }
            b"fldChar" => match attr(e, "w:fldCharType").as_deref() {
                Some("begin") => self.fields.push(Field {
                    instruction: String::new(),
                    link: false,
                }),
                Some("separate") => {
                    if let Some(f) = self.fields.last_mut() {
                        if let Some(url) = hyperlink_target(&f.instruction) {
                            f.link = true;
                            self.links.push(Some(url));
                        }
                    }
                }
                Some("end") => {
                    if let Some(f) = self.fields.pop() {
                        if f.link {
                            self.links.pop();
                        }
                    }
                }
                _ => {}
            },
            b"docPr" => {
                self.alt = attr(e, "descr")
                    .filter(|d| !d.trim().is_empty())
                    .or_else(|| attr(e, "title"))
                    .unwrap_or_default();
            }
            b"blip" | b"imagedata" => {
                let id = attr(e, "r:embed").or_else(|| attr(e, "r:id"));
                if let Some(image) = id.and_then(|id| self.image(&id)) {
                    let alt = std::mem::take(&mut self.alt);
                    if let Some(p) = self.paras.last_mut() {
                        p.inlines.push(Inline::Image(Image {
                            alt,
                            src: String::new(),
                            data: Some(image),
                        }));
                    }
                }
            }
            b"tbl" => self.tables.push(TableBuilder::default()),
            b"tr" => {
                if let Some(t) = self.tables.last_mut() {
                    t.row = Vec::new();
                }
            }
            b"tc" => {
                if let Some(t) = self.tables.last_mut() {
                    t.cell = Vec::new();
                    t.span = 1;
                    t.merged = false;
                    t.cell_align = None;
                }
            }
            b"gridSpan" => {
                if let Some(t) = self.tables.last_mut() {
                    t.span = attr(e, "w:val").and_then(|v| v.parse().ok()).unwrap_or(1);
                }
            }
            b"vMerge" => {
                if let Some(t) = self.tables.last_mut() {
                    t.merged = attr(e, "w:val").is_none_or(|v| v == "continue");
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &[u8]) {
        match name {
            b"pPr" => self.in_ppr = false,
            b"rPr" => self.in_rpr = false,
            b"t" => self.in_text = false,
            b"instrText" => self.in_instr = false,
            b"hyperlink" | b"fldSimple" => {
                self.links.pop();
            }
            b"p" => {
                if let Some(p) = self.paras.pop() {
                    if self.paras.is_empty() {
                        if let Some(t) = self.tables.last_mut() {
                            t.cell_align.get_or_insert(p.align);
                        }
                    }
                    let piece = self.finish(p);
                    if self.paras.is_empty() {
                        self.emit(piece);
                        let deferred = std::mem::take(&mut self.deferred);
                        for d in deferred {
                            self.emit(d);
                        }
                    } else {
                        self.deferred.push(piece);
                    }
                }
            }
            b"tc" => {
                if let Some(t) = self.tables.last_mut() {
                    let content = if t.merged {
                        Vec::new()
                    } else {
                        cell_inlines(group(std::mem::take(&mut t.cell)))
                    };
                    t.row.push(content);
                    let align = t.cell_align.take().unwrap_or_default();
                    t.row_aligns.push(align);
                    for _ in 1..t.span {
                        t.row.push(Vec::new());
                        t.row_aligns.push(align);
                    }
                }
            }
            b"tr" => {
                if let Some(t) = self.tables.last_mut() {
                    let row = std::mem::take(&mut t.row);
                    t.rows.push(row);
                    let aligns = std::mem::take(&mut t.row_aligns);
                    t.aligns.push(aligns);
                }
            }
            b"tbl" => {
                if let Some(t) = self.tables.pop() {
                    let mut table = Table {
                        align: Vec::new(),
                        rows: t.rows,
                    };
                    table.align_from_cells(&t.aligns);
                    unbold_header(&mut table);
                    if table
                        .rows
                        .iter()
                        .any(|r| r.iter().any(|c| !ir::is_blank(c)))
                    {
                        self.emit(Piece::Block(Block::Table(table)));
                    }
                }
            }
            _ => {}
        }
    }

    fn emit(&mut self, piece: Piece) {
        match self.tables.last_mut() {
            Some(t) => t.cell.push(piece),
            None => self.body.push(piece),
        }
    }

    fn push_text(&mut self, text: &str) {
        let Some(p) = self.paras.last_mut() else {
            return;
        };
        let link = self.links.iter().rev().find_map(Clone::clone);
        p.runs += 1;
        if self.run.mono {
            p.mono_runs += 1;
        }
        p.inlines.push(Inline::Text {
            text: text.to_string(),
            style: Style {
                code: self.run.mono,
                ..self.run.style
            },
            link,
        });
    }

    fn image(&mut self, id: &str) -> Option<Rc<ImageData>> {
        if let Some(image) = self.images.get(id) {
            return Some(image.clone());
        }
        let rel = self.rels.get(id).filter(|r| !r.external)?;
        let target = rel.target.clone();
        let image = Rc::new(ImageData::sniff(self.package.bytes(&target)?)?);
        self.images.insert(id.to_string(), image.clone());
        Some(image)
    }

    fn finish(&mut self, p: Para) -> Piece {
        let style = p.style.as_deref().unwrap_or("");
        let mut inlines = ir::normalize(p.inlines);
        let heading = self
            .styles
            .heading_level(style)
            .or(p.outline.filter(|l| *l < 9).map(|l| l + 1));
        let num = p
            .num
            .clone()
            .or_else(|| self.styles.num_id(style).map(|id| (id, 0)))
            .filter(|(id, _)| !id.is_empty() && id != "0");
        let kind = if let Some(level) = heading {
            Kind::Heading(level.min(6))
        } else if let Some((ordered, start, level, id)) = num
            .as_ref()
            .and_then(|(id, l)| self.numbering.level(id, *l).map(|(o, s)| (o, s, *l, id)))
        {
            // Numbers continue across a list interrupted by other paragraphs, as in Word.
            let counter = self
                .counters
                .entry((id.clone(), level))
                .or_insert(start.saturating_sub(1));
            *counter += 1;
            let number = *counter;
            self.counters
                .retain(|(other, l), _| other != id || *l <= level);
            Kind::Item {
                level,
                ordered,
                number,
            }
        } else if self.styles.named(style, |n| {
            ["code", "source", "preformatted", "verbatim", "plain text"]
                .iter()
                .any(|k| n.contains(k))
        }) || (p.runs > 0 && p.runs == p.mono_runs)
        {
            Kind::Code
        } else if self
            .styles
            .named(style, |n| n.contains("quote") || n == "block text")
        {
            Kind::Quote
        } else {
            Kind::Normal
        };
        if kind == Kind::Code {
            inlines = vec![ir::text(ir::plain(&inlines))];
        } else if let Kind::Heading(_) = kind {
            // Headings hold text only: a bold heading is still just a heading.
            for inline in &mut inlines {
                if let Inline::Text { style, .. } = inline {
                    *style = Style::default();
                }
            }
            inlines = ir::normalize(inlines);
        }
        Piece::Para(kind, inlines)
    }
}

/// Every writer shows the header row in bold, so a header written in bold is plain.
fn unbold_header(table: &mut Table) {
    let Some(header) = table.rows.first_mut() else {
        return;
    };
    let all_bold = header.iter().flatten().all(|i| match i {
        Inline::Text { text, style, .. } => style.bold || text.trim().is_empty(),
        _ => true,
    });
    if all_bold {
        for cell in header.iter_mut() {
            for inline in cell.iter_mut() {
                if let Inline::Text { style, .. } = inline {
                    style.bold = false;
                }
            }
            *cell = ir::normalize(std::mem::take(cell));
        }
    }
}

fn hyperlink_target(instruction: &str) -> Option<String> {
    let rest = instruction.trim().strip_prefix("HYPERLINK")?.trim();
    let url = if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next()?
    } else {
        rest.split_whitespace().next()?
    };
    (!url.is_empty() && !url.starts_with('\\')).then(|| url.to_string())
}

/// Builds blocks from paragraphs: consecutive list items become nested lists, code lines
/// one code block and quote paragraphs one quote.
fn group(pieces: Vec<Piece>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut pieces = pieces.into_iter().peekable();
    while let Some(piece) = pieces.next() {
        match piece {
            Piece::Block(b) => blocks.push(b),
            Piece::Para(Kind::Heading(level), inlines) => {
                if !ir::is_blank(&inlines) {
                    blocks.push(Block::Heading(level, inlines));
                }
            }
            Piece::Para(Kind::Normal, inlines) => {
                if !ir::is_blank(&inlines) {
                    blocks.push(Block::Paragraph(inlines));
                }
            }
            Piece::Para(Kind::Code, inlines) => {
                let mut lines = vec![ir::plain(&inlines)];
                while let Some(Piece::Para(Kind::Code, _)) = pieces.peek() {
                    if let Some(Piece::Para(_, next)) = pieces.next() {
                        lines.push(ir::plain(&next));
                    }
                }
                let code = lines.join("\n");
                if !code.trim().is_empty() {
                    blocks.push(Block::Code(code.trim_end().to_string()));
                }
            }
            Piece::Para(Kind::Quote, inlines) => {
                let mut inner = vec![Block::Paragraph(inlines)];
                while let Some(Piece::Para(Kind::Quote, _)) = pieces.peek() {
                    if let Some(Piece::Para(_, next)) = pieces.next() {
                        inner.push(Block::Paragraph(next));
                    }
                }
                inner.retain(|b| !matches!(b, Block::Paragraph(i) if ir::is_blank(i)));
                if !inner.is_empty() {
                    blocks.push(Block::Quote(inner));
                }
            }
            Piece::Para(
                Kind::Item {
                    level,
                    ordered,
                    number,
                },
                inlines,
            ) => {
                let mut items = vec![(level, ordered, number, inlines)];
                while let Some(Piece::Para(Kind::Item { .. }, _)) = pieces.peek() {
                    if let Some(Piece::Para(
                        Kind::Item {
                            level,
                            ordered,
                            number,
                        },
                        inlines,
                    )) = pieces.next()
                    {
                        items.push((level, ordered, number, inlines));
                    }
                }
                let items: Vec<ir::ListItem> = items
                    .into_iter()
                    .map(|(level, ordered, number, content)| ir::ListItem {
                        level,
                        ordered,
                        number,
                        content,
                    })
                    .collect();
                blocks.extend(ir::build_lists(&items));
            }
        }
    }
    blocks
}

/// A table cell holds one run of text: paragraphs become line breaks.
fn cell_inlines(blocks: Vec<Block>) -> Vec<Inline> {
    let mut out = Vec::new();
    for block in blocks {
        if !out.is_empty() {
            out.push(Inline::Break);
        }
        match block {
            Block::Paragraph(i) | Block::Heading(_, i) => out.extend(i),
            Block::Code(c) => out.push(Inline::Text {
                text: c,
                style: Style {
                    code: true,
                    ..Style::default()
                },
                link: None,
            }),
            Block::List { items, start } => {
                for (n, item) in items.into_iter().enumerate() {
                    if n > 0 {
                        out.push(Inline::Break);
                    }
                    out.push(ir::text(match start {
                        Some(s) => format!("{}. ", s + n as u64),
                        None => "• ".into(),
                    }));
                    out.extend(cell_inlines(item));
                }
            }
            Block::Quote(inner) => out.extend(cell_inlines(inner)),
            Block::Table(t) => {
                for row in t.rows {
                    let cells: Vec<String> = row.iter().map(|c| ir::plain(c)).collect();
                    out.push(ir::text(cells.join(" | ")));
                    out.push(Inline::Break);
                }
            }
            Block::Rule => {}
        }
    }
    ir::normalize(out)
}

// ---------- writing ----------

/// Width of the text area of an A4 page with 2.5 cm margins, in twentieths of a point.
const TEXT_WIDTH_TWIPS: u32 = 9071;
/// The same in EMUs, the unit of drawing sizes.
const TEXT_WIDTH_EMU: u64 = 5_760_720;
const MAX_IMAGE_HEIGHT_EMU: u64 = 7_920_000;

struct Writer {
    body: String,
    rels: Vec<String>,
    media: Vec<(String, Vec<u8>)>,
    /// Ordered list instances: (level, first number).
    ordered: Vec<(usize, u64)>,
    links: HashMap<String, String>,
    images: HashMap<*const ImageData, (String, String)>,
    next_rel: usize,
    next_drawing: usize,
}

pub fn write(blocks: &[Block]) -> Result<Vec<u8>> {
    let mut w = Writer {
        body: String::new(),
        rels: Vec::new(),
        media: Vec::new(),
        ordered: Vec::new(),
        links: HashMap::new(),
        images: HashMap::new(),
        next_rel: 10,
        next_drawing: 1,
    };
    w.blocks(blocks, 0, false);
    if blocks.is_empty() || matches!(blocks.last(), Some(Block::Table(_))) {
        w.body.push_str("<w:p/>");
    }
    let title = ir::title(blocks).unwrap_or_default();

    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <w:document xmlns:w=\"{W}\" xmlns:r=\"{R}\" xmlns:wp=\"{WP}\" xmlns:a=\"{A}\" xmlns:pic=\"{PIC}\">\
         <w:body>{}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
         <w:pgMar w:top=\"1418\" w:right=\"1418\" w:bottom=\"1418\" w:left=\"1418\" w:header=\"709\" w:footer=\"709\" w:gutter=\"0\"/>\
         </w:sectPr></w:body></w:document>",
        w.body
    );
    let numbering = numbering(&w.ordered);
    package_with(document, w.rels.concat(), w.media, &title, numbering)
}

/// A Word package from its main document, the relationships it adds after `rId9`, media
/// parts and a title.
pub(crate) fn package(
    document: String,
    rels: String,
    media: Vec<(String, Vec<u8>)>,
    title: &str,
) -> Result<Vec<u8>> {
    package_with(document, rels, media, title, numbering(&[]))
}

fn package_with(
    document: String,
    extra_rels: String,
    media: Vec<(String, Vec<u8>)>,
    title: &str,
    numbering: String,
) -> Result<Vec<u8>> {
    let rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{PR}\">\
         <Relationship Id=\"rId1\" Type=\"{R}/styles\" Target=\"styles.xml\"/>\
         <Relationship Id=\"rId2\" Type=\"{R}/numbering\" Target=\"numbering.xml\"/>\
         <Relationship Id=\"rId3\" Type=\"{R}/settings\" Target=\"settings.xml\"/>{extra_rels}</Relationships>"
    );

    let mut parts = vec![
        (
            "[Content_Types].xml".to_string(),
            content_types().into_bytes(),
        ),
        ("_rels/.rels".to_string(), PACKAGE_RELS.as_bytes().to_vec()),
        (
            "docProps/core.xml".to_string(),
            core_properties(title).into_bytes(),
        ),
        ("word/document.xml".to_string(), document.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_string(),
            rels.into_bytes(),
        ),
        ("word/styles.xml".to_string(), STYLES.as_bytes().to_vec()),
        ("word/numbering.xml".to_string(), numbering.into_bytes()),
        (
            "word/settings.xml".to_string(),
            SETTINGS.as_bytes().to_vec(),
        ),
    ];
    parts.extend(media);
    crate::ooxml::write_package(&parts)
}

impl Writer {
    fn blocks(&mut self, blocks: &[Block], level: usize, quote: bool) {
        for block in blocks {
            match block {
                Block::Heading(n, inlines) => {
                    let style = format!("<w:pStyle w:val=\"Heading{}\"/>", n.clamp(&1, &6));
                    self.paragraph(&style, inlines, false);
                }
                Block::Paragraph(inlines) => {
                    let props = match (quote, level) {
                        (true, _) => "<w:pStyle w:val=\"Quote\"/>".to_string(),
                        (false, 0) => String::new(),
                        (false, l) => format!(
                            "<w:pStyle w:val=\"ListParagraph\"/><w:ind w:left=\"{}\"/>",
                            720 * l
                        ),
                    };
                    self.paragraph(&props, inlines, false);
                }
                Block::List { start, items } => self.list(*start, items, level, quote),
                Block::Quote(inner) => self.blocks(inner, level, true),
                Block::Code(code) => {
                    self.body
                        .push_str("<w:p><w:pPr><w:pStyle w:val=\"SourceCode\"/></w:pPr>");
                    for (i, line) in code.split('\n').enumerate() {
                        self.body.push_str("<w:r>");
                        if i > 0 {
                            self.body.push_str("<w:br/>");
                        }
                        push_text(&mut self.body, line);
                        self.body.push_str("</w:r>");
                    }
                    self.body.push_str("</w:p>");
                }
                Block::Table(table) => self.table(table),
                Block::Rule => self.body.push_str(
                    "<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"A6A6A6\"/></w:pBdr></w:pPr></w:p>",
                ),
            }
        }
    }

    fn list(&mut self, start: Option<u64>, items: &[Vec<Block>], level: usize, quote: bool) {
        let num_id = match start {
            None => 1,
            Some(first) => {
                self.ordered.push((level.min(8), first));
                self.ordered.len() + 1
            }
        };
        for item in items {
            let mut numbered = false;
            for block in item {
                match block {
                    Block::Paragraph(inlines) if !numbered => {
                        let props = format!(
                            "<w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>",
                            level.min(8)
                        );
                        self.paragraph(&props, inlines, false);
                        numbered = true;
                    }
                    Block::List { start, items } => self.list(*start, items, level + 1, quote),
                    other => {
                        if !numbered {
                            // An item that starts with something else still gets its number.
                            let props = format!(
                                "<w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>",
                                level.min(8)
                            );
                            self.paragraph(&props, &[], false);
                            numbered = true;
                        }
                        self.blocks(std::slice::from_ref(other), level + 1, quote);
                    }
                }
            }
            if item.is_empty() {
                let props = format!(
                    "<w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>",
                    level.min(8)
                );
                self.paragraph(&props, &[], false);
            }
        }
    }

    fn table(&mut self, table: &Table) {
        let columns = table.columns().max(1);
        let width = TEXT_WIDTH_TWIPS / columns as u32;
        self.body.push_str(
            "<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/><w:tblW w:w=\"5000\" w:type=\"pct\"/>\
             <w:tblLook w:val=\"04A0\" w:firstRow=\"1\" w:lastRow=\"0\" w:firstColumn=\"0\" w:lastColumn=\"0\" w:noHBand=\"0\" w:noVBand=\"1\"/></w:tblPr><w:tblGrid>",
        );
        for _ in 0..columns {
            let _ = write!(self.body, "<w:gridCol w:w=\"{width}\"/>");
        }
        self.body.push_str("</w:tblGrid>");
        for (r, row) in table.rows.iter().enumerate() {
            self.body.push_str("<w:tr>");
            if r == 0 {
                self.body.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            for c in 0..columns {
                let _ = write!(
                    self.body,
                    "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>{}</w:tcPr>",
                    if r == 0 {
                        "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/>"
                    } else {
                        ""
                    }
                );
                let align = match table.align.get(c).copied().unwrap_or_default() {
                    Align::Center => "<w:jc w:val=\"center\"/>",
                    Align::Right => "<w:jc w:val=\"right\"/>",
                    _ => "",
                };
                let props = format!("<w:spacing w:before=\"0\" w:after=\"0\"/>{align}");
                let empty = Vec::new();
                let cell = row.get(c).unwrap_or(&empty);
                self.paragraph(&props, cell, r == 0);
                self.body.push_str("</w:tc>");
            }
            self.body.push_str("</w:tr>");
        }
        self.body.push_str("</w:tbl>");
    }

    fn paragraph(&mut self, props: &str, inlines: &[Inline], bold: bool) {
        self.body.push_str("<w:p>");
        if !props.is_empty() {
            let _ = write!(self.body, "<w:pPr>{props}</w:pPr>");
        }
        let mut i = 0;
        while i < inlines.len() {
            if let Inline::Text {
                link: Some(url), ..
            } = &inlines[i]
            {
                let mut j = i;
                while matches!(&inlines.get(j), Some(Inline::Text { link: Some(u), .. }) if u == url)
                {
                    j += 1;
                }
                let id = self.link(url);
                match id {
                    Some(id) => {
                        let _ = write!(self.body, "<w:hyperlink r:id=\"{id}\">");
                        for inline in &inlines[i..j] {
                            self.inline(inline, bold, true);
                        }
                        self.body.push_str("</w:hyperlink>");
                    }
                    None => {
                        for inline in &inlines[i..j] {
                            self.inline(inline, bold, false);
                        }
                    }
                }
                i = j;
            } else {
                self.inline(&inlines[i], bold, false);
                i += 1;
            }
        }
        self.body.push_str("</w:p>");
    }

    fn inline(&mut self, inline: &Inline, bold: bool, link: bool) {
        match inline {
            Inline::Break => self.body.push_str("<w:r><w:br/></w:r>"),
            Inline::Text { text, style, .. } => {
                self.body.push_str("<w:r>");
                let mut props = String::new();
                if link {
                    props.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
                } else if style.code {
                    props.push_str("<w:rStyle w:val=\"VerbatimChar\"/>");
                }
                if style.bold || bold {
                    props.push_str("<w:b/>");
                }
                if style.italic {
                    props.push_str("<w:i/>");
                }
                if style.strike {
                    props.push_str("<w:strike/>");
                }
                if !props.is_empty() {
                    let _ = write!(self.body, "<w:rPr>{props}</w:rPr>");
                }
                for (n, line) in text.split('\n').enumerate() {
                    if n > 0 {
                        self.body.push_str("<w:br/>");
                    }
                    push_text(&mut self.body, line);
                }
                self.body.push_str("</w:r>");
            }
            Inline::Image(image) => match &image.data {
                Some(data) => self.image(data, &image.alt),
                None if !image.alt.is_empty() => {
                    self.body.push_str("<w:r><w:rPr><w:i/></w:rPr>");
                    push_text(&mut self.body, &format!("[{}]", image.alt));
                    self.body.push_str("</w:r>");
                }
                None => {}
            },
        }
    }

    fn link(&mut self, url: &str) -> Option<String> {
        let external = url.contains(':') && !url.starts_with('#');
        if !external {
            return None;
        }
        if let Some(id) = self.links.get(url) {
            return Some(id.clone());
        }
        let id = format!("rId{}", self.next_rel);
        self.next_rel += 1;
        self.rels.push(format!(
            "<Relationship Id=\"{id}\" Type=\"{R}/hyperlink\" Target=\"{}\" TargetMode=\"External\"/>",
            escape(url)
        ));
        self.links.insert(url.to_string(), id.clone());
        Some(id)
    }

    fn image(&mut self, data: &Rc<ImageData>, alt: &str) {
        let key = Rc::as_ptr(data);
        let (id, name) = match self.images.get(&key) {
            Some(found) => found.clone(),
            None => {
                let n = self.media.len() + 1;
                let name = format!("image{n}.{}", data.kind.extension());
                let id = format!("rId{}", self.next_rel);
                self.next_rel += 1;
                self.rels.push(format!(
                    "<Relationship Id=\"{id}\" Type=\"{R}/image\" Target=\"media/{name}\"/>"
                ));
                self.media
                    .push((format!("word/media/{name}"), data.bytes.clone()));
                self.images.insert(key, (id.clone(), name.clone()));
                (id, name)
            }
        };
        // Pixels at 96 dpi, shrunk to fit the page.
        let mut cx = u64::from(data.width) * 9525;
        let mut cy = u64::from(data.height) * 9525;
        let scale = (TEXT_WIDTH_EMU as f64 / cx as f64)
            .min(MAX_IMAGE_HEIGHT_EMU as f64 / cy as f64)
            .min(1.0);
        cx = (cx as f64 * scale) as u64;
        cy = (cy as f64 * scale) as u64;
        let n = self.next_drawing;
        self.next_drawing += 1;
        let _ = write!(
            self.body,
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
             <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>\
             <wp:docPr id=\"{n}\" name=\"Picture {n}\" descr=\"{alt}\"/>\
             <wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
             <a:graphic><a:graphicData uri=\"{PIC}\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"{name}\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
             <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr>\
             </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>",
            alt = escape(alt)
        );
    }
}

/// Text in runs: tabs become tab elements, spaces are kept.
fn push_text(out: &mut String, text: &str) {
    for (i, piece) in text.split('\t').enumerate() {
        if i > 0 {
            out.push_str("<w:tab/>");
        }
        if !piece.is_empty() {
            let _ = write!(out, "<w:t xml:space=\"preserve\">{}</w:t>", escape(piece));
        }
    }
}

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const PR: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn content_types() -> String {
    let wml = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Default Extension=\"png\" ContentType=\"image/png\"/>\
         <Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>\
         <Default Extension=\"gif\" ContentType=\"image/gif\"/>\
         <Override PartName=\"/word/document.xml\" ContentType=\"{wml}.document.main+xml\"/>\
         <Override PartName=\"/word/styles.xml\" ContentType=\"{wml}.styles+xml\"/>\
         <Override PartName=\"/word/numbering.xml\" ContentType=\"{wml}.numbering+xml\"/>\
         <Override PartName=\"/word/settings.xml\" ContentType=\"{wml}.settings+xml\"/>\
         <Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
         </Types>"
    )
}

const PACKAGE_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
</Relationships>";

pub(crate) fn core_properties(title: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><dc:title>{}</dc:title></cp:coreProperties>",
        escape(title)
    )
}

const SETTINGS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:defaultTabStop w:val=\"720\"/><w:characterSpacingControl w:val=\"doNotCompress\"/>\
<w:compat><w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat>\
</w:settings>";

const STYLES: &str = include_str!("docx_styles.xml");

fn numbering(ordered: &[(usize, u64)]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:numbering xmlns:w=\"{W}\">"
    );
    let bullets = ["•", "◦", "▪"];
    let formats = [("decimal", "."), ("lowerLetter", "."), ("lowerRoman", ".")];
    out.push_str(
        "<w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>",
    );
    for l in 0..9 {
        let _ = write!(
            out,
            "<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"{}\"/>\
             <w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
            bullets[l % 3],
            720 * (l + 1)
        );
    }
    out.push_str("</w:abstractNum>");
    out.push_str(
        "<w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"hybridMultilevel\"/>",
    );
    for l in 0..9 {
        let (format, suffix) = formats[l % 3];
        let _ = write!(
            out,
            "<w:lvl w:ilvl=\"{l}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"%{}{suffix}\"/>\
             <w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
            l + 1,
            720 * (l + 1)
        );
    }
    out.push_str("</w:abstractNum>");
    out.push_str("<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>");
    for (i, (level, start)) in ordered.iter().enumerate() {
        let _ = write!(
            out,
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/>\
             <w:lvlOverride w:ilvl=\"{level}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride></w:num>",
            i + 2
        );
    }
    out.push_str("</w:numbering>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyperlink_fields_give_their_target() {
        assert_eq!(
            hyperlink_target(" HYPERLINK \"https://a.b/c\" \\o \"tip\""),
            Some("https://a.b/c".into())
        );
        assert_eq!(hyperlink_target("PAGE"), None);
    }

    #[test]
    fn written_documents_read_back_the_same() {
        let blocks = ir::from_markdown(
            "# Título\n\nTexto com **negrito**, *itálico* e [link](https://example.com).\n\n\
             - um\n- dois\n  1. dois.um\n  2. dois.dois\n\n5. cinco\n6. seis\n\n> citação\n\n\
             ```\nfn main() {}\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n",
        );
        let docx = write(&blocks).unwrap();
        let back = read(&docx).unwrap();
        assert_eq!(ir::to_markdown(&back), ir::to_markdown(&blocks));
    }

    #[test]
    fn column_alignment_survives() {
        let blocks = ir::from_markdown("| a | n |\n| --- | --: |\n| x | 1 |\n| y | 2 |\n");
        let back = read(&write(&blocks).unwrap()).unwrap();
        assert_eq!(back, blocks);
    }
}
