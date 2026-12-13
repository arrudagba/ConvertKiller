//! Fonts for PDF output.
//!
//! The web app registers Liberation Sans and Mono ([`add_font`]); they are embedded as
//! subsets (only the glyphs used) with a ToUnicode map, so any Latin, Greek or Cyrillic
//! text is drawn and stays searchable and copyable. Without them the PDF standard fonts
//! Helvetica and Courier are used, which cover Western European text only.

use crate::metrics;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Filter, Finish, Name, Pdf, Rect, Ref, Str};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

static FONTS: Mutex<Vec<(String, Arc<Vec<u8>>)>> = Mutex::new(Vec::new());

/// Registers a font file by name, like `LiberationSans-Bold.ttf`.
pub fn add_font(name: &str, data: Vec<u8>) {
    let mut fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    fonts.retain(|(n, _)| n != name);
    fonts.push((name.to_string(), Arc::new(data)));
}

fn registered(name: &str) -> Option<Arc<Vec<u8>>> {
    let fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    fonts
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, d)| d.clone())
}

/// The faces a document uses.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Face {
    Regular,
    Bold,
    Italic,
    BoldItalic,
    Mono,
    MonoBold,
}

impl Face {
    pub const ALL: [Face; 6] = [
        Face::Regular,
        Face::Bold,
        Face::Italic,
        Face::BoldItalic,
        Face::Mono,
        Face::MonoBold,
    ];

    pub fn styled(bold: bool, italic: bool, mono: bool) -> Face {
        match (mono, bold, italic) {
            (true, true, _) => Face::MonoBold,
            (true, false, _) => Face::Mono,
            (false, true, true) => Face::BoldItalic,
            (false, true, false) => Face::Bold,
            (false, false, true) => Face::Italic,
            (false, false, false) => Face::Regular,
        }
    }

    fn file(self) -> &'static str {
        match self {
            Face::Regular => "LiberationSans-Regular.ttf",
            Face::Bold => "LiberationSans-Bold.ttf",
            Face::Italic => "LiberationSans-Italic.ttf",
            Face::BoldItalic => "LiberationSans-BoldItalic.ttf",
            Face::Mono => "LiberationMono-Regular.ttf",
            Face::MonoBold => "LiberationMono-Bold.ttf",
        }
    }

    fn standard(self) -> &'static str {
        match self {
            Face::Regular => "Helvetica",
            Face::Bold => "Helvetica-Bold",
            Face::Italic => "Helvetica-Oblique",
            Face::BoldItalic => "Helvetica-BoldOblique",
            Face::Mono => "Courier",
            Face::MonoBold => "Courier-Bold",
        }
    }

    pub fn resource(self) -> Name<'static> {
        Name(match self {
            Face::Regular => b"F1",
            Face::Bold => b"F2",
            Face::Italic => b"F3",
            Face::BoldItalic => b"F4",
            Face::Mono => b"F5",
            Face::MonoBold => b"F6",
        })
    }
}

/// Font files in use, kept alive while the faces parsed from them borrow them.
pub struct FontFiles(Vec<Option<Arc<Vec<u8>>>>);

impl FontFiles {
    pub fn load() -> FontFiles {
        FontFiles(Face::ALL.iter().map(|f| registered(f.file())).collect())
    }
}

struct Embedded<'a> {
    data: &'a [u8],
    face: ttf_parser::Face<'a>,
    scale: f32,
    /// Glyphs used, with the text each stands for.
    used: RefCell<BTreeMap<u16, char>>,
    cache: RefCell<HashMap<char, (u16, f32)>>,
}

enum Kind<'a> {
    Embedded(Box<Embedded<'a>>),
    Standard,
}

pub struct Fonts<'a> {
    faces: Vec<(Face, Kind<'a>)>,
}

impl<'a> Fonts<'a> {
    pub fn new(files: &'a FontFiles) -> Fonts<'a> {
        let faces = Face::ALL
            .iter()
            .zip(&files.0)
            .map(|(&face, file)| {
                let kind = file
                    .as_ref()
                    .and_then(|data| {
                        let parsed = ttf_parser::Face::parse(data, 0).ok()?;
                        let scale = 1000.0 / f32::from(parsed.units_per_em());
                        Some(Kind::Embedded(Box::new(Embedded {
                            data,
                            face: parsed,
                            scale,
                            used: RefCell::new(BTreeMap::new()),
                            cache: RefCell::new(HashMap::new()),
                        })))
                    })
                    .unwrap_or(Kind::Standard);
                (face, kind)
            })
            .collect();
        Fonts { faces }
    }

    fn kind(&self, face: Face) -> &Kind<'a> {
        &self.faces.iter().find(|(f, _)| *f == face).unwrap().1
    }

