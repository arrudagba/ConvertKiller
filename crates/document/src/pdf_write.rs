//! PDF output: the document model laid out on pages.
//!
//! Text is wrapped with the real advance widths of the fonts, headings stay with what
//! follows them, tables are sized to their content and repeat their header on each page,
//! and images keep their proportions. Headings become bookmarks, links stay clickable,
//! and the text can be searched and copied.

use crate::fonts::{deflate, Face, FontFiles, Fonts};
use crate::ir::{self, Align, Block, ImageData, ImageKind, Inline, Style, Table};
use converter_core::{ConvertError, Result};
use pdf_writer::types::{ActionType, AnnotationType};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use std::collections::HashMap;
use std::rc::Rc;

/// The page shape a document is laid out on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    /// A4 portrait.
    Document,
    /// One 16:9 page per slide, starting a new page at each rule.
    Slides,
    /// A4 landscape when the document is a wide table, portrait otherwise.
    Wide,
}

struct Metrics {
    width: f32,
    height: f32,
    margin_x: f32,
    margin_top: f32,
    margin_bottom: f32,
    base: f32,
    line: f32,
    headings: [f32; 6],
    code: f32,
    table: f32,
    after: f32,
}

impl Metrics {
    fn for_page(page: Page) -> Metrics {
        match page {
            Page::Slides => Metrics {
                width: 960.0,
                height: 540.0,
                margin_x: 54.0,
                margin_top: 44.0,
                margin_bottom: 40.0,
                base: 18.0,
                line: 1.3,
                headings: [30.0, 24.0, 20.0, 18.0, 18.0, 18.0],
                code: 13.0,
                table: 13.0,
                after: 9.0,
            },
            Page::Wide => Metrics {
                width: 841.89,
                height: 595.28,
                margin_x: 36.0,
                margin_top: 40.0,
                margin_bottom: 40.0,
                base: 10.0,
                line: 1.35,
                headings: [18.0, 15.0, 13.0, 11.5, 10.5, 10.5],
                code: 8.5,
                table: 8.5,
                after: 6.0,
            },
            Page::Document => Metrics {
                width: 595.28,
                height: 841.89,
                margin_x: 62.0,
                margin_top: 62.0,
                margin_bottom: 62.0,
                base: 11.0,
                line: 1.4,
                headings: [20.0, 16.0, 13.5, 12.0, 11.0, 11.0],
                code: 9.0,
                table: 9.5,
                after: 7.0,
            },
        }
    }

    /// The same page with text `factor` times the size.
    fn scaled(mut self, factor: f32) -> Metrics {
        self.base *= factor;
        self.code *= factor;
        self.table *= factor;
        self.after *= factor;
        for h in &mut self.headings {
            *h *= factor;
        }
        self
    }

    fn top(&self) -> f32 {
        self.height - self.margin_top
    }

    fn text_width(&self) -> f32 {
        self.width - 2.0 * self.margin_x
    }
}

type Rgb = [f32; 3];
const TEXT: Rgb = [0.1, 0.1, 0.1];
const HEADING: Rgb = [0.12, 0.22, 0.39];
const MUTED: Rgb = [0.35, 0.35, 0.35];
const LINK: Rgb = [0.02, 0.39, 0.76];
const RULE: Rgb = [0.65, 0.65, 0.65];

/// A piece of text with one look.
#[derive(Clone)]
struct Piece {
    text: String,
    face: Face,
    size: f32,
    color: Rgb,
    link: Option<String>,
    strike: bool,
    width: f32,
}

/// Widths within this many points count as equal.
const EPSILON: f32 = 0.01;

#[derive(Clone)]
enum Atom {
    /// A word: its pieces, more than one when its letters change style.
    Word(Vec<Piece>),
    Space(Piece),
    Newline,
}

#[derive(Default, Clone)]
struct Line {
    pieces: Vec<(f32, Piece)>,
    width: f32,
    size: f32,
}

struct PageState {
    under: Content,
    over: Content,
    links: Vec<(Rect, String)>,
    images: Vec<usize>,
}

/// A decoration drawn alongside a run of blocks: a quote's bar or a code background.
#[derive(Clone, Copy)]
enum Decoration {
    Bar { x: f32 },
    Shade { x: f32, width: f32 },
}

struct Layout<'a> {
    fonts: &'a Fonts<'a>,
    m: Metrics,
    page_kind: Page,
    pages: Vec<PageState>,
    y: f32,
    images: Vec<Rc<ImageData>>,
    image_index: HashMap<*const ImageData, usize>,
    headings: Vec<(u8, String, usize, f32)>,
    open: Vec<(Decoration, usize, f32)>,
}

