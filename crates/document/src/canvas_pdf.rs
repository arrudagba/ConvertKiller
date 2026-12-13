//! Paints a [`Canvas`] as a PDF: shapes, gradients, images and text where the source put
//! them, with fonts embedded as subsets so the text can be searched and copied.

use crate::canvas::{
    self, apply, compose, Canvas, Cap, Item, Join, Paint, Rgba, Seg, Stroke, TextBox,
};
use crate::fonts::{deflate, FontFiles, Fonts};
use crate::ir::{ImageData, ImageKind};
use crate::pdf_write::{write_images, write_outline};
use converter_core::Result;
use pdf_writer::types::{
    ActionType, AnnotationType, FunctionShadingType, LineCapStyle, LineJoinStyle, MaskType,
};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use std::collections::HashMap;
use std::rc::Rc;

/// Link areas of a page, in PDF coordinates, with their addresses.
type Links = Vec<([f32; 4], String)>;

struct Gradient {
    linear: bool,
    coords: [f32; 6],
    stops: Vec<(f32, Rgba)>,
}

#[derive(Default)]
struct Resources {
    images: Vec<Rc<ImageData>>,
    image_index: HashMap<*const ImageData, usize>,
    /// Opacity levels in hundredths.
    alphas: Vec<u8>,
    gradients: Vec<Gradient>,
    /// Gradients of opacity, used as soft masks.
    masks: Vec<Gradient>,
}

impl Resources {
    fn image(&mut self, data: &Rc<ImageData>) -> Option<usize> {
        if !matches!(data.kind, ImageKind::Png | ImageKind::Jpeg) {
            return None;
        }
        let key = Rc::as_ptr(data);
        if let Some(&i) = self.image_index.get(&key) {
            return Some(i);
        }
        let i = self.images.len();
        self.images.push(data.clone());
        self.image_index.insert(key, i);
        Some(i)
    }

    fn alpha(&mut self, a: f32) -> Option<String> {
        let level = (a.clamp(0.0, 1.0) * 100.0).round() as u8;
        if level >= 100 {
            return None;
        }
        if !self.alphas.contains(&level) {
            self.alphas.push(level);
        }
        Some(format!("A{level}"))
    }
}

struct Painter<'a> {
    fonts: &'a Fonts<'a>,
    res: Resources,
}

