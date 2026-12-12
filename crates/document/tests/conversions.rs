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

fn convert(input: &[u8], from: &str, to: &str) -> String {
    let result = DocumentConverter
        .convert(input, &fmt(from), &fmt(to))
        .unwrap_or_else(|e| panic!("{from} -> {to}: {e}"));
    assert_eq!(result.mime, DocumentConverter::mime_type(to));
    String::from_utf8(result.data).expect("output is UTF-8")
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
    let inputs = [
        ("MD", MARKDOWN),
        ("HTML", PAGE),
        ("TXT", "Linha um\nLinha dois\n\nOutro parágrafo"),
    ];
    for (src, text) in inputs {
        for dst in DocumentConverter::DOCUMENTS.iter().filter(|d| **d != src) {
            let out = convert(text.as_bytes(), src, dst);
            assert!(!out.trim().is_empty(), "{src} -> {dst} is empty");
        }
    }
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
    for (from, to) in [("MD", "JSON"), ("CSV", "HTML"), ("TXT", "TXT")] {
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
