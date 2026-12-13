//! Document and data conversion backend.
//!
//! Documents: Markdown, HTML, plain text, Word (DOCX), PowerPoint (PPTX) and PDF. Data:
//! JSON, YAML, TOML and CSV; a CSV file is also a table that documents can show, and a
//! document's first table can be saved as CSV. Text is decoded from UTF-8, UTF-16 or
//! Windows-1252 and always written as UTF-8.
//!
//! Between Word, PowerPoint and PDF, files keep their look: they are read as placed pages
//! (`canvas`) and written from them. Conversions between Markdown, HTML and text keep
//! their direct paths; the others go through the document model in [`ir`].

#[cfg(feature = "office")]
mod canvas;
#[cfg(feature = "office")]
mod canvas_office;
#[cfg(feature = "office")]
mod canvas_pdf;
#[cfg(feature = "office")]
mod chart;
mod data;
#[cfg(feature = "office")]
mod docx;
#[cfg(feature = "office")]
mod drawingml;
#[cfg(feature = "office")]
mod fonts;
#[cfg(feature = "office")]
mod geometry;
#[cfg_attr(not(feature = "office"), allow(dead_code))]
mod ir;
mod markdown;
#[cfg(feature = "office")]
mod metafile;
#[cfg(feature = "office")]
mod metrics;
#[cfg(feature = "office")]
mod ooxml;
#[cfg(feature = "office")]
mod pdf_canvas;
#[cfg(feature = "office")]
mod pdf_read;
#[cfg(feature = "office")]
mod pdf_write;
#[cfg(feature = "office")]
mod pptx;
#[cfg(feature = "office")]
mod slides;
mod table;
mod text;
#[cfg(feature = "office")]
mod word;
#[cfg(feature = "office")]
mod xml;

#[cfg(feature = "office")]
pub use fonts::add_font;

/// The font files a conversion draws with, so that a caller can register only those
/// ([`add_font`]). Word and PowerPoint files are scanned for the fonts they name; other
/// sources use Liberation Sans and Mono.
#[cfg(feature = "office")]
pub fn fonts_for(input: &[u8], from: &str, to: &str) -> Vec<String> {
    use fonts::{Face, Family};
    if !to.eq_ignore_ascii_case("PDF") {
        return Vec::new();
    }
    let from = from.to_ascii_uppercase();
    let faces: Vec<Face> = match from.as_str() {
        "DOCX" | "PPTX" => office_faces(input),
        "TXT" => vec![Face::REGULAR],
        "CSV" => vec![Face::REGULAR, Face::new(Family::Sans, true, false)],
        _ => [(false, false), (true, false), (false, true), (true, true)]
            .iter()
            .map(|&(b, i)| Face::new(Family::Sans, b, i))
            .chain([Face::MONO, Face::new(Family::Mono, true, false)])
            .collect(),
    };
    let mut names: Vec<String> = faces.iter().map(|f| f.file()).collect();
    names.dedup();
    if has_emoji(input, &from) {
        names.push(Face::new(Family::Emoji, false, false).file());
    }
    names
}

/// Whether a document has emoji, which need a font of their own.
#[cfg(feature = "office")]
fn has_emoji(input: &[u8], from: &str) -> bool {
    match from {
        "DOCX" | "PPTX" => {
            let Ok(mut package) = ooxml::Package::open(input, "Office") else {
                return false;
            };
            package.names().iter().any(|name| {
                (name.starts_with("word/") || name.starts_with("ppt/"))
                    && name.ends_with(".xml")
                    && package
                        .text(name)
                        .is_some_and(|t| t.chars().any(fonts::is_emoji))
            })
        }
        _ => text::decode(input).chars().any(fonts::is_emoji),
    }
}