    /// Width of a text in points.
    pub fn width(&self, face: Face, size: f32, text: &str) -> f32 {
        let units: f32 = match self.kind(face) {
            Kind::Embedded(e) => text.chars().map(|c| e.glyph(c).1).sum(),
            Kind::Standard => text.chars().map(|c| standard_width(face, c)).sum(),
        };
        units * size / 1000.0
    }

    /// Bytes for a text-showing operator, marking the glyphs used.
    pub fn encode(&self, face: Face, text: &str) -> Vec<u8> {
        match self.kind(face) {
            Kind::Embedded(e) => {
                let mut out = Vec::with_capacity(text.len() * 2);
                let mut used = e.used.borrow_mut();
                for c in text.chars() {
                    let (gid, _) = e.glyph(c);
                    used.entry(gid).or_insert(c);
                    out.extend_from_slice(&gid.to_be_bytes());
                }
                out
            }
            Kind::Standard => text.chars().map(win_ansi).collect(),
        }
    }

    /// Writes the fonts and returns them by resource name.
    pub fn embed(
        &self,
        pdf: &mut Pdf,
        next: &mut impl FnMut() -> Ref,
    ) -> Vec<(Name<'static>, Ref)> {
        let mut out = Vec::new();
        for (n, (face, kind)) in self.faces.iter().enumerate() {
            // Faces the document does not use are left out.
            if let Kind::Embedded(e) = kind {
                if e.used.borrow().is_empty() {
                    continue;
                }
            }
            let id = next();
            match kind {
                Kind::Standard => {
                    pdf.type1_font(id)
                        .base_font(Name(face.standard().as_bytes()))
                        .encoding_predefined(Name(b"WinAnsiEncoding"));
                }
                Kind::Embedded(e) => e.write(pdf, id, n, *face, next),
            }
            out.push((face.resource(), id));
        }
        out
    }
}

impl Embedded<'_> {
    fn glyph(&self, c: char) -> (u16, f32) {
        if let Some(found) = self.cache.borrow().get(&c) {
            return *found;
        }
        let gid = self.face.glyph_index(c).map_or(0, |g| g.0);
        let advance = self
            .face
            .glyph_hor_advance(ttf_parser::GlyphId(gid))
            .map_or(0.0, |a| f32::from(a) * self.scale);
        self.cache.borrow_mut().insert(c, (gid, advance));
        (gid, advance)
    }

    fn write(
        &self,
        pdf: &mut Pdf,
        type0: Ref,
        n: usize,
        face: Face,
        next: &mut impl FnMut() -> Ref,
    ) {
        let cid = next();
        let descriptor = next();
        let file = next();
        let cmap_id = next();
        let used = self.used.borrow();
        let ps_name = face.file().trim_end_matches(".ttf");
        // Subset fonts are named with six capital letters and a plus sign.
        let tag: String = (0..6)
            .map(|i| char::from(b'A' + ((n * 7 + i * 3 + used.len()) % 26) as u8))
            .collect();
        let base = format!("{tag}+{ps_name}");

        pdf.type0_font(type0)
            .base_font(Name(base.as_bytes()))
            .encoding_predefined(Name(b"Identity-H"))
            .descendant_font(cid)
            .to_unicode(cmap_id);

        let mut font = pdf.cid_font(cid);
        font.subtype(CidFontType::Type2)
            .base_font(Name(base.as_bytes()))
            .system_info(SystemInfo {
                registry: Str(b"Adobe"),
                ordering: Str(b"Identity"),
                supplement: 0,
            })
            .font_descriptor(descriptor)
            .default_width(0.0)
            .cid_to_gid_map_predefined(Name(b"Identity"));
        {
            let mut widths = font.widths();
            for &gid in used.keys() {
                let advance = self
                    .face
                    .glyph_hor_advance(ttf_parser::GlyphId(gid))
                    .map_or(0.0, |a| f32::from(a) * self.scale);
                widths.consecutive(gid, [advance]);
            }
        }
        font.finish();

        let bbox = self.face.global_bounding_box();
        let s = self.scale;
        let mut flags = FontFlags::NON_SYMBOLIC;
        if self.face.is_italic() {
            flags |= FontFlags::ITALIC;
        }
        if self.face.is_monospaced() {
            flags |= FontFlags::FIXED_PITCH;
        }
        pdf.font_descriptor(descriptor)
            .name(Name(base.as_bytes()))
            .flags(flags)
            .bbox(Rect::new(
                f32::from(bbox.x_min) * s,
                f32::from(bbox.y_min) * s,
                f32::from(bbox.x_max) * s,
                f32::from(bbox.y_max) * s,
            ))
            .italic_angle(self.face.italic_angle())
            .ascent(f32::from(self.face.ascender()) * s)
            .descent(f32::from(self.face.descender()) * s)
            .cap_height(f32::from(self.face.capital_height().unwrap_or(self.face.ascender())) * s)
            .stem_v(if self.face.is_bold() { 120.0 } else { 80.0 })
            .font_file2(file);

        let glyphs: Vec<u16> = used.keys().copied().collect();
        let program = subset(self.data, &glyphs).unwrap_or_else(|| self.data.to_vec());
        let compressed = deflate(&program);
        pdf.stream(file, &compressed)
            .filter(Filter::FlateDecode)
            .pair(Name(b"Length1"), program.len() as i32);

        let mut cmap = UnicodeCmap::new(
            Name(b"Custom"),
            SystemInfo {
                registry: Str(b"Adobe"),
                ordering: Str(b"UCS"),
                supplement: 0,
            },
        );
        for (&gid, &c) in used.iter() {
            if gid != 0 {
                cmap.pair(gid, c);
            }
        }
        let cmap = cmap.finish();
        pdf.stream(cmap_id, cmap.as_slice());
    }
}

