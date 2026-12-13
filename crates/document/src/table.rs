//! CSV as a table: read into the document model and written from its first table.

use crate::ir::{self, Block, Table};
use converter_core::{ConvertError, Result};

pub fn read(text: &str) -> Result<Vec<Block>> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(crate::data::delimiter(text))
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| ConvertError::Decode(format!("invalid CSV: {e}")))?;
        rows.push(record.iter().map(|f| vec![ir::text(f)]).collect::<Vec<_>>());
    }
    if rows.is_empty() {
        return Err(ConvertError::Decode("the CSV file is empty".into()));
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    for row in &mut rows {
        row.resize_with(columns, Vec::new);
        for cell in row.iter_mut() {
            *cell = ir::normalize(std::mem::take(cell));
        }
    }
    // Numbers line up on the right, as in a spreadsheet.
    let align = (0..columns)
        .map(|c| {
            let numeric = rows.iter().skip(1).all(|r| {
                let t = ir::plain(&r[c]);
                t.is_empty() || is_number(&t)
            }) && rows.iter().skip(1).any(|r| !ir::plain(&r[c]).is_empty());
            if numeric {
                ir::Align::Right
            } else {
                ir::Align::None
            }
        })
        .collect();
    Ok(vec![Block::Table(Table { align, rows })])
}

fn is_number(text: &str) -> bool {
    let t = text
        .trim()
        .trim_start_matches(['-', '+', '$', '€', '£'])
        .trim_start_matches("R$")
        .trim_end_matches('%')
        .trim();
    !t.is_empty()
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\u{a0}'))
}

pub fn write(blocks: &[Block]) -> Result<String> {
    let table = ir::first_table(blocks).ok_or_else(|| {
        ConvertError::Unsupported("the document has no table to save as CSV".into())
    })?;
    let mut writer = csv::Writer::from_writer(Vec::new());
    let columns = table.columns();
    for row in &table.rows {
        let cells: Vec<String> = (0..columns)
            .map(|c| row.get(c).map(|cell| ir::plain(cell)).unwrap_or_default())
            .collect();
        writer
            .write_record(&cells)
            .map_err(|e| ConvertError::Encode(format!("CSV: {e}")))?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|e| ConvertError::Encode(format!("CSV: {e}")))?;
    String::from_utf8(bytes).map_err(|e| ConvertError::Encode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_tables_round_trip() {
        let csv = "nome;valor\nAna;10,5\n\"Bia; Jr\";7\n";
        let blocks = read(csv).unwrap();
        let Block::Table(t) = &blocks[0] else {
            panic!()
        };
        assert_eq!(t.align[1], ir::Align::Right);
        assert_eq!(
            write(&blocks).unwrap(),
            "nome,valor\nAna,\"10,5\"\nBia; Jr,7\n"
        );
    }
}
