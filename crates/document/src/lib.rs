//! Document and data conversion backend.
//!
//! Documents: Markdown, HTML and plain text. Data: JSON, YAML, TOML and CSV. Text is
//! decoded from UTF-8, UTF-16 or Windows-1252 and always written as UTF-8.

mod data;
mod markdown;
mod text;

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};

pub struct DocumentConverter;

impl DocumentConverter {
    pub const DOCUMENTS: [&'static str; 3] = ["MD", "HTML", "TXT"];
    pub const DATA: [&'static str; 4] = ["JSON", "YAML", "TOML", "CSV"];

    fn category(id: &str) -> Option<&'static str> {
        if Self::DOCUMENTS.contains(&id) {
            Some("document")
        } else if Self::DATA.contains(&id) {
            Some("data")
        } else {
            None
        }
    }

    pub fn mime_type(format: &str) -> &'static str {
        match format.to_uppercase().as_str() {
            "MD" => "text/markdown; charset=utf-8",
            "HTML" => "text/html; charset=utf-8",
            "TXT" => "text/plain; charset=utf-8",
            "JSON" => "application/json",
            "YAML" => "application/yaml",
            "TOML" => "application/toml",
            "CSV" => "text/csv; charset=utf-8",
            _ => "application/octet-stream",
        }
    }
}

impl Converter for DocumentConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        match (from, to) {
            (Format::Document(a), Format::Document(b)) | (Format::Data(a), Format::Data(b)) => {
                a != b && Self::category(a).is_some() && Self::category(a) == Self::category(b)
            }
            _ => false,
        }
    }

    fn convert_with(
        &self,
        input: &[u8],
        from: &Format,
        to: &Format,
        _options: &Options,
        progress: Progress<'_>,
    ) -> Result<ConversionResult> {
        if !self.supports(from, to) {
            return Err(ConvertError::Unsupported(format!(
                "cannot convert {from} to {to}"
            )));
        }
        progress(0.0);
        let source = text::decode(input);
        let output = match (from.as_str(), to.as_str()) {
            ("MD", "HTML") => markdown::to_html(&source),
            ("MD", "TXT") => markdown::to_text(&source),
            ("HTML", "MD") => html_to_markdown(&source)?,
            ("HTML", "TXT") => markdown::to_text(&html_to_markdown(&source)?),
            ("TXT", "HTML") => text::to_html(&source),
            ("TXT", "MD") => text::to_markdown(&source),
            (src, dst) => {
                let value = data::parse(&source, src)?;
                progress(0.5);
                data::write(&value, dst)?
            }
        };
        progress(1.0);
        Ok(ConversionResult {
            data: output.into_bytes(),
            mime: Self::mime_type(to.as_str()).to_string(),
        })
    }
}

/// Markdown for the visible content of a page: scripts, styles and the `<head>` are left
/// out.
fn html_to_markdown(html: &str) -> Result<String> {
    let converter = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec![
            "head", "script", "style", "noscript", "template", "iframe",
        ])
        .options(htmd::options::Options {
            bullet_list_marker: htmd::options::BulletListMarker::Dash,
            ul_bullet_spacing: 1,
            ol_number_spacing: 1,
            ..Default::default()
        })
        .build();
    let mut markdown = converter
        .convert(html)
        .map_err(|e| ConvertError::Decode(format!("invalid HTML: {e}")))?;
    markdown.truncate(markdown.trim_end().len());
    markdown.push('\n');
    Ok(markdown)
}

/// A standalone page: UTF-8, readable on any screen, light and dark.
pub(crate) fn html_page(title: &str, body: &str) -> String {
    const STYLE: &str = "\
:root{color-scheme:light dark}\
body{max-width:46rem;margin:2rem auto;padding:0 1rem;font:16px/1.6 system-ui,sans-serif}\
pre,code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:.9em}\
pre{padding:.8rem 1rem;overflow:auto;background:rgba(127,127,127,.12);border-radius:6px}\
table{border-collapse:collapse}th,td{border:1px solid rgba(127,127,127,.4);padding:.3rem .6rem}\
blockquote{margin:0;padding-left:1rem;border-left:4px solid rgba(127,127,127,.4)}\
img{max-width:100%}";
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        text::escape_html(title.trim())
    )
}
