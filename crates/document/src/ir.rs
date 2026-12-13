//! The document model every rich conversion goes through: headings, paragraphs, lists,
//! quotes, code, tables, images and rules. Readers (Markdown, Word, PowerPoint, PDF, CSV)
//! build it and writers turn it into their format, so each format is written once.
//!
//! Markdown is its text form: [`from_markdown`] and [`to_markdown`] are inverse for what
//! the model holds, which keeps the existing Markdown, HTML and text paths in use.

use crate::text::escape_markdown_line;
use base64::Engine as _;
use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text {
        text: String,
        style: Style,
        link: Option<String>,
    },
    /// A line break inside a paragraph.
    Break,
    Image(Image),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub alt: String,
    /// Where the image came from: a URL, or a `data:` URI when `data` is set.
    pub src: String,
    pub data: Option<Rc<ImageData>>,
}

/// An image carried inside the document. Only formats every writer can embed are kept.
#[derive(Debug, PartialEq)]
pub struct ImageData {
    pub kind: ImageKind,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
}

impl ImageKind {
    pub fn mime(self) -> &'static str {
        match self {
            ImageKind::Png => "image/png",
            ImageKind::Jpeg => "image/jpeg",
            ImageKind::Gif => "image/gif",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ImageKind::Png => "png",
            ImageKind::Jpeg => "jpeg",
            ImageKind::Gif => "gif",
        }
    }
}

impl ImageData {
    /// Recognizes PNG, JPEG and GIF and reads their size from the header.
    pub fn sniff(bytes: Vec<u8>) -> Option<ImageData> {
        let (kind, width, height) = image_size(&bytes)?;
        (width > 0 && height > 0).then_some(ImageData {
            kind,
            bytes,
            width,
            height,
        })
    }

    pub fn data_uri(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.kind.mime(),
            base64::engine::general_purpose::STANDARD.encode(&self.bytes)
        )
    }
}

fn image_size(b: &[u8]) -> Option<(ImageKind, u32, u32)> {
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    if b.starts_with(b"\x89PNG\r\n\x1a\n") && b.get(12..16) == Some(b"IHDR") {
        return Some((ImageKind::Png, be32(16)?, be32(20)?));
    }
    if b.starts_with(b"GIF8") && b.len() >= 10 {
        let w = u16::from_le_bytes([b[6], b[7]]);
        let h = u16::from_le_bytes([b[8], b[9]]);
        return Some((ImageKind::Gif, w.into(), h.into()));
    }
    if b.starts_with(&[0xff, 0xd8]) {
        // Walk the segments up to the first start-of-frame marker.
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xff {
                i += 1;
                continue;
            }
            let marker = b[i + 1];
            if marker == 0xff || marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
                i += if marker == 0xff { 1 } else { 2 };
                continue;
            }
            let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
            let sof = matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
            if sof {
                let h = u16::from_be_bytes([b[i + 5], b[i + 6]]);
                let w = u16::from_be_bytes([b[i + 7], b[i + 8]]);
                return Some((ImageKind::Jpeg, w.into(), h.into()));
            }
            i += 2 + len;
        }
    }
    None
}

/// Decodes a `data:` URI holding a PNG, JPEG or GIF.
pub fn image_from_data_uri(uri: &str) -> Option<ImageData> {
    let rest = uri.trim().strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .ok()?;
    ImageData::sniff(bytes)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub align: Vec<Align>,
    /// The first row is the header.
    pub rows: Vec<Vec<Vec<Inline>>>,
}

impl Table {
    pub fn columns(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    /// Column alignments from the alignment of each cell: a column is aligned when all
    /// its filled body cells agree.
    pub fn align_from_cells(&mut self, cells: &[Vec<Align>]) {
        let columns = self.columns();
        self.align = (0..columns)
            .map(|c| {
                let mut found: Option<Align> = None;
                for (r, row) in self.rows.iter().enumerate().skip(1) {
                    if row.get(c).is_none_or(|cell| is_blank(cell)) {
                        continue;
                    }
                    let a = cells
                        .get(r)
                        .and_then(|row| row.get(c))
                        .copied()
                        .unwrap_or_default();
                    match found {
                        None => found = Some(a),
                        Some(f) if f != a => return Align::None,
                        _ => {}
                    }
                }
                match found {
                    Some(Align::Left) | None => Align::None,
                    Some(a) => a,
                }
            })
            .collect();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Vec<Inline>),
    Paragraph(Vec<Inline>),
    List {
        /// First number of an ordered list; `None` for bullets.
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Quote(Vec<Block>),
    Code(String),
    Table(Table),
    /// A horizontal rule; between slides, a slide break.
    Rule,
}

pub fn text(text: impl Into<String>) -> Inline {
    Inline::Text {
        text: text.into(),
        style: Style::default(),
        link: None,
    }
}

/// The text of some inlines, without formatting; images give their alt text.
pub fn plain(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Break => out.push('\n'),
            Inline::Image(image) => out.push_str(&image.alt),
        }
    }
    out
}

