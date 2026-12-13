//! PDF input: the text of a PDF, rebuilt into a document.
//!
//! A PDF positions characters on pages; it has no paragraphs. They are rebuilt from the
//! positions and sizes of the characters: lines from characters on one baseline,
//! paragraphs from line spacing and indentation, headings from larger text, lists from
//! bullet and number markers. Page numbers and running headers are dropped, words split
//! by a hyphen at the end of a line are joined, and a paragraph that runs over a page
//! break is kept whole. Scanned pages hold pictures of text, which needs OCR.

use crate::ir::{self, Block, Inline, ListItem};
use converter_core::{ConvertError, Result};
use pdf_extract::{MediaBox, OutputDev, OutputError, Transform};
use std::collections::HashMap;

struct Glyph {
    x: f64,
    /// Distance from the top of the page.
    y: f64,
    size: f64,
    advance: f64,
    text: String,
}

#[derive(Default)]
struct Collector {
    pages: Vec<(f64, f64, Vec<Glyph>)>,
    current: Vec<Glyph>,
    top: f64,
    left: f64,
    width: f64,
    height: f64,
}

impl OutputDev for Collector {
    fn begin_page(
        &mut self,
        _: u32,
        media: &MediaBox,
        _: Option<(f64, f64, f64, f64)>,
    ) -> std::result::Result<(), OutputError> {
        self.top = media.ury;
        self.left = media.llx;
        self.width = media.urx - media.llx;
        self.height = media.ury - media.lly;
        self.current.clear();
        Ok(())
    }

    fn end_page(&mut self) -> std::result::Result<(), OutputError> {
        let glyphs = std::mem::take(&mut self.current);
        self.pages.push((self.width, self.height, glyphs));
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        _: f64,
        font_size: f64,
        text: &str,
    ) -> std::result::Result<(), OutputError> {
        // Rotated text (watermarks, axis labels) is left out.
        if trm.m12.abs() > trm.m11.abs() * 0.1 || trm.m21.abs() > trm.m22.abs() * 0.1 {
            return Ok(());
        }
        let size = font_size * (trm.m11 * trm.m22).abs().sqrt();
        if !size.is_finite() || size <= 0.0 {
            return Ok(());
        }
        self.current.push(Glyph {
            x: trm.m31 - self.left,
            y: self.top - trm.m32,
            size,
            advance: width * size,
            text: text.to_string(),
        });
        Ok(())
    }

    fn begin_word(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }

    fn end_word(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> std::result::Result<(), OutputError> {
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Line {
    text: String,
    x0: f64,
    x1: f64,
    y: f64,
    size: f64,
}

pub fn read(input: &[u8]) -> Result<Vec<Block>> {
    let mut doc = pdf_extract::Document::load_mem(input)
        .map_err(|e| ConvertError::Decode(format!("not a readable PDF file: {e}")))?;
    let mut collector = Collector::default();
    let result = if doc.is_encrypted() {
        // Files with only an owner password open without one.
        pdf_extract::output_doc_encrypted(&mut doc, &mut collector, "")
    } else {
        pdf_extract::output_doc(&doc, &mut collector)
    };
    result.map_err(|e| match e {
        OutputError::PdfError(_) if doc.is_encrypted() => {
            ConvertError::Decode("the PDF is protected by a password".into())
        }
        e => ConvertError::Decode(format!("could not read the PDF: {e:?}")),
    })?;
    let pages: Vec<(f64, f64, Vec<Line>)> = collector
        .pages
        .into_iter()
        .map(|(w, h, glyphs)| (w, h, lines(glyphs)))
        .collect();
    let blocks = build(pages);
    if blocks.is_empty() {
        return Err(ConvertError::Decode(
            "the PDF has no text to extract: it may be a scanned image, which needs OCR".into(),
        ));
    }
    Ok(blocks)
}

/// Characters to lines, in the order the page draws them.
fn lines(glyphs: Vec<Glyph>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut current: Option<Line> = None;
    let mut space = false;
    for g in glyphs {
        let blank = g.text.trim().is_empty();
        if let Some(line) = &mut current {
            let same_line = (g.y - line.y).abs() < 0.5 * g.size.max(line.size)
                && g.x > line.x0 - g.size
                && g.x >= line.x1 - g.size * 0.6;
            if same_line {
                if blank {
                    space = true;
                    line.x1 = line.x1.max(g.x + g.advance);
                    continue;
                }
                let gap = g.x - line.x1;
                if (space || gap > g.size * 0.15) && !line.text.ends_with(' ') {
                    line.text.push(' ');
                }
                line.text.push_str(&g.text);
                line.x1 = g.x + g.advance;
                // The size of a line is that of most of its text: a superscript does not
                // make a heading.
                if g.size > line.size && line.text.chars().count() < 3 {
                    line.size = g.size;
                }
                space = false;
                continue;
            }
            out.push(current.take().unwrap());
        }
        space = false;
        if blank {
            continue;
        }
        current = Some(Line {
            text: g.text.clone(),
            x0: g.x,
            x1: g.x + g.advance,
            y: g.y,
            size: g.size,
        });
    }
    out.extend(current);
    for line in &mut out {
        line.text = line.text.trim().to_string();
    }
    out.retain(|l| !l.text.is_empty());
    out
}

/// Page numbers, and headers or footers repeated on many pages, are not content.
fn drop_furniture(pages: &mut [(f64, f64, Vec<Line>)]) {
    let key = |l: &Line| -> String {
        l.text
            .chars()
            .map(|c| if c.is_ascii_digit() { '#' } else { c })
            .collect()
    };
    let edge = |l: &Line, h: f64| l.y < h * 0.09 || l.y > h * 0.91;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, h, lines) in pages.iter() {
        let mut seen = std::collections::HashSet::new();
        for l in lines.iter().filter(|l| edge(l, *h)) {
            if seen.insert(key(l)) {
                *counts.entry(key(l)).or_default() += 1;
            }
        }
    }
    let page_count = pages.len();
    let repeated =
        |k: &str| page_count >= 3 && counts.get(k).copied().unwrap_or(0) * 2 >= page_count;
    for (_, h, lines) in pages.iter_mut() {
        let h = *h;
        lines.retain(|l| {
            if !edge(l, h) {
                return true;
            }
            let t = l.text.trim();
            let page_number = t.len() <= 12
                && t.chars().any(|c| c.is_ascii_digit())
                && t.split_whitespace().all(|w| {
                    w.chars()
                        .all(|c| c.is_ascii_digit() || "/|-–—.".contains(c))
                        || w.len() <= 6
                });
            !(page_number && t.chars().filter(|c| c.is_alphabetic()).count() <= 6)
                && !repeated(&key(l))
        });
    }
}

/// A list marker at the start of a line: whether it is numbered, the number, and where
/// the text starts.
fn marker(text: &str) -> Option<(bool, u64, usize)> {
    let first = text.chars().next()?;
    if "•◦▪▫‣●○■□➢►–-*·".contains(first) {
        let rest = &text[first.len_utf8()..];
        if rest.starts_with(' ') || rest.starts_with('\t') || "•◦▪▫‣●○■□➢►·".contains(first)
        {
            return Some((false, 1, first.len_utf8()));
        }
        return None;
    }
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let after = &text[digits..];
        if (after.starts_with(". ") || after.starts_with(") ")) && after.len() > 2 {
            let n = text[..digits].parse().ok()?;
            return Some((true, n, digits + 1));
        }
    }
    None
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .ends_with(['.', '!', '?', ':', ';', '"', '”', ')', '»'])
}

/// Joins the lines of a paragraph: words broken by a hyphen are put back together.
fn join(lines: &[&str]) -> String {
    let mut out = String::new();
    for line in lines {
        let line = line.trim();
        if out.ends_with('-')
            && !out.ends_with(" -")
            && line.chars().next().is_some_and(char::is_lowercase)
        {
            out.pop();
        } else if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

enum Para {
    Text(Vec<String>, f64),
    Item(bool, u64, f64, Vec<String>),
}

fn build(mut pages: Vec<(f64, f64, Vec<Line>)>) -> Vec<Block> {
    drop_furniture(&mut pages);
    // The body size: the size most of the text is set in.
    let mut by_size: HashMap<i64, usize> = HashMap::new();
    for (_, _, lines) in &pages {
        for l in lines {
            *by_size.entry((l.size * 2.0).round() as i64).or_default() += l.text.chars().count();
        }
    }
    let body = by_size
        .iter()
        .max_by_key(|(size, n)| (**n, -**size))
        .map_or(11.0, |(s, _)| *s as f64 / 2.0);
    // Larger sizes used for short lines are heading levels, largest first.
    let mut heading_sizes: Vec<i64> = by_size
        .keys()
        .copied()
        .filter(|s| *s as f64 / 2.0 >= body * 1.15)
        .collect();
    heading_sizes.sort_unstable_by(|a, b| b.cmp(a));
    heading_sizes.truncate(4);
    let level_of = |size: f64| -> Option<u8> {
        let key = (size * 2.0).round() as i64;
        heading_sizes
            .iter()
            .position(|s| *s == key)
            .map(|i| i as u8 + 1)
    };

    // The usual distance between lines of a paragraph, relative to their size: the most
    // common gap between neighbouring lines of the same size.
    let mut gaps: HashMap<i64, usize> = HashMap::new();
    for (_, _, lines) in &pages {
        for pair in lines.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let gap = b.y - a.y;
            if (a.size - b.size).abs() < 0.6 && gap > 0.0 && gap < a.size * 3.0 {
                *gaps
                    .entry(((gap / a.size) * 20.0).round() as i64)
                    .or_default() += 1;
            }
        }
    }
    let leading = gaps
        .iter()
        .max_by_key(|(ratio, n)| (**n, -**ratio))
        .map_or(1.2, |(r, _)| *r as f64 / 20.0)
        .clamp(1.0, 2.6);

    let mut paras: Vec<Para> = Vec::new();
    // Whether the last paragraph of the previous page may continue on this one.
    for (width, _, lines) in &pages {
        let right = lines.iter().map(|l| l.x1).fold(0.0, f64::max).min(*width);
        let left = lines.iter().map(|l| l.x0).fold(f64::MAX, f64::min);
        let text_width = (right - left).max(1.0);
        let mut previous: Option<&Line> = None;
        let mut page_start = true;
        for line in lines {
            let heading = level_of(line.size).is_some() && line.text.chars().count() <= 200;
            let new_block = match previous {
                None => true,
                Some(p) => {
                    let gap = line.y - p.y;
                    let spacing = p.size.max(line.size) * (leading + 0.35);
                    // The lines of a list item after the first are indented to its text.
                    let in_item =
                        matches!(paras.last(), Some(Para::Item(_, _, x, _)) if line.x0 > *x);
                    (line.size - p.size).abs() > 0.6
                        || gap > spacing
                        || gap < -p.size
                        || marker(&line.text).is_some()
                        || (p.x1 < right - text_width * 0.12 && ends_sentence(&p.text))
                        || (line.x0 > p.x0 + line.size * 0.9 && !in_item)
                }
            };
            let continues = page_start
                && !heading
                && marker(&line.text).is_none()
                && line.text.chars().next().is_some_and(char::is_lowercase)
                && match paras.last() {
                    Some(Para::Text(t, size)) => {
                        (size - line.size).abs() < 0.6
                            && !t.last().is_some_and(|l| ends_sentence(l))
                    }
                    _ => false,
                };
            page_start = false;
            if continues || !new_block {
                match paras.last_mut() {
                    Some(Para::Text(t, _)) | Some(Para::Item(_, _, _, t)) => {
                        t.push(line.text.clone())
                    }
                    None => paras.push(Para::Text(vec![line.text.clone()], line.size)),
                }
            } else if let Some((ordered, number, at)) = marker(&line.text) {
                let text = line.text[at..].trim().to_string();
                paras.push(Para::Item(ordered, number, line.x0, vec![text]));
            } else {
                paras.push(Para::Text(vec![line.text.clone()], line.size));
            }
            previous = Some(line);
        }
    }

    let mut blocks = Vec::new();
    let mut items: Vec<(bool, u64, f64, String)> = Vec::new();
    let flush = |items: &mut Vec<(bool, u64, f64, String)>, blocks: &mut Vec<Block>| {
        if items.is_empty() {
            return;
        }
        let min_x = items.iter().map(|i| i.2).fold(f64::MAX, f64::min);
        let list: Vec<ListItem> = items
            .drain(..)
            .map(|(ordered, number, x, text)| ListItem {
                level: ((x - min_x) / (body * 1.5)).round().clamp(0.0, 8.0) as u8,
                ordered,
                number,
                content: vec![ir::text(text)],
            })
            .collect();
        blocks.extend(ir::build_lists(&list));
    };
    for para in paras {
        match para {
            Para::Item(ordered, number, x, lines) => {
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                items.push((ordered, number, x, join(&refs)));
            }
            Para::Text(lines, size) => {
                flush(&mut items, &mut blocks);
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                let text = join(&refs);
                let inlines: Vec<Inline> = vec![ir::text(text.clone())];
                match level_of(size) {
                    Some(level) if text.chars().count() <= 200 && lines.len() <= 3 => {
                        blocks.push(Block::Heading(level, inlines));
                    }
                    _ => blocks.push(Block::Paragraph(inlines)),
                }
            }
        }
    }
    flush(&mut items, &mut blocks);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x0: f64, y: f64, size: f64) -> Line {
        Line {
            text: text.into(),
            x0,
            x1: x0 + text.len() as f64 * size * 0.5,
            y,
            size,
        }
    }

    #[test]
    fn markers_start_list_items() {
        assert_eq!(marker("• item"), Some((false, 1, 3)));
        assert_eq!(marker("12. item"), Some((true, 12, 3)));
        assert_eq!(marker("- item"), Some((false, 1, 1)));
        assert_eq!(marker("-5 degrees"), None);
        assert_eq!(marker("2024. Fim"), None);
    }

    #[test]
    fn hyphenated_words_are_joined() {
        assert_eq!(join(&["uma pala-", "vra quebrada"]), "uma palavra quebrada");
        assert_eq!(join(&["Norte -", "Sul"]), "Norte - Sul");
    }

    #[test]
    fn structure_is_rebuilt_from_positions() {
        let page = vec![
            line("Report", 50.0, 60.0, 20.0),
            line(
                "This is the first line of a paragraph that is long and",
                50.0,
                100.0,
                10.0,
            ),
            line("continues here.", 50.0, 113.0, 10.0),
            line("• first", 60.0, 140.0, 10.0),
            line("• second", 60.0, 153.0, 10.0),
            line("3", 290.0, 780.0, 10.0),
        ];
        let blocks = build(vec![(595.0, 842.0, page)]);
        let md = ir::to_markdown(&blocks);
        assert_eq!(
            md,
            "# Report\n\nThis is the first line of a paragraph that is long and continues here.\n\n- first\n- second\n"
        );
    }
}