pub fn write(blocks: &[Block], page: Page) -> Result<Vec<u8>> {
    let page = match page {
        Page::Wide if ir::first_table(blocks).is_some_and(|t| t.columns() > 5) => Page::Wide,
        Page::Wide => Page::Document,
        other => other,
    };
    let files = FontFiles::load();
    let fonts = Fonts::new(&files);
    let m = Metrics::for_page(page);
    let mut layout = Layout {
        fonts: &fonts,
        y: m.top(),
        m,
        page_kind: page,
        pages: Vec::new(),
        images: Vec::new(),
        image_index: HashMap::new(),
        headings: Vec::new(),
        open: Vec::new(),
    };
    let x = layout.m.margin_x;
    let width = layout.m.text_width();
    if page == Page::Slides {
        // A slide is one page: text that does not fit is made smaller, as presentation
        // programs do, and only runs over when it would become too small to read.
        const SCALES: [f32; 5] = [1.0, 0.86, 0.74, 0.64, 0.56];
        for slide in blocks.split(|b| matches!(b, Block::Rule)) {
            for (n, scale) in SCALES.iter().enumerate() {
                let (pages, headings) = (layout.pages.len(), layout.headings.len());
                layout.m = Metrics::for_page(page).scaled(*scale);
                layout.new_page();
                layout.blocks(slide, x, width, TEXT, false);
                if layout.pages.len() == pages + 1 || n == SCALES.len() - 1 {
                    break;
                }
                layout.pages.truncate(pages);
                layout.headings.truncate(headings);
            }
        }
        if layout.pages.is_empty() {
            layout.new_page();
        }
        layout.m = Metrics::for_page(page);
    } else {
        layout.new_page();
        layout.blocks(blocks, x, width, TEXT, false);
    }
    layout.finish(ir::title(blocks))
}

impl<'a> Layout<'a> {
    fn new_page(&mut self) {
        let index = self.pages.len();
        // Decorations running over the page break continue on the next page.
        let open = std::mem::take(&mut self.open);
        for (decoration, page, top) in &open {
            self.draw_decoration(*decoration, *page, *top, self.m.margin_bottom);
        }
        self.pages.push(PageState {
            under: Content::new(),
            over: Content::new(),
            links: Vec::new(),
            images: Vec::new(),
        });
        self.y = self.m.top();
        self.open = open
            .into_iter()
            .map(|(d, _, _)| (d, index, self.y))
            .collect();
    }

    fn fresh(&self) -> bool {
        (self.y - self.m.top()).abs() < 0.01
    }

    /// Starts a new page unless `height` still fits on this one.
    fn ensure(&mut self, height: f32) {
        if self.y - height < self.m.margin_bottom && !self.fresh() {
            self.new_page();
        }
    }

    fn page(&mut self) -> &mut PageState {
        self.pages.last_mut().unwrap()
    }

    fn space(&mut self, amount: f32) {
        if !self.fresh() {
            self.y -= amount;
        }
    }

    fn open(&mut self, decoration: Decoration) {
        let page = self.pages.len() - 1;
        self.open.push((decoration, page, self.y));
    }

    fn close(&mut self) {
        if let Some((decoration, page, top)) = self.open.pop() {
            let y = self.y;
            self.draw_decoration(decoration, page, top, y);
        }
    }

    fn draw_decoration(&mut self, decoration: Decoration, page: usize, top: f32, bottom: f32) {
        if top - bottom < 0.5 {
            return;
        }
        let state = &mut self.pages[page];
        match decoration {
            Decoration::Bar { x } => {
                state
                    .over
                    .save_state()
                    .set_stroke_rgb(0.75, 0.75, 0.75)
                    .set_line_width(2.5)
                    .move_to(x, top)
                    .line_to(x, bottom)
                    .stroke()
                    .restore_state();
            }
            Decoration::Shade { x, width } => {
                state
                    .under
                    .save_state()
                    .set_fill_rgb(0.95, 0.95, 0.95)
                    .rect(x, bottom, width, top - bottom)
                    .fill_nonzero()
                    .restore_state();
            }
        }
    }

    // ---------- blocks ----------

    fn blocks(&mut self, blocks: &[Block], x: f32, width: f32, color: Rgb, quote: bool) {
        for (i, block) in blocks.iter().enumerate() {
            match block {
                Block::Heading(level, inlines) => {
                    let next_height = self.m.base * self.m.line * 2.0;
                    self.heading(*level, inlines, x, width, next_height);
                }
                Block::Paragraph(inlines) => {
                    self.paragraph(inlines, x, width, color, quote, Align::None);
                    self.space(self.m.after);
                }
                Block::List { start, items } => {
                    self.list(*start, items, x, width, color, quote);
                    self.space(self.m.after);
                }
                Block::Quote(inner) => {
                    let gap = self.m.base * 0.3;
                    self.ensure(self.m.base * self.m.line);
                    self.open(Decoration::Bar { x: x + 2.0 });
                    self.y -= gap;
                    self.blocks(inner, x + 14.0, width - 14.0, MUTED, true);
                    self.close();
                    self.space(self.m.after);
                }
                Block::Code(code) => {
                    self.code(code, x, width);
                    self.space(self.m.after);
                }
                Block::Table(table) => {
                    self.table(table, x, width);
                    self.space(self.m.after * 1.5);
                }
                Block::Rule => {
                    if self.page_kind == Page::Slides {
                        if i + 1 < blocks.len() && !self.fresh() {
                            self.new_page();
                        }
                    } else {
                        self.ensure(self.m.base);
                        let y = self.y - self.m.base * 0.5;
                        self.page()
                            .over
                            .save_state()
                            .set_stroke_rgb(RULE[0], RULE[1], RULE[2])
                            .set_line_width(0.75)
                            .move_to(x, y)
                            .line_to(x + width, y)
                            .stroke()
                            .restore_state();
                        self.y -= self.m.base;
                    }
                }
            }
        }
    }

