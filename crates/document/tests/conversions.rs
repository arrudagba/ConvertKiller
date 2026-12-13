//! Integration tests for every document and data conversion the app offers.

use converter_core::{Converter, Format, Options};
use converter_document::DocumentConverter;
use serde_json::{json, Value};

fn fmt(id: &str) -> Format {
    let category = if DocumentConverter::DATA.contains(&id) {
        "data"
    } else {
        "document"
    };
    Format::new(id, category)
}

fn convert_bytes(input: &[u8], from: &str, to: &str) -> Vec<u8> {
    let result = DocumentConverter
        .convert(input, &fmt(from), &fmt(to))
        .unwrap_or_else(|e| panic!("{from} -> {to}: {e}"));
    assert_eq!(result.mime, DocumentConverter::mime_type(to));
    result.data
}

fn convert(input: &[u8], from: &str, to: &str) -> String {
    String::from_utf8(convert_bytes(input, from, to)).expect("output is UTF-8")
}

#[cfg(feature = "office")]
const BINARY: [&str; 3] = ["DOCX", "PPTX", "PDF"];

/// The fonts the web app registers for PDF output.
#[cfg(feature = "office")]
fn register_fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/convert-killer/public/fonts"
        );
        for face in [
            "Sans-Regular",
            "Sans-Bold",
            "Sans-Italic",
            "Sans-BoldItalic",
            "Mono-Regular",
            "Mono-Bold",
        ] {
            let name = format!("Liberation{face}.ttf");
            if let Ok(data) = std::fs::read(format!("{dir}/{name}")) {
                converter_document::add_font(&name, data);
            }
        }
    });
}

const MARKDOWN: &str = "# Relatório de vendas\n\nTotal de **R$ 1.200** em _março_. Veja [o painel](https://example.com/painel).\n\n\
                        - Norte\n- Sul\n  - Porto Alegre\n\n1. primeiro\n2. segundo\n\n> Nota: valores brutos.\n\n\
                        ```\nsoma = 1200\n```\n\n| Região | Valor |\n|:--|--:|\n| Norte | 700 |\n| Sul | 500 |\n";

const PAGE: &str = "<!doctype html><html><head><title>t</title><style>p{color:red}</style>\
                    <script>alert('x')</script></head><body><h1>Título</h1><p>Um <b>texto</b> com \
                    <a href=\"https://example.com\">link</a>.</p><ul><li>a</li><li>b</li></ul>\
                    <table><tr><th>x</th><th>y</th></tr><tr><td>1</td><td>2</td></tr></table></body></html>";

// ---------- documents ----------

#[test]
fn every_document_pair_converts() {
    #[cfg(feature = "office")]
    register_fonts();
    #[allow(unused_mut)]
    let mut inputs: Vec<(&str, Vec<u8>)> = vec![
        ("MD", MARKDOWN.into()),
        ("HTML", PAGE.into()),
        ("TXT", "Linha um\nLinha dois\n\nOutro parágrafo".into()),
    ];
    #[cfg(feature = "office")]
    for binary in BINARY {
        inputs.push((binary, convert_bytes(MARKDOWN.as_bytes(), "MD", binary)));
    }
    for (src, input) in &inputs {
        let targets = DocumentConverter::DOCUMENTS
            .iter()
            .filter(|d| DocumentConverter.supports(&fmt(src), &fmt(d)));
        for dst in targets {
            let out = convert_bytes(input, src, dst);
            assert!(out.len() > 20, "{src} -> {dst} is empty");
            match *dst {
                "DOCX" | "PPTX" => assert!(out.starts_with(b"PK\x03\x04"), "{src} -> {dst}"),
                "PDF" => assert!(out.starts_with(b"%PDF-"), "{src} -> {dst}"),
                _ => assert!(String::from_utf8(out).is_ok(), "{src} -> {dst}"),
            }
        }
    }
}

/// The structure of a document, compared without formatting.
#[cfg(feature = "office")]
fn outline(md: &str) -> Vec<String> {
    md.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "<!-- -->" && *l != "---")
        .map(|l| l.replace(['*', '\\'], ""))
        .collect()
}

