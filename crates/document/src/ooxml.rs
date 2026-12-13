//! What Word and PowerPoint files share: a ZIP package of XML parts linked by
//! relationship files.

use converter_core::{ConvertError, Result};
use quick_xml::events::BytesStart;
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

/// Largest part read from a package, against ZIP bombs.
const MAX_PART: u64 = 256 * 1024 * 1024;

pub struct Package {
    zip: zip::ZipArchive<Cursor<Vec<u8>>>,
    kind: &'static str,
}

impl Package {
    pub fn open(input: &[u8], kind: &'static str) -> Result<Package> {
        let zip = zip::ZipArchive::new(Cursor::new(input.to_vec())).map_err(|_| {
            ConvertError::Decode(format!(
                "not a {kind} file (an older .doc or .ppt file must be saved in the new format first)"
            ))
        })?;
        Ok(Package { zip, kind })
    }

    /// The paths of the parts.
    pub fn names(&self) -> Vec<String> {
        self.zip
            .file_names()
            .filter_map(|n| n.ok().map(|n| n.into_owned()))
            .collect()
    }

    pub fn bytes(&mut self, path: &str) -> Option<Vec<u8>> {
        let file = self.zip.by_name(path).ok()?;
        let mut out = Vec::with_capacity(file.size().min(MAX_PART) as usize);
        file.take(MAX_PART).read_to_end(&mut out).ok()?;
        Some(out)
    }

    pub fn text(&mut self, path: &str) -> Option<String> {
        self.bytes(path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// A part that must exist.
    pub fn required(&mut self, path: &str) -> Result<String> {
        let kind = self.kind;
        self.text(path)
            .ok_or_else(|| ConvertError::Decode(format!("not a {kind} file: {path} is missing")))
    }

    /// The relationships of a part, by id.
    pub fn relationships(&mut self, part: &str) -> Relationships {
        let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
        let rels_path = if dir.is_empty() {
            format!("_rels/{name}.rels")
        } else {
            format!("{dir}/_rels/{name}.rels")
        };
        let mut map = HashMap::new();
        if let Some(xml) = self.text(&rels_path) {
            let mut reader = quick_xml::Reader::from_str(&xml);
            loop {
                match reader.read_event() {
                    Ok(quick_xml::events::Event::Empty(e) | quick_xml::events::Event::Start(e))
                        if local(e.name().as_ref()) == b"Relationship" =>
                    {
                        let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) else {
                            continue;
                        };
                        let external = attr(&e, "TargetMode").as_deref() == Some("External");
                        let target = if external {
                            target
                        } else {
                            resolve(dir, &target)
                        };
                        map.insert(id, Relationship { target, external });
                    }
                    Ok(quick_xml::events::Event::Eof) | Err(_) => break,
                    _ => {}
                }
            }
        }
        Relationships(map)
    }
}

pub struct Relationship {
    pub target: String,
    pub external: bool,
}

#[derive(Default)]
pub struct Relationships(HashMap<String, Relationship>);

impl Relationships {
    /// The package paths of the internal targets.
    pub fn targets(&self) -> impl Iterator<Item = &str> {
        self.0
            .values()
            .filter(|r| !r.external)
            .map(|r| r.target.as_str())
    }

    pub fn get(&self, id: &str) -> Option<&Relationship> {
        self.0.get(id)
    }

    /// The target of a link to outside the package.
    pub fn url(&self, id: &str) -> Option<String> {
        self.get(id)
            .filter(|r| r.external)
            .map(|r| r.target.clone())
    }
}

/// A package path from a target relative to `dir`.
fn resolve(dir: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_string();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// A reader that reports `<a/>` as a start and an end, so callers handle one shape.
pub fn reader(xml: &str) -> quick_xml::Reader<&[u8]> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    reader
}

/// The text of a text-like event: character data, CDATA or an entity reference.
pub fn event_text(event: &quick_xml::events::Event) -> Option<String> {
    use quick_xml::events::Event;
    match event {
        Event::Text(t) => Some(t.xml10_content().into_owned()),
        Event::CData(c) => Some(c.to_string()),
        Event::GeneralRef(r) => Some(entity(r)),
        _ => None,
    }
}

fn entity(name: &str) -> String {
    let number = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        name.strip_prefix('#').and_then(|d| d.parse().ok())
    };
    if let Some(c) = number.and_then(char::from_u32) {
        return c.to_string();
    }
    match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        _ => "",
    }
    .to_string()
}

/// An element or attribute name without its namespace prefix, as bytes to match against.
pub fn local(name: &str) -> &[u8] {
    name.rsplit(':').next().unwrap_or(name).as_bytes()
}

/// Resolves the entity and character references in an attribute value.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        match rest[amp..].find(';') {
            Some(semi) if semi <= 12 => {
                out.push_str(&entity(&rest[amp + 1..amp + semi]));
                rest = &rest[amp + semi + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[amp + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// An attribute by name. A prefixed name (`r:id`) also matches the same local name under
/// another prefix; an unprefixed one only matches unprefixed attributes.
pub fn attr(e: &BytesStart, key: &str) -> Option<String> {
    let wanted_local = local(key);
    let prefixed = key.contains(':');
    let mut fallback = None;
    for a in e.attributes().with_checks(false).flatten() {
        let name: &str = a.key.as_ref();
        if name == key {
            return Some(unescape(&a.value));
        }
        if prefixed && name.contains(':') && local(name) == wanted_local {
            fallback = Some(unescape(&a.value));
        }
    }
    fallback
}

/// An OOXML on/off property: present without `val`, or with a true value.
pub fn on(e: &BytesStart) -> bool {
    !matches!(
        attr(e, "w:val").or_else(|| attr(e, "val")).as_deref(),
        Some("0" | "false" | "off" | "none")
    )
}

/// Text for an XML text node or attribute value. Characters XML cannot hold are dropped.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

/// Writes a ZIP package. `[Content_Types].xml` goes first, as Office expects.
pub fn write_package(parts: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let err = |e: &dyn std::fmt::Display| ConvertError::Encode(format!("ZIP: {e}"));
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut ordered: Vec<&(String, Vec<u8>)> = parts.iter().collect();
    ordered.sort_by_key(|(name, _)| name != "[Content_Types].xml");
    for (name, data) in ordered {
        // Compressed images do not shrink further.
        let options = if name.ends_with(".png") || name.ends_with(".jpeg") || name.ends_with(".gif")
        {
            stored
        } else {
            deflated
        };
        zip.start_file(name.as_str(), options)
            .map_err(|e| err(&e))?;
        zip.write_all(data).map_err(|e| err(&e))?;
    }
    Ok(zip.finish().map_err(|e| err(&e))?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_resolve_against_the_part() {
        assert_eq!(resolve("word", "media/a.png"), "word/media/a.png");
        assert_eq!(resolve("ppt/slides", "../media/a.png"), "ppt/media/a.png");
        assert_eq!(resolve("ppt/slides", "/ppt/media/a.png"), "ppt/media/a.png");
    }

    #[test]
    fn escaping_drops_what_xml_cannot_hold() {
        assert_eq!(escape("a<b & \"c\"\u{1}"), "a&lt;b &amp; &quot;c&quot;");
    }
}
