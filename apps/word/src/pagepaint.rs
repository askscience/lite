//! Pages of a WordCraft layout on a lite-ui canvas, only what the damage needs.
//!
//! Lines of text, fills and rules (almost all of a page) are painted here: glyph
//! coverages come from [`lite_ui::glyphs`], so a scrolled page costs one copy per
//! glyph and a keystroke repaints a paragraph. Pictures, charts, shapes, turned or
//! bent text go through WordCraft's own rasterizer once, at the size they are
//! shown, and are kept as pictures.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use kurbo::PathEl;
use lite_ui::canvas::{fill_device_rect, Canvas};
use lite_ui::glyphs::{self, GlyphCache};
use lite_ui::pages;
use lite_ui::tiny_skia::{Color, Pixmap, PixmapMut};
use lite_ui::R;
use wordcraft_doc::props::Rgb;
use wordcraft_doc::Document;
use wordcraft_engine::render::{render_items, RenderOptions};
use wordcraft_fonts::{FaceRef, FontDb};
use wordcraft_geom::Rect;
use wordcraft_layout::display::{DisplayOptions, Draw, ItemDisplay, Stroke};
use wordcraft_layout::{DocLayout, Page, Placed};

/// Bytes of pictures kept.
const PICTURES: usize = 12 << 20;

#[derive(Default)]
pub struct Painter {
    pub glyphs: GlyphCache,
    /// Draw lists of the pages painted lately, for the layout they were made from.
    lists: HashMap<usize, Vec<Slot>>,
    of: Option<Arc<DocLayout>>,
    pictures: HashMap<(u64, u32, u32), Rc<Pixmap>>,
    picture_bytes: usize,
}

/// A placed item of a page and, once it was on screen, what it draws.
struct Slot {
    /// Page points.
    area: Rect,
    /// Which list of the page (header, footer, body) and where in it.
    at: (u8, usize),
    made: Option<Rc<Item>>,
}

struct Item {
    area: Rect,
    draws: Vec<Draw>,
    /// Drawn whole by WordCraft's rasterizer, under this key.
    picture: Option<u64>,
}

fn color(c: Rgb, a: f32) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// A rectangle on whole device pixels, one at least: rules stay sharp and equally thin.
fn snapped(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, c: Color) {
    let s = cv.scale();
    let (x0, y0) = ((x * s).round() as i32, (y * s).round() as i32);
    let (x1, y1) = (((x + w) * s).round() as i32, ((y + h) * s).round() as i32);
    fill_device_rect(cv, x0, y0, (x1 - x0).max(1), (y1 - y0).max(1), c);
}

/// Draws the painter knows; anything else is a picture.
fn simple(d: &Draw) -> bool {
    match d {
        Draw::Glyphs { face, x_scale, .. } => !face.has_color_glyphs() && (*x_scale - 1.0).abs() < 0.001,
        Draw::Fill { .. } => true,
        Draw::Line { x0, y0, x1, y1, .. } => x0 == x1 || y0 == y1,
        _ => false,
    }
}

/// Where item `it` may paint, in page points.
pub fn area_of(it: &Placed, page: &Page) -> Rect {
    match it {
        Placed::Lines { para, l0, l1, x, y, turn, .. } => {
            let h: f32 = para.lines.get(*l0..*l1).unwrap_or(&[]).iter().map(|l| l.height).sum();
            if *turn != wordcraft_doc::props::TextDirection::Horizontal {
                return Rect { x: 0.0, y: 0.0, w: page.w, h: page.h };
            }
            // Marks, list labels and italics reach past the lines.
            let left = (*x - 40.0).max(0.0);
            Rect { x: left, y: *y - 6.0, w: page.w - left, h: h + 12.0 }
        }
        Placed::Fill { rect, .. } | Placed::Cell { rect, .. } | Placed::Object { rect, .. } => *rect,
        Placed::Rule { x0, y0, x1, y1, .. } => Rect { x: x0.min(*x1) - 4.0, y: y0.min(*y1) - 4.0, w: (x1 - x0).abs() + 8.0, h: (y1 - y0).abs() + 8.0 },
        Placed::Image { rect, spin, .. } | Placed::Graphic { rect, spin, .. } | Placed::Clip { rect, spin, .. } => grow(spin.bounds(*rect), 2.0),
        Placed::Shape { rect, spin, stroke_width, .. } => grow(spin.bounds(*rect), stroke_width.max(1.0) + 14.0),
    }
}

fn grow(r: Rect, d: f32) -> Rect {
    Rect { x: r.x - d, y: r.y - d, w: r.w + 2.0 * d, h: r.h + 2.0 * d }
}