#[test]
#[cfg(feature = "office")]
fn word_documents_keep_everything_markdown_holds() {
    let docx = convert_bytes(MARKDOWN.as_bytes(), "MD", "DOCX");
    let back = convert(&docx, "DOCX", "MD");
    for fragment in [
        "# Relatório de vendas\n",
        "Total de **R$ 1.200** em *março*. Veja [o painel](https://example.com/painel).",
        "- Norte\n- Sul\n  - Porto Alegre\n",
        "1. primeiro\n2. segundo\n",
        "> Nota: valores brutos.\n",
        "```\nsoma = 1200\n```\n",
        "| Região | Valor |\n| --- | --: |\n| Norte | 700 |\n| Sul | 500 |\n",
    ] {
        assert!(back.contains(fragment), "missing {fragment:?} in\n{back}");
    }
    // Read again, the document does not change.
    let again = convert(&convert_bytes(back.as_bytes(), "MD", "DOCX"), "DOCX", "MD");
    assert_eq!(again, back);
    // A Word file is a package Word and LibreOffice expect: content types first.
    assert_eq!(&docx[30..49], b"[Content_Types].xml");
}

#[test]
#[cfg(feature = "office")]
fn presentations_have_a_slide_per_section() {
    let md = "# Plano\n\n## Objetivos\n\n- crescer\n- lucrar\n  - muito\n\n## Números\n\n| a | b |\n| --- | --: |\n| 1 | 2 |\n";
    let pptx = convert_bytes(md.as_bytes(), "MD", "PPTX");
    let back = convert(&pptx, "PPTX", "MD");
    assert_eq!(
        back,
        "# Plano\n\n---\n\n# Objetivos\n\n- crescer\n- lucrar\n  - muito\n\n---\n\n# Números\n\n| a | b |\n| --- | --: |\n| 1 | 2 |\n"
    );
    // Slides are separate pages in a PDF.
    register_fonts();
    let pdf = convert_bytes(&pptx, "PPTX", "PDF");
    let pages = pdf
        .windows(12)
        .filter(|w| w.starts_with(b"/Type /Page") && w[11] != b's')
        .count();
    assert_eq!(pages, 3);
}

#[test]
#[cfg(feature = "office")]
fn pdf_text_comes_back_as_a_document() {
    register_fonts();
    let pdf = convert_bytes(MARKDOWN.as_bytes(), "MD", "PDF");
    let md = convert(&pdf, "PDF", "MD");
    let lines = outline(&md);
    for expected in [
        "# Relatório de vendas",
        "Total de R$ 1.200 em março. Veja o painel.",
        "- Norte",
        "- Porto Alegre",
        "1. primeiro",
        "2. segundo",
        "Nota: valores brutos.",
    ] {
        assert!(
            lines.iter().any(|l| l == expected),
            "missing {expected:?} in\n{md}"
        );
    }
}

/// The entries of a ZIP package.
#[cfg(feature = "office")]
fn part(package: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(package)).expect("a ZIP package");
    let mut out = String::new();
    std::io::Read::read_to_string(&mut zip.by_name(name).expect(name), &mut out).unwrap();
    out
}

#[cfg(feature = "office")]
fn page_sizes(pdf: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(pdf);
    text.match_indices("/MediaBox [")
        .map(|(i, _)| {
            let rest = &text[i + 11..];
            rest[..rest.find(']').unwrap()].trim().to_string()
        })
        .collect()
}

#[test]
#[cfg(feature = "office")]
fn word_pages_print_as_laid_out() {
    register_fonts();
    let docx = convert_bytes(MARKDOWN.as_bytes(), "MD", "DOCX");
    let pdf = convert_bytes(&docx, "DOCX", "PDF");
    // The section's A4 page, and the text as Word lays it out.
    assert_eq!(page_sizes(&pdf), ["0 0 595.3 841.9"]);
    let text = convert(&pdf, "PDF", "TXT");
    for fragment in [
        "Relatório de vendas",
        "Porto Alegre",
        "soma = 1200",
        "Norte",
    ] {
        assert!(text.contains(fragment), "missing {fragment:?} in\n{text}");
    }
    // Headings become bookmarks.
    assert!(String::from_utf8_lossy(&pdf).contains("/Outlines"));
}

#[test]
#[cfg(feature = "office")]
fn slides_print_as_they_look() {
    register_fonts();
    let md = "# Plano\n\n## Objetivos\n\n- crescer\n- lucrar\n";
    let pptx = convert_bytes(md.as_bytes(), "MD", "PPTX");
    let pdf = convert_bytes(&pptx, "PPTX", "PDF");
    // One page per slide, of the presentation's size.
    assert_eq!(page_sizes(&pdf), ["0 0 960 540", "0 0 960 540"]);
    let text = convert(&pdf, "PDF", "TXT");
    assert!(
        text.contains("Objetivos") && text.contains("crescer"),
        "{text}"
    );
}

