//! Markdown (CommonMark with the GitHub extensions) to HTML and to plain text.

use crate::html_page;
use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES
}

/// A standalone HTML page, titled after the first heading.
pub fn to_html(markdown: &str) -> String {
    let mut body = String::with_capacity(markdown.len() * 3 / 2);
    pulldown_cmark::html::push_html(&mut body, Parser::new_ext(markdown, options()));
    html_page(&title(markdown), &body)
}

/// Text of the first heading, or nothing.
fn title(markdown: &str) -> String {
    let mut in_heading = false;
    let mut title = String::new();
    for event in Parser::new_ext(markdown, options()) {
        match event {
            Event::Start(Tag::Heading { .. }) => in_heading = true,
            Event::End(TagEnd::Heading(_)) => return title,
            Event::Text(t) | Event::Code(t) if in_heading => title.push_str(&t),
            _ => {}
        }
    }
    title
}

/// Plain text that keeps the document's structure readable: underlined headings, list
/// markers, indented code, aligned tables, and link targets after their text.
pub fn to_text(markdown: &str) -> String {
    let mut w = TextWriter::default();
    for event in Parser::new_ext(markdown, options()) {
        w.event(event);
    }
    w.finish()
}

#[derive(Default)]
struct TextWriter {
    out: String,
    /// Prefixes of the enclosing blocks ("> " for quotes, indentation for list items).
    prefixes: Vec<String>,
    /// Text replacing the innermost prefix on the next line: a list item's marker.
    marker: Option<String>,
    at_line_start: bool,
    /// Blank lines owed before the next block.
    pending_blank: bool,
    lists: Vec<Option<u64>>,
    heading: Option<(HeadingLevel, usize)>,
    links: Vec<String>,
    image: Option<String>,
    table: Option<Table>,
}

#[derive(Default)]
struct Table {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<String>>,
    header_rows: usize,
    cell: Option<String>,
}

impl TextWriter {
    fn start_block(&mut self) {
        if !self.out.is_empty() {
            if !self.at_line_start {
                self.newline();
            }
            if self.pending_blank {
                self.newline();
            }
        }
        self.pending_blank = false;
    }

    fn end_block(&mut self) {
        if !self.at_line_start {
            self.newline();
        }
        self.pending_blank = true;
    }

    fn newline(&mut self) {
        // Trailing spaces from the prefix of an empty line are noise.
        self.out.truncate(self.out.trim_end_matches(' ').len());
        self.out.push('\n');
        self.at_line_start = true;
    }