    fn heading(&mut self, level: u8, inlines: &[Inline], x: f32, width: f32, keep: f32) {
        let level = level.clamp(1, 6);
        let size = self.m.headings[usize::from(level - 1)];
        let color = if level <= 3 { HEADING } else { TEXT };
        let base = Style {
            bold: true,
            italic: level == 6,
            ..Style::default()
        };
        let atoms = self.atoms(inlines, size, base, color);
        let lines = self.break_lines(&atoms, width, size);
        let height: f32 = lines.iter().map(|l| l.size.max(size) * 1.2).sum();
        self.space(size * 0.8);
        // A heading at the foot of a page goes to the next page with its text.
        self.ensure(height + keep);
        let page = self.pages.len() - 1;
        self.headings
            .push((level, ir::plain(inlines).trim().to_string(), page, self.y));
        for line in &lines {
            self.draw_line(line, x, width, 1.2, Align::None);
        }
        self.y -= size * 0.35;
    }

    fn paragraph(
        &mut self,
        inlines: &[Inline],
        x: f32,
        width: f32,
        color: Rgb,
        quote: bool,
        align: Align,
    ) {
        // Images are placed between the lines of text around them.
        let mut run: Vec<Inline> = Vec::new();
        for inline in inlines {
            match inline {
                Inline::Image(image)
                    if image
                        .data
                        .as_ref()
                        .is_some_and(|d| d.kind != ImageKind::Gif) =>
                {
                    self.text(&std::mem::take(&mut run), x, width, color, quote, align);
                    if let Some(data) = &image.data {
                        self.image(data, x, width);
                    }
                }
                Inline::Image(image) => {
                    if !image.alt.is_empty() {
                        run.push(Inline::Text {
                            text: format!("[{}]", image.alt),
                            style: Style {
                                italic: true,
                                ..Style::default()
                            },
                            link: None,
                        });
                    }
                }
                other => run.push(other.clone()),
            }
        }
        self.text(&run, x, width, color, quote, align);
    }

    fn text(
        &mut self,
        inlines: &[Inline],
        x: f32,
        width: f32,
        color: Rgb,
        quote: bool,
        align: Align,
    ) {
        if ir::is_blank(inlines) {
            return;
        }
        let base = Style {
            italic: quote,
            ..Style::default()
        };
        let atoms = self.atoms(inlines, self.m.base, base, color);
        let lines = self.break_lines(&atoms, width, self.m.base);
        for line in &lines {
            self.draw_line(line, x, width, self.m.line, align);
        }
    }

    fn list(
        &mut self,
        start: Option<u64>,
        items: &[Vec<Block>],
        x: f32,
        width: f32,
        color: Rgb,
        quote: bool,
    ) {
        let indent = (self.m.base * 1.6).max(18.0);
        let size = self.m.base;
        for (n, item) in items.iter().enumerate() {
            let marker = match start {
                Some(s) => format!("{}.", s + n as u64),
                None => "•".to_string(),
            };
            let face = if quote { Face::ITALIC } else { Face::REGULAR };
            let marker_width = self.fonts.width(face, size, &marker);
            self.ensure(size * self.m.line);
            // The marker sits on the first line of the item, right-aligned in the gutter.
            let page = self.pages.len() - 1;
            let top = self.y;
            let mx = x + indent - marker_width - size * 0.35;
            let baseline = top - (size * self.m.line - size) / 2.0 - size * 0.8;
            let mut first_text = true;
            for block in item {
                if first_text {
                    if let Block::Paragraph(_) = block {
                        first_text = false;
                        let state = &mut self.pages[page];
                        draw_text(state, self.fonts, mx, baseline, face, size, color, &marker);
                        self.blocks(
                            std::slice::from_ref(block),
                            x + indent,
                            width - indent,
                            color,
                            quote,
                        );
                        // Paragraph spacing inside a tight list is smaller.
                        self.y += self.m.after - size * 0.25;
                        continue;
                    }
                }
                if first_text {
                    first_text = false;
                    let state = &mut self.pages[page];
                    draw_text(state, self.fonts, mx, baseline, face, size, color, &marker);
                }
                self.blocks(
                    std::slice::from_ref(block),
                    x + indent,
                    width - indent,
                    color,
                    quote,
                );
                if matches!(block, Block::List { .. }) {
                    self.y += self.m.after;
                }
            }
            if item.is_empty() {
                let state = &mut self.pages[page];
                draw_text(state, self.fonts, mx, baseline, face, size, color, &marker);
                self.y -= size * self.m.line;
            }
        }
    }