/// Joins neighbouring runs with the same style and link, and drops empty ones.
pub fn normalize(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        if let Inline::Text { text, style, link } = &inline {
            if text.is_empty() {
                continue;
            }
            if let Some(Inline::Text {
                text: prev,
                style: prev_style,
                link: prev_link,
            }) = out.last_mut()
            {
                if prev_style == style && prev_link == link {
                    prev.push_str(text);
                    continue;
                }
            }
        }
        out.push(inline);
    }
    // Line breaks at the edges of a paragraph render as nothing.
    while matches!(out.last(), Some(Inline::Break)) {
        out.pop();
    }
    while matches!(out.first(), Some(Inline::Break)) {
        out.remove(0);
    }
    out
}

/// Whether some inlines show nothing.
pub fn is_blank(inlines: &[Inline]) -> bool {
    inlines.iter().all(|i| match i {
        Inline::Text { text, .. } => text.trim().is_empty(),
        Inline::Break => true,
        Inline::Image(_) => false,
    })
}

/// The first table of a document, looking inside lists and quotes too.
pub fn first_table(blocks: &[Block]) -> Option<&Table> {
    blocks.iter().find_map(|b| match b {
        Block::Table(t) => Some(t),
        Block::Quote(inner) => first_table(inner),
        Block::List { items, .. } => items.iter().find_map(|item| first_table(item)),
        _ => None,
    })
}

/// Text of the first heading, used as the document title.
pub fn title(blocks: &[Block]) -> Option<String> {
    blocks.iter().find_map(|b| match b {
        Block::Heading(_, inlines) => {
            let t = plain(inlines).trim().to_string();
            (!t.is_empty()).then_some(t)
        }
        _ => None,
    })
}

/// A paragraph of a list, as Word and PowerPoint store them: flat, with a level.
pub struct ListItem {
    pub level: u8,
    pub ordered: bool,
    pub number: u64,
    pub content: Vec<Inline>,
}

/// Nested lists from flat list paragraphs. A change between bullets and numbers at the
/// same level starts a new list.
pub fn build_lists(items: &[ListItem]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let level = items[i].level;
        blocks.push(build_list(items, &mut i, level));
    }
    blocks
}

fn build_list(items: &[ListItem], i: &mut usize, level: u8) -> Block {
    let ordered = items[*i].ordered;
    let start = ordered.then_some(items[*i].number);
    let mut out: Vec<Vec<Block>> = Vec::new();
    while *i < items.len() {
        let item = &items[*i];
        if item.level < level {
            break;
        }
        if item.level > level {
            let nested = build_list(items, i, item.level);
            if out.is_empty() {
                out.push(Vec::new());
            }
            out.last_mut().unwrap().push(nested);
            continue;
        }
        if item.ordered != ordered && !out.is_empty() {
            break;
        }
        out.push(if is_blank(&item.content) {
            Vec::new()
        } else {
            vec![Block::Paragraph(item.content.clone())]
        });
        *i += 1;
    }
    Block::List { start, items: out }
}

// ---------- Markdown to the model ----------

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
}

enum Frame {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    List(Option<u64>, Vec<Vec<Block>>),
    Item(Vec<Block>),
}

impl Frame {
    fn blocks(&mut self) -> &mut Vec<Block> {
        match self {
            Frame::Root(b) | Frame::Quote(b) | Frame::Item(b) => b,
            // Loose content directly in a list starts an item.
            Frame::List(_, items) => {
                if items.is_empty() {
                    items.push(Vec::new());
                }
                items.last_mut().unwrap()
            }
        }
    }
}

#[derive(Default)]
struct Inlines {
    out: Vec<Inline>,
    style: Style,
    links: Vec<String>,
    image: Option<(String, String)>,
}

