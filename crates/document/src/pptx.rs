//! PowerPoint presentations (.pptx): read into the document model and written from it.
//!
//! Each slide becomes a section: its title a heading, its text paragraphs and bulleted
//! or numbered lists, then its tables and pictures, with a rule between slides. Writing
//! goes the other way: the document is split into slides at rules or at its headings,
//! and content that does not fit continues on another slide with the same title.

use crate::ir::{self, Align, Block, Image, ImageData, Inline, ListItem, Style, Table};
use crate::ooxml::{attr, escape, event_text, local, reader, Package, Relationships};
use converter_core::{ConvertError, Result};
use quick_xml::events::Event;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

// ---------- reading ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShapeKind {
    Title,
    Subtitle,
    /// A content placeholder: its paragraphs are bullets unless told otherwise.
    Body,
    Text,
}

struct Paragraph {
    align: Align,
    level: u8,
    /// `Some(ordered)` when the paragraph has its own bullet or number.
    bullet: Option<bool>,
    no_bullet: bool,
    start: u64,
    inlines: Vec<Inline>,
}

/// A table being read: its rows, the row and cell being read, and whether that cell is
/// covered by a merged one.
type TableState = (
    Vec<Vec<Vec<Inline>>>,
    Vec<Vec<Inline>>,
    Vec<Vec<Inline>>,
    bool,
);

struct Shape {
    kind: ShapeKind,
    x: i64,
    y: i64,
    paragraphs: Vec<Paragraph>,
    table: Option<Table>,
    image: Option<Image>,
}