pub fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    let _ = encoder.write_all(data);
    encoder.finish().unwrap_or_default()
}

fn standard_width(face: Face, c: char) -> f32 {
    if matches!(face, Face::Mono | Face::MonoBold) {
        return 600.0;
    }
    let code = win_ansi(c);
    let table = if matches!(face, Face::Bold | Face::BoldItalic) {
        &metrics::HELVETICA_BOLD
    } else {
        &metrics::HELVETICA
    };
    code.checked_sub(32)
        .map_or(278.0, |i| f32::from(table[usize::from(i)]))
}

/// The WinAnsi code of a character; `?` for those it lacks.
fn win_ansi(c: char) -> u8 {
    const HIGH: [(char, u8); 27] = [
        ('€', 0x80),
        ('‚', 0x82),
        ('ƒ', 0x83),
        ('„', 0x84),
        ('…', 0x85),
        ('†', 0x86),
        ('‡', 0x87),
        ('ˆ', 0x88),
        ('‰', 0x89),
        ('Š', 0x8a),
        ('‹', 0x8b),
        ('Œ', 0x8c),
        ('Ž', 0x8e),
        ('‘', 0x91),
        ('’', 0x92),
        ('“', 0x93),
        ('”', 0x94),
        ('•', 0x95),
        ('–', 0x96),
        ('—', 0x97),
        ('˜', 0x98),
        ('™', 0x99),
        ('š', 0x9a),
        ('›', 0x9b),
        ('œ', 0x9c),
        ('ž', 0x9e),
        ('Ÿ', 0x9f),
    ];
    match c as u32 {
        0x20..=0x7e | 0xa0..=0xff => c as u8,
        _ => HIGH
            .iter()
            .find(|(ch, _)| *ch == c)
            .map_or(b'?', |(_, b)| *b),
    }
}