impl Inlines {
    fn push_text(&mut self, text: &str, code: bool) {
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(text);
            return;
        }
        self.out.push(Inline::Text {
            text: text.to_string(),
            style: Style { code, ..self.style },
            link: self.links.last().cloned(),
        });
    }
}

pub fn from_markdown(markdown: &str) -> Vec<Block> {
    let mut stack = vec![Frame::Root(Vec::new())];
    let mut inlines: Option<Inlines> = None;
    let mut heading: Option<u8> = None;
    let mut code: Option<String> = None;
    let mut table: Option<Table> = None;
    let mut row: Vec<Vec<Inline>> = Vec::new();

    for event in Parser::new_ext(markdown, options()) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    flush_tight(&mut inlines, &mut stack);
                    inlines = Some(Inlines::default());
                }
                Tag::TableCell => inlines = Some(Inlines::default()),
                Tag::Heading { level, .. } => {
                    flush_tight(&mut inlines, &mut stack);
                    heading = Some(level as u8);
                    inlines = Some(Inlines::default());
                }
                Tag::BlockQuote(_) => {
                    flush_tight(&mut inlines, &mut stack);
                    stack.push(Frame::Quote(Vec::new()));
                }
                Tag::List(start) => {
                    flush_tight(&mut inlines, &mut stack);
                    stack.push(Frame::List(start, Vec::new()));
                }
                Tag::Item => stack.push(Frame::Item(Vec::new())),
                Tag::CodeBlock(_) => {
                    flush_tight(&mut inlines, &mut stack);
                    code = Some(String::new());
                }
                Tag::Table(align) => {
                    flush_tight(&mut inlines, &mut stack);
                    table = Some(Table {
                        align: align
                            .iter()
                            .map(|a| match a {
                                Alignment::None => Align::None,
                                Alignment::Left => Align::Left,
                                Alignment::Center => Align::Center,
                                Alignment::Right => Align::Right,
                            })
                            .collect(),
                        rows: Vec::new(),
                    })
                }
                Tag::TableHead | Tag::TableRow => row = Vec::new(),
                Tag::Emphasis => style_of(&mut inlines, |s| s.italic = true),
                Tag::Strong => style_of(&mut inlines, |s| s.bold = true),
                Tag::Strikethrough => style_of(&mut inlines, |s| s.strike = true),
                Tag::Link { dest_url, .. } => {
                    if let Some(i) = &mut inlines {
                        i.links.push(dest_url.to_string());
                    }
                }
                Tag::Image { dest_url, .. } => {
                    // An image outside a paragraph (in a list item without one) gets one.
                    let i = inlines.get_or_insert_with(Inlines::default);
                    i.image = Some((dest_url.to_string(), String::new()));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if let Some(i) = inlines.take() {
                        let content = normalize(i.out);
                        if !content.is_empty() {
                            stack
                                .last_mut()
                                .unwrap()
                                .blocks()
                                .push(Block::Paragraph(content));
                        }
                    }
                }
                TagEnd::Heading(_) => {
                    if let Some(i) = inlines.take() {
                        let level = heading.take().unwrap_or(1);
                        stack
                            .last_mut()
                            .unwrap()
                            .blocks()
                            .push(Block::Heading(level, normalize(i.out)));
                    }
                }
                TagEnd::TableCell => {
                    row.push(inlines.take().map(|i| normalize(i.out)).unwrap_or_default());
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    if let Some(t) = &mut table {
                        t.rows.push(std::mem::take(&mut row));
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = table.take() {
                        stack.last_mut().unwrap().blocks().push(Block::Table(t));
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Frame::Quote(blocks)) = stack.pop() {
                        stack
                            .last_mut()
                            .unwrap()
                            .blocks()
                            .push(Block::Quote(blocks));
                    }
                }
                TagEnd::Item => {
                    // Tight list items have their text without a paragraph.
                    let pending = inlines.take().map(|i| normalize(i.out));
                    if let Some(Frame::Item(mut blocks)) = stack.pop() {
                        if let Some(content) = pending.filter(|c| !c.is_empty()) {
                            blocks.push(Block::Paragraph(content));
                        }
                        if let Some(Frame::List(_, items)) = stack.last_mut() {
                            items.push(blocks);
                        }
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Frame::List(start, items)) = stack.pop() {
                        stack
                            .last_mut()
                            .unwrap()
                            .blocks()
                            .push(Block::List { start, items });
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(mut c) = code.take() {
                        if c.ends_with('\n') {
                            c.pop();
                        }
                        stack.last_mut().unwrap().blocks().push(Block::Code(c));
                    }
                }
                TagEnd::Emphasis => style_of(&mut inlines, |s| s.italic = false),
                TagEnd::Strong => style_of(&mut inlines, |s| s.bold = false),
                TagEnd::Strikethrough => style_of(&mut inlines, |s| s.strike = false),
                TagEnd::Link => {
                    if let Some(i) = &mut inlines {
                        i.links.pop();
                    }
                }
                TagEnd::Image => {
                    if let Some(i) = &mut inlines {
                        if let Some((src, alt)) = i.image.take() {
                            let data = image_from_data_uri(&src).map(Rc::new);
                            i.out.push(Inline::Image(Image { alt, src, data }));
                        }
                    }
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some(c) = &mut code {
                    c.push_str(&t);
                } else {
                    // Text straight in a tight list item.
                    if inlines.is_none() && matches!(stack.last(), Some(Frame::Item(_))) {
                        inlines = Some(Inlines::default());
                    }
                    if let Some(i) = &mut inlines {
                        i.push_text(&t, false);
                    }
                }
            }
            Event::Code(t) => {
                if inlines.is_none() && matches!(stack.last(), Some(Frame::Item(_))) {
                    inlines = Some(Inlines::default());
                }
                if let Some(i) = &mut inlines {
                    i.push_text(&t, true);
                }
            }
            Event::SoftBreak => {
                if let Some(i) = &mut inlines {
                    i.push_text(" ", false);
                }
            }
            Event::HardBreak => {
                if let Some(i) = &mut inlines {
                    if i.image.is_none() {
                        i.out.push(Inline::Break);
                    }
                }
            }
            Event::TaskListMarker(done) => {
                if inlines.is_none() {
                    inlines = Some(Inlines::default());
                }
                if let Some(i) = &mut inlines {
                    i.push_text(if done { "☑ " } else { "☐ " }, false);
                }
            }
            Event::Rule => {
                flush_tight(&mut inlines, &mut stack);
                stack.last_mut().unwrap().blocks().push(Block::Rule);
            }
            Event::Html(h) | Event::InlineHtml(h) => {
                // Line breaks written as HTML, common in tables, are kept.
                let tag = h.trim().to_ascii_lowercase();
                if matches!(tag.as_str(), "<br>" | "<br/>" | "<br />") {
                    if let Some(i) = &mut inlines {
                        i.out.push(Inline::Break);
                    }
                }
            }
            Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }
    match stack.into_iter().next() {
        Some(Frame::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

/// The text of a tight list item, which has no paragraph of its own, ends where a block
/// starts inside the item.
fn flush_tight(inlines: &mut Option<Inlines>, stack: &mut [Frame]) {
    if let Some(Frame::Item(blocks)) = stack.last_mut() {
        if let Some(i) = inlines.take() {
            let content = normalize(i.out);
            if !content.is_empty() {
                blocks.push(Block::Paragraph(content));
            }
        }
    }
}

fn style_of(inlines: &mut Option<Inlines>, change: impl FnOnce(&mut Style)) {
    if let Some(i) = inlines {
        change(&mut i.style);
    }
}

// ---------- the model to Markdown ----------

pub fn to_markdown(blocks: &[Block]) -> String {
    let mut out = String::new();
    write_blocks(&mut out, blocks, "", false);
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

/// Whether a list can be written without blank lines: each item holds one paragraph at
/// most, plus nested lists.
fn is_tight(items: &[Vec<Block>]) -> bool {
    items.iter().all(|item| {
        item.iter().enumerate().all(|(i, b)| match b {
            Block::Paragraph(_) => i == 0,
            Block::List { .. } => true,
            _ => false,
        })
    })
}

fn write_blocks(out: &mut String, blocks: &[Block], indent: &str, tight: bool) {
    let mut previous_list: Option<bool> = None;
    for block in blocks {
        let list_kind = match block {
            Block::List { start, .. } => Some(start.is_some()),
            _ => None,
        };
        if !out.is_empty() && !out.ends_with("\n\n") {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            if !tight {
                out.push_str(indent.trim_end());
                out.push('\n');
            }
        }
        // Two lists of the same kind in a row would merge; a comment keeps them apart.
        if list_kind.is_some() && list_kind == previous_list {
            out.push_str(indent);
            out.push_str("<!-- -->\n\n");
        }
        previous_list = list_kind;
        match block {
            Block::Heading(level, inlines) => {
                out.push_str(indent);
                out.push_str(&"#".repeat(usize::from((*level).clamp(1, 6))));
                out.push(' ');
                out.push_str(&inline_markdown(inlines, false).replace('\n', " "));
                out.push('\n');
            }
            Block::Paragraph(inlines) => {
                let text = inline_markdown(inlines, true);
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        out.push_str("\\\n");
                    }
                    out.push_str(indent);
                    out.push_str(line);
                }
                out.push('\n');
            }
            Block::List { start, items } => {
                let tight = is_tight(items);
                for (n, item) in items.iter().enumerate() {
                    if n > 0 && !tight {
                        out.push_str(indent.trim_end());
                        out.push('\n');
                    }
                    let marker = match start {
                        Some(s) => format!("{}. ", s + n as u64),
                        None => "- ".to_string(),
                    };
                    let child = format!("{indent}{}", " ".repeat(marker.len()));
                    let mut body = String::new();
                    write_blocks(&mut body, item, &child, tight);
                    let body = body.trim_end();
                    out.push_str(indent);
                    out.push_str(&marker);
                    // The first line is already indented by the marker.
                    out.push_str(body.strip_prefix(child.as_str()).unwrap_or(body));
                    out.push('\n');
                }
            }
            Block::Quote(inner) => {
                let mut body = String::new();
                write_blocks(&mut body, inner, "", false);
                for line in body.trim_end().lines() {
                    out.push_str(indent);
                    out.push('>');
                    if !line.is_empty() {
                        out.push(' ');
                        out.push_str(line);
                    }
                    out.push('\n');
                }
            }
            Block::Code(code) => {
                let longest = longest_run(code, '`');
                let fence = "`".repeat(longest.max(2) + 1);
                out.push_str(indent);
                out.push_str(&fence);
                out.push('\n');
                for line in code.lines() {
                    out.push_str(indent);
                    out.push_str(line);
                    out.push('\n');
                }
                out.push_str(indent);
                out.push_str(&fence);
                out.push('\n');
            }
            Block::Table(table) => write_table(out, table, indent),
            Block::Rule => {
                out.push_str(indent);
                out.push_str("---\n");
            }
        }
    }
}

fn longest_run(text: &str, c: char) -> usize {
    let mut best = 0;
    let mut run = 0;
    for ch in text.chars() {
        run = if ch == c { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

fn write_table(out: &mut String, table: &Table, indent: &str) {
    let columns = table.columns().max(1);
    let cell = |c: &[Inline]| {
        inline_markdown(c, false)
            .replace('\n', "<br>")
            .replace(" | ", " \\| ")
    };
    let mut rows = table.rows.iter();
    let header = rows.next().cloned().unwrap_or_default();
    let line = |out: &mut String, cells: &[Vec<Inline>]| {
        out.push_str(indent);
        out.push('|');
        for i in 0..columns {
            let text = cells.get(i).map(|c| cell(c)).unwrap_or_default();
            out.push(' ');
            out.push_str(&text);
            out.push_str(" |");
        }
        out.push('\n');
    };
    line(out, &header);
    out.push_str(indent);
    out.push('|');
    for i in 0..columns {
        out.push_str(match table.align.get(i).copied().unwrap_or_default() {
            Align::None => " --- |",
            Align::Left => " :-- |",
            Align::Center => " :-: |",
            Align::Right => " --: |",
        });
    }
    out.push('\n');
    for row in rows {
        line(out, row);
    }
}

/// Markdown for a run of inlines. Emphasis markers hug the text, so spaces at the edges
/// of a styled run go outside them.
fn inline_markdown(inlines: &[Inline], paragraph_start: bool) -> String {
    let mut out = String::new();
    let mut at_line_start = paragraph_start;
    let mut i = 0;
    while i < inlines.len() {
        match &inlines[i] {
            Inline::Break => {
                out.push('\n');
                at_line_start = paragraph_start;
                i += 1;
            }
            Inline::Image(image) => {
                let src = image
                    .data
                    .as_ref()
                    .map_or_else(|| image.src.clone(), |d| d.data_uri());
                out.push_str(&format!(
                    "![{}]({})",
                    escape_inline(&image.alt),
                    destination(&src)
                ));
                at_line_start = false;
                i += 1;
            }
            Inline::Text {
                link: Some(url), ..
            } => {
                // A link spans every following run with the same target.
                let mut j = i;
                while matches!(&inlines.get(j), Some(Inline::Text { link: Some(u), .. }) if u == url)
                {
                    j += 1;
                }
                let label = styled_runs(&inlines[i..j], false);
                if label.trim().is_empty() {
                    out.push_str(&format!("<{url}>"));
                } else {
                    out.push_str(&format!("[{label}]({})", destination(url)));
                }
                at_line_start = false;
                i = j;
            }
            Inline::Text { .. } => {
                let mut j = i;
                while matches!(&inlines.get(j), Some(Inline::Text { link: None, .. })) {
                    j += 1;
                }
                out.push_str(&styled_runs(&inlines[i..j], at_line_start));
                at_line_start = false;
                i = j;
            }
        }
    }
    out
}

/// A link or image target; in angle brackets when it has spaces or parentheses.
fn destination(url: &str) -> String {
    if url.contains([' ', '(', ')', '<', '>']) || url.is_empty() {
        format!("<{}>", url.replace('<', "%3C").replace('>', "%3E"))
    } else {
        url.to_string()
    }
}

fn styled_runs(runs: &[Inline], at_line_start: bool) -> String {
    let mut out = String::new();
    for (n, run) in runs.iter().enumerate() {
        let Inline::Text { text, style, .. } = run else {
            continue;
        };
        if style.code {
            let ticks = "`".repeat(longest_run(text, '`') + 1);
            let pad = if text.starts_with('`') || text.ends_with('`') {
                " "
            } else {
                ""
            };
            let core = format!("{ticks}{pad}{}{pad}{ticks}", text.replace('\n', " "));
            out.push_str(&wrap_style(
                &core,
                Style {
                    code: false,
                    ..*style
                },
            ));
            continue;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            out.push_str(text);
            continue;
        }
        let lead = &text[..text.len() - text.trim_start().len()];
        let trail = &text[text.trim_end().len()..];
        let escaped = if n == 0 && at_line_start && lead.is_empty() {
            escape_markdown_line(trimmed)
        } else {
            escape_inline(trimmed)
        };
        out.push_str(lead);
        out.push_str(&wrap_style(&escaped, *style));
        out.push_str(trail);
    }
    out
}

fn wrap_style(core: &str, style: Style) -> String {
    let mut marks = String::new();
    if style.bold {
        marks.push_str("**");
    }
    if style.italic {
        marks.push('*');
    }
    if style.strike {
        marks.push_str("~~");
    }
    let closing: String = marks.chars().rev().collect();
    format!("{marks}{core}{closing}")
}

fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Title\n\nSome **bold** and *it* with `code` and [a link](https://x.y).\n\n\
                          - one\n- two\n  - nested\n\n3. three\n4. four\n\n> quoted\n\n\
                          ```\nlet x = 1;\n```\n\n| a | b |\n| :-- | --: |\n| 1 | 2 |\n\n---\n\nEnd";

    #[test]
    fn markdown_round_trips_through_the_model() {
        let blocks = from_markdown(SAMPLE);
        let again = from_markdown(&to_markdown(&blocks));
        assert_eq!(blocks, again);
        assert!(matches!(blocks[0], Block::Heading(1, _)));
        assert!(matches!(blocks[2], Block::List { start: None, .. }));
        assert!(matches!(blocks[3], Block::List { start: Some(3), .. }));
        assert!(matches!(blocks[6], Block::Table(_)));
        assert!(matches!(blocks[7], Block::Rule));
    }

    #[test]
    fn styled_spaces_stay_outside_the_markers() {
        let inlines = vec![
            text("a"),
            Inline::Text {
                text: " bold ".into(),
                style: Style {
                    bold: true,
                    ..Style::default()
                },
                link: None,
            },
            text("b"),
        ];
        assert_eq!(inline_markdown(&inlines, true), "a **bold** b");
    }

    #[test]
    fn text_that_looks_like_markdown_is_escaped() {
        let blocks = vec![Block::Paragraph(vec![text(
            "# not a heading *or emphasis*",
        )])];
        let md = to_markdown(&blocks);
        assert_eq!(from_markdown(&md), blocks);
    }

    #[test]
    fn image_sizes_are_read_from_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&[0, 0, 0, 7, 0, 0, 0, 3]);
        let data = ImageData::sniff(png).unwrap();
        assert_eq!((data.kind, data.width, data.height), (ImageKind::Png, 7, 3));
        let back = image_from_data_uri(&data.data_uri()).unwrap();
        assert_eq!(back, data);
    }
}