pub fn read(input: &[u8]) -> Result<Vec<Block>> {
    let mut package = Package::open(input, "PowerPoint")?;
    let main = "ppt/presentation.xml";
    let presentation = package.required(main)?;
    let rels = package.relationships(main);
    let mut slides = Vec::new();
    let mut r = reader(&presentation);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) if local(e.name().as_ref()) == b"sldId" => {
                if let Some(rel) = attr(&e, "r:id").and_then(|id| rels.get(&id)) {
                    slides.push(rel.target.clone());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let mut blocks = Vec::new();
    let mut images = HashMap::new();
    for (n, path) in slides.iter().enumerate() {
        let Some(xml) = package.text(path) else {
            continue;
        };
        let slide_rels = package.relationships(path);
        let shapes = parse_slide(&xml, &slide_rels, &mut package, &mut images);
        if n > 0 {
            blocks.push(Block::Rule);
        }
        blocks.extend(slide_blocks(shapes));
    }
    if slides.is_empty() {
        return Err(ConvertError::Decode(
            "the presentation has no slides".into(),
        ));
    }
    Ok(blocks)
}

fn parse_slide(
    xml: &str,
    rels: &Relationships,
    package: &mut Package,
    images: &mut HashMap<String, Rc<ImageData>>,
) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let mut shape: Option<Shape> = None;
    let mut paragraph: Option<Paragraph> = None;
    let mut style = Style::default();
    let mut link: Option<String> = None;
    let mut in_text = false;
    let mut in_rpr = false;
    let mut in_xfrm = false;
    let mut in_body = false;
    let mut field_skip = false;
    let mut alt = String::new();
    let mut table: Option<TableState> = None;
    // Alignment of each table cell, by row, and of the cell being read.
    let mut aligns: Vec<Vec<Align>> = Vec::new();
    let mut row_aligns: Vec<Align> = Vec::new();
    let mut cell_align: Option<Align> = None;
    let mut r = reader(xml);
    loop {
        let event = match r.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(e) => e,
        };
        match &event {
            Event::Start(e) => match local(e.name().as_ref()) {
                b"sp" | b"pic" | b"graphicFrame" => {
                    shape = Some(Shape {
                        kind: ShapeKind::Text,
                        x: 0,
                        y: i64::MAX,
                        paragraphs: Vec::new(),
                        table: None,
                        image: None,
                    });
                    alt.clear();
                }
                b"ph" => {
                    if let Some(s) = &mut shape {
                        s.kind = match attr(e, "type").as_deref() {
                            Some("title" | "ctrTitle") => ShapeKind::Title,
                            Some("subTitle") => ShapeKind::Subtitle,
                            Some("body" | "obj") | None => ShapeKind::Body,
                            // Dates, footers and slide numbers repeat on every slide.
                            Some("dt" | "ftr" | "sldNum" | "hdr") => {
                                shape = None;
                                continue;
                            }
                            Some(_) => ShapeKind::Text,
                        };
                    }
                }
                b"cNvPr" => {
                    alt = attr(e, "descr").unwrap_or_default();
                }
                b"xfrm" => in_xfrm = !in_body,
                b"off" if in_xfrm => {
                    if let Some(s) = &mut shape {
                        if s.y == i64::MAX {
                            s.x = attr(e, "x").and_then(|v| v.parse().ok()).unwrap_or(0);
                            s.y = attr(e, "y").and_then(|v| v.parse().ok()).unwrap_or(0);
                        }
                    }
                }
                b"txBody" => {
                    in_body = true;
                    // Placeholders placed by the layout have no position of their own:
                    // content ones sit near the top.
                    if let Some(s) = &mut shape {
                        if s.y == i64::MAX
                            && matches!(s.kind, ShapeKind::Body | ShapeKind::Subtitle)
                        {
                            s.y = 1_400_000;
                        }
                    }
                }
                b"tbl" => {
                    table = Some((Vec::new(), Vec::new(), Vec::new(), false));
                    aligns.clear();
                }
                b"tc" => {
                    if let Some(t) = &mut table {
                        t.2.clear();
                        t.3 = attr(e, "hMerge").is_some() || attr(e, "vMerge").is_some();
                    }
                }
                b"p" if in_body => {
                    paragraph = Some(Paragraph {
                        align: Align::Left,
                        level: 0,
                        bullet: None,
                        no_bullet: false,
                        start: 1,
                        inlines: Vec::new(),
                    });
                }
                b"pPr" => {
                    if let Some(p) = &mut paragraph {
                        p.level = attr(e, "lvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                        p.align = match attr(e, "algn").as_deref() {
                            Some("ctr") => Align::Center,
                            Some("r") => Align::Right,
                            _ => Align::Left,
                        };
                    }
                }
                b"buNone" => {
                    if let Some(p) = &mut paragraph {
                        p.no_bullet = true;
                    }
                }
                b"buChar" | b"buBlip" => {
                    if let Some(p) = &mut paragraph {
                        p.bullet = Some(false);
                    }
                }
                b"buAutoNum" => {
                    if let Some(p) = &mut paragraph {
                        p.bullet = Some(true);
                        p.start = attr(e, "startAt").and_then(|v| v.parse().ok()).unwrap_or(1);
                    }
                }
                b"r" => {
                    style = Style::default();
                    link = None;
                }
                b"fld" => {
                    style = Style::default();
                    link = None;
                    field_skip = attr(e, "type").is_some_and(|t| t == "slidenum");
                }
                b"rPr" => {
                    in_rpr = true;
                    style.bold = attr(e, "b").is_some_and(|v| v == "1" || v == "true");
                    style.italic = attr(e, "i").is_some_and(|v| v == "1" || v == "true");
                    style.strike = attr(e, "strike").is_some_and(|v| v != "noStrike");
                }
                b"latin" if in_rpr => {
                    style.code = attr(e, "typeface").is_some_and(|f| {
                        let f = f.to_lowercase();
                        ["courier", "consolas", "mono", "menlo"]
                            .iter()
                            .any(|m| f.contains(m))
                    });
                }
                b"hlinkClick" if in_rpr => {
                    link = attr(e, "r:id").and_then(|id| rels.url(&id));
                }
                b"t" => in_text = paragraph.is_some(),
                b"br" => {
                    if let Some(p) = &mut paragraph {
                        p.inlines.push(Inline::Break);
                    }
                }
                b"blip" => {
                    let id = attr(e, "r:embed");
                    let image = id.and_then(|id| {
                        if let Some(found) = images.get(&id) {
                            return Some(found.clone());
                        }
                        let rel = rels.get(&id).filter(|r| !r.external)?;
                        let data = Rc::new(ImageData::sniff(package.bytes(&rel.target)?)?);
                        images.insert(id, data.clone());
                        Some(data)
                    });
                    if let (Some(s), Some(data)) = (&mut shape, image) {
                        if s.image.is_none() && s.paragraphs.is_empty() {
                            s.image = Some(Image {
                                alt: alt.clone(),
                                src: String::new(),
                                data: Some(data),
                            });
                        }
                    }
                }
                _ => {}
            },
            Event::End(e) => match local(e.name().as_ref()) {
                b"sp" | b"pic" | b"graphicFrame" => {
                    if let Some(s) = shape.take() {
                        shapes.push(s);
                    }
                }
                b"xfrm" => in_xfrm = false,
                b"txBody" => in_body = false,
                b"rPr" => in_rpr = false,
                b"t" => in_text = false,
                b"fld" => field_skip = false,
                b"p" => {
                    if let Some(p) = paragraph.take() {
                        if let Some(t) = &mut table {
                            cell_align.get_or_insert(p.align);
                            t.2.push(ir::normalize(p.inlines));
                        } else if let Some(s) = &mut shape {
                            s.paragraphs.push(Paragraph {
                                inlines: ir::normalize(p.inlines),
                                ..p
                            });
                        }
                    }
                }
                b"tc" => {
                    if let Some(t) = &mut table {
                        let mut cell = Vec::new();
                        if !t.3 {
                            for (i, p) in t.2.drain(..).enumerate() {
                                if i > 0 {
                                    cell.push(Inline::Break);
                                }
                                cell.extend(p);
                            }
                        }
                        t.1.push(ir::normalize(cell));
                        row_aligns.push(cell_align.take().unwrap_or_default());
                    }
                }
                b"tr" => {
                    if let Some(t) = &mut table {
                        let row = std::mem::take(&mut t.1);
                        t.0.push(row);
                        aligns.push(std::mem::take(&mut row_aligns));
                    }
                }
                b"tbl" => {
                    if let (Some(t), Some(s)) = (table.take(), &mut shape) {
                        let mut parsed = Table {
                            align: Vec::new(),
                            rows: t.0,
                        };
                        parsed.align_from_cells(&aligns);
                        s.table = Some(parsed);
                    }
                }
                _ => {}
            },
            _ => {
                if in_text && !field_skip {
                    if let (Some(text), Some(p)) = (event_text(&event), &mut paragraph) {
                        p.inlines.push(Inline::Text {
                            text,
                            style,
                            link: link.clone(),
                        });
                    }
                }
            }
        }
    }
    // Reading order: the title first, then top to bottom and left to right, with shapes
    // a few millimetres apart vertically taken as one row.
    shapes.sort_by_key(|s| (s.kind != ShapeKind::Title, s.y / 228_600, s.x));
    shapes
}