    fn write(&mut self, text: &str) {
        if let Some(table) = &mut self.table {
            if let Some(cell) = &mut table.cell {
                cell.push_str(text);
            }
            return;
        }
        if let Some(alt) = &mut self.image {
            alt.push_str(text);
            return;
        }
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            if line.is_empty() {
                continue;
            }
            if self.at_line_start {
                self.write_prefix();
            }
            self.out.push_str(line);
            if let Some((_, len)) = &mut self.heading {
                *len += line.chars().count();
            }
        }
    }

    fn write_prefix(&mut self) {
        let last = self.prefixes.len().saturating_sub(1);
        for (i, p) in self.prefixes.iter().enumerate() {
            match (&self.marker, i == last) {
                (Some(marker), true) => self.out.push_str(marker),
                _ => self.out.push_str(p),
            }
        }
        self.marker = None;
        self.at_line_start = false;
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.write(&t),
            Event::Code(t) => self.write(&t),
            Event::Html(_) | Event::InlineHtml(_) => {}
            Event::InlineMath(t) | Event::DisplayMath(t) => self.write(&t),
            Event::FootnoteReference(name) => self.write(&format!("[{name}]")),
            Event::SoftBreak | Event::HardBreak => self.write("\n"),
            Event::Rule => {
                self.start_block();
                self.write("----------");
                self.end_block();
            }
            Event::TaskListMarker(done) => self.write(if done { "[x] " } else { "[ ] " }),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.start_block(),
            Tag::Heading { level, .. } => {
                self.start_block();
                self.heading = Some((level, 0));
            }
            Tag::BlockQuote(_) => {
                self.start_block();
                self.prefixes.push("> ".into());
            }
            Tag::CodeBlock(_) => {
                self.start_block();
                self.prefixes.push("    ".into());
            }
            Tag::List(start) => {
                if self.lists.is_empty() {
                    self.start_block();
                }
                self.lists.push(start);
            }
            Tag::Item => {
                if !self.at_line_start {
                    self.newline();
                }
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => "- ".into(),
                };
                self.prefixes.push(" ".repeat(marker.len()));
                self.marker = Some(marker);
            }
            Tag::FootnoteDefinition(name) => {
                self.start_block();
                self.write(&format!("[{name}] "));
            }
            Tag::Table(alignments) => {
                self.start_block();
                self.table = Some(Table {
                    alignments,
                    ..Table::default()
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.rows.push(Vec::new());
                }
            }
            Tag::TableCell => {
                if let Some(t) = &mut self.table {
                    t.cell = Some(String::new());
                }
            }
            Tag::Link { dest_url, .. } => self.links.push(dest_url.to_string()),
            Tag::Image { .. } => self.image = Some(String::new()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.end_block(),
            TagEnd::Heading(_) => {
                if let Some((level, len)) = self.heading.take() {
                    let underline = match level {
                        HeadingLevel::H1 => Some('='),
                        HeadingLevel::H2 => Some('-'),
                        _ => None,
                    };
                    if let Some(c) = underline {
                        self.newline();
                        self.write(&c.to_string().repeat(len.max(3)));
                    }
                }
                self.end_block();
            }
            TagEnd::BlockQuote(_) | TagEnd::CodeBlock => {
                self.prefixes.pop();
                self.end_block();
            }
            TagEnd::List(_) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.end_block();
                }
            }
            TagEnd::Item => {
                self.prefixes.pop();
                self.marker = None;
                // Items of a tight list hold their text directly.
                if !self.at_line_start {
                    self.newline();
                }
                self.pending_blank = false;
            }
            TagEnd::FootnoteDefinition => self.end_block(),
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.write_table(&table);
                }
                self.end_block();
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.header_rows = t.rows.len();
                }
            }
            TagEnd::TableCell => {
                if let Some(t) = &mut self.table {
                    if let (Some(cell), Some(row)) = (t.cell.take(), t.rows.last_mut()) {
                        row.push(cell.trim().to_owned());
                    }
                }
            }
            TagEnd::Link => {
                if let Some(url) = self.links.pop() {
                    let text_is_url = self.out.ends_with(&url);
                    if !url.is_empty() && !text_is_url && !url.starts_with('#') {
                        self.write(&format!(" ({url})"));
                    }
                }
            }
            TagEnd::Image => {
                if let Some(alt) = self.image.take() {
                    if !alt.is_empty() {
                        self.write(&format!("[{alt}]"));
                    }
                }
            }
            _ => {}
        }
    }

    fn write_table(&mut self, table: &Table) {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let width = |c: usize| {
            table
                .rows
                .iter()
                .filter_map(|r| r.get(c))
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(0)
                .max(3)
        };
        let widths: Vec<usize> = (0..columns).map(width).collect();
        let pad = |text: &str, c: usize| {
            let fill = widths[c].saturating_sub(text.chars().count());
            match table.alignments.get(c) {
                Some(Alignment::Right) => format!("{}{text}", " ".repeat(fill)),
                Some(Alignment::Center) => {
                    format!(
                        "{}{text}{}",
                        " ".repeat(fill / 2),
                        " ".repeat(fill - fill / 2)
                    )
                }
                _ => format!("{text}{}", " ".repeat(fill)),
            }
        };
        for (r, row) in table.rows.iter().enumerate() {
            let line: Vec<String> = (0..columns)
                .map(|c| pad(row.get(c).map_or("", String::as_str), c))
                .collect();
            self.write(line.join(" | ").trim_end());
            self.newline();
            if r + 1 == table.header_rows {
                let rule: Vec<String> = widths.iter().map(|&w| "-".repeat(w)).collect();
                self.write(&rule.join("-+-"));
                self.newline();
            }
        }
    }

    fn finish(mut self) -> String {
        self.out.truncate(self.out.trim_end().len());
        self.out.push('\n');
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_page_has_the_rendered_markdown() {
        let html = to_html("# Title & more\n\nSome *text*.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<title>Title &amp; more</title>"));
        assert!(html.contains("<h1>Title &amp; more</h1>"));
        assert!(html.contains("<em>text</em>"));
        assert!(html.contains("<table>"));
    }

    #[test]
    fn text_keeps_the_structure() {
        let md = "# Title\n\nIntro with a [link](https://example.com) and `code`.\n\n\
                  - one\n- two\n  - nested\n\n1. first\n2. second\n\n> quoted\n> text\n\n\
                  ```\nlet x = 1;\n```\n\n| Name | Qty |\n|:-----|----:|\n| apple | 3 |\n";
        let text = to_text(md);
        let expected = "Title\n=====\n\n\
                        Intro with a link (https://example.com) and code.\n\n\
                        - one\n- two\n  - nested\n\n1. first\n2. second\n\n> quoted\n> text\n\n\
                        \x20   let x = 1;\n\n\
                        Name  | Qty\n------+----\napple |   3\n";
        assert_eq!(text, expected, "\n{text}");
    }
}
