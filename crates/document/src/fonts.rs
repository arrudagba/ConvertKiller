//! Fonts for PDF output.
//!
//! The web app registers font files by name ([`add_font`]): Liberation Sans, Serif and
//! Mono, which have the metrics of Arial, Times New Roman and Courier New, and Carlito and
//! Caladea, which have those of Calibri and Cambria, so text breaks into lines where Office
//! breaks it. Fonts are embedded as subsets (only the glyphs used) with a ToUnicode map,
//! so the text stays searchable and copyable. A character a font lacks is drawn with
//! another registered one that has it. Without any font file the PDF standard fonts are
//! used, which cover Western European text only.

use crate::metrics;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Filter, Finish, Name, Pdf, Rect, Ref, Str};
use std::cell::{OnceCell, RefCell};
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

/// The font families the converter can draw with.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Family {
    #[default]
    Sans,
    Serif,
    Mono,
    /// Calibri's metrics.
    Carlito,
    /// Cambria's metrics.
    Caladea,
    /// Emoji and symbols, only for the characters the others lack.
    Emoji,
}

impl Family {
    pub const ALL: [Family; 6] = [
        Family::Sans,
        Family::Serif,
        Family::Mono,
        Family::Carlito,
        Family::Caladea,
        Family::Emoji,
    ];

    /// The family that stands in for a font name used in a document.
    pub fn for_name(name: &str) -> Family {
        let n = name.trim().to_ascii_lowercase();
        if n.starts_with("calibri") || n.starts_with("carlito") {
            return Family::Carlito;
        }
        if n.starts_with("cambria") || n.starts_with("caladea") {
            return Family::Caladea;
        }
        const MONO: [&str; 10] = [
            "mono",
            "courier",
            "consolas",
            "menlo",
            "monaco",
            "console",
            "code",
            "fixed",
            "typewriter",
            "terminal",
        ];
        if MONO.iter().any(|m| n.contains(m)) {
            return Family::Mono;
        }
        const SERIF: [&str; 22] = [
            "times",
            "georgia",
            "garamond",
            "antiqua",
            "palatino",
            "schoolbook",
            "bookman",
            "constantia",
            "baskerville",
            "minion",
            "tinos",
            "didot",
            "bodoni",
            "rockwell",
            "goudy",
            "perpetua",
            "cochin",
            "charter",
            "caslon",
            "mincho",
            "song",
            "batang",
        ];
        let without_sans = n.replace("sans serif", "").replace("sans-serif", "");
        if without_sans.contains("serif") || SERIF.iter().any(|s| n.contains(s)) {
            return Family::Serif;
        }
        Family::Sans
    }

    fn stem(self) -> &'static str {
        match self {
            Family::Sans => "LiberationSans",
            Family::Serif => "LiberationSerif",
            Family::Mono => "LiberationMono",
            Family::Carlito => "Carlito",
            Family::Caladea => "Caladea",
            Family::Emoji => "NotoEmoji",
        }
    }

    /// Families tried, in order, when this one has no font file.
    fn substitutes(self) -> &'static [Family] {
        match self {
            Family::Sans => &[Family::Carlito, Family::Serif],
            Family::Serif => &[Family::Caladea, Family::Sans],
            Family::Mono => &[Family::Sans],
            Family::Carlito => &[Family::Sans, Family::Caladea],
            Family::Caladea => &[Family::Serif, Family::Sans],
            Family::Emoji => &[Family::Sans],
        }
    }
}

/// Characters that only shape their neighbours (variation selectors, joiners) and draw
/// nothing.
pub fn invisible(c: char) -> bool {
    matches!(c as u32, 0xFE00..=0xFE0F | 0x200B..=0x200F | 0x2060..=0x2064 | 0xFEFF | 0xE0100..=0xE01EF)
}

/// Whether a character is drawn from the emoji font.
pub fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x2300..=0x23FF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x1F000..=0x1FAFF)
}

/// A family in one of its four styles.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Face {
    pub family: Family,
    pub bold: bool,
    pub italic: bool,
}

const COUNT: usize = 24;

impl Face {
    pub const REGULAR: Face = Face::new(Family::Sans, false, false);
    pub const ITALIC: Face = Face::new(Family::Sans, false, true);
    pub const MONO: Face = Face::new(Family::Mono, false, false);

    pub const fn new(family: Family, bold: bool, italic: bool) -> Face {
        Face {
            family,
            bold,
            italic,
        }
    }

    /// A face of the default sans-serif or monospaced family.
    pub fn styled(bold: bool, italic: bool, mono: bool) -> Face {
        let family = if mono { Family::Mono } else { Family::Sans };
        Face::new(family, bold, italic)
    }

    fn index(self) -> usize {
        let family = Family::ALL
            .iter()
            .position(|&f| f == self.family)
            .unwrap_or(0);
        family * 4 + usize::from(self.bold) * 2 + usize::from(self.italic)
    }

    fn from_index(i: usize) -> Face {
        Face::new(Family::ALL[i / 4], i % 4 >= 2, i % 2 == 1)
    }

