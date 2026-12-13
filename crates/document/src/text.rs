//! Plain text: decoding with the encodings text files use in practice, and conversion of
//! plain text to Markdown and HTML.

use crate::html_page;

/// Decodes text as UTF-8 (with or without a byte order mark) or UTF-16 (with one). Bytes
/// that are not valid UTF-8 are read as Windows-1252, the usual encoding of older text
/// files in Western languages, rather than replaced with U+FFFD.
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return decode(rest);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| windows_1252(b)).collect(),
    }
}

fn utf16(bytes: &[u8], read: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|&c| read(c));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn windows_1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9F => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

/// Line endings normalized to `\n`.
pub fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// Paragraphs: runs of lines separated by blank lines.
fn paragraphs(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.split("\n\n")
        .map(|p| p.lines().collect::<Vec<_>>())
        .filter(|lines| lines.iter().any(|l| !l.trim().is_empty()))
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Each paragraph becomes a `<p>`, and each line break inside it a `<br>`.
pub fn to_html(text: &str) -> String {
    let text = normalize_newlines(text);
    let mut body = String::new();
    for lines in paragraphs(&text) {
        body.push_str("<p>");
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                body.push_str("<br>\n");
            }
            body.push_str(&escape_html(line));
        }
        body.push_str("</p>\n");
    }
    let title = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    html_page(title, &body)
}

/// Markdown that renders as the text does: characters with a meaning in Markdown are
/// escaped and each line break is kept with a hard break.
pub fn to_markdown(text: &str) -> String {
    let text = normalize_newlines(text);
    let mut out = String::new();
    for lines in paragraphs(&text) {
        let last = lines.len() - 1;
        for (i, line) in lines.iter().enumerate() {
            out.push_str(&escape_markdown_line(line));
            out.push_str(if i < last { "\\\n" } else { "\n" });
        }
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

pub(crate) fn escape_markdown_line(line: &str) -> String {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let mut out = String::with_capacity(line.len() + 8);
    // Leading spaces would turn the line into a code block; non-breaking ones keep the look.
    out.extend(indent.chars().map(|c| {
        if c == '\t' {
            "\u{a0}\u{a0}\u{a0}\u{a0}"
        } else {
            "\u{a0}"
        }
    }));
    // Markers that only count at the start of a line: headings, quotes, lists, rules,
    // setext underlines, and the dot or parenthesis of "1." / "1)".
    let block_marker = trimmed.starts_with(['#', '>', '-', '+', '=', '*', '_']);
    let ordered_at = ordered_marker(trimmed).then(|| dot_index(trimmed));
    for (i, c) in trimmed.chars().enumerate() {
        let inline = matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~'
        );
        if inline || (i == 0 && block_marker) || Some(i) == ordered_at {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Whether the line starts like an ordered list item ("12. " or "3) ").
fn ordered_marker(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let mut rest = line[digits..].chars();
    digits > 0
        && digits <= 9
        && matches!(rest.next(), Some('.' | ')'))
        && matches!(rest.next(), None | Some(' ' | '\t'))
}

fn dot_index(line: &str) -> usize {
    line.chars().take_while(char::is_ascii_digit).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_are_detected() {
        assert_eq!(decode("olá".as_bytes()), "olá");
        assert_eq!(decode(b"\xEF\xBB\xBFhi"), "hi");
        assert_eq!(decode(b"\xFF\xFEh\0i\0"), "hi");
        assert_eq!(decode(b"\xFE\xFF\0h\0i"), "hi");
        // "ação" in Windows-1252, with a curly quote.
        assert_eq!(decode(b"a\xE7\xE3o \x93x\x94"), "ação “x”");
    }

    #[test]
    fn markdown_escapes_only_what_matters() {
        assert_eq!(to_markdown("# not a heading"), "\\# not a heading\n");
        assert_eq!(to_markdown("1. not a list"), "1\\. not a list\n");
        assert_eq!(to_markdown("a *b* c"), "a \\*b\\* c\n");
        assert_eq!(to_markdown("one\ntwo\n\nthree"), "one\\\ntwo\n\nthree\n");
        assert_eq!(to_markdown("price: 5.00"), "price: 5.00\n");
    }
}