/// Faces a Word or PowerPoint file uses: the families of the fonts it names and of its
/// theme, in the styles it seems to use.
#[cfg(feature = "office")]
fn office_faces(input: &[u8]) -> Vec<fonts::Face> {
    use fonts::{Face, Family};
    let mut families = vec![Family::Sans];
    let (mut bold, mut italic) = (false, false);
    let Ok(mut package) = ooxml::Package::open(input, "Office") else {
        return vec![Face::REGULAR];
    };
    for name in package.names() {
        let shown = name.starts_with("word/") || name.starts_with("ppt/");
        // Notes and handouts are not drawn.
        let unshown = name.contains("notes") || name.contains("handout");
        if !name.ends_with(".xml") || !shown || unshown {
            continue;
        }
        let Some(xml) = package.text(&name) else {
            continue;
        };
        // Latin text only: themes also name fonts for other scripts.
        for key in ["<a:latin typeface=\"", "w:ascii=\"", "w:hAnsi=\""] {
            for piece in xml.split(key).skip(1) {
                let font = piece.split('"').next().unwrap_or("");
                if font.is_empty() || font.starts_with('+') {
                    continue;
                }
                let family = Family::for_name(font);
                if !families.contains(&family) {
                    families.push(family);
                }
            }
        }
        bold |= xml.contains(" b=\"1\"") || xml.contains("<w:b/>") || xml.contains("<w:b />");
        italic |= xml.contains(" i=\"1\"") || xml.contains("<w:i/>") || xml.contains("<w:i />");
    }
    let mut faces = Vec::new();
    for family in families {
        faces.push(Face::new(family, false, false));
        faces.push(Face::new(family, true, false));
        if italic {
            faces.push(Face::new(family, false, true));
        }
        if italic && bold {
            faces.push(Face::new(family, true, true));
        }
    }
    faces
}

use converter_core::{
    ConversionResult, ConvertError, Converter, Format, Options, Progress, Result,
};

pub struct DocumentConverter;