pub fn write(canvas: &Canvas) -> Result<Vec<u8>> {
    let files = FontFiles::load();
    let fonts = Fonts::new(&files);
    let mut painter = Painter {
        fonts: &fonts,
        res: Resources::default(),
    };
    let mut pages: Vec<(Vec<u8>, Links)> = Vec::new();
    for sheet in &canvas.sheets {
        let mut content = Content::new();
        // Everything is drawn with y going down from the top of the page.
        content.transform([1.0, 0.0, 0.0, -1.0, 0.0, sheet.height]);
        let mut links = Vec::new();
        for item in &sheet.items {
            painter.item(&mut content, item, &mut links);
        }
        let links = links
            .into_iter()
            .map(|(r, url): ([f32; 4], String)| {
                ([r[0], sheet.height - r[3], r[2], sheet.height - r[1]], url)
            })
            .collect();
        pages.push((content.finish().to_vec(), links));
    }
    if pages.is_empty() {
        pages.push((Vec::new(), Vec::new()));
    }

    let mut pdf = Pdf::new();
    let mut next_id = 1;
    let mut next = || {
        let id = Ref::new(next_id);
        next_id += 1;
        id
    };
    let catalog = next();
    let tree = next();
    let info = next();
    let outline = next();
    let page_ids: Vec<Ref> = pages.iter().map(|_| next()).collect();
    let content_ids: Vec<Ref> = pages.iter().map(|_| next()).collect();
    let font_ids = fonts.embed(&mut pdf, &mut next);
    let image_ids = write_images(&mut pdf, &painter.res.images, &mut next)?;
    let alpha_ids: Vec<(u8, Ref)> = painter
        .res
        .alphas
        .iter()
        .map(|&level| {
            let id = next();
            let a = f32::from(level) / 100.0;
            pdf.ext_graphics(id).non_stroking_alpha(a).stroking_alpha(a);
            (level, id)
        })
        .collect();
    let shading_ids: Vec<Ref> = painter
        .res
        .gradients
        .iter()
        .map(|g| write_shading(&mut pdf, g, &mut next))
        .collect();
    let mask_ids: Vec<Ref> = painter
        .res
        .masks
        .iter()
        .map(|g| {
            let shading = write_shading(&mut pdf, g, &mut next);
            let form = next();
            let mut f = pdf.form_xobject(form, b"/Sh0 sh");
            f.bbox(Rect::new(-1.0e5, -1.0e5, 1.0e5, 1.0e5));
            f.group().transparency().color_space().device_rgb();
            f.resources().shadings().pair(Name(b"Sh0"), shading);
            f.finish();
            let id = next();
            pdf.ext_graphics(id)
                .soft_mask()
                .subtype(MaskType::Luminosity)
                .group(form);
            id
        })
        .collect();

    for (i, (stream, links)) in pages.iter().enumerate() {
        let sheet = canvas.sheets.get(i);
        let (w, h) = sheet.map_or((595.28, 841.89), |s| (s.width, s.height));
        pdf.stream(content_ids[i], &deflate(stream))
            .filter(Filter::FlateDecode);
        let annotation_ids: Vec<Ref> = links.iter().map(|_| next()).collect();
        for ((rect, url), id) in links.iter().zip(&annotation_ids) {
            let mut annotation = pdf.annotation(*id);
            annotation
                .subtype(AnnotationType::Link)
                .rect(Rect::new(rect[0], rect[1], rect[2], rect[3]))
                .border(0.0, 0.0, 0.0, None);
            annotation
                .action()
                .action_type(ActionType::Uri)
                .uri(Str(url.as_bytes()));
        }
        let mut page = pdf.page(page_ids[i]);
        page.media_box(Rect::new(0.0, 0.0, w, h))
            .parent(tree)
            .contents(content_ids[i]);
        if !annotation_ids.is_empty() {
            page.annotations(annotation_ids.iter().copied());
        }
        let mut resources = page.resources();
        {
            let mut dict = resources.fonts();
            for (name, id) in &font_ids {
                dict.pair(*name, *id);
            }
        }
        if !image_ids.is_empty() {
            let mut dict = resources.x_objects();
            for (n, id) in image_ids.iter().enumerate() {
                dict.pair(Name(format!("Im{n}").as_bytes()), *id);
            }
        }
        if !alpha_ids.is_empty() || !mask_ids.is_empty() {
            let mut dict = resources.ext_g_states();
            for (level, id) in &alpha_ids {
                dict.pair(Name(format!("A{level}").as_bytes()), *id);
            }
            for (n, id) in mask_ids.iter().enumerate() {
                dict.pair(Name(format!("M{n}").as_bytes()), *id);
            }
        }
        if !shading_ids.is_empty() {
            let mut dict = resources.shadings();
            for (n, id) in shading_ids.iter().enumerate() {
                dict.pair(Name(format!("Sh{n}").as_bytes()), *id);
            }
        }
        resources.finish();
        page.finish();
    }
    pdf.pages(tree)
        .kids(page_ids.iter().copied())
        .count(page_ids.len() as i32);

    let headings: Vec<(u8, String, usize, f32)> = canvas
        .outline
        .iter()
        .filter(|(_, _, sheet, _)| *sheet < page_ids.len())
        .map(|(level, title, sheet, y)| {
            let h = canvas.sheets.get(*sheet).map_or(841.89, |s| s.height);
            (*level, title.clone(), *sheet, h - y)
        })
        .collect();
    if !headings.is_empty() {
        write_outline(&mut pdf, outline, &headings, &page_ids, &mut next);
    }
    let mut cat = pdf.catalog(catalog);
    cat.pages(tree);
    if !headings.is_empty() {
        cat.outlines(outline);
    }
    cat.finish();
    let mut doc_info = pdf.document_info(info);
    if let Some(title) = canvas.title.as_deref().filter(|t| !t.trim().is_empty()) {
        doc_info.title(TextStr(title.trim()));
    }
    doc_info.producer(TextStr("ConvertKiller"));
    doc_info.finish();
    Ok(pdf.finish())
}

fn write_shading(pdf: &mut Pdf, g: &Gradient, next: &mut impl FnMut() -> Ref) -> Ref {
    let function = write_function(pdf, &g.stops, next);
    let id = next();
    let mut shading = pdf.function_shading(id);
    if g.linear {
        shading
            .shading_type(FunctionShadingType::Axial)
            .coords(g.coords[..4].iter().copied());
    } else {
        shading
            .shading_type(FunctionShadingType::Radial)
            .coords(g.coords.iter().copied());
    }
    shading.color_space().device_rgb();
    shading.function(function).extend([true, true]);
    shading.finish();
    id
}