    /// The file name a face is registered under.
    pub fn file(self) -> String {
        let style = match (self.bold, self.italic) {
            (false, false) => "Regular",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (true, true) => "BoldItalic",
        };
        format!("{}-{style}.ttf", self.family.stem())
    }

    fn standard(self) -> &'static str {
        let mono = self.family == Family::Mono;
        match (mono, self.bold, self.italic) {
            (true, false, false) => "Courier",
            (true, true, false) => "Courier-Bold",
            (true, false, true) => "Courier-Oblique",
            (true, true, true) => "Courier-BoldOblique",
            (false, false, false) => "Helvetica",
            (false, true, false) => "Helvetica-Bold",
            (false, false, true) => "Helvetica-Oblique",
            (false, true, true) => "Helvetica-BoldOblique",
        }
    }

    fn resource(self) -> Name<'static> {
        const NAMES: [&[u8]; COUNT] = [
            b"F0", b"F1", b"F2", b"F3", b"F4", b"F5", b"F6", b"F7", b"F8", b"F9", b"F10", b"F11",
            b"F12", b"F13", b"F14", b"F15", b"F16", b"F17", b"F18", b"F19", b"F20", b"F21", b"F22",
            b"F23",
        ];
        Name(NAMES[self.index()])
    }
}

/// Font files in use, kept alive while the faces parsed from them borrow them.
pub struct FontFiles(Vec<Option<Arc<Vec<u8>>>>);

impl FontFiles {
    pub fn load() -> FontFiles {
        FontFiles(
            (0..COUNT)
                .map(|i| registered(&Face::from_index(i).file()))
                .collect(),
        )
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

pub struct Fonts<'a> {
    files: &'a FontFiles,
    parsed: Vec<OnceCell<Option<Box<Embedded<'a>>>>>,
    /// Standard fonts drawn with, when files are missing.
    standard_used: RefCell<[bool; COUNT]>,
    resolved: RefCell<HashMap<(Face, char), Face>>,
}

impl<'a> Fonts<'a> {
    pub fn new(files: &'a FontFiles) -> Fonts<'a> {
        Fonts {
            files,
            parsed: (0..COUNT).map(|_| OnceCell::new()).collect(),
            standard_used: RefCell::new([false; COUNT]),
            resolved: RefCell::new(HashMap::new()),
        }
    }

    fn embedded(&self, face: Face) -> Option<&Embedded<'a>> {
        let i = face.index();
        self.parsed[i]
            .get_or_init(|| {
                let data: &'a [u8] = self.files.0[i].as_deref()?;
                let parsed = ttf_parser::Face::parse(data, 0).ok()?;
                let scale = 1000.0 / f32::from(parsed.units_per_em());
                Some(Box::new(Embedded {
                    data,
                    face: parsed,
                    scale,
                    used: RefCell::new(BTreeMap::new()),
                    cache: RefCell::new(HashMap::new()),
                }))
            })
            .as_deref()
    }

    /// The face text asked for in `face` is drawn with: the face itself, or a substitute
    /// family's when its file is missing.
    pub fn resolve(&self, face: Face) -> Face {
        std::iter::once(face.family)
            .chain(face.family.substitutes().iter().copied())
            .map(|family| Face { family, ..face })
            .find(|f| self.embedded(*f).is_some())
            .unwrap_or(Face {
                family: if face.family == Family::Mono {
                    Family::Mono
                } else {
                    Family::Sans
                },
                ..face
            })
    }

    /// The face a character is drawn with: `face` when its font has the character,
    /// otherwise the first registered font that does.
    pub fn pick(&self, face: Face, c: char) -> Face {
        let primary = self.resolve(face);
        if c.is_whitespace() || c.is_control() {
            return primary;
        }
        if let Some(found) = self.resolved.borrow().get(&(primary, c)) {
            return *found;
        }
        let has = |f: Face| self.embedded(f).is_some_and(|e| e.glyph(c).0 != 0);
        let picked = if self.embedded(primary).is_none() || has(primary) {
            primary
        } else {
            let styles = [(face.bold, face.italic), (false, false)];
            styles
                .iter()
                .flat_map(|&(bold, italic)| {
                    Family::ALL.iter().map(move |&family| Face {
                        family,
                        bold,
                        italic,
                    })
                })
                .find(|f| has(*f))
                .unwrap_or(primary)
        };
        self.resolved.borrow_mut().insert((primary, c), picked);
        picked
    }

    /// Splits a text into runs drawn with one face each.
    pub fn split(&self, face: Face, text: &str) -> Vec<(Face, String)> {
        let mut out: Vec<(Face, String)> = Vec::new();
        for c in text.chars().filter(|c| !invisible(*c)) {
            let f = self.pick(face, c);
            match out.last_mut() {
                Some((last, s)) if *last == f => s.push(c),
                _ => out.push((f, c.to_string())),
            }
        }
        out
    }