    fn code(&mut self, code: &str, x: f32, width: f32) {
        let size = self.m.code;
        let pad = size * 0.7;
        let line_h = size * 1.35;
        let inner = width - 2.0 * pad;
        let mut lines: Vec<String> = Vec::new();
        for source in code.split('\n') {
            let source = source.replace('\t', "    ");
            let mut current = String::new();
            let mut w = 0.0;
            for c in source.chars() {
                let cw = self
                    .fonts
                    .width(Face::MONO, size, c.encode_utf8(&mut [0; 4]));
                if w + cw > inner && !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                    w = 0.0;
                }
                current.push(c);
                w += cw;
            }
            lines.push(current);
        }
        self.ensure(line_h * 2.0 + 2.0 * pad);
        self.open(Decoration::Shade { x, width });
        self.y -= pad;
        for line in lines {
            if self.y - line_h < self.m.margin_bottom + pad {
                self.y -= pad.min(self.y - self.m.margin_bottom);
                self.new_page();
                self.y -= pad;
            }
            let baseline = self.y - (line_h - size) / 2.0 - size * 0.8;
            let fonts = self.fonts;
            draw_text(
                self.page(),
                fonts,
                x + pad,
                baseline,
                Face::MONO,
                size,
                TEXT,
                &line,
            );
            self.y -= line_h;
        }
        self.y -= pad;
        self.close();
    }

    fn table(&mut self, table: &Table, x: f32, width: f32) {
        let columns = table.columns();
        if columns == 0 {
            return;
        }
        let size = self.m.table;
        let pad = size * 0.45;
        let line = 1.25;
        // Each cell's words, measured once.
        let cells: Vec<Vec<Vec<Atom>>> = table
            .rows
            .iter()
            .enumerate()
            .map(|(r, row)| {
                (0..columns)
                    .map(|c| {
                        let content = row.get(c).map(Vec::as_slice).unwrap_or_default();
                        let base = Style {
                            bold: r == 0,
                            ..Style::default()
                        };
                        self.atoms(content, size, base, TEXT)
                    })
                    .collect()
            })
            .collect();
        // Natural width (all on one line) and narrowest width (longest word) of columns.
        let mut natural = vec![0.0f32; columns];
        let mut narrow = vec![0.0f32; columns];
        for row in &cells {
            for (c, atoms) in row.iter().enumerate() {
                let mut line_w = 0.0f32;
                for atom in atoms {
                    match atom {
                        Atom::Word(pieces) => {
                            let w: f32 = pieces.iter().map(|p| p.width).sum();
                            line_w += w;
                            narrow[c] = narrow[c].max(w);
                        }
                        Atom::Space(p) => line_w += p.width,
                        Atom::Newline => {
                            natural[c] = natural[c].max(line_w);
                            line_w = 0.0;
                        }
                    }
                }
                natural[c] = natural[c].max(line_w);
            }
        }
        let extra = 2.0 * pad;
        let cap = width / columns as f32;
        let narrow: Vec<f32> = narrow
            .iter()
            .map(|w| w.min(cap.max(width * 0.3)) + extra)
            .collect();
        let natural: Vec<f32> = natural
            .iter()
            .zip(&narrow)
            .map(|(n, w)| (n + extra).max(*w))
            .collect();
        let widths: Vec<f32> = if natural.iter().sum::<f32>() <= width {
            natural
        } else if narrow.iter().sum::<f32>() >= width {
            let total: f32 = narrow.iter().sum();
            narrow.iter().map(|w| w * width / total).collect()
        } else {
            let room = width - narrow.iter().sum::<f32>();
            let want: f32 = natural.iter().zip(&narrow).map(|(n, w)| n - w).sum();
            natural
                .iter()
                .zip(&narrow)
                .map(|(n, w)| w + (n - w) * room / want.max(0.001))
                .collect()
        };
        let rows: Vec<(Vec<Vec<Line>>, f32)> = cells
            .iter()
            .map(|row| {
                let laid: Vec<Vec<Line>> = row
                    .iter()
                    .zip(&widths)
                    .map(|(atoms, w)| self.break_lines(atoms, w - extra, size))
                    .collect();
                let h = laid
                    .iter()
                    .map(|lines| lines.iter().map(|l| l.size.max(size) * line).sum::<f32>())
                    .fold(size * line, f32::max)
                    + extra;
                (laid, h)
            })
            .collect();
        let total_w: f32 = widths.iter().sum();
        let draw_row = |layout: &mut Self, r: usize| {
            let (laid, h) = &rows[r];
            let top = layout.y;
            let state = layout.pages.last_mut().unwrap();
            if r == 0 {
                state
                    .under
                    .save_state()
                    .set_fill_rgb(0.93, 0.93, 0.93)
                    .rect(x, top - h, total_w, *h)
                    .fill_nonzero()
                    .restore_state();
            }
            state
                .over
                .save_state()
                .set_stroke_rgb(RULE[0], RULE[1], RULE[2])
                .set_line_width(0.5);
            let mut cx = x;
            for w in &widths {
                state.over.rect(cx, top - h, *w, *h);
                cx += w;
            }
            state.over.stroke().restore_state();
            let mut cx = x;
            for (c, lines) in laid.iter().enumerate() {
                layout.y = top - pad;
                let align = table.align.get(c).copied().unwrap_or_default();
                for l in lines {
                    layout.draw_line(l, cx + pad, widths[c] - extra, line, align);
                }
                cx += widths[c];
            }
            layout.y = top - h;
        };
        self.ensure(rows[0].1 + rows.get(1).map_or(0.0, |r| r.1));
        draw_row(self, 0);
        for (r, (_, h)) in rows.iter().enumerate().skip(1) {
            let h = *h;
            if self.y - h < self.m.margin_bottom {
                self.new_page();
                draw_row(self, 0);
            }
            draw_row(self, r);
        }
    }

    fn image(&mut self, data: &Rc<ImageData>, x: f32, width: f32) {
        let max_h = (self.m.top() - self.m.margin_bottom) * 0.9;
        let mut w = data.width as f32 * 0.75;
        let mut h = data.height as f32 * 0.75;
        let scale = (width / w).min(max_h / h).min(1.0);
        w *= scale;
        h *= scale;
        self.space(self.m.base * 0.3);
        self.ensure(h);
        let index = *self.image_index.entry(Rc::as_ptr(data)).or_insert_with(|| {
            self.images.push(data.clone());
            self.images.len() - 1
        });
        let y = self.y - h;
        let state = self.page();
        if !state.images.contains(&index) {
            state.images.push(index);
        }
        let name = format!("Im{index}");
        state
            .over
            .save_state()
            .transform([w, 0.0, 0.0, h, x, y])
            .x_object(Name(name.as_bytes()))
            .restore_state();
        self.y = y - self.m.base * 0.3;
    }

    // ---------- text ----------

    fn atoms(&self, inlines: &[Inline], size: f32, base: Style, color: Rgb) -> Vec<Atom> {
        let mut atoms = Vec::new();
        for inline in inlines {
            match inline {
                Inline::Break => atoms.push(Atom::Newline),
                Inline::Image(image) => {
                    if !image.alt.is_empty() {
                        let text = format!("[{}]", image.alt);
                        self.push_words(&mut atoms, &text, Face::ITALIC, size, color, None, false);
                    }
                }
                Inline::Text { text, style, link } => {
                    let face = Face::styled(
                        style.bold || base.bold,
                        style.italic || base.italic,
                        style.code,
                    );
                    let size = if style.code { size * 0.92 } else { size };
                    let link = link
                        .clone()
                        .filter(|u| u.contains(':') && !u.starts_with('#'));
                    let color = if link.is_some() { LINK } else { color };
                    for (i, part) in text.split('\n').enumerate() {
                        if i > 0 {
                            atoms.push(Atom::Newline);
                        }
                        self.push_words(
                            &mut atoms,
                            part,
                            face,
                            size,
                            color,
                            link.clone(),
                            style.strike,
                        );
                    }
                }
            }
        }
        atoms
    }

    #[allow(clippy::too_many_arguments)]
    fn push_words(
        &self,
        atoms: &mut Vec<Atom>,
        text: &str,
        face: Face,
        size: f32,
        color: Rgb,
        link: Option<String>,
        strike: bool,
    ) {
        let mut word = String::new();
        let piece = |text: String, fonts: &Fonts| Piece {
            width: fonts.width(face, size, &text),
            text,
            face,
            size,
            color,
            link: link.clone(),
            strike,
        };
        // Letters right after a word, in another style, are still that word.
        let push_word = |atoms: &mut Vec<Atom>, p: Piece| match atoms.last_mut() {
            Some(Atom::Word(pieces)) => pieces.push(p),
            _ => atoms.push(Atom::Word(vec![p])),
        };
        for c in text.chars() {
            if c == ' ' || c == '\t' {
                if !word.is_empty() {
                    push_word(atoms, piece(std::mem::take(&mut word), self.fonts));
                }
                let space = if c == '\t' { "    " } else { " " };
                atoms.push(Atom::Space(piece(space.to_string(), self.fonts)));
            } else {
                word.push(c);
            }
        }
        if !word.is_empty() {
            push_word(atoms, piece(word, self.fonts));
        }
    }

    /// Greedy line breaking at spaces; words wider than the line are cut.
    fn break_lines(&self, atoms: &[Atom], width: f32, size: f32) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut line = Line {
            size,
            ..Line::default()
        };
        let mut space: Option<Piece> = None;
        for atom in atoms {
            match atom {
                Atom::Newline => {
                    lines.push(std::mem::replace(
                        &mut line,
                        Line {
                            size,
                            ..Line::default()
                        },
                    ));
                    space = None;
                }
                Atom::Space(p) => {
                    if !line.pieces.is_empty() {
                        space = Some(p.clone());
                    }
                }
                Atom::Word(pieces) => {
                    let total: f32 = pieces.iter().map(|p| p.width).sum();
                    let space_w = space.as_ref().map_or(0.0, |s| s.width);
                    if !line.pieces.is_empty() && line.width + space_w + total > width + EPSILON {
                        lines.push(std::mem::replace(
                            &mut line,
                            Line {
                                size,
                                ..Line::default()
                            },
                        ));
                        space = None;
                    }
                    if let Some(s) = space.take() {
                        push_piece(&mut line, s);
                    }
                    if total <= width + EPSILON {
                        for p in pieces {
                            push_piece(&mut line, p.clone());
                        }
                        continue;
                    }
                    // Cut a word wider than the line (a URL, say) into pieces that fit.
                    for p in pieces {
                        let mut part = String::new();
                        for c in p.text.chars() {
                            let mut next = part.clone();
                            next.push(c);
                            let w = self.fonts.width(p.face, p.size, &next);
                            if line.width + w > width + EPSILON
                                && (!part.is_empty() || !line.pieces.is_empty())
                            {
                                if !part.is_empty() {
                                    let mut piece = p.clone();
                                    piece.width = self.fonts.width(p.face, p.size, &part);
                                    piece.text = std::mem::take(&mut part);
                                    push_piece(&mut line, piece);
                                }
                                lines.push(std::mem::replace(
                                    &mut line,
                                    Line {
                                        size,
                                        ..Line::default()
                                    },
                                ));
                                next = c.to_string();
                            }
                            part = next;
                        }
                        if !part.is_empty() {
                            let mut piece = p.clone();
                            piece.width = self.fonts.width(p.face, p.size, &part);
                            piece.text = part;
                            push_piece(&mut line, piece);
                        }
                    }
                }
            }
        }
        lines.push(line);
        while lines.len() > 1 && lines.last().is_some_and(|l| l.pieces.is_empty()) {
            lines.pop();
        }
        lines
    }

    fn draw_line(&mut self, line: &Line, x: f32, width: f32, factor: f32, align: Align) {
        let size = line.size;
        let height = size * factor;
        self.ensure(height);
        let baseline = self.y - (height - size) / 2.0 - size * 0.8;
        let offset = match align {
            Align::Right => (width - line.width).max(0.0),
            Align::Center => ((width - line.width) / 2.0).max(0.0),
            _ => 0.0,
        };
        let fonts = self.fonts;
        let state = self.page();
        let mut link_start: Option<(f32, f32, String, f32)> = None;
        for (px, piece) in &line.pieces {
            let px = x + offset + px;
            draw_text(
                state,
                fonts,
                px,
                baseline,
                piece.face,
                piece.size,
                piece.color,
                &piece.text,
            );
            if piece.link.is_some() || piece.strike {
                let y = if piece.strike {
                    baseline + piece.size * 0.3
                } else {
                    baseline - piece.size * 0.12
                };
                state
                    .over
                    .save_state()
                    .set_stroke_rgb(piece.color[0], piece.color[1], piece.color[2])
                    .set_line_width(piece.size * 0.06)
                    .move_to(px, y)
                    .line_to(px + piece.width, y)
                    .stroke()
                    .restore_state();
            }
            match (&piece.link, &mut link_start) {
                (Some(url), Some((_, end, current, _))) if current == url => {
                    *end = px + piece.width;
                }
                (link, _) => {
                    if let Some((start, end, url, s)) = link_start.take() {
                        state.links.push((
                            Rect::new(start, baseline - s * 0.25, end, baseline + s * 0.85),
                            url,
                        ));
                    }
                    if let Some(url) = link {
                        link_start = Some((px, px + piece.width, url.clone(), piece.size));
                    }
                }
            }
        }
        if let Some((start, end, url, s)) = link_start {
            state.links.push((
                Rect::new(start, baseline - s * 0.25, end, baseline + s * 0.85),
                url,
            ));
        }
        self.y -= height;
    }

    // ---------- output ----------

    fn finish(mut self, title: Option<String>) -> Result<Vec<u8>> {
        while !self.open.is_empty() {
            self.close();
        }
        let page_count = self.pages.len();
        // Page numbers, when there is more than one page.
        if page_count > 1 {
            let fonts = self.fonts;
            let size = (self.m.base * 0.75).max(8.0);
            for (i, state) in self.pages.iter_mut().enumerate() {
                let label = format!("{}", i + 1);
                let w = fonts.width(Face::REGULAR, size, &label);
                let x = if self.page_kind == Page::Slides {
                    self.m.width - self.m.margin_x - w
                } else {
                    (self.m.width - w) / 2.0
                };
                let y = self.m.margin_bottom * 0.45;
                draw_text(state, fonts, x, y, Face::REGULAR, size, MUTED, &label);
            }
        }

        let mut pdf = Pdf::new();
        let mut next_id = 1;
        let mut next = || {
            let id = Ref::new(next_id);
            next_id += 1;
            id
        };
        let catalog = next();
        let tree = next();
        let info = next();
        let outline = next();
        let page_ids: Vec<Ref> = (0..page_count).map(|_| next()).collect();
        let content_ids: Vec<Ref> = (0..page_count).map(|_| next()).collect();
        let fonts = self.fonts.embed(&mut pdf, &mut next);
        let image_ids = write_images(&mut pdf, &self.images, &mut next)?;

        for (i, state) in self.pages.into_iter().enumerate() {
            let mut stream = state.under.finish().to_vec();
            stream.push(b'\n');
            stream.extend_from_slice(state.over.finish().as_slice());
            let compressed = deflate(&stream);
            pdf.stream(content_ids[i], &compressed)
                .filter(Filter::FlateDecode);
            let annotation_ids: Vec<Ref> = state.links.iter().map(|_| next()).collect();
            for ((rect, url), id) in state.links.iter().zip(&annotation_ids) {
                let mut annotation = pdf.annotation(*id);
                annotation
                    .subtype(AnnotationType::Link)
                    .rect(*rect)
                    .border(0.0, 0.0, 0.0, None);
                annotation
                    .action()
                    .action_type(ActionType::Uri)
                    .uri(Str(url.as_bytes()));
            }
            let mut page = pdf.page(page_ids[i]);
            page.media_box(Rect::new(0.0, 0.0, self.m.width, self.m.height))
                .parent(tree)
                .contents(content_ids[i]);
            if !annotation_ids.is_empty() {
                page.annotations(annotation_ids.iter().copied());
            }
            let mut resources = page.resources();
            {
                let mut dict = resources.fonts();
                for (name, id) in &fonts {
                    dict.pair(*name, *id);
                }
            }
            if !state.images.is_empty() {
                let mut dict = resources.x_objects();
                for index in &state.images {
                    let name = format!("Im{index}");
                    dict.pair(Name(name.as_bytes()), image_ids[*index]);
                }
            }
            resources.finish();
            page.finish();
        }
        pdf.pages(tree)
            .kids(page_ids.iter().copied())
            .count(page_count as i32);

        let has_outline = !self.headings.is_empty();
        if has_outline {
            write_outline(&mut pdf, outline, &self.headings, &page_ids, &mut next);
        }
        let mut cat = pdf.catalog(catalog);
        cat.pages(tree);
        if has_outline {
            cat.outlines(outline);
        }
        cat.finish();
        let mut doc_info = pdf.document_info(info);
        if let Some(t) = &title {
            doc_info.title(TextStr(t));
        }
        doc_info.producer(TextStr("ConvertKiller"));
        doc_info.finish();
        Ok(pdf.finish())
    }
}