/// A function from 0–1 to the colours of some stops.
fn write_function(pdf: &mut Pdf, stops: &[(f32, Rgba)], next: &mut impl FnMut() -> Ref) -> Ref {
    let rgb = |c: &Rgba| [c.r, c.g, c.b];
    let mut stops: Vec<(f32, Rgba)> = stops.to_vec();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    if stops.is_empty() {
        stops.push((0.0, Rgba::WHITE));
    }
    if stops.len() == 1 {
        stops.push((1.0, stops[0].1));
    }
    let pieces: Vec<Ref> = stops
        .windows(2)
        .map(|w| {
            let id = next();
            pdf.exponential_function(id)
                .domain([0.0, 1.0])
                .c0(rgb(&w[0].1))
                .c1(rgb(&w[1].1))
                .n(1.0);
            id
        })
        .collect();
    let (first, last) = (
        stops[0].0.clamp(0.0, 1.0),
        stops[stops.len() - 1].0.clamp(0.0, 1.0),
    );
    if pieces.len() == 1 && first <= 0.0 && last >= 1.0 {
        return pieces[0];
    }
    let id = next();
    let bounds: Vec<f32> = stops[1..stops.len() - 1]
        .iter()
        .map(|s| s.0.clamp(0.0, 1.0))
        .collect();
    let mut f = pdf.stitching_function(id);
    f.domain([
        first.min(last - 0.0001).max(0.0),
        last.max(first + 0.0001).min(1.0),
    ]);
    f.functions(pieces.iter().copied());
    f.bounds(bounds);
    f.encode(pieces.iter().flat_map(|_| [0.0, 1.0]));
    f.finish();
    id
}

fn path(content: &mut Content, segs: &[Seg]) {
    for s in segs {
        match *s {
            Seg::Move(x, y) => {
                content.move_to(x, y);
            }
            Seg::Line(x, y) => {
                content.line_to(x, y);
            }
            Seg::Cubic(x1, y1, x2, y2, x, y) => {
                content.cubic_to(x1, y1, x2, y2, x, y);
            }
            Seg::Close => {
                content.close_path();
            }
        }
    }
}