fn slide_blocks(shapes: Vec<Shape>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut titled = false;
    for shape in shapes {
        if let Some(mut table) = shape.table {
            if table
                .rows
                .iter()
                .any(|r| r.iter().any(|c| !ir::is_blank(c)))
            {
                unbold_header(&mut table);
                blocks.push(Block::Table(table));
            }
            continue;
        }
        if let Some(image) = shape.image {
            blocks.push(Block::Paragraph(vec![Inline::Image(image)]));
            continue;
        }
        match shape.kind {
            ShapeKind::Title if !titled => {
                let mut inlines = Vec::new();
                for p in &shape.paragraphs {
                    if !inlines.is_empty() && !ir::is_blank(&p.inlines) {
                        inlines.push(ir::text(" "));
                    }
                    inlines.extend(p.inlines.iter().cloned().map(|mut i| {
                        if let Inline::Text { style, .. } = &mut i {
                            *style = Style::default();
                        }
                        if matches!(i, Inline::Break) {
                            i = ir::text(" ");
                        }
                        i
                    }));
                }
                let inlines = ir::normalize(inlines);
                if !ir::is_blank(&inlines) {
                    blocks.push(Block::Heading(1, inlines));
                    titled = true;
                }
            }
            kind => {
                let mut items: Vec<ListItem> = Vec::new();
                let flush = |items: &mut Vec<ListItem>, blocks: &mut Vec<Block>| {
                    if !items.is_empty() {
                        blocks.extend(ir::build_lists(items));
                        items.clear();
                    }
                };
                // Paragraphs set wholly in a code font are lines of one code block.
                let mut code: Vec<String> = Vec::new();
                let flush_code = |code: &mut Vec<String>, blocks: &mut Vec<Block>| {
                    while code.last().is_some_and(String::is_empty) {
                        code.pop();
                    }
                    if !code.is_empty() {
                        blocks.push(Block::Code(code.join("\n")));
                        code.clear();
                    }
                };
                for p in shape.paragraphs {
                    let is_code = p.bullet.is_none()
                        && !ir::is_blank(&p.inlines)
                        && p.inlines.iter().all(|i| match i {
                            Inline::Text { text, style, .. } => {
                                style.code || text.trim().is_empty()
                            }
                            Inline::Break => true,
                            Inline::Image(_) => false,
                        });
                    if is_code {
                        flush(&mut items, &mut blocks);
                        code.push(ir::plain(&p.inlines));
                        continue;
                    }
                    if ir::is_blank(&p.inlines) {
                        if !code.is_empty() {
                            code.push(String::new());
                        }
                        continue;
                    }
                    flush_code(&mut code, &mut blocks);
                    let bullet = match (p.bullet, p.no_bullet, kind) {
                        (_, true, _) => None,
                        (Some(ordered), _, _) => Some(ordered),
                        (None, _, ShapeKind::Body) => Some(false),
                        _ => None,
                    };
                    match bullet {
                        Some(ordered) => {
                            let number = if ordered {
                                // Numbers count up from the start within one run of items.
                                let before = items
                                    .iter()
                                    .rev()
                                    .take_while(|i| i.level >= p.level)
                                    .filter(|i| i.level == p.level && i.ordered)
                                    .count() as u64;
                                p.start + before
                            } else {
                                1
                            };
                            items.push(ListItem {
                                level: p.level,
                                ordered,
                                number,
                                content: p.inlines,
                            });
                        }
                        None => {
                            flush(&mut items, &mut blocks);
                            blocks.push(Block::Paragraph(p.inlines));
                        }
                    }
                }
                flush_code(&mut code, &mut blocks);
                flush(&mut items, &mut blocks);
            }
        }
    }
    blocks
}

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

// ---------- writing ----------

const SLIDE_W: i64 = 12_192_000;
const SLIDE_H: i64 = 6_858_000;
const MARGIN: i64 = 457_200;
const TITLE_Y: i64 = 365_760;
const TITLE_H: i64 = 1_005_840;
const BODY_Y: i64 = TITLE_Y + TITLE_H + 91_440;
const BODY_W: i64 = SLIDE_W - 2 * MARGIN;
const BODY_H: i64 = SLIDE_H - BODY_Y - 365_760;
/// One point in EMUs.
const PT: i64 = 12_700;

/// Something placed on a slide body, with its estimated height.
enum Element {
    /// Paragraph XML and the height it takes.
    Text(String, i64),
    Table(Table, Vec<i64>),
    Image(Rc<ImageData>, String),
}

struct Slide {
    title: Vec<Inline>,
    elements: Vec<Element>,
}

struct Writer {
    /// Relationship lines of the slide being written.
    rels: Vec<String>,
    links: HashMap<String, String>,
    media: Vec<(String, Vec<u8>)>,
    media_names: HashMap<*const ImageData, String>,
}

pub fn write(blocks: &[Block]) -> Result<Vec<u8>> {
    let sections = sections(blocks);
    let mut slides: Vec<Slide> = Vec::new();
    let mut w = Writer {
        rels: Vec::new(),
        links: HashMap::new(),
        media: Vec::new(),
        media_names: HashMap::new(),
    };
    for (title, body) in sections {
        let mut elements = Vec::new();
        for block in &body {
            layout_block(block, 0, false, &mut elements);
        }
        paginate(title, elements, &mut slides);
    }
    if slides.is_empty() {
        slides.push(Slide {
            title: Vec::new(),
            elements: Vec::new(),
        });
    }

    let mut written = Vec::with_capacity(slides.len());
    for slide in &slides {
        w.rels = vec![format!(
            "<Relationship Id=\"rId1\" Type=\"{R}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>"
        )];
        w.links.clear();
        let xml = w.slide(slide);
        written.push((xml, w.rels.concat()));
    }
    let title = ir::title(blocks).unwrap_or_default();
    package(written, w.media, (SLIDE_W, SLIDE_H), &title)
}