/// A TrueType font with only some glyphs. Glyph ids stay the same (the others are left
/// empty), so text keeps its codes; tables a PDF reader does not need are dropped.
fn subset(data: &[u8], glyphs: &[u16]) -> Option<Vec<u8>> {
    let be16 = |o: usize| Some(u16::from_be_bytes(data.get(o..o + 2)?.try_into().ok()?));
    let be32 = |o: usize| Some(u32::from_be_bytes(data.get(o..o + 4)?.try_into().ok()?));
    let count = usize::from(be16(4)?);
    let mut tables: HashMap<[u8; 4], &[u8]> = HashMap::new();
    for i in 0..count {
        let rec = 12 + 16 * i;
        let tag: [u8; 4] = data.get(rec..rec + 4)?.try_into().ok()?;
        let offset = be32(rec + 8)? as usize;
        let length = be32(rec + 12)? as usize;
        tables.insert(tag, data.get(offset..offset + length)?);
    }
    let head = tables.get(b"head")?;
    let maxp = tables.get(b"maxp")?;
    let loca = tables.get(b"loca")?;
    let glyf = tables.get(b"glyf")?;
    let long = u16::from_be_bytes([head[50], head[51]]) == 1;
    let num_glyphs = usize::from(u16::from_be_bytes([maxp[4], maxp[5]]));
    let offset = |g: usize| -> Option<usize> {
        if long {
            Some(u32::from_be_bytes(loca.get(g * 4..g * 4 + 4)?.try_into().ok()?) as usize)
        } else {
            Some(
                usize::from(u16::from_be_bytes(
                    loca.get(g * 2..g * 2 + 2)?.try_into().ok()?,
                )) * 2,
            )
        }
    };
    // The glyphs used, glyph 0 and every component of a composite glyph.
    let mut keep = vec![false; num_glyphs];
    let mut stack: Vec<usize> = glyphs.iter().map(|&g| usize::from(g)).collect();
    stack.push(0);
    while let Some(g) = stack.pop() {
        if g >= num_glyphs || keep[g] {
            continue;
        }
        keep[g] = true;
        let (start, end) = (offset(g)?, offset(g + 1)?);
        let glyph = glyf.get(start..end)?;
        if glyph.len() >= 10 && i16::from_be_bytes([glyph[0], glyph[1]]) < 0 {
            let mut p = 10;
            loop {
                let flags = u16::from_be_bytes(glyph.get(p..p + 2)?.try_into().ok()?);
                let component = u16::from_be_bytes(glyph.get(p + 2..p + 4)?.try_into().ok()?);
                stack.push(usize::from(component));
                p += 4 + if flags & 0x1 != 0 { 4 } else { 2 };
                p += if flags & 0x8 != 0 {
                    2
                } else if flags & 0x40 != 0 {
                    4
                } else if flags & 0x80 != 0 {
                    8
                } else {
                    0
                };
                if flags & 0x20 == 0 {
                    break;
                }
            }
        }
    }
    let mut new_glyf = Vec::new();
    let mut new_loca = Vec::with_capacity((num_glyphs + 1) * 4);
    for (g, kept) in keep.iter().enumerate() {
        new_loca.extend_from_slice(&(new_glyf.len() as u32).to_be_bytes());
        if *kept {
            new_glyf.extend_from_slice(glyf.get(offset(g)?..offset(g + 1)?)?);
            while new_glyf.len() % 4 != 0 {
                new_glyf.push(0);
            }
        }
    }
    new_loca.extend_from_slice(&(new_glyf.len() as u32).to_be_bytes());
    let mut new_head = head.to_vec();
    new_head[8..12].copy_from_slice(&[0; 4]);
    new_head[50..52].copy_from_slice(&1u16.to_be_bytes());

    let mut out_tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"glyf", new_glyf),
        (*b"head", new_head),
        (*b"loca", new_loca),
    ];
    for tag in [b"cvt ", b"fpgm", b"hhea", b"hmtx", b"maxp", b"prep"] {
        if let Some(t) = tables.get(tag) {
            out_tables.push((*tag, t.to_vec()));
        }
    }
    out_tables.sort_by_key(|(tag, _)| *tag);
    let n = out_tables.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    let entry_selector = 15 - n.leading_zeros() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&(n * 16 - search_range).to_be_bytes());
    let mut offset = 12 + 16 * out_tables.len();
    let mut body = Vec::new();
    for (tag, table) in &out_tables {
        let checksum = table
            .chunks(4)
            .map(|c| {
                let mut word = [0u8; 4];
                word[..c.len()].copy_from_slice(c);
                u32::from_be_bytes(word)
            })
            .fold(0u32, u32::wrapping_add);
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(table.len() as u32).to_be_bytes());
        body.extend_from_slice(table);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        offset = 12 + 16 * out_tables.len() + body.len();
    }
    out.extend_from_slice(&body);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_fonts_cover_western_text() {
        assert_eq!(win_ansi('é'), 0xe9);
        assert_eq!(win_ansi('€'), 0x80);
        assert_eq!(win_ansi('Ж'), b'?');
        assert_eq!(standard_width(Face::Regular, ' '), 278.0);
        assert_eq!(standard_width(Face::Mono, 'W'), 600.0);
    }

    #[test]
    fn subsets_keep_the_glyphs_used() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/convert-killer/public/fonts/LiberationSans-Regular.ttf"
        );
        let Ok(data) = std::fs::read(path) else {
            return;
        };
        let face = ttf_parser::Face::parse(&data, 0).unwrap();
        let a = face.glyph_index('a').unwrap().0;
        let sub = subset(&data, &[a]).unwrap();
        assert!(
            sub.len() < data.len() / 4,
            "{} of {}",
            sub.len(),
            data.len()
        );
        let parsed = ttf_parser::Face::parse(&sub, 0).unwrap();
        assert!(parsed
            .outline_glyph(ttf_parser::GlyphId(a), &mut Sink)
            .is_some());
    }

    struct Sink;
    impl ttf_parser::OutlineBuilder for Sink {
        fn move_to(&mut self, _: f32, _: f32) {}
        fn line_to(&mut self, _: f32, _: f32) {}
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn close(&mut self) {}
    }
}