fn push_piece(line: &mut Line, piece: Piece) {
    line.size = line.size.max(piece.size);
    if let Some((_, last)) = line.pieces.last_mut() {
        if last.face == piece.face
            && last.size == piece.size
            && last.color == piece.color
            && last.link == piece.link
            && last.strike == piece.strike
        {
            last.text.push_str(&piece.text);
            last.width += piece.width;
            line.width += piece.width;
            return;
        }
    }
    let x = line.width;
    line.width += piece.width;
    line.pieces.push((x, piece));
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    state: &mut PageState,
    fonts: &Fonts,
    x: f32,
    baseline: f32,
    face: Face,
    size: f32,
    color: Rgb,
    text: &str,
) {
    if text.trim().is_empty() {
        return;
    }
    state
        .over
        .begin_text()
        .set_fill_rgb(color[0], color[1], color[2])
        .next_line(x, baseline);
    for (face, part) in fonts.split(face, text) {
        let bytes = fonts.encode(face, &part);
        state
            .over
            .set_font(fonts.resource(face), size)
            .show(Str(&bytes));
    }
    state.over.end_text();
}

pub(crate) fn write_images(
    pdf: &mut Pdf,
    images: &[Rc<ImageData>],
    next: &mut impl FnMut() -> Ref,
) -> Result<Vec<Ref>> {
    let mut ids = Vec::with_capacity(images.len());
    for image in images {
        let id = next();
        match image.kind {
            ImageKind::Jpeg => {
                let (components, adobe) = jpeg_info(&image.bytes);
                let mut x = pdf.image_xobject(id, &image.bytes);
                x.filter(Filter::DctDecode);
                x.width(image.width as i32)
                    .height(image.height as i32)
                    .bits_per_component(8);
                match components {
                    1 => x.color_space().device_gray(),
                    4 => {
                        x.color_space().device_cmyk();
                        // Adobe writes CMYK JPEGs inverted.
                        if adobe {
                            x.decode([1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
                        }
                    }
                    _ => x.color_space().device_rgb(),
                }
            }
            ImageKind::Png => {
                let Pixels {
                    samples: pixels,
                    alpha,
                    gray,
                    width,
                    height,
                } = decode_png(&image.bytes).ok_or_else(|| {
                    ConvertError::Decode("an embedded PNG image is damaged".into())
                })?;
                let mask = alpha.map(|a| {
                    let mask_id = next();
                    let compressed = deflate(&a);
                    let mut m = pdf.image_xobject(mask_id, &compressed);
                    m.filter(Filter::FlateDecode);
                    m.width(width as i32)
                        .height(height as i32)
                        .bits_per_component(8);
                    m.color_space().device_gray();
                    m.finish();
                    mask_id
                });
                let compressed = deflate(&pixels);
                let mut x = pdf.image_xobject(id, &compressed);
                x.filter(Filter::FlateDecode);
                x.width(width as i32)
                    .height(height as i32)
                    .bits_per_component(8);
                if gray {
                    x.color_space().device_gray();
                } else {
                    x.color_space().device_rgb();
                }
                if let Some(mask_id) = mask {
                    x.s_mask(mask_id);
                }
            }
            ImageKind::Gif => {}
        }
        ids.push(id);
    }
    Ok(ids)
}

/// Number of colour components of a JPEG, and whether it has an Adobe marker.
fn jpeg_info(b: &[u8]) -> (u8, bool) {
    let mut adobe = false;
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = b[i + 1];
        if marker == 0xff || (0xd0..=0xd8).contains(&marker) || marker == 0x01 {
            i += if marker == 0xff { 1 } else { 2 };
            continue;
        }
        let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        if marker == 0xee && b.get(i + 4..i + 9) == Some(b"Adobe") {
            adobe = true;
        }
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            return (b[i + 9], adobe);
        }
        i += 2 + len;
    }
    (3, adobe)
}