impl Painter<'_> {
    fn item(&mut self, content: &mut Content, item: &Item, links: &mut Vec<([f32; 4], String)>) {
        match item {
            Item::Path {
                path: segs,
                fill,
                stroke,
            } => {
                if segs.is_empty() {
                    return;
                }
                if let Some(fill) = fill {
                    self.fill(content, segs, fill);
                }
                if let Some(stroke) = stroke {
                    self.stroke(content, segs, stroke);
                }
            }
            Item::Image {
                data,
                transform,
                clip,
                alpha,
            } => {
                let Some(index) = self.res.image(data) else {
                    return;
                };
                content.save_state();
                if let Some(clip) = clip {
                    path(content, clip);
                    content.clip_nonzero();
                    content.end_path();
                }
                if let Some(gs) = self.res.alpha(*alpha) {
                    content.set_parameters(Name(gs.as_bytes()));
                }
                // Image space has y going up.
                let m = compose(transform, &[1.0, 0.0, 0.0, -1.0, 0.0, 1.0]);
                content.transform(m);
                content.x_object(Name(format!("Im{index}").as_bytes()));
                content.restore_state();
            }
            Item::Text(tb) => self.text(content, tb, links),
            Item::Group { clip, items } => {
                content.save_state();
                if let Some(clip) = clip {
                    path(content, clip);
                    content.clip_nonzero();
                    content.end_path();
                }
                for i in items {
                    self.item(content, i, links);
                }
                content.restore_state();
            }
            Item::Link { rect, url } => links.push((*rect, url.clone())),
        }
    }

    fn fill(&mut self, content: &mut Content, segs: &[Seg], fill: &Paint) {
        match fill {
            Paint::Solid(c) => {
                if c.a <= 0.0 {
                    return;
                }
                content.save_state();
                if let Some(gs) = self.res.alpha(c.a) {
                    content.set_parameters(Name(gs.as_bytes()));
                }
                content.set_fill_rgb(c.r, c.g, c.b);
                path(content, segs);
                content.fill_even_odd();
                content.restore_state();
            }
            Paint::Linear { from, to, stops } => {
                let coords = [from.0, from.1, to.0, to.1, 0.0, 0.0];
                self.shade(content, segs, true, coords, stops);
            }
            Paint::Radial {
                center,
                radius,
                stops,
            } => {
                let coords = [center.0, center.1, 0.0, center.0, center.1, *radius];
                self.shade(content, segs, false, coords, stops);
            }
        }
    }

    fn shade(
        &mut self,
        content: &mut Content,
        segs: &[Seg],
        linear: bool,
        coords: [f32; 6],
        stops: &[(f32, Rgba)],
    ) {
        let n = self.res.gradients.len();
        self.res.gradients.push(Gradient {
            linear,
            coords,
            stops: stops.to_vec(),
        });
        content.save_state();
        let alpha = stops.iter().map(|s| s.1.a).fold(0.0f32, f32::max);
        let varies = stops.iter().any(|s| (s.1.a - alpha).abs() > 0.01);
        if varies {
            // Opacity that changes along the gradient is a soft mask of its own.
            let m = self.res.masks.len();
            self.res.masks.push(Gradient {
                linear,
                coords,
                stops: stops
                    .iter()
                    .map(|(p, c)| (*p, Rgba::rgb(c.a, c.a, c.a)))
                    .collect(),
            });
            content.set_parameters(Name(format!("M{m}").as_bytes()));
        } else if let Some(gs) = self.res.alpha(alpha) {
            content.set_parameters(Name(gs.as_bytes()));
        }
        path(content, segs);
        content.clip_even_odd();
        content.end_path();
        content.shading(Name(format!("Sh{n}").as_bytes()));
        content.restore_state();
    }

    fn stroke(&mut self, content: &mut Content, segs: &[Seg], s: &Stroke) {
        if s.color.a <= 0.0 || s.width <= 0.0 {
            return;
        }
        content.save_state();
        if let Some(gs) = self.res.alpha(s.color.a) {
            content.set_parameters(Name(gs.as_bytes()));
        }
        content.set_stroke_rgb(s.color.r, s.color.g, s.color.b);
        content.set_line_width(s.width);
        content.set_line_cap(match s.cap {
            Cap::Butt => LineCapStyle::ButtCap,
            Cap::Round => LineCapStyle::RoundCap,
            Cap::Square => LineCapStyle::ProjectingSquareCap,
        });
        content.set_line_join(match s.join {
            Join::Miter => LineJoinStyle::MiterJoin,
            Join::Round => LineJoinStyle::RoundJoin,
            Join::Bevel => LineJoinStyle::BevelJoin,
        });
        if !s.dash.is_empty() {
            content.set_dash_pattern(s.dash.iter().copied(), 0.0);
        }
        path(content, segs);
        content.stroke();
        content.restore_state();
    }

    fn text(&mut self, content: &mut Content, tb: &TextBox, links: &mut Vec<([f32; 4], String)>) {
        let fonts = self.fonts;
        let laid = canvas::layout(fonts, tb);
        let (start, end) = tb.lines.unwrap_or((0, laid.lines.len()));
        let end = end.min(laid.lines.len());
        if start >= end {
            return;
        }
        let shown = &laid.lines[start..end];
        let first_top = shown[0].top - if start > 0 { 0.0 } else { shown[0].before };
        let last = &shown[shown.len() - 1];
        let height = last.top + last.height - first_top;
        let offset = canvas::text_top(
            tb,
            if tb.lines.is_some() {
                height
            } else {
                laid.height
            },
        ) - if tb.lines.is_some() { first_top } else { 0.0 };
        let left = tb.insets[0];
        content.save_state();
        content.transform(tb.transform);
        let text_width = tb.width - tb.insets[0] - tb.insets[2];
        // Backgrounds first: paragraph shading, then highlights.
        for line in shown {
            let para = &tb.paragraphs[line.para];
            if let Some(c) = para.shading {
                content.set_fill_rgb(c.r, c.g, c.b);
                content.rect(
                    left + para.left,
                    offset + line.top - line.before,
                    text_width - para.left - para.right,
                    line.height + line.before + line.after,
                );
                content.fill_nonzero();
            }
            for g in &line.pieces {
                if let Some(c) = g.highlight {
                    let (a, d) = fonts.metrics(g.face);
                    content.set_fill_rgb(c.r, c.g, c.b);
                    content.rect(
                        left + g.x,
                        offset + line.baseline - a * g.size,
                        g.width,
                        (a + d) * g.size,
                    );
                    content.fill_nonzero();
                }
            }
        }
        for line in shown {
            let baseline = offset + line.baseline;
            for g in &line.pieces {
                if let Some((graphic, w, h)) = &g.image {
                    let top = baseline - g.rise - h;
                    let item = graphic.place([*w, 0.0, 0.0, *h, left + g.x, top], None, 1.0);
                    self.item(content, &item, links);
                    continue;
                }
                if g.text.trim().is_empty() && !g.underline && !g.strike {
                    continue;
                }
                let x = left + g.x;
                let y = baseline - g.rise;
                let alpha = self.res.alpha(g.color.a);
                if let Some(gs) = &alpha {
                    content.save_state();
                    content.set_parameters(Name(gs.as_bytes()));
                }
                if !g.text.trim().is_empty() {
                    content.begin_text();
                    content.set_fill_rgb(g.color.r, g.color.g, g.color.b);
                    if g.spacing != 0.0 {
                        content.set_char_spacing(g.spacing);
                    }
                    content.set_text_matrix([1.0, 0.0, 0.0, -1.0, x, y]);
                    for (face, part) in fonts.split(g.face, &g.text) {
                        let bytes = fonts.encode(face, &part);
                        content.set_font(fonts.resource(face), g.size);
                        content.show(Str(&bytes));
                    }
                    content.end_text();
                }
                let thickness = (g.size * 0.06).max(0.5);
                if g.underline {
                    content.set_fill_rgb(g.color.r, g.color.g, g.color.b);
                    content.rect(x, y + g.size * 0.12, g.width, thickness);
                    content.fill_nonzero();
                }
                if g.strike {
                    content.set_fill_rgb(g.color.r, g.color.g, g.color.b);
                    content.rect(x, y - g.size * 0.28, g.width, thickness);
                    content.fill_nonzero();
                }
                if alpha.is_some() {
                    content.restore_state();
                }
                if let Some(url) = &g.link {
                    let (a, d) = fonts.metrics(g.face);
                    let corners = [
                        apply(&tb.transform, x, y - a * g.size),
                        apply(&tb.transform, x + g.width, y - a * g.size),
                        apply(&tb.transform, x, y + d * g.size),
                        apply(&tb.transform, x + g.width, y + d * g.size),
                    ];
                    let xs = corners.iter().map(|c| c.0);
                    let ys = corners.iter().map(|c| c.1);
                    let rect = [
                        xs.clone().fold(f32::MAX, f32::min),
                        ys.clone().fold(f32::MAX, f32::min),
                        xs.fold(f32::MIN, f32::max),
                        ys.fold(f32::MIN, f32::max),
                    ];
                    match links.last_mut() {
                        // Pieces of one link on a line make one area.
                        Some((r, u))
                            if u == url
                                && (r[1] - rect[1]).abs() < 1.0
                                && (rect[0] - r[2]).abs() < 2.0 =>
                        {
                            r[2] = rect[2];
                        }
                        _ => links.push((rect, url.clone())),
                    }
                }
            }
        }
        content.restore_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{rect_path, Para, Run, Sheet};
    use crate::fonts::Face;

    #[test]
    fn canvases_become_pdfs() {
        let tb = TextBox {
            transform: canvas::translate(10.0, 10.0),
            width: 200.0,
            height: 50.0,
            paragraphs: vec![Para {
                runs: vec![Run::new("Olá, mundo", Face::REGULAR, 12.0, Rgba::BLACK)],
                end_size: 12.0,
                ..Para::default()
            }],
            ..TextBox::default()
        };
        let canvas = Canvas {
            title: Some("t".into()),
            sheets: vec![Sheet {
                width: 300.0,
                height: 200.0,
                items: vec![
                    Item::Path {
                        path: rect_path(0.0, 0.0, 300.0, 200.0),
                        fill: Some(Paint::Linear {
                            from: (0.0, 0.0),
                            to: (300.0, 0.0),
                            stops: vec![
                                (0.0, Rgba::WHITE),
                                (0.5, Rgba::hex(0xff0000)),
                                (1.0, Rgba::BLACK),
                            ],
                        }),
                        stroke: Some(Stroke {
                            color: Rgba::BLACK,
                            width: 2.0,
                            dash: vec![4.0, 2.0],
                            cap: Cap::Round,
                            join: Join::Round,
                        }),
                    },
                    Item::Text(Box::new(tb)),
                ],
            }],
            outline: vec![(1, "t".into(), 0, 10.0)],
        };
        let pdf = write(&canvas).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }
}