impl DocumentConverter {
    pub const DOCUMENTS: [&'static str; 6] = ["MD", "HTML", "TXT", "DOCX", "PPTX", "PDF"];
    pub const DATA: [&'static str; 4] = ["JSON", "YAML", "TOML", "CSV"];
    /// Documents a CSV table can be shown in.
    pub const CSV_TARGETS: [&'static str; 6] = ["MD", "HTML", "TXT", "DOCX", "PPTX", "PDF"];
    /// Documents whose first table can be saved as CSV. Text and PDF files hold no tables
    /// a reader can find reliably.
    pub const CSV_SOURCES: [&'static str; 4] = ["MD", "HTML", "DOCX", "PPTX"];

    /// Word, PowerPoint and PDF need the `office` feature.
    pub const OFFICE: [&'static str; 3] = ["DOCX", "PPTX", "PDF"];

    fn available(id: &str) -> bool {
        cfg!(feature = "office") || !Self::OFFICE.contains(&id)
    }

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
            "DOCX" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "PPTX" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "PDF" => "application/pdf",
            _ => "application/octet-stream",
        }
    }
}

impl Converter for DocumentConverter {
    fn supports(&self, from: &Format, to: &Format) -> bool {
        if !Self::available(from.as_str()) || !Self::available(to.as_str()) {
            return false;
        }
        match (from, to) {
            (Format::Document(a), Format::Document(b)) | (Format::Data(a), Format::Data(b)) => {
                a != b && Self::category(a).is_some() && Self::category(a) == Self::category(b)
            }
            (Format::Data(a), Format::Document(b)) => {
                a == "CSV" && Self::CSV_TARGETS.contains(&b.as_str())
            }
            (Format::Document(a), Format::Data(b)) => {
                b == "CSV" && Self::CSV_SOURCES.contains(&a.as_str())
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
        let (src, dst) = (from.as_str(), to.as_str());
        let textual = |id: &str| !matches!(id, "DOCX" | "PPTX" | "PDF");
        let output: Vec<u8> = match (src, dst) {
            ("MD" | "HTML" | "TXT", "MD" | "HTML" | "TXT") => {
                let source = text::decode(input);
                match (src, dst) {
                    ("MD", "HTML") => markdown::to_html(&source),
                    ("MD", _) => markdown::to_text(&source),
                    ("HTML", "MD") => html_to_markdown(&source)?,
                    ("HTML", _) => markdown::to_text(&html_to_markdown(&source)?),
                    (_, "HTML") => text::to_html(&source),
                    _ => text::to_markdown(&source),
                }
                .into_bytes()
            }
            #[cfg(feature = "office")]
            ("DOCX", "PDF") => {
                let canvas = word::render(input)?;
                progress(0.5);
                canvas_pdf::write(&canvas)?
            }
            // Pages become slides, and slides pages, keeping their look.
            #[cfg(feature = "office")]
            ("DOCX", "PPTX") => {
                let canvas = word::render(input)?;
                progress(0.5);
                canvas_office::write_pptx(&canvas)?
            }
            #[cfg(feature = "office")]
            ("PPTX", "DOCX") => {
                let canvas = slides::render(input)?;
                progress(0.5);
                canvas_office::write_docx(&canvas)?
            }
            #[cfg(feature = "office")]
            ("PDF", "PPTX") => {
                let canvas = pdf_canvas::render(input)?;
                progress(0.5);
                canvas_office::write_pptx(&canvas)?
            }
            #[cfg(feature = "office")]
            ("PDF", "DOCX") => {
                let canvas = pdf_canvas::render(input)?;
                progress(0.5);
                canvas_office::write_docx(&canvas)?
            }
            #[cfg(feature = "office")]
            ("PPTX", "PDF") => {
                let canvas = slides::render(input)?;
                progress(0.5);
                canvas_pdf::write(&canvas)?
            }
            (_, _) if Self::DATA.contains(&src) && Self::DATA.contains(&dst) => {
                let value = data::parse(&text::decode(input), src)?;
                progress(0.5);
                data::write(&value, dst)?.into_bytes()
            }
            _ => {
                let source = textual(src).then(|| text::decode(input));
                let blocks = match src {
                    "MD" => ir::from_markdown(source.as_deref().unwrap_or_default()),
                    "HTML" => {
                        ir::from_markdown(&html_to_markdown(source.as_deref().unwrap_or_default())?)
                    }
                    "TXT" => {
                        ir::from_markdown(&text::to_markdown(source.as_deref().unwrap_or_default()))
                    }
                    "CSV" => table::read(source.as_deref().unwrap_or_default())?,
                    #[cfg(feature = "office")]
                    "DOCX" => docx::read(input)?,
                    #[cfg(feature = "office")]
                    "PPTX" => pptx::read(input)?,
                    #[cfg(feature = "office")]
                    "PDF" => pdf_read::read(input)?,
                    _ => unreachable!("checked by supports"),
                };
                progress(0.5);
                write_document(&blocks, src, dst)?
            }
        };
        progress(1.0);
        Ok(ConversionResult {
            data: output,
            mime: Self::mime_type(to.as_str()).to_string(),
        })
    }
}

#[cfg_attr(not(feature = "office"), allow(unused_variables))]
fn write_document(blocks: &[ir::Block], src: &str, dst: &str) -> Result<Vec<u8>> {
    Ok(match dst {
        "MD" => ir::to_markdown(blocks).into_bytes(),
        "HTML" => markdown::to_html(&ir::to_markdown(blocks)).into_bytes(),
        "TXT" => markdown::to_text(&ir::to_markdown(blocks)).into_bytes(),
        "CSV" => table::write(blocks)?.into_bytes(),
        #[cfg(feature = "office")]
        "DOCX" => docx::write(blocks)?,
        #[cfg(feature = "office")]
        "PPTX" => pptx::write(blocks)?,
        #[cfg(feature = "office")]
        "PDF" => {
            let page = match src {
                "PPTX" => pdf_write::Page::Slides,
                "CSV" => pdf_write::Page::Wide,
                _ => pdf_write::Page::Document,
            };
            pdf_write::write(blocks, page)?
        }
        _ => return Err(ConvertError::Unsupported(format!("cannot write {dst}"))),
    })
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