/// A presentation package from slides (their XML and the relationships after the
/// layout's, `rId1`), media parts, the slide size in EMU and a title.
pub(crate) fn package(
    slides: Vec<(String, String)>,
    media: Vec<(String, Vec<u8>)>,
    size: (i64, i64),
    title: &str,
) -> Result<Vec<u8>> {
    let (slide_w, slide_h) = size;
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut slide_list = String::new();
    let mut presentation_rels = String::new();
    let count = slides.len();
    for (i, (xml, rels)) in slides.into_iter().enumerate() {
        let n = i + 1;
        let rels = format!("{XML_HEAD}<Relationships xmlns=\"{PR}\">{rels}</Relationships>");
        parts.push((format!("ppt/slides/slide{n}.xml"), xml.into_bytes()));
        parts.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            rels.into_bytes(),
        ));
        let _ = write!(
            slide_list,
            "<p:sldId id=\"{}\" r:id=\"rId{}\"/>",
            255 + n,
            9 + n
        );
        let _ = write!(
            presentation_rels,
            "<Relationship Id=\"rId{}\" Type=\"{R}/slide\" Target=\"slides/slide{n}.xml\"/>",
            9 + n
        );
    }
    parts.push((
        "[Content_Types].xml".into(),
        content_types(count).into_bytes(),
    ));
    parts.push(("_rels/.rels".into(), PACKAGE_RELS.as_bytes().to_vec()));
    parts.push((
        "docProps/core.xml".into(),
        crate::docx::core_properties(title).into_bytes(),
    ));
    parts.push((
        "ppt/presentation.xml".into(),
        format!(
            "{XML_HEAD}<p:presentation xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\" saveSubsetFonts=\"1\">\
             <p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
             <p:sldIdLst>{slide_list}</p:sldIdLst>\
             <p:sldSz cx=\"{slide_w}\" cy=\"{slide_h}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/>\
             </p:presentation>"
        )
        .into_bytes(),
    ));
    parts.push((
        "ppt/_rels/presentation.xml.rels".into(),
        format!(
            "{XML_HEAD}<Relationships xmlns=\"{PR}\">\
             <Relationship Id=\"rId1\" Type=\"{R}/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>\
             <Relationship Id=\"rId2\" Type=\"{R}/theme\" Target=\"theme/theme1.xml\"/>\
             <Relationship Id=\"rId3\" Type=\"{R}/presProps\" Target=\"presProps.xml\"/>\
             <Relationship Id=\"rId4\" Type=\"{R}/viewProps\" Target=\"viewProps.xml\"/>\
             <Relationship Id=\"rId5\" Type=\"{R}/tableStyles\" Target=\"tableStyles.xml\"/>\
             {presentation_rels}</Relationships>"
        )
        .into_bytes(),
    ));
    parts.push((
        "ppt/presProps.xml".into(),
        format!("{XML_HEAD}<p:presentationPr xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"/>")
            .into_bytes(),
    ));
    parts.push((
        "ppt/viewProps.xml".into(),
        format!(
            "{XML_HEAD}<p:viewPr xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\">\
             <p:normalViewPr><p:restoredLeft sz=\"15620\"/><p:restoredTop sz=\"94660\"/></p:normalViewPr>\
             <p:gridSpacing cx=\"76200\" cy=\"76200\"/></p:viewPr>"
        )
        .into_bytes(),
    ));
    parts.push((
        "ppt/tableStyles.xml".into(),
        format!(
            "{XML_HEAD}<a:tblStyleLst xmlns:a=\"{A}\" def=\"{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}\"/>"
        )
        .into_bytes(),
    ));
    parts.push((
        "ppt/slideMasters/slideMaster1.xml".into(),
        master().into_bytes(),
    ));
    parts.push((
        "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
        format!(
            "{XML_HEAD}<Relationships xmlns=\"{PR}\">\
             <Relationship Id=\"rId1\" Type=\"{R}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>\
             <Relationship Id=\"rId2\" Type=\"{R}/theme\" Target=\"../theme/theme1.xml\"/>\
             </Relationships>"
        )
        .into_bytes(),
    ));
    parts.push((
        "ppt/slideLayouts/slideLayout1.xml".into(),
        layout().into_bytes(),
    ));
    parts.push((
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(),
        format!(
            "{XML_HEAD}<Relationships xmlns=\"{PR}\">\
             <Relationship Id=\"rId1\" Type=\"{R}/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/>\
             </Relationships>"
        )
        .into_bytes(),
    ));
    parts.push((
        "ppt/theme/theme1.xml".into(),
        include_str!("pptx_theme.xml").as_bytes().to_vec(),
    ));
    parts.extend(media);
    crate::ooxml::write_package(&parts)
}

/// Splits a document into slides at its rules and before each heading of the top level
/// (the second level when a single top heading is the title).
fn sections(blocks: &[Block]) -> Vec<(Vec<Inline>, Vec<Block>)> {
    let levels: Vec<u8> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading(l, _) => Some(*l),
            _ => None,
        })
        .collect();
    let split = levels.iter().min().map(|&top| {
        let tops = levels.iter().filter(|l| **l == top).count();
        if tops == 1 && levels.iter().any(|l| *l == top + 1) {
            top + 1
        } else {
            top
        }
    });
    let mut chunks: Vec<Vec<Block>> = vec![Vec::new()];
    for block in blocks {
        match block {
            Block::Rule => chunks.push(Vec::new()),
            Block::Heading(l, _)
                if split.is_some_and(|s| *l <= s) && !chunks.last().unwrap().is_empty() =>
            {
                chunks.push(vec![block.clone()]);
            }
            _ => chunks.last_mut().unwrap().push(block.clone()),
        }
    }
    chunks
        .into_iter()
        .filter(|c| !c.is_empty())
        .map(|mut chunk| {
            let title = match chunk.first() {
                Some(Block::Heading(_, inlines)) => {
                    let t = inlines.clone();
                    chunk.remove(0);
                    t
                }
                _ => Vec::new(),
            };
            (title, chunk)
        })
        .collect()
}

