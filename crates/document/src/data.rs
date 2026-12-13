//! Structured data: JSON, YAML, TOML and CSV, converted through a JSON value that keeps
//! the order of keys.

use converter_core::{ConvertError, Result};
use serde_json::{Map, Value};

pub fn parse(text: &str, format: &str) -> Result<Value> {
    let err = |e: &dyn std::fmt::Display| ConvertError::Decode(format!("invalid {format}: {e}"));
    match format {
        "JSON" => serde_json::from_str(text).map_err(|e| err(&e)),
        "YAML" => serde_saphyr::from_str(text).map_err(|e| err(&e)),
        "TOML" => toml::from_str(text).map_err(|e| err(&e)),
        "CSV" => parse_csv(text),
        _ => Err(ConvertError::Unsupported(format!("cannot read {format}"))),
    }
}

pub fn write(value: &Value, format: &str) -> Result<String> {
    let err = |e: &dyn std::fmt::Display| ConvertError::Encode(format!("{format}: {e}"));
    let mut out = match format {
        "JSON" => serde_json::to_string_pretty(value).map_err(|e| err(&e))?,
        "YAML" => serde_saphyr::to_string(value).map_err(|e| err(&e))?,
        "TOML" => write_toml(value)?,
        "CSV" => write_csv(value)?,
        _ => return Err(ConvertError::Unsupported(format!("cannot write {format}"))),
    };
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn write_toml(value: &Value) -> Result<String> {
    if !value.is_object() {
        return Err(ConvertError::Unsupported(
            "TOML needs a table (key/value pairs) at the top level".into(),
        ));
    }
    if let Some(path) = find_null(value, "") {
        return Err(ConvertError::Unsupported(format!(
            "TOML has no null value (found at {path})"
        )));
    }
    toml::to_string_pretty(value).map_err(|e| ConvertError::Encode(format!("TOML: {e}")))
}

fn find_null(value: &Value, path: &str) -> Option<String> {
    match value {
        Value::Null => Some(if path.is_empty() {
            "the top level".into()
        } else {
            path.into()
        }),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| find_null(v, &format!("{path}[{i}]"))),
        Value::Object(map) => map.iter().find_map(|(k, v)| {
            let key = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            find_null(v, &key)
        }),
        _ => None,
    }
}

/// The separator a CSV file uses: the candidate found most often on the first line,
/// outside quotes. Spreadsheets in many locales write semicolons.
pub(crate) fn delimiter(text: &str) -> u8 {
    let first = text.lines().next().unwrap_or("");
    let mut counts = [(b',', 0), (b';', 0), (b'\t', 0), (b'|', 0)];
    let mut quoted = false;
    for b in first.bytes() {
        if b == b'"' {
            quoted = !quoted;
        } else if !quoted {
            if let Some(entry) = counts.iter_mut().find(|(d, _)| *d == b) {
                entry.1 += 1;
            }
        }
    }
    counts
        .iter()
        .max_by_key(|(_, n)| *n)
        .filter(|(_, n)| *n > 0)
        .map_or(b',', |(d, _)| *d)
}

/// Rows as objects keyed by the header row.
fn parse_csv(text: &str) -> Result<Value> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter(text))
        .flexible(true)
        .from_reader(text.as_bytes());
    let err = |e: csv::Error| ConvertError::Decode(format!("invalid CSV: {e}"));
    let headers: Vec<String> = reader
        .headers()
        .map_err(err)?
        .iter()
        .enumerate()
        .map(|(i, h)| {
            if h.is_empty() {
                format!("column{}", i + 1)
            } else {
                h.to_owned()
            }
        })
        .collect();
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(err)?;
        let mut row = Map::new();
        for (i, field) in record.iter().enumerate() {
            let key = headers
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("column{}", i + 1));
            row.insert(key, cell_value(field));
        }
        rows.push(Value::Object(row));
    }
    Ok(Value::Array(rows))
}

/// CSV cells are text. Numbers become numbers only when that loses nothing: "007", "1.50"
/// or "1e3" stay strings, since writing the number back would change them.
fn cell_value(field: &str) -> Value {
    if let Ok(n) = field.parse::<i64>() {
        if n.to_string() == field {
            return Value::from(n);
        }
    }
    if let Ok(x) = field.parse::<f64>() {
        if x.is_finite() && x.to_string() == field {
            return Value::from(x);
        }
    }
    Value::String(field.to_owned())
}

fn write_csv(value: &Value) -> Result<String> {
    let not_records =
        || ConvertError::Unsupported("CSV needs a list of records (an array of objects)".into());
    let rows = match value {
        Value::Array(rows) => rows.as_slice(),
        // A single object is one record.
        Value::Object(_) => std::slice::from_ref(value),
        _ => return Err(not_records()),
    };
    let mut writer = csv::Writer::from_writer(Vec::new());
    let err = |e: csv::Error| ConvertError::Encode(format!("CSV: {e}"));
    if rows.iter().all(Value::is_array) {
        for row in rows {
            let cells: Vec<String> = row
                .as_array()
                .into_iter()
                .flatten()
                .map(cell_text)
                .collect();
            writer.write_record(&cells).map_err(err)?;
        }
    } else if rows.iter().all(Value::is_object) {
        // Columns in the order keys first appear.
        let mut columns: Vec<&str> = Vec::new();
        for row in rows {
            for key in row.as_object().into_iter().flat_map(Map::keys) {
                if !columns.contains(&key.as_str()) {
                    columns.push(key);
                }
            }
        }
        writer.write_record(&columns).map_err(err)?;
        for row in rows {
            let cells: Vec<String> = columns
                .iter()
                .map(|c| row.get(*c).map(cell_text).unwrap_or_default())
                .collect();
            writer.write_record(&cells).map_err(err)?;
        }
    } else {
        return Err(not_records());
    }
    let bytes = writer
        .into_inner()
        .map_err(|e| ConvertError::Encode(format!("CSV: {e}")))?;
    String::from_utf8(bytes).map_err(|e| ConvertError::Encode(e.to_string()))
}

/// Nested values go into one cell as JSON.
fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_delimiters_are_detected() {
        assert_eq!(delimiter("a,b,c\n"), b',');
        assert_eq!(delimiter("a;b;\"x,y\"\n"), b';');
        assert_eq!(delimiter("a\tb\n"), b'\t');
        assert_eq!(delimiter("single\n"), b',');
    }

    #[test]
    fn csv_numbers_are_only_inferred_when_exact() {
        assert_eq!(cell_value("42"), Value::from(42));
        assert_eq!(cell_value("-1.5"), Value::from(-1.5));
        assert_eq!(cell_value("007"), Value::from("007"));
        assert_eq!(cell_value("1.50"), Value::from("1.50"));
        assert_eq!(cell_value(""), Value::from(""));
    }
}