    /// Width of a text in points, with the fonts each character is drawn with.
    pub fn width(&self, face: Face, size: f32, text: &str) -> f32 {
        let units: f32 = text
            .chars()
            .filter(|c| !invisible(*c))
            .map(|c| {
                let f = self.pick(face, c);
                match self.embedded(f) {
                    Some(e) => e.glyph(c).1,
                    None => standard_width(f, c),
                }
            })
            .sum();
        units * size / 1000.0
    }

    /// Ascent and descent (both positive) as fractions of the font size, and the line
    /// gap word processors add.
    pub fn metrics(&self, face: Face) -> (f32, f32) {
        let face = self.resolve(face);
        match self.embedded(face) {
            Some(e) => {
                let upem = f32::from(e.face.units_per_em());
                let os2 = e.face.tables().os2;
                let (ascent, descent) = match os2 {
                    Some(t) if t.windows_ascender() > 0 => (
                        f32::from(t.windows_ascender()),
                        f32::from(t.windows_descender()).abs(),
                    ),
                    _ => (
                        f32::from(e.face.ascender()),
                        f32::from(e.face.descender()).abs() + f32::from(e.face.line_gap()),
                    ),
                };
                (ascent / upem, descent / upem)
            }
            None if face.family == Family::Mono => (0.833, 0.3),
            None => (0.905, 0.212),
        }
    }

    /// The extra space Windows puts between lines of a font (its external leading), as a
    /// fraction of the font size: the part of the line gap the Windows ascent and descent
    /// don't already cover. Word adds it to single-spaced lines, so a line of Arial is
    /// 1.15 times its size and one of Calibri 1.22 times.
    pub fn leading(&self, face: Face) -> f32 {
        let face = self.resolve(face);
        let Some(e) = self.embedded(face) else {
            return 0.0;
        };
        let Some(os2) = e.face.tables().os2 else {
            return 0.0;
        };
        let upem = f32::from(e.face.units_per_em());
        let win = f32::from(os2.windows_ascender()) + f32::from(os2.windows_descender()).abs();
        let typo = f32::from(e.face.ascender()) + f32::from(e.face.descender()).abs();
        (f32::from(e.face.line_gap()) - (win - typo)).max(0.0) / upem
    }

    /// Bytes for a text-showing operator, marking the glyphs used.
    pub fn encode(&self, face: Face, text: &str) -> Vec<u8> {
        let face = self.resolve(face);
        match self.embedded(face) {
            Some(e) => {
                let mut out = Vec::with_capacity(text.len() * 2);
                let mut used = e.used.borrow_mut();
                for c in text.chars() {
                    let (gid, _) = e.glyph(c);
                    used.entry(gid).or_insert(c);
                    out.extend_from_slice(&gid.to_be_bytes());
                }
                out
            }
            None => {
                self.standard_used.borrow_mut()[face.index()] = true;
                text.chars().map(win_ansi).collect()
            }
        }
    }

    /// The resource name a face is drawn with.
    pub fn resource(&self, face: Face) -> Name<'static> {
        self.resolve(face).resource()
    }

    /// Writes the fonts used and returns them by resource name.
    pub fn embed(
        &self,
        pdf: &mut Pdf,
        next: &mut impl FnMut() -> Ref,
    ) -> Vec<(Name<'static>, Ref)> {
        let mut out = Vec::new();
        for i in 0..COUNT {
            let face = Face::from_index(i);
            let embedded = self.parsed[i].get().and_then(|e| e.as_deref());
            match embedded {
                Some(e) if !e.used.borrow().is_empty() => {
                    let id = next();
                    e.write(pdf, id, i, face, next);
                    out.push((face.resource(), id));
                }
                _ if self.standard_used.borrow()[i] => {
                    let id = next();
                    pdf.type1_font(id)
                        .base_font(Name(face.standard().as_bytes()))
                        .encoding_predefined(Name(b"WinAnsiEncoding"));
                    out.push((face.resource(), id));
                }
                _ => {}
            }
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
        let file_name = face.file();
        let ps_name = file_name.trim_end_matches(".ttf");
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
    if face.family == Family::Mono {
        return 600.0;
    }
    let code = win_ansi(c);
    let table = if face.bold {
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
    fn emoji_have_a_font_and_selectors_draw_nothing() {
        assert!(is_emoji('✅') && is_emoji('⏳') && is_emoji('😀') && !is_emoji('é'));
        assert!(invisible('\u{FE0F}') && invisible('\u{200D}') && !invisible(' '));
        let files = FontFiles::load();
        let fonts = Fonts::new(&files);
        assert_eq!(fonts.width(Face::REGULAR, 10.0, "\u{FE0F}"), 0.0);
        assert!(fonts
            .split(Face::REGULAR, "a\u{FE0F}b")
            .iter()
            .all(|(_, t)| !t.contains('\u{FE0F}')));
    }

    #[test]
    fn standard_fonts_cover_western_text() {
        assert_eq!(win_ansi('é'), 0xe9);
        assert_eq!(win_ansi('€'), 0x80);
        assert_eq!(win_ansi('Ж'), b'?');
        assert_eq!(standard_width(Face::REGULAR, ' '), 278.0);
        assert_eq!(standard_width(Face::MONO, 'W'), 600.0);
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