/// Body text size in points, and the slide's average character width relative to it.
const BODY_PT: i64 = 20;
const CODE_PT: i64 = 14;

/// Estimated lines a paragraph takes in a box `width` EMUs wide.
fn lines(text: &str, size_pt: i64, width: i64) -> i64 {
    let per_line = ((width as f64) / (size_pt as f64 * PT as f64 * 0.5)).max(8.0);
    text.split('\n')
        .map(|l| ((l.chars().count() as f64) / per_line).ceil().max(1.0) as i64)
        .sum()
}

fn layout_block(block: &Block, level: u8, quote: bool, out: &mut Vec<Element>) {
    let base = Style {
        italic: quote,
        ..Style::default()
    };
    let color = quote.then_some("595959");
    match block {
        Block::Heading(_, inlines) => {
            let runs = runs_xml(inlines, BODY_PT + 4, Style { bold: true, ..base }, color);
            let h = lines(&ir::plain(inlines), BODY_PT + 4, BODY_W) * (BODY_PT + 4) * PT * 6 / 5
                + 8 * PT;
            out.push(Element::Text(
                format!("<a:p><a:pPr><a:spcBef><a:spcPts val=\"800\"/></a:spcBef><a:buNone/></a:pPr>{runs}</a:p>"),
                h,
            ));
        }
        Block::Paragraph(inlines) => {
            // Pictures are placed on their own; the text around them stays a paragraph.
            let (images, text): (Vec<&Inline>, Vec<&Inline>) = inlines
                .iter()
                .partition(|i| matches!(i, Inline::Image(Image { data: Some(_), .. })));
            let text: Vec<Inline> = text.into_iter().cloned().collect();
            if !ir::is_blank(&text) {
                let indent = i64::from(level) * 457_200;
                let runs = runs_xml(&text, BODY_PT, base, color);
                let h = lines(&ir::plain(&text), BODY_PT, BODY_W - indent) * BODY_PT * PT * 6 / 5
                    + 6 * PT;
                out.push(Element::Text(
                    format!(
                        "<a:p><a:pPr marL=\"{indent}\" indent=\"0\"><a:spcBef><a:spcPts val=\"600\"/></a:spcBef><a:buNone/></a:pPr>{runs}</a:p>"
                    ),
                    h,
                ));
            }
            for image in images {
                if let Inline::Image(Image {
                    data: Some(data),
                    alt,
                    ..
                }) = image
                {
                    out.push(Element::Image(data.clone(), alt.clone()));
                }
            }
        }
        Block::List { start, items } => {
            for item in items {
                let mut first = true;
                for block in item {
                    match block {
                        Block::Paragraph(inlines) if first => {
                            let indent = 342_900 + i64::from(level) * 457_200;
                            let bullet = match start {
                                // Numbers count up from `startAt` along the list.
                                Some(s) => format!(
                                    "<a:buFont typeface=\"+mj-lt\"/><a:buAutoNum type=\"arabicPeriod\" startAt=\"{s}\"/>"
                                ),
                                None => "<a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/>".into(),
                            };
                            let runs = runs_xml(inlines, BODY_PT, base, color);
                            let h = lines(&ir::plain(inlines), BODY_PT, BODY_W - indent)
                                * BODY_PT
                                * PT
                                * 6
                                / 5
                                + 4 * PT;
                            out.push(Element::Text(
                                format!(
                                    "<a:p><a:pPr marL=\"{indent}\" lvl=\"{}\" indent=\"-342900\"><a:spcBef><a:spcPts val=\"400\"/></a:spcBef>{bullet}</a:pPr>{runs}</a:p>",
                                    level.min(8)
                                ),
                                h,
                            ));
                            first = false;
                        }
                        Block::List { .. } => layout_block(block, level + 1, quote, out),
                        other => {
                            first = false;
                            layout_block(other, level + 1, quote, out);
                        }
                    }
                }
            }
        }
        Block::Quote(inner) => {
            for b in inner {
                layout_block(b, level + 1, true, out);
            }
        }
        Block::Code(code) => {
            let indent = i64::from(level) * 457_200;
            let mut xml = String::new();
            for line in code.split('\n') {
                let _ = write!(
                    xml,
                    "<a:p><a:pPr marL=\"{indent}\" indent=\"0\"><a:buNone/></a:pPr><a:r><a:rPr lang=\"en-US\" sz=\"{}\" dirty=\"0\"><a:latin typeface=\"Courier New\"/></a:rPr><a:t>{}</a:t></a:r></a:p>",
                    CODE_PT * 100,
                    escape(line)
                );
            }
            let h = lines(code, CODE_PT, BODY_W - indent) * CODE_PT * PT * 6 / 5 + 6 * PT;
            out.push(Element::Text(xml, h));
        }
        Block::Table(table) => {
            let heights = table
                .rows
                .iter()
                .map(|row| row_height(row, table.columns().max(1)))
                .collect();
            out.push(Element::Table(table.clone(), heights));
        }
        Block::Rule => {}
    }
}

const TABLE_PT: i64 = 14;

fn row_height(row: &[Vec<Inline>], columns: usize) -> i64 {
    let width = BODY_W / columns as i64;
    let lines = row
        .iter()
        .map(|c| lines(&ir::plain(c), TABLE_PT, width - 182_880))
        .max()
        .unwrap_or(1);
    lines * TABLE_PT * PT * 6 / 5 + 91_440
}