/// Whether two placed items look the same. Paragraphs are compared by identity:
/// the layout keeps an unchanged one.
fn same(a: &Placed, b: &Placed) -> bool {
    match (a, b) {
        (Placed::Lines { para: p, l0, l1, x, y, .. }, Placed::Lines { para: q, l0: m0, l1: m1, x: u, y: v, .. }) => Arc::ptr_eq(p, q) && l0 == m0 && l1 == m1 && x == u && y == v,
        (Placed::Fill { rect, color }, Placed::Fill { rect: r, color: c }) => same_rect(rect, r) && color == c,
        (Placed::Rule { x0, y0, x1, y1, .. }, Placed::Rule { x0: a, y0: b, x1: c, y1: d, .. }) => (x0, y0, x1, y1) == (a, b, c, d),
        (Placed::Cell { rect, .. }, Placed::Cell { rect: r, .. }) | (Placed::Object { rect, .. }, Placed::Object { rect: r, .. }) => same_rect(rect, r),
        (Placed::Image { rect, media, crop, .. }, Placed::Image { rect: r, media: m, crop: c, .. }) => same_rect(rect, r) && media == m && crop == c,
        _ => false,
    }
}

fn same_rect(a: &Rect, b: &Rect) -> bool {
    (a.x, a.y, a.w, a.h) == (b.x, b.y, b.w, b.h)
}

/// What page `i` must repaint going from `old` to `new`, in page points
/// (`None`: nothing).
pub fn changed(old: &DocLayout, new: &DocLayout, i: usize) -> Option<Rect> {
    let (Some(a), Some(b)) = (old.pages.get(i), new.pages.get(i)) else {
        return new.pages.get(i).or(old.pages.get(i)).map(|p| Rect { x: 0.0, y: 0.0, w: p.w, h: p.h });
    };
    let mut out: Option<Rect> = None;
    let mut add = |r: Rect| {
        out = Some(match out {
            None => r,
            Some(o) => {
                let (x, y) = (o.x.min(r.x), o.y.min(r.y));
                Rect { x, y, w: (o.x + o.w).max(r.x + r.w) - x, h: (o.y + o.h).max(r.y + r.h) - y }
            }
        });
    };
    if a.number != b.number || (a.w, a.h) != (b.w, b.h) {
        add(Rect { x: 0.0, y: 0.0, w: b.w.max(a.w), h: b.h.max(a.h) });
    }
    for (la, lb) in [(&a.items, &b.items), (&a.header, &b.header), (&a.footer, &b.footer)] {
        // Same from the start and same to the end; what lies between changed.
        let head = la.iter().zip(lb.iter()).take_while(|(x, y)| same(x, y)).count();
        let tail = la[head..].iter().rev().zip(lb[head..].iter().rev()).take_while(|(x, y)| same(x, y)).count();
        // One paragraph on both sides: only the lines that differ.
        if let ([x], [y]) = (&la[head..la.len() - tail], &lb[head..lb.len() - tail]) {
            if let Some(r) = changed_lines(x, y, b) {
                add(r);
                continue;
            }
        }
        for it in &la[head..la.len() - tail] {
            add(area_of(it, a));
        }
        for it in &lb[head..lb.len() - tail] {
            add(area_of(it, b));
        }
    }
    out
}