#[test]
#[cfg(feature = "office")]
fn pages_become_slides_and_slides_pages() {
    register_fonts();
    let docx = convert_bytes(MARKDOWN.as_bytes(), "MD", "DOCX");
    let pptx = convert_bytes(&docx, "DOCX", "PPTX");
    // A slide of the page's size per page, the text in editable boxes.
    let presentation = part(&pptx, "ppt/presentation.xml");
    assert!(presentation.contains("cx=\"7560310\""), "{presentation}");
    let slide = part(&pptx, "ppt/slides/slide1.xml");
    assert!(slide.contains("Relatório de vendas") && slide.contains("txBox=\"1\""));
    // And back: a Word page per slide, with the shapes placed on it.
    let back = convert_bytes(&pptx, "PPTX", "DOCX");
    let document = part(&back, "word/document.xml");
    assert!(document.contains("wp:anchor") && document.contains("Relatório de vendas"));
    assert!(
        document.contains("w:pgSz w:w=\"11906\""),
        "the page keeps its size"
    );
}

#[test]
#[cfg(feature = "office")]
fn pdf_pages_keep_their_look_in_office_files() {
    register_fonts();
    let pdf = convert_bytes(MARKDOWN.as_bytes(), "MD", "PDF");
    let pptx = convert_bytes(&pdf, "PDF", "PPTX");
    let slide = part(&pptx, "ppt/slides/slide1.xml");
    // Text keeps its font and place; the code block's shading is a shape.
    assert!(slide.contains("Relatório de vendas"), "{slide}");
    assert!(slide.contains("typeface=\"Liberation Sans\""), "{slide}");
    assert!(slide.contains("<a:custGeom>"));
    let docx = convert_bytes(&pdf, "PDF", "DOCX");
    let document = part(&docx, "word/document.xml");
    assert!(document.contains("Porto Alegre") && document.contains("w:txbxContent"));
}

#[test]
#[cfg(feature = "office")]
fn pdfs_embed_only_the_glyphs_used() {
    register_fonts();
    let pdf = convert_bytes("Olá, Ж ελληνικά €".as_bytes(), "TXT", "PDF");
    assert!(pdf.len() < 40_000, "{} bytes", pdf.len());
    let back = convert(&pdf, "PDF", "TXT");
    assert_eq!(back.trim(), "Olá, Ж ελληνικά €");
}

#[test]
#[cfg(feature = "office")]
fn csv_becomes_a_table_in_documents() {
    register_fonts();
    let csv = "produto;preço\nCafé;12,50\nPão;\"3,00\"\n";
    let html = convert(csv.as_bytes(), "CSV", "HTML");
    assert!(html.contains("<th>produto</th>"));
    assert!(html.contains("<td style=\"text-align: right\">12,50</td>"));
    for via in ["DOCX", "PPTX", "MD", "HTML"] {
        let doc = convert_bytes(csv.as_bytes(), "CSV", via);
        let back = convert(&doc, via, "CSV");
        assert_eq!(
            back, "produto,preço\nCafé,\"12,50\"\nPão,\"3,00\"\n",
            "via {via}"
        );
    }
    assert!(convert_bytes(csv.as_bytes(), "CSV", "PDF").starts_with(b"%PDF-"));
    assert!(convert(csv.as_bytes(), "CSV", "TXT").contains("Café"));
}

#[test]
fn documents_without_a_table_cannot_become_csv() {
    let err = DocumentConverter
        .convert(b"# just text", &fmt("MD"), &fmt("CSV"))
        .unwrap_err();
    assert_eq!(err.code(), "UNSUPPORTED");
    assert!(err.detail().contains("no table"));
}

#[test]
#[cfg(feature = "office")]
fn damaged_office_files_and_pdfs_are_decode_errors() {
    for from in BINARY {
        let err = DocumentConverter
            .convert(
                b"this is not the file it claims to be",
                &fmt(from),
                &fmt("TXT"),
            )
            .unwrap_err();
        assert_eq!(err.code(), "DECODE", "{from}");
    }
}