/// The 8-bit pixels of a PNG.
struct Pixels {
    samples: Vec<u8>,
    /// Alpha samples, when some pixel is not opaque.
    alpha: Option<Vec<u8>>,
    gray: bool,
    width: u32,
    height: u32,
}

fn decode_png(bytes: &[u8]) -> Option<Pixels> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let (channels, gray) = match info.color_type {
        png::ColorType::Grayscale => (1, true),
        png::ColorType::GrayscaleAlpha => (2, true),
        png::ColorType::Rgb => (3, false),
        png::ColorType::Rgba => (4, false),
        png::ColorType::Indexed => return None,
    };
    let has_alpha = channels == 2 || channels == 4;
    if !has_alpha {
        return Some(Pixels {
            samples: buf,
            alpha: None,
            gray,
            width: info.width,
            height: info.height,
        });
    }
    let color = channels - 1;
    let pixels = buf.len() / channels;
    let mut samples = Vec::with_capacity(pixels * color);
    let mut alpha = Vec::with_capacity(pixels);
    for px in buf.chunks_exact(channels) {
        samples.extend_from_slice(&px[..color]);
        alpha.push(px[color]);
    }
    let opaque = alpha.iter().all(|&a| a == 255);
    Some(Pixels {
        samples,
        alpha: (!opaque).then_some(alpha),
        gray,
        width: info.width,
        height: info.height,
    })
}