/// The band of lines that differ between two layouts of one paragraph at the same place.
fn changed_lines(a: &Placed, b: &Placed, page: &Page) -> Option<Rect> {
    let (Placed::Lines { para: p, l0, l1, x, y, turn, .. }, Placed::Lines { para: q, l0: m0, l1: m1, x: u, y: v, .. }) = (a, b) else { return None };
    if x != u || y != v || l0 != m0 || *turn != wordcraft_doc::props::TextDirection::Horizontal {
        return None;
    }
    // Another look (a color, a face) keeps every glyph in place: the whole paragraph then.
    let look = |a: &wordcraft_layout::para::StyleRun, b: &wordcraft_layout::para::StyleRun| a.face.id() == b.face.id() && a.size == b.size && (a.synth_bold, a.synth_italic) == (b.synth_bold, b.synth_italic) && (Arc::ptr_eq(&a.rc, &b.rc) || a.rc == b.rc);
    if p.styles.len() != q.styles.len() || !p.styles.iter().zip(&q.styles).all(|(a, b)| look(a, b)) {
        return None;
    }
    let same_line = |i: usize, j: usize| -> bool {
        let (Some(k), Some(l)) = (p.lines.get(i), q.lines.get(j)) else { return false };
        if k.height != l.height || k.xs != l.xs || k.hyphen != l.hyphen {
            return false;
        }
        let (Some(ca), Some(cb)) = (p.clusters.get(k.c0..k.c1), q.clusters.get(l.c0..l.c1)) else { return false };
        ca.len() == cb.len()
            && ca.iter().zip(cb).all(|(c, d)| {
                let g = |pl: &wordcraft_layout::ParaLayout, c: &wordcraft_layout::para::Cluster| pl.glyphs.get(c.g0 as usize..c.g1 as usize).map(|g| g.iter().map(|g| g.gid).fold(0u64, |h, i| h.wrapping_mul(0x100_0193) ^ u64::from(i)));
                c.style == d.style && g(p, c) == g(q, d)
            })
    };
    let mut top = *y;
    let mut i = *l0;
    while i < *l1 && i < *m1 && same_line(i, i) {
        top += p.lines[i].height;
        i += 1;
    }
    let height = |pl: &wordcraft_layout::ParaLayout, to: usize| pl.lines.get(*l0..to).unwrap_or(&[]).iter().map(|l| l.height).sum::<f32>();
    let (ha, hb) = (height(p, *l1), height(q, *m1));
    let mut bottom = y + ha.max(hb);
    if ha == hb && l1 == m1 {
        let mut j = *l1;
        while j > i && same_line(j - 1, j - 1) {
            j -= 1;
            bottom -= p.lines[j].height;
        }
    }
    let left = (*x - 40.0).max(0.0);
    Some(Rect { x: left, y: top - 6.0, w: page.w - left, h: (bottom - top).max(0.0) + 12.0 })
}

impl Painter {
    /// Forgets the drawings of the old layout.
    fn follow(&mut self, lay: &Arc<DocLayout>) {
        if !self.of.as_ref().is_some_and(|o| Arc::ptr_eq(o, lay)) {
            self.lists.clear();
            self.of = Some(lay.clone());
        }
    }

    /// Where every item of page `i` is; what it draws is made when it shows.
    fn slots(&mut self, lay: &Arc<DocLayout>, i: usize) {
        self.follow(lay);
        if self.lists.contains_key(&i) {
            return;
        }
        // A few pages around the view are enough.
        if self.lists.len() > 8 {
            self.lists.clear();
        }
        let Some(page) = lay.pages.get(i) else { return };
        let mut out = Vec::with_capacity(page.items.len() + 8);
        for (l, items) in [&page.header, &page.footer, &page.items].into_iter().enumerate() {
            for (n, it) in items.iter().enumerate() {
                if !matches!(it, Placed::Cell { .. } | Placed::Object { .. }) {
                    out.push(Slot { area: area_of(it, page), at: (l as u8, n), made: None });
                }
            }
        }
        self.lists.insert(i, out);
    }

    /// Paints page `i` of `lay` at `r` (logical), what the canvas' damage shows of it.
    pub fn paint(&mut self, cv: &mut Canvas, doc: &Document, lay: &Arc<DocLayout>, i: usize, r: R, view: R) {
        let Some(page) = lay.pages.get(i) else { return };
        self.slots(lay, i);
        if let Some(c) = doc.settings.page_color {
            pages::fill_cut(cv, r, view, color(c, 1.0));
        }
        let z = r.2 / page.w.max(1.0);
        let opts = DisplayOptions { dim_header: false, ..DisplayOptions::default() };
        let mut show: Option<ItemDisplay> = None;
        let mut n = 0;
        while let Some(s) = self.lists.get_mut(&i).and_then(|l| l.get_mut(n)) {
            n += 1;
            let a = (r.0 + s.area.x * z, r.1 + s.area.y * z, s.area.w * z, s.area.h * z);
            if a.1 > view.1 + view.3 || a.1 + a.3 < view.1 || !cv.visible(a.0, a.1, a.2, a.3) {
                continue;
            }
            let it = match &s.made {
                Some(it) => it.clone(),
                None => {
                    let list = [&page.header, &page.footer, &page.items][s.at.0 as usize];
                    let placed = &list[s.at.1];
                    let draws = show.get_or_insert_with(|| ItemDisplay::new(doc, page)).draws(placed, &opts);
                    let picture = (!draws.iter().all(simple)).then(|| picture_key(placed, lay, i, n));
                    let it = Rc::new(Item { area: s.area, draws, picture });
                    s.made = Some(it.clone());
                    it
                }
            };
            match it.picture {
                Some(k) => self.picture(cv, doc, &it, k, a, z, view),
                None => {
                    for d in &it.draws {
                        self.draw(cv, d, r, z);
                    }
                }
            }
        }
    }