#[test]
#[cfg(feature = "office")]
fn images_travel_with_the_document() {
    register_fonts();
    // A 2x1 red PNG, as an editor would paste it.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAADUlEQVR4nGP4z8AARAAI/gH/xp559wAAAABJRU5ErkJggg==";
    let md = format!("# Foto\n\n![um ponto](data:image/png;base64,{png})\n");
    for via in ["DOCX", "PPTX"] {
        let doc = convert_bytes(md.as_bytes(), "MD", via);
        let back = convert(&doc, via, "MD");
        assert!(
            back.contains("![um ponto](data:image/png;base64,"),
            "via {via}: {back}"
        );
    }
    let pdf = convert_bytes(md.as_bytes(), "MD", "PDF");
    assert!(pdf.windows(13).any(|w| w == b"/Subtype /Ima"));
}

#[test]
fn markdown_becomes_a_complete_html_page() {
    let html = convert(MARKDOWN.as_bytes(), "MD", "HTML");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<meta charset=\"utf-8\">"));
    assert!(html.contains("<title>Relatório de vendas</title>"));
    for fragment in [
        "<strong>R$ 1.200</strong>",
        "<em>março</em>",
        "<a href=\"https://example.com/painel\">o painel</a>",
        "<blockquote>",
        "<table>",
        "<td style=\"text-align: right\">700</td>",
        "<code>soma = 1200\n</code>",
    ] {
        assert!(html.contains(fragment), "missing {fragment}");
    }
}

#[test]
fn markdown_to_text_keeps_the_structure_readable() {
    let text = convert(MARKDOWN.as_bytes(), "MD", "TXT");
    for line in [
        "Relatório de vendas",
        "===================",
        "Total de R$ 1.200 em março. Veja o painel (https://example.com/painel).",
        "- Norte",
        "  - Porto Alegre",
        "2. segundo",
        "> Nota: valores brutos.",
        "    soma = 1200",
        "Região | Valor",
        "Norte  |   700",
    ] {
        assert!(
            text.lines().any(|l| l == line),
            "missing line {line:?} in\n{text}"
        );
    }
}

#[test]
fn html_keeps_its_content_and_drops_scripts_and_styles() {
    let md = convert(PAGE.as_bytes(), "HTML", "MD");
    assert!(md.contains("# Título"));
    assert!(md.contains("**texto**"));
    assert!(md.contains("[link](https://example.com)"));
    assert!(md.contains("- a\n- b"));
    assert!(md.contains("| x | y |"));
    for gone in ["alert", "color:red", "<script", "t\n"] {
        assert!(!md.contains(gone), "{gone} leaked into {md}");
    }
    let text = convert(PAGE.as_bytes(), "HTML", "TXT");
    assert!(text.starts_with("Título\n======"));
    assert!(text.contains("Um texto com link (https://example.com)."));
    assert!(!text.contains("alert"));
}

#[test]
fn plain_text_round_trips_through_markdown() {
    let text = "# não é título\n1. nem lista\n*nem ênfase* e [nem link](x)\n\nSegundo parágrafo";
    let md = convert(text.as_bytes(), "TXT", "MD");
    // Rendered back to text, the Markdown reads exactly like the original.
    let back = convert(md.as_bytes(), "MD", "TXT");
    assert_eq!(back.trim_end(), text);
    let html = convert(text.as_bytes(), "TXT", "HTML");
    assert!(
        html.contains("<p># não é título<br>\n1. nem lista<br>\n*nem ênfase* e [nem link](x)</p>")
    );
    assert!(html.contains("<title># não é título</title>"));
}

