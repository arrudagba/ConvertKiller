//! A small XML tree, for parts read with their inheritance in mind (themes, masters,
//! layouts, styles) where looking things up beats streaming.
//!
//! Names lose their namespace prefix. Markup-compatibility blocks keep their fallback,
//! which every reader understands.

use crate::ooxml::{event_text, local};
use quick_xml::events::{BytesStart, Event};

#[derive(Debug, Default, Clone)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    /// Text directly inside the element.
    pub text: String,
}

/// Deepest nesting kept, against hostile files.
const MAX_DEPTH: usize = 256;

pub fn parse(xml: &str) -> Node {
    parse_with(xml, &[])
}

/// Parses keeping the markup-compatibility choices whose namespaces are all in
/// `supported`; other blocks keep their fallback.
pub fn parse_with(xml: &str, supported: &[&str]) -> Node {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack: Vec<Node> = vec![Node::default()];
    // Elements skipped until the stack shrinks back to this depth.
    let mut skip: Option<usize> = None;
    // For each open `mc:AlternateContent`, whether one of its branches was taken.
    let mut taken: Vec<bool> = Vec::new();
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(e) => e,
        };
        match &event {
            Event::Start(e) => {
                if skip.is_some() {
                    stack.push(Node::default());
                    continue;
                }
                let name = String::from_utf8_lossy(local(e.name().as_ref())).into_owned();
                let attrs = attributes(e);
                let skipped = match name.as_str() {
                    _ if stack.len() > MAX_DEPTH => true,
                    "AlternateContent" => {
                        taken.push(false);
                        false
                    }
                    "Choice" | "Fallback" => {
                        let usable =
                            name == "Fallback"
                                || attrs.iter().find(|(k, _)| k == "Requires").is_some_and(
                                    |(_, v)| v.split_whitespace().all(|ns| supported.contains(&ns)),
                                );
                        match taken.last_mut() {
                            Some(t) if !*t && usable => {
                                *t = true;
                                false
                            }
                            _ => true,
                        }
                    }
                    _ => false,
                };
                if skipped {
                    skip = Some(stack.len());
                    stack.push(Node::default());
                    continue;
                }
                stack.push(Node {
                    name,
                    attrs,
                    ..Node::default()
                });
            }
            Event::End(_) => {
                let Some(node) = stack.pop() else { break };
                if let Some(depth) = skip {
                    if stack.len() == depth {
                        skip = None;
                    }
                    continue;
                }
                let Some(parent) = stack.last_mut() else {
                    break;
                };
                match node.name.as_str() {
                    // The branch taken stands in for the whole block.
                    "AlternateContent" => {
                        taken.pop();
                        parent.children.extend(node.children);
                    }
                    "Choice" | "Fallback" => parent.children.extend(node.children),
                    _ => parent.children.push(node),
                }
            }
            other => {
                if skip.is_none() {
                    if let (Some(text), Some(top)) = (event_text(other), stack.last_mut()) {
                        top.text.push_str(&text);
                    }
                }
            }
        }
    }
    while stack.len() > 1 {
        let node = stack.pop().unwrap();
        if skip.is_none_or(|d| stack.len() < d) {
            stack.last_mut().unwrap().children.push(node);
        }
    }
    let mut root = stack.pop().unwrap_or_default();
    if root.children.len() == 1 {
        root.children.pop().unwrap()
    } else {
        root
    }
}

fn attributes(e: &BytesStart) -> Vec<(String, String)> {
    e.attributes()
        .with_checks(false)
        .flatten()
        .filter_map(|a| {
            let key: &str = a.key.as_ref();
            let value = crate::ooxml::attr(e, key)?;
            Some((key.to_string(), value))
        })
        .collect()
}

static EMPTY: Node = Node {
    name: String::new(),
    attrs: Vec::new(),
    children: Vec::new(),
    text: String::new(),
};

impl Node {
    /// An attribute by name. An unprefixed name matches the unprefixed attribute first,
    /// then any prefixed one; a prefixed name (`r:id`) matches only prefixed attributes
    /// with that local name, whatever their prefix.
    pub fn attr(&self, name: &str) -> Option<&str> {
        let local = |k: &str| k.rsplit(':').next().unwrap_or(k).to_string();
        let found = if let Some((_, wanted)) = name.split_once(':') {
            self.attrs
                .iter()
                .find(|(k, _)| k.contains(':') && local(k) == wanted)
        } else {
            self.attrs
                .iter()
                .find(|(k, _)| k == name)
                .or_else(|| self.attrs.iter().find(|(k, _)| local(k) == name))
        };
        found.map(|(_, v)| v.as_str())
    }

    pub fn num(&self, name: &str) -> Option<f64> {
        self.attr(name)?.trim().parse().ok()
    }

    /// An on/off attribute: `1`, `true` or `on`.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.attr(name).map(|v| matches!(v, "1" | "true" | "on"))
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    /// A child, or an empty element when it is missing.
    pub fn get(&self, name: &str) -> &Node {
        self.child(name).unwrap_or(&EMPTY)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Follows a path of child names.
    pub fn at(&self, path: &[&str]) -> Option<&Node> {
        let mut node = self;
        for name in path {
            node = node.child(name)?;
        }
        Some(node)
    }

    /// The first descendant with a name, depth first.
    pub fn find(&self, name: &str) -> Option<&Node> {
        for c in &self.children {
            if c.name == name {
                return Some(c);
            }
            if let Some(found) = c.find(name) {
                return Some(found);
            }
        }
        None
    }

    /// All the text inside, in document order.
    pub fn deep_text(&self) -> String {
        let mut out = self.text.clone();
        for c in &self.children {
            out.push_str(&c.deep_text());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trees_keep_names_attributes_and_text() {
        let root = parse(
            r#"<p:sld xmlns:p="x"><p:cSld><a:t>a &amp; b</a:t><a:off x="1" y="2"/></p:cSld></p:sld>"#,
        );
        assert_eq!(root.name, "sld");
        let c = root.get("cSld");
        assert_eq!(c.get("t").text, "a & b");
        assert_eq!(c.get("off").num("y"), Some(2.0));
        assert!(c.get("missing").name.is_empty());
    }

    #[test]
    fn compatibility_blocks_keep_their_fallback() {
        let root = parse(
            "<r><mc:AlternateContent><mc:Choice Requires=\"x\"><new/></mc:Choice>\
             <mc:Fallback><old/></mc:Fallback></mc:AlternateContent><after/></r>",
        );
        let names: Vec<&str> = root.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["old", "after"]);
        let chosen = parse_with(
            "<r><mc:AlternateContent><mc:Choice Requires=\"wps\"><new/></mc:Choice>\
             <mc:Fallback><old/></mc:Fallback></mc:AlternateContent></r>",
            &["wps"],
        );
        assert_eq!(chosen.children[0].name, "new");
        assert_eq!(chosen.children.len(), 1);
    }
}