pub(crate) fn write_outline(
    pdf: &mut Pdf,
    outline: Ref,
    headings: &[(u8, String, usize, f32)],
    pages: &[Ref],
    next: &mut impl FnMut() -> Ref,
) {
    let ids: Vec<Ref> = headings.iter().map(|_| next()).collect();
    // Parent of each heading: the nearest earlier heading of a higher level.
    let mut parents: Vec<Option<usize>> = Vec::with_capacity(headings.len());
    let mut stack: Vec<usize> = Vec::new();
    for (i, (level, ..)) in headings.iter().enumerate() {
        while stack.last().is_some_and(|&p| headings[p].0 >= *level) {
            stack.pop();
        }
        parents.push(stack.last().copied());
        stack.push(i);
    }
    let children = |parent: Option<usize>| -> Vec<usize> {
        (0..headings.len())
            .filter(|&i| parents[i] == parent)
            .collect()
    };
    let roots = children(None);
    pdf.outline(outline)
        .first(ids[roots[0]])
        .last(ids[*roots.last().unwrap()])
        .count(roots.len() as i32);
    for i in 0..headings.len() {
        let siblings = children(parents[i]);
        let position = siblings.iter().position(|&s| s == i).unwrap();
        let kids = children(Some(i));
        let (_, title, page, y) = &headings[i];
        let title = if title.is_empty() {
            "—"
        } else {
            title.as_str()
        };
        let mut item = pdf.outline_item(ids[i]);
        item.title(TextStr(title))
            .parent(parents[i].map_or(outline, |p| ids[p]));
        if position > 0 {
            item.prev(ids[siblings[position - 1]]);
        }
        if let Some(&n) = siblings.get(position + 1) {
            item.next(ids[n]);
        }
        if !kids.is_empty() {
            item.first(ids[kids[0]])
                .last(ids[*kids.last().unwrap()])
                .count(-(kids.len() as i32));
        }
        item.dest().page(pages[*page]).xyz(0.0, *y + 4.0, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_become_pdfs() {
        let blocks = ir::from_markdown(
            "# Título\n\nTexto com **negrito** e [link](https://example.com).\n\n- um\n- dois\n\n\
             | a | b |\n| --- | --: |\n| x | 1 |\n\n```\ncode\n```\n\n> quote\n",
        );
        let pdf = write(&blocks, Page::Document).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(pdf.len() > 1000);
    }

    #[test]
    fn long_documents_break_into_pages() {
        let paragraph = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(20);
        let md = format!("# Long\n\n{}", format!("{paragraph}\n\n").repeat(40));
        let blocks = ir::from_markdown(&md);
        let pdf = write(&blocks, Page::Document).unwrap();
        let count = pdf.windows(10).filter(|w| w == b"/Type /Pag").count();
        assert!(count > 5, "{count}");
    }
}