/// Places elements on slides, starting another slide with the same title when the body
/// is full. Long tables are split between rows, with their header repeated.
fn paginate(title: Vec<Inline>, elements: Vec<Element>, slides: &mut Vec<Slide>) {
    let mut current = Slide {
        title: title.clone(),
        elements: Vec::new(),
    };
    let mut used = 0;
    for element in elements {
        match element {
            Element::Text(xml, h) => {
                if used + h > BODY_H && used > 0 {
                    slides.push(std::mem::replace(
                        &mut current,
                        Slide {
                            title: title.clone(),
                            elements: Vec::new(),
                        },
                    ));
                    used = 0;
                }
                used += h;
                current.elements.push(Element::Text(xml, h));
            }
            Element::Image(data, alt) => {
                // A picture needs a fair share of the slide, or it goes on the next one.
                if used > BODY_H / 2 {
                    slides.push(std::mem::replace(
                        &mut current,
                        Slide {
                            title: title.clone(),
                            elements: Vec::new(),
                        },
                    ));
                }
                // Whatever follows a picture goes on the next slide.
                used = BODY_H;
                current.elements.push(Element::Image(data, alt));
            }
            Element::Table(table, heights) => {
                let header = table.rows.first().cloned().unwrap_or_default();
                let header_h = heights.first().copied().unwrap_or(0);
                let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
                let mut row_heights: Vec<i64> = Vec::new();
                let mut h = 0;
                for (i, row) in table.rows.iter().enumerate().skip(1) {
                    let rh = heights[i];
                    if used + header_h + h + rh > BODY_H && (!rows.is_empty() || used > 0) {
                        if !rows.is_empty() {
                            let mut part = vec![header.clone()];
                            part.append(&mut rows);
                            current.elements.push(Element::Table(
                                Table {
                                    align: table.align.clone(),
                                    rows: part,
                                },
                                std::mem::take(&mut row_heights),
                            ));
                        }
                        slides.push(std::mem::replace(
                            &mut current,
                            Slide {
                                title: title.clone(),
                                elements: Vec::new(),
                            },
                        ));
                        used = 0;
                        h = 0;
                    }
                    rows.push(row.clone());
                    row_heights.push(rh);
                    h += rh;
                }
                let mut part = vec![header];
                part.append(&mut rows);
                used += header_h + h + 12 * PT;
                current.elements.push(Element::Table(
                    Table {
                        align: table.align.clone(),
                        rows: part,
                    },
                    Vec::new(),
                ));
            }
        }
    }
    slides.push(current);
}

fn run_props(size: i64, style: Style, color: Option<&str>, extra: &str) -> String {
    let mut attrs = format!("lang=\"en-US\" sz=\"{}\"", size * 100);
    if style.bold {
        attrs.push_str(" b=\"1\"");
    }
    if style.italic {
        attrs.push_str(" i=\"1\"");
    }
    if style.strike {
        attrs.push_str(" strike=\"sngStrike\"");
    }
    // Every run names its font: some readers carry a code font over to the next run.
    let latin = if style.code {
        "<a:latin typeface=\"Courier New\"/>"
    } else {
        "<a:latin typeface=\"+mn-lt\"/>"
    };
    let fill = color
        .map(|c| format!("<a:solidFill><a:srgbClr val=\"{c}\"/></a:solidFill>"))
        .unwrap_or_default();
    format!("<a:rPr {attrs} dirty=\"0\">{fill}{latin}{extra}</a:rPr>")
}

/// Runs for some inlines. Link targets are written as `{link:URL}` and replaced by a
/// relationship of the slide when it is written.
fn runs_xml(inlines: &[Inline], size: i64, base: Style, color: Option<&str>) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, style, link } => {
                let style = Style {
                    bold: style.bold || base.bold,
                    italic: style.italic || base.italic,
                    ..*style
                };
                let extra = link
                    .as_ref()
                    .filter(|u| u.contains(':') && !u.starts_with('#'))
                    .map(|u| {
                        format!(
                            "<a:hlinkClick r:id=\"{{link:{}}}\"/>",
                            escape(u).replace('}', "%7D")
                        )
                    })
                    .unwrap_or_default();
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        let _ = write!(out, "<a:br>{}</a:br>", run_props(size, style, color, ""));
                    }
                    if !line.is_empty() {
                        let _ = write!(
                            out,
                            "<a:r>{}<a:t>{}</a:t></a:r>",
                            run_props(size, style, color, &extra),
                            escape(line)
                        );
                    }
                }
            }
            Inline::Break => {
                let _ = write!(out, "<a:br>{}</a:br>", run_props(size, base, color, ""));
            }
            Inline::Image(image) => {
                if image.data.is_none() && !image.alt.is_empty() {
                    let _ = write!(
                        out,
                        "<a:r>{}<a:t>[{}]</a:t></a:r>",
                        run_props(
                            size,
                            Style {
                                italic: true,
                                ..base
                            },
                            color,
                            ""
                        ),
                        escape(&image.alt)
                    );
                }
            }
        }
    }
    if out.is_empty() {
        let _ = write!(
            out,
            "<a:endParaRPr lang=\"en-US\" sz=\"{}\" dirty=\"0\"/>",
            size * 100
        );
    }
    out
}