    fn draw(&mut self, cv: &mut Canvas, d: &Draw, r: R, z: f32) {
        match d {
            Draw::Glyphs { face, size, glyphs, color: c, alpha, synth_bold, synth_italic, .. } => {
                if *alpha <= 0.0 {
                    return;
                }
                let style = u8::from(*synth_bold) | u8::from(*synth_italic) << 1;
                let rgba = [c.0, c.1, c.2, (alpha.clamp(0.0, 1.0) * 255.0) as u8];
                for (gid, x, y) in glyphs {
                    self.glyphs.draw(cv, face.id(), *gid, style, size * z, r.0 + x * z, r.1 + y * z, rgba, || outline(face, *gid, *synth_italic));
                    if *synth_bold {
                        let more = size * z * 0.03;
                        self.glyphs.draw(cv, face.id(), *gid, style, size * z, r.0 + x * z + more, r.1 + y * z, rgba, || outline(face, *gid, *synth_italic));
                    }
                }
            }
            Draw::Fill { rect, color: c, alpha, .. } => snapped(cv, r.0 + rect.x * z, r.1 + rect.y * z, rect.w * z, rect.h * z, color(*c, *alpha)),
            Draw::Line { x0, y0, x1, y1, width, color: c, stroke, alpha, .. } => {
                let w = (width * z).max(1.0 / cv.scale());
                let c = color(*c, *alpha);
                let (x, y) = (r.0 + x0.min(*x1) * z, r.1 + y0.min(*y1) * z);
                let (len, across) = ((x1 - x0).abs().max((y1 - y0).abs()) * z, x0 == x1);
                let mut bar = |from: f32, n: f32, off: f32, w: f32| {
                    if across {
                        snapped(cv, x - w / 2.0 + off, y + from, w, n, c)
                    } else {
                        snapped(cv, x + from, y - w / 2.0 + off, n, w, c)
                    }
                };
                match stroke {
                    Stroke::Double | Stroke::Triple => {
                        bar(0.0, len, -w, (w * 0.6).max(0.5));
                        bar(0.0, len, w, (w * 0.6).max(0.5));
                    }
                    Stroke::Solid => bar(0.0, len, 0.0, w),
                    _ => {
                        let on = if matches!(stroke, Stroke::Dotted) { w.max(1.0) } else { 4.0 * w };
                        let mut at = 0.0;
                        while at < len {
                            bar(at, on.min(len - at), 0.0, w);
                            at += on * 2.0;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// An item WordCraft draws, kept at the size it is shown.
    #[allow(clippy::too_many_arguments)]
    fn picture(&mut self, cv: &mut Canvas, doc: &Document, it: &Item, key: u64, a: R, z: f32, view: R) {
        let s = z * cv.scale();
        // A huge one is drawn smaller and stretched.
        let s = s.min(2400.0 / it.area.w.max(it.area.h).max(1.0));
        let (w, h) = ((it.area.w * s).ceil().max(1.0) as u32, (it.area.h * s).ceil().max(1.0) as u32);
        let k = (key, w, h);
        if !self.pictures.contains_key(&k) {
            let out = render_items(doc, &it.draws, it.area, s, &RenderOptions::default());
            let mut px = out.pixels;
            let Some(pm) = PixmapMut::from_bytes(&mut px, out.width, out.height).map(|p| p.to_owned()) else { return };
            if self.picture_bytes > PICTURES {
                self.pictures.clear();
                self.picture_bytes = 0;
            }
            self.picture_bytes += pm.data().len();
            self.pictures.insert(k, Rc::new(pm));
        }
        if let Some(pm) = self.pictures.get(&k) {
            pages::blend_scaled(cv, pm.as_ref().as_ref(), a, view);
        }
    }

    /// Bytes held: glyphs and pictures.
    /// "Aa" in the face `family`, `at` its middle and its line.
    pub fn sample(&mut self, cv: &mut Canvas, family: &str, at: (f32, f32), size: f32, ink: Color) {
        let face = wordcraft_fonts::word::resolve(family, false, false).face;
        let em = face.units_per_em().max(1.0) as f32;
        let v = wordcraft_fonts::shape(&face, "Aa", &[], |c| c);
        let wide: f32 = v.iter().map(|g| g.x_advance as f32 / em * size).sum();
        let mut x = at.0 - wide / 2.0;
        let c = ink.to_color_u8();
        for g in v {
            self.glyphs.draw(cv, face.id(), g.gid, 0, size, x, at.1, [c.red(), c.green(), c.blue(), c.alpha()], || outline(&face, g.gid, false));
            x += g.x_advance as f32 / em * size;
        }
    }

    pub fn held(&self) -> (usize, usize) {
        (self.glyphs.bytes(), self.picture_bytes)
    }
}

/// A picture keeps its key from one layout to the next; a chart or a shape gets a new one.
fn picture_key(it: &Placed, lay: &Arc<DocLayout>, page: usize, n: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match it {
        Placed::Image { media, crop, spin, .. } => {
            media.hash(&mut h);
            crop.map(f32::to_bits).hash(&mut h);
            format!("{spin:?}").hash(&mut h);
        }
        Placed::Lines { para, l0, .. } => (Arc::as_ptr(para) as usize, *l0).hash(&mut h),
        _ => (Arc::as_ptr(lay) as usize, page, n).hash(&mut h),
    }
    h.finish()
}

/// A glyph's outline for one em = 1, y down.
fn outline(face: &FaceRef, gid: u32, italic: bool) -> Option<lite_ui::tiny_skia::Path> {
    let p = FontDb::global().outline(face, gid);
    let k = 1.0 / face.units_per_em().max(1.0);
    let f = |p: kurbo::Point| {
        // WordCraft's outlines are y down already.
        let x = if italic { p.x - 0.21 * p.y } else { p.x };
        ((x * k) as f32, (p.y * k) as f32)
    };
    glyphs::path_of(p.elements().iter().map(|e| match *e {
        PathEl::MoveTo(a) => (0, [f(a).0, f(a).1, 0.0, 0.0, 0.0, 0.0]),
        PathEl::LineTo(a) => (1, [f(a).0, f(a).1, 0.0, 0.0, 0.0, 0.0]),
        PathEl::QuadTo(a, b) => (2, [f(a).0, f(a).1, f(b).0, f(b).1, 0.0, 0.0]),
        PathEl::CurveTo(a, b, c) => (3, [f(a).0, f(a).1, f(b).0, f(b).1, f(c).0, f(c).1]),
        PathEl::ClosePath => (4, [0.0; 6]),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_word_core::engine::{self, Design};
    use serde_json::json;
    use wordcraft_engine::Session;

    fn page(s: &mut Session, z: f32) -> Pixmap {
        let lay = s.layout();
        let (w, h) = ((lay.pages[0].w * z) as u32, (lay.pages[0].h * z) as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(Color::WHITE);
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, w, h);
        let r = (0.0, 0.0, w as f32, h as f32);
        Painter::default().paint(&mut cv, &s.doc, &lay, 0, r, r);
        pm
    }

    /// Ink per page, compared with WordCraft's own raster of it.
    #[test]
    fn close_to_wordcrafts_page() {
        let mut d = engine::markdown_to_doc("# A title\n\nSome *text* with **bold** words, enough of them to wrap over two lines of the page at this size.\n\n| A | B |\n|---|---|\n| 1 | 2 |\n");
        engine::apply_look(&mut d, &Design::default().with_template_defaults("classic"), &Design::default());
        let mut s = Session::new(d);
        s.view.proofing = false;
        let mine = page(&mut s, 1.0);
        let lay = s.layout();
        let theirs = wordcraft_engine::render::render_page(&s.doc, &lay.pages[0], 1.0, &RenderOptions::default());
        let ink = |d: &[u8]| d.chunks(4).map(|p| 255 - u64::from(p[1])).sum::<u64>();
        let (a, b) = (ink(mine.data()), ink(&theirs.pixels));
        assert!(a > 0 && (a as f64 / b as f64 - 1.0).abs() < 0.25, "{a} {b}");
        if let Some(dir) = std::env::var_os("WORD_SHOT_DIR") {
            mine.save_png(std::path::Path::new(&dir).join("page.png")).unwrap();
        }
    }

    #[test]
    fn a_keystroke_repaints_its_lines_only() {
        let text = "The quick brown fox jumps over the lazy dog and runs away. ".repeat(8);
        let mut s = Session::new(engine::markdown_to_doc(&format!("{text}\n\n{text}\n\nLast.")));
        s.view.proofing = false;
        let a = s.layout();
        assert_eq!(changed(&a, &a, 0).map(|r| r.h), None);
        // At the end of the second paragraph: its last line.
        s.run("select.range", &json!({"anchor": {"story": "body", "path": [1], "off": text.trim_end().len()}, "focus": {"story": "body", "path": [1], "off": text.trim_end().len()}})).unwrap();
        s.run("text.insert", &json!({"text": "x"})).unwrap();
        let b = s.layout();
        let r = changed(&a, &b, 0).unwrap();
        assert!(r.h < 45.0, "{r:?}");
        let whole = &b.pages[0].items[1];
        assert!(area_of(whole, &b.pages[0]).h > 80.0);
    }
}