#[test]
fn text_encodings_are_detected() {
    // Windows-1252 ("ação"), UTF-16 with a byte order mark, and UTF-8 with one.
    assert!(convert(b"a\xE7\xE3o", "TXT", "HTML").contains("ação"));
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain("olá".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    assert!(convert(&utf16, "TXT", "MD").starts_with("olá"));
    assert!(convert(b"\xEF\xBB\xBF# T", "MD", "HTML").contains("<h1>T</h1>"));
}

#[test]
fn html_output_escapes_text() {
    let html = convert(b"<script>x</script> & \"q\"", "TXT", "HTML");
    assert!(html.contains("&lt;script&gt;x&lt;/script&gt; &amp; &quot;q&quot;"));
    assert!(!html.contains("<script>"));
}

// ---------- data ----------

fn parse(text: &str, format: &str) -> Value {
    serde_json::from_str(&convert(text.as_bytes(), format, "JSON")).unwrap()
}

#[test]
fn data_round_trips_between_every_format() {
    let value = json!({
        "name": "ConvertKiller",
        "version": 2,
        "ratio": 0.5,
        "private": true,
        "tags": ["wasm", "rust"],
        "server": {"host": "localhost", "ports": [80, 443]}
    });
    let json_text = serde_json::to_string(&value).unwrap();
    for dst in ["YAML", "TOML"] {
        let text = convert(json_text.as_bytes(), "JSON", dst);
        assert_eq!(parse(&text, dst), value, "JSON -> {dst} -> JSON\n{text}");
    }
    let yaml = convert(json_text.as_bytes(), "JSON", "YAML");
    let toml = convert(yaml.as_bytes(), "YAML", "TOML");
    assert_eq!(parse(&toml, "TOML"), value);
    // Key order is kept.
    assert!(yaml.find("name").unwrap() < yaml.find("server").unwrap());
}

#[test]
fn csv_becomes_records_and_back() {
    // Semicolons, as spreadsheets in many locales write, quotes and an empty cell.
    let csv = "nome;idade;cep;obs\nAna;30;01234;\"diz \"\"oi\"\"; tchau\"\nBia;25;;\n";
    let records = parse(csv, "CSV");
    assert_eq!(
        records,
        json!([
            {"nome": "Ana", "idade": 30, "cep": "01234", "obs": "diz \"oi\"; tchau"},
            {"nome": "Bia", "idade": 25, "cep": "", "obs": ""}
        ])
    );
    let back = convert(
        serde_json::to_string(&records).unwrap().as_bytes(),
        "JSON",
        "CSV",
    );
    assert_eq!(
        back,
        "nome,idade,cep,obs\nAna,30,01234,\"diz \"\"oi\"\"; tchau\"\nBia,25,,\n"
    );
}

#[test]
fn csv_output_takes_every_key_and_flattens_nesting_to_json() {
    let records = json!([{"a": 1, "b": {"x": [1, 2]}}, {"c": null, "a": "two"}]);
    let csv = convert(records.to_string().as_bytes(), "JSON", "CSV");
    assert_eq!(csv, "a,b,c\n1,\"{\"\"x\"\":[1,2]}\",\ntwo,,\n");
    let rows = json!([[1, 2], ["x", "y"]]);
    assert_eq!(
        convert(rows.to_string().as_bytes(), "JSON", "CSV"),
        "1,2\nx,y\n"
    );
}

#[test]
fn what_a_format_cannot_hold_is_explained() {
    let cases: [(&str, &str, &str, &str); 4] = [
        ("[1, 2]", "JSON", "TOML", "table"),
        (r#"{"a": null}"#, "JSON", "TOML", "null value (found at a)"),
        ("42", "JSON", "CSV", "list of records"),
        (r#"[1, {"a": 1}]"#, "JSON", "CSV", "list of records"),
    ];
    for (input, from, to, reason) in cases {
        let err = DocumentConverter
            .convert(input.as_bytes(), &fmt(from), &fmt(to))
            .unwrap_err();
        assert_eq!(err.code(), "UNSUPPORTED", "{input}");
        assert!(err.detail().contains(reason), "{input}: {err}");
    }
}

#[test]
fn invalid_input_is_a_decode_error() {
    for (input, from) in [("{", "JSON"), ("a: [", "YAML"), ("= 1", "TOML")] {
        let err = DocumentConverter
            .convert(input.as_bytes(), &fmt(from), &fmt("CSV"))
            .unwrap_err();
        assert_eq!(err.code(), "DECODE", "{from}");
    }
}

// ---------- behaviour ----------

#[test]
fn categories_do_not_mix() {
    for (from, to) in [
        ("MD", "JSON"),
        ("JSON", "HTML"),
        ("TXT", "CSV"),
        ("PDF", "CSV"),
        ("TXT", "TXT"),
    ] {
        assert!(
            !DocumentConverter.supports(&fmt(from), &fmt(to)),
            "{from} -> {to}"
        );
    }
    assert!(!DocumentConverter.supports(&Format::new("PNG", "image"), &fmt("TXT")));
}

#[test]
fn progress_goes_from_zero_to_one() {
    let mut seen = Vec::new();
    DocumentConverter
        .convert_with(
            b"a,b\n1,2\n",
            &fmt("CSV"),
            &fmt("YAML"),
            &Options::default(),
            &mut |p| seen.push(p),
        )
        .unwrap();
    assert_eq!(seen.first(), Some(&0.0));
    assert_eq!(seen.last(), Some(&1.0));
}