impl Writer {
    fn slide(&mut self, slide: &Slide) -> String {
        let mut shapes = String::new();
        let mut id = 2;
        if !ir::is_blank(&slide.title) {
            let runs = runs_xml(&slide.title, 32, Style::default(), None);
            let _ = write!(
                shapes,
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Title {id}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr>\
                 <p:spPr><a:xfrm><a:off x=\"{MARGIN}\" y=\"{TITLE_Y}\"/><a:ext cx=\"{BODY_W}\" cy=\"{TITLE_H}\"/></a:xfrm></p:spPr>\
                 <p:txBody><a:bodyPr anchor=\"b\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p>{runs}</a:p></p:txBody></p:sp>"
            );
            id += 1;
        }
        let mut y = BODY_Y;
        let mut text = String::new();
        let mut text_h = 0;
        let flush_text = |shapes: &mut String,
                          text: &mut String,
                          text_h: &mut i64,
                          y: &mut i64,
                          id: &mut usize| {
            if text.is_empty() {
                return;
            }
            let h = (*text_h).min(SLIDE_H - *y - 182_880).max(PT * 30);
            let _ = write!(
                shapes,
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Text {id}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr>\
                 <p:spPr><a:xfrm><a:off x=\"{MARGIN}\" y=\"{y}\"/><a:ext cx=\"{BODY_W}\" cy=\"{h}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>\
                 <p:txBody><a:bodyPr wrap=\"square\" lIns=\"91440\" tIns=\"45720\" rIns=\"91440\" bIns=\"45720\"><a:normAutofit/></a:bodyPr><a:lstStyle/>{text}</p:txBody></p:sp>",
                y = *y
            );
            *y += h;
            *id += 1;
            text.clear();
            *text_h = 0;
        };
        for element in &slide.elements {
            match element {
                Element::Text(xml, h) => {
                    text.push_str(xml);
                    text_h += h;
                }
                Element::Table(table, _) => {
                    flush_text(&mut shapes, &mut text, &mut text_h, &mut y, &mut id);
                    let h = self.table(&mut shapes, table, y, id);
                    y += h + 12 * PT;
                    id += 1;
                }
                Element::Image(data, alt) => {
                    flush_text(&mut shapes, &mut text, &mut text_h, &mut y, &mut id);
                    let h = self.picture(&mut shapes, data, alt, y, id);
                    y += h;
                    id += 1;
                }
            }
        }
        flush_text(&mut shapes, &mut text, &mut text_h, &mut y, &mut id);
        let shapes = self.resolve_links(shapes);
        format!(
            "{XML_HEAD}<p:sld xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:cSld><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld>\
             <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
        )
    }

    /// Replaces the `{link:URL}` placeholders with relationships of the slide.
    fn resolve_links(&mut self, xml: String) -> String {
        let mut out = String::with_capacity(xml.len());
        let mut rest = xml.as_str();
        while let Some(start) = rest.find("{link:") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 6..];
            let end = after.find('}').unwrap_or(after.len());
            let url = &after[..end];
            let id = match self.links.get(url) {
                Some(id) => id.clone(),
                None => {
                    let id = format!("rId{}", self.rels.len() + 1);
                    self.rels.push(format!(
                        "<Relationship Id=\"{id}\" Type=\"{R}/hyperlink\" Target=\"{url}\" TargetMode=\"External\"/>"
                    ));
                    self.links.insert(url.to_string(), id.clone());
                    id
                }
            };
            out.push_str(&id);
            rest = &after[(end + 1).min(after.len())..];
        }
        out.push_str(rest);
        out
    }

    fn table(&mut self, shapes: &mut String, table: &Table, y: i64, id: usize) -> i64 {
        let columns = table.columns().max(1);
        let col_w = BODY_W / columns as i64;
        let mut rows_xml = String::new();
        let mut total = 0;
        for (r, row) in table.rows.iter().enumerate() {
            let h = row_height(row, columns);
            total += h;
            let _ = write!(rows_xml, "<a:tr h=\"{h}\">");
            for c in 0..columns {
                let empty = Vec::new();
                let cell = row.get(c).unwrap_or(&empty);
                let align = match table.align.get(c).copied().unwrap_or_default() {
                    Align::Center => " algn=\"ctr\"",
                    Align::Right => " algn=\"r\"",
                    _ => "",
                };
                let runs = runs_xml(
                    cell,
                    TABLE_PT,
                    Style {
                        bold: r == 0,
                        ..Style::default()
                    },
                    None,
                );
                let line = |side: &str| {
                    format!("<a:{side} w=\"9525\"><a:solidFill><a:srgbClr val=\"A6A6A6\"/></a:solidFill></a:{side}>")
                };
                let fill = if r == 0 { "F2F2F2" } else { "FFFFFF" };
                let _ = write!(
                    rows_xml,
                    "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr{align}/>{runs}</a:p></a:txBody>\
                     <a:tcPr marL=\"91440\" marR=\"91440\" marT=\"45720\" marB=\"45720\">{}{}{}{}<a:solidFill><a:srgbClr val=\"{fill}\"/></a:solidFill></a:tcPr></a:tc>",
                    line("lnL"),
                    line("lnR"),
                    line("lnT"),
                    line("lnB")
                );
            }
            rows_xml.push_str("</a:tr>");
        }
        let mut grid = String::new();
        for _ in 0..columns {
            let _ = write!(grid, "<a:gridCol w=\"{col_w}\"/>");
        }
        let _ = write!(
            shapes,
            "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"Table {id}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>\
             <p:xfrm><a:off x=\"{MARGIN}\" y=\"{y}\"/><a:ext cx=\"{}\" cy=\"{total}\"/></p:xfrm>\
             <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr firstRow=\"1\" bandRow=\"1\"/>\
             <a:tblGrid>{grid}</a:tblGrid>{rows_xml}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
            col_w * columns as i64
        );
        total
    }

    fn picture(
        &mut self,
        shapes: &mut String,
        data: &Rc<ImageData>,
        alt: &str,
        y: i64,
        id: usize,
    ) -> i64 {
        let key = Rc::as_ptr(data);
        let name = match self.media_names.get(&key) {
            Some(n) => n.clone(),
            None => {
                let name = format!("image{}.{}", self.media.len() + 1, data.kind.extension());
                self.media
                    .push((format!("ppt/media/{name}"), data.bytes.clone()));
                self.media_names.insert(key, name.clone());
                name
            }
        };
        let rid = format!("rId{}", self.rels.len() + 1);
        self.rels.push(format!(
            "<Relationship Id=\"{rid}\" Type=\"{R}/image\" Target=\"../media/{name}\"/>"
        ));
        let room_h = (SLIDE_H - y - 274_320).max(PT * 72);
        let mut cx = i64::from(data.width) * 9525;
        let mut cy = i64::from(data.height) * 9525;
        let scale = (BODY_W as f64 / cx as f64)
            .min(room_h as f64 / cy as f64)
            .min(1.0);
        cx = (cx as f64 * scale) as i64;
        cy = (cy as f64 * scale) as i64;
        let x = (SLIDE_W - cx) / 2;
        let _ = write!(
            shapes,
            "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"Picture {id}\" descr=\"{}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>\
             <p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>\
             <p:spPr><a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
            escape(alt)
        );
        cy
    }
}

const XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const PR: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const GROUP: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
<p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

const PACKAGE_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
</Relationships>";

fn content_types(slides: usize) -> String {
    let pml = "application/vnd.openxmlformats-officedocument.presentationml";
    let mut out = format!(
        "{XML_HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Default Extension=\"png\" ContentType=\"image/png\"/>\
         <Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>\
         <Default Extension=\"gif\" ContentType=\"image/gif\"/>\
         <Override PartName=\"/ppt/presentation.xml\" ContentType=\"{pml}.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"{pml}.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"{pml}.slideLayout+xml\"/>\
         <Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
         <Override PartName=\"/ppt/presProps.xml\" ContentType=\"{pml}.presProps+xml\"/>\
         <Override PartName=\"/ppt/viewProps.xml\" ContentType=\"{pml}.viewProps+xml\"/>\
         <Override PartName=\"/ppt/tableStyles.xml\" ContentType=\"{pml}.tableStyles+xml\"/>\
         <Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>"
    );
    for n in 1..=slides {
        let _ = write!(
            out,
            "<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"{pml}.slide+xml\"/>"
        );
    }
    out.push_str("</Types>");
    out
}

fn placeholders() -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"{MARGIN}\" y=\"{TITLE_Y}\"/><a:ext cx=\"{BODY_W}\" cy=\"{TITLE_H}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>\
         <p:txBody><a:bodyPr anchor=\"b\"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>\
         <p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Content Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"{MARGIN}\" y=\"{BODY_Y}\"/><a:ext cx=\"{BODY_W}\" cy=\"{BODY_H}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>\
         <p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>"
    )
}

fn master() -> String {
    let level = |n: usize, size: u32, bullet: &str| {
        let indent = 228_600 * n;
        format!(
            "<a:lvl{n}pPr marL=\"{}\" indent=\"-228600\" algn=\"l\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\">\
             <a:lnSpc><a:spcPct val=\"90000\"/></a:lnSpc><a:spcBef><a:spcPts val=\"1000\"/></a:spcBef>{bullet}\
             <a:defRPr sz=\"{size}\" kern=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:ea typeface=\"+mn-ea\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:lvl{n}pPr>",
            indent
        )
    };
    let mut body = String::new();
    let mut other = String::new();
    for n in 1..=9 {
        let size = [2800, 2400, 2000, 1800, 1800, 1800, 1800, 1800, 1800][n - 1];
        body.push_str(&level(
            n,
            size,
            "<a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/>",
        ));
        other.push_str(&format!(
            "<a:lvl{n}pPr marL=\"{}\" algn=\"l\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\"><a:defRPr sz=\"1800\" kern=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:ea typeface=\"+mn-ea\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:lvl{n}pPr>",
            457_200 * (n - 1)
        ));
    }
    format!(
        "{XML_HEAD}<p:sldMaster xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg>\
         <p:spTree>{GROUP}{}</p:spTree></p:cSld>\
         <p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
         <p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst>\
         <p:txStyles><p:titleStyle><a:lvl1pPr algn=\"l\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\"><a:lnSpc><a:spcPct val=\"90000\"/></a:lnSpc><a:spcBef><a:spcPct val=\"0\"/></a:spcBef><a:buNone/>\
         <a:defRPr sz=\"4000\" kern=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/><a:ea typeface=\"+mj-ea\"/><a:cs typeface=\"+mj-cs\"/></a:defRPr></a:lvl1pPr></p:titleStyle>\
         <p:bodyStyle>{body}</p:bodyStyle><p:otherStyle>{other}</p:otherStyle></p:txStyles></p:sldMaster>",
        placeholders()
    )
}

fn layout() -> String {
    format!(
        "{XML_HEAD}<p:sldLayout xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\" type=\"obj\" preserve=\"1\">\
         <p:cSld name=\"Title and Content\"><p:spTree>{GROUP}{}</p:spTree></p:cSld>\
         <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>",
        placeholders()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_split_into_slides_at_headings() {
        let blocks = ir::from_markdown("# Deck\n\nintro\n\n## One\n\n- a\n- b\n\n## Two\n\ntext\n");
        let s = sections(&blocks);
        assert_eq!(s.len(), 3);
        assert_eq!(ir::plain(&s[1].0), "One");
    }

    #[test]
    fn written_presentations_read_back() {
        let md = "# Primeiro\n\n- um\n- dois\n  - dois.um\n\n---\n\n# Segundo\n\nTexto **forte** e [link](https://example.com).\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n```\nfn main() {\n\n    x();\n}\n```\n";
        let blocks = ir::from_markdown(md);
        let pptx = write(&blocks).unwrap();
        let back = read(&pptx).unwrap();
        assert_eq!(ir::to_markdown(&back), ir::to_markdown(&blocks));
    }
}
