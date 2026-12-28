//! Slides of another program's deck on a canvas: grounds, shapes with their fills and
//! lines, pictures, tables, charts and text of many styles, turned and mirrored.

use std::sync::Arc;

use lite_impress_core::foreign::{self, *};
use lite_impress_core::geometry::{self, Cmd, Outline, Shade};
use lite_impress_core::model::{DeckSlide, Element};
use lite_ui::boxtext::Editor;
use lite_ui::canvas::{self, fill_rect, Canvas};
use lite_ui::color::fade;
use lite_ui::plot::{self, Plot};
use lite_ui::richbox::{self, Frame, Laid, Layout, Look as Style, Rich};
use lite_ui::text::{Metrics, Text, Weight};
use lite_ui::tiny_skia::{Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Path, PathBuilder, Pattern, Pixmap, PixmapPaint, Point, RadialGradient, SpreadMode, Stroke, StrokeDash, Transform};
use lite_ui::R;

use crate::deck::{Pictures, State};
use crate::stage::{Show, Stage};

/// Where a slide is painted and what it stands on.
#[derive(Clone, Copy)]
struct Page<'a> {
    design: &'a Design,
    pictures: &'a Pictures,
    r: R,
    z: f32,
    /// The slide's number, and the one its fields were read with.
    number: (i64, i64),
    show: &'a Show<'a>,
}

pub fn color(c: Rgba) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

fn weight(c: &Chars) -> Weight {
    match (c.face, c.bold, c.italic) {
        (Face::Sans, false, false) => Weight::Regular,
        (Face::Sans, true, false) => Weight::Medium,
        (Face::Sans, false, true) => Weight::Italic,
        (Face::Sans, true, true) => Weight::MediumItalic,
        (Face::Serif, false, false) => Weight::Serif,
        (Face::Serif, true, false) => Weight::SerifBold,
        (Face::Serif, false, true) => Weight::SerifItalic,
        (Face::Serif, true, true) => Weight::SerifBoldItalic,
        (Face::Mono, false, _) => Weight::Mono,
        (Face::Mono, true, _) => Weight::MonoBold,
    }
}

fn style(c: &Chars) -> Style {
    Style { size: c.size, weight: weight(c), color: color(c.color), underline: c.underline, strike: c.strike, back: c.back.map(color), raise: c.raise, caps: c.caps, narrow: c.narrow, spacing: c.spacing }
}

fn roman(mut n: u32) -> String {
    const V: [(u32, &str); 13] = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
    let mut s = String::new();
    for (v, t) in V {
        while n >= v && s.len() < 40 {
            s.push_str(t);
            n -= v;
        }
    }
    s
}

/// `n` in one of the styles of numbered lists (`arabicPeriod`, `alphaLcParenR`, ...).
pub fn count(style: &str, n: u32) -> String {
    let letter = |n: u32| {
        let i = n.max(1) - 1;
        String::from(char::from(b'a' + (i % 26) as u8)).repeat((i / 26 + 1).min(9) as usize)
    };
    let s = if style.starts_with("alphaLc") {
        letter(n)
    } else if style.starts_with("alphaUc") {
        letter(n).to_uppercase()
    } else if style.starts_with("romanLc") {
        roman(n)
    } else if style.starts_with("romanUc") {
        roman(n).to_uppercase()
    } else {
        n.to_string()
    };
    if style.ends_with("ParenBoth") {
        format!("({s})")
    } else if style.ends_with("ParenR") {
        format!("{s})")
    } else if style.ends_with("Period") {
        format!("{s}.")
    } else {
        s
    }
}

/// The bullet or number before each paragraph.
fn marks(b: &Body) -> Vec<Option<String>> {
    // At each level: the style it counts in and the last number.
    let mut at: [Option<(String, u32)>; 10] = Default::default();
    b.paras
        .iter()
        .map(|p| {
            let l = usize::from(p.level).min(9);
            at[l + 1..].iter_mut().for_each(|a| *a = None);
            let Some(m) = &p.bullet else {
                at[l] = None;
                return None;
            };
            match &m.mark {
                Mark::Count(style, from) => {
                    let n = match &at[l] {
                        Some((s, n)) if s == style => n + 1,
                        _ => *from,
                    };
                    // An empty one shows nothing and does not count.
                    if p.is_empty() {
                        return None;
                    }
                    at[l] = Some((style.clone(), n));
                    Some(count(style, n))
                }
                m => {
                    at[l] = None;
                    Some(match m {
                        Mark::Text(s) => s.clone(),
                        // Room for the picture [`dots`] draws.
                        _ => "\u{a0}\u{a0}".into(),
                    })
                }
            }
        })
        .collect()
}

/// The text as it is laid out. `number`: the slide's number over the one it was read with.
pub fn rich(b: &Body, number: Option<(i64, i64)>) -> Rich {
    let mut out = Rich::default();
    let space = |s: Space| match s {
        Space::Times(v) => richbox::Space::Times(v),
        Space::Exact(v) => richbox::Space::Exact(v),
    };
    for (i, (p, mark)) in b.paras.iter().zip(marks(b)).enumerate() {
        if i > 0 {
            out.text.push('\n');
        }
        let mut spans = Vec::new();
        for r in &p.runs {
            let text = match number {
                Some((now, was)) if r.field && now != was && r.text == was.to_string() => now.to_string(),
                _ => r.text.clone(),
            };
            spans.push((text.len(), style(&r.look)));
            out.text.push_str(&text);
        }
        let head = p.runs.first().map_or(&p.end, |r| &r.look);
        let bullet = mark.zip(p.bullet.as_ref()).map(|(s, m)| {
            let size = if m.size < 0.0 { -m.size } else { head.size * if m.size == 0.0 { 1.0 } else { m.size } };
            // A large dot made small is the common one: as big, and at the height of the letters.
            let (s, size) = if s == "\u{25cf}" && size < head.size * 0.6 { ("\u{2022}".into(), size * 2.2) } else { (s, size) };
            (s, Style { size, color: color(m.color.unwrap_or(head.color)), underline: false, strike: false, back: None, raise: 0.0, caps: 0, spacing: 0.0, ..style(head) })
        });
        out.paras.push(richbox::Para { spans, end: style(&p.end), align: p.align, left: p.left, right: p.right, first: p.first, line: space(p.line), before: space(p.before), after: space(p.after), bullet });
    }
    out
}

/// The outline of an object `w` by `h`, in page units from its corner.
pub fn outline(m: &More, w: f32, h: f32, unit: f64) -> geometry::Shape {
    let (fw, fh, per) = (f64::from(w) / unit, f64::from(h) / unit, 1.0 / unit);
    match &m.geo {
        Geo::Preset(n, a) => match geometry::preset(n) {
            Some(f) => geometry::shape(&f, a, fw, fh, per),
            None => square(w, h),
        },
        Geo::Paths(s, w0, h0) => foreign::stretched(s, (*w0, *h0), (w, h)),
        Geo::Enhanced(e) => geometry::enhanced(e, fw, fh, per),
        Geo::Rect => square(w, h),
    }
}

fn square(w: f32, h: f32) -> geometry::Shape {
    geometry::Shape { paths: vec![Outline { shade: Shade::Normal, stroke: true, cmds: vec![Cmd::M(0.0, 0.0), Cmd::L(w, 0.0), Cmd::L(w, h), Cmd::L(0.0, h), Cmd::Z] }], text: None }
}

fn path(cmds: &[Cmd]) -> Option<Path> {
    let mut b = PathBuilder::new();
    for c in cmds {
        match *c {
            Cmd::M(x, y) => b.move_to(x, y),
            Cmd::L(x, y) => b.line_to(x, y),
            Cmd::C(a, c, d, e, x, y) => b.cubic_to(a, c, d, e, x, y),
            Cmd::Z => b.close(),
        }
    }
    b.finish()
}

/// The box of an object, its corner left and up also when it is a line drawn the other way.
pub fn frame(e: &Element) -> (R, (bool, bool)) {
    let (x, y, w, h) = (e.x as f32, e.y as f32, e.w as f32, e.h as f32);
    let flip = e.more.as_ref().map_or((false, false), |m| m.flip);
    let line = DeckSlide::is_line(e);
    let flip = if line { (w < 0.0, h < 0.0) } else { flip };
    ((x.min(x + w), y.min(y + h), w.abs(), h.abs()), flip)
}

/// The box the text of an object goes in, in page units, before any turning.
pub fn text_box(e: &Element, unit: f64) -> R {
    let (r, flip) = frame(e);
    let Some(m) = &e.more else { return r };
    let t = match &m.geo {
        Geo::Rect => None,
        _ => outline(m, r.2, r.3, unit).text,
    };
    let mut t = t.unwrap_or([0.0, 0.0, r.2, r.3]);
    if flip.0 {
        (t[0], t[2]) = (r.2 - t[2], r.2 - t[0]);
    }
    let i = m.body.as_ref().map_or([0.0; 4], |b| b.inset);
    let (x0, y0) = (t[0] + i[0], t[1] + i[1]);
    // A box with no room keeps a little.
    let (w, h) = ((t[2] - i[2] - x0).max(4.0), (t[3] - i[3] - y0).max(1.0));
    (r.0 + x0, r.1 + y0, w, h)
}

/// How a body fills a box `w` by `h`.
pub fn filled(b: &Body, t: &Rich, w: f32, h: f32, m: &impl Metrics) -> Frame {
    let mut f = Frame { valign: b.valign, wrap: b.wrap, columns: b.columns, gap: b.gap, closer: b.closer, ..Frame::new(w, h) };
    f.scale = b.scale;
    if b.scale <= 0.0 {
        // Edited: how small it must be is worked out here.
        f.scale = 1.0;
        if b.fit == Fit::Shrink && richbox::layout(t, &f, m).height > h + 0.5 {
            // The lines come closer first, then all of it gets smaller.
            f.closer = f.closer.max(0.2);
            f.scale = richbox::shrink(t, &f, m);
        }
    }
    f
}

pub fn body(e: &Element, cell: Option<(usize, usize)>) -> Option<&Body> {
    let m = e.more.as_ref()?;
    match cell {
        Some((r, c)) => Some(&m.table.as_ref()?.cells.get(r)?.get(c)?.body),
        None => m.body.as_ref(),
    }
}

/// The heights of a table's rows: what the file gives, or what their text needs.
pub fn rows(e: &Element, m: &impl Metrics) -> Vec<f32> {
    let Some(t) = e.more.as_ref().and_then(|m| m.table.as_ref()) else { return Vec::new() };
    let cols = columns(e);
    let mut out: Vec<f32> = t.rows.iter().map(|r| r.0).collect();
    for (r, row) in t.cells.iter().enumerate() {
        for (c, q) in row.iter().enumerate().filter(|(_, q)| !q.covered && q.rows <= 1 && q.body.turn == 0) {
            let w: f32 = cols[c..(c + q.cols.max(1)).min(cols.len())].iter().sum();
            let i = q.body.inset;
            let t = rich(&q.body, None);
            let need = richbox::layout(&t, &Frame::new((w - i[0] - i[2]).max(4.0), 1.0), m).height + i[1] + i[3];
            if let Some(o) = out.get_mut(r) {
                *o = o.max(need);
            }
        }
    }
    out
}

fn columns(e: &Element) -> Vec<f32> {
    let Some(t) = e.more.as_ref().and_then(|m| m.table.as_ref()) else { return Vec::new() };
    let sum: f32 = t.cols.iter().map(|c| c.0).sum();
    let k = if sum > 0.0 { e.w as f32 / sum } else { 1.0 };
    t.cols.iter().map(|c| c.0 * k).collect()
}

/// The boxes of a table's cells that show: row, column, box in page units.
pub fn cells(e: &Element, m: &impl Metrics) -> Vec<(usize, usize, R)> {
    let Some(t) = e.more.as_ref().and_then(|m| m.table.as_ref()) else { return Vec::new() };
    let (cols, rows) = (columns(e), rows(e, m));
    let sum = |v: &[f32], a: usize, b: usize| v[a.min(v.len())..b.min(v.len())].iter().sum::<f32>();
    let mut out = Vec::new();
    for (r, row) in t.cells.iter().enumerate() {
        for (c, q) in row.iter().enumerate().filter(|(_, q)| !q.covered) {
            out.push((r, c, (e.x as f32 + sum(&cols, 0, c), e.y as f32 + sum(&rows, 0, r), sum(&cols, c, c + q.cols.max(1)), sum(&rows, r, r + q.rows.max(1)))));
        }
    }
    out
}

/// The text being typed in: its box in page units, the text with its looks, its layout.
pub fn typing(e: &Element, cell: Option<(usize, usize)>, unit: f64, m: &impl Metrics) -> Option<(R, Rich, Layout)> {
    let b = body(e, cell)?;
    let r = match cell {
        Some((r, c)) => {
            let q = cells(e, m).into_iter().find(|q| (q.0, q.1) == (r, c))?.2;
            (q.0 + b.inset[0], q.1 + b.inset[1], (q.2 - b.inset[0] - b.inset[2]).max(4.0), (q.3 - b.inset[1] - b.inset[3]).max(1.0))
        }
        None => text_box(e, unit),
    };
    let t = rich(b, None);
    let l = richbox::layout(&t, &filled(b, &t, r.2, r.3, m), m);
    Some((r, t, l))
}

/// How high a box must be for its text (one that grows with it).
pub fn needed(e: &Element, unit: f64, m: &impl Metrics) -> Option<f32> {
    let b = e.more.as_ref()?.body.as_ref()?;
    let r = text_box(e, unit);
    let t = rich(b, None);
    let h = richbox::layout(&t, &filled(b, &t, r.2, r.3, m), m).height;
    Some(e.h as f32 - r.3 + h)
}

pub fn press(e: &mut Editor, k: lite_ui::Key, rich: &Rich, layout: &Layout, m: &impl Metrics) -> lite_ui::boxtext::Event {
    e.press(k, &Laid { rich, layout, m })
}

/// Paints slide `i` in `r`.
#[allow(clippy::too_many_arguments)]
pub fn slide(stage: &mut Stage, cv: &mut Canvas, text: &mut Text, st: &State, i: usize, pictures: &Pictures, r: R, show: &Show) {
    let (Some(design), Some(s)) = (st.design.as_deref(), st.slides.get(i)) else { return };
    let Some(more) = s.more.as_deref() else { return };
    let z = r.2 / 640.0;
    stage.point = design.point as f32;
    let first = design.first;
    let mut p = Page { design, pictures, r, z, number: (first + i as i64, 0), show };
    let look = design.looks.get(more.look);
    let ground = more.ground.as_ref().or(look.map(|l| &l.ground)).unwrap_or(&Paint::None);
    stage.sheet(cv, ground, pictures, r);
    if let Some(l) = look.filter(|_| more.shapes) {
        let show = Show::default();
        let q = Page { show: &show, ..p };
        for e in &l.shapes {
            let Some(place) = e.more.as_ref().and_then(|m| m.holder.as_ref()).and_then(|h| ["ftr", "dt", "sldNum"].iter().position(|k| *k == h.0)) else {
                element(stage, cv, text, &q, e, usize::MAX, 0);
                continue;
            };
            // A place of the master that each slide fills or leaves out.
            if let Some(says) = &more.foot[place] {
                element(stage, cv, text, &q, &footed(e, says, place == 2), usize::MAX, 0);
            }
        }
    }
    p.number.1 = first + more.src as i64;
    for (n, e) in s.elements.iter().enumerate() {
        element(stage, cv, text, &p, e, n, 0);
    }
}

/// Paints what is on slide `i` alone, with nothing under it.
#[allow(clippy::too_many_arguments)]
pub fn objects(stage: &mut Stage, cv: &mut Canvas, text: &mut Text, st: &State, i: usize, pictures: &Pictures, r: R, show: &Show) {
    let (Some(design), Some(s)) = (st.design.as_deref(), st.slides.get(i)) else { return };
    stage.point = design.point as f32;
    let page = Page { design, pictures, r, z: r.2 / 640.0, number: (0, 0), show };
    for (n, e) in s.elements.iter().enumerate() {
        element(stage, cv, text, &page, e, n, 0);
    }
}

/// A footer of the master with what this slide says there: its field, else all of its text.
pub fn footed(e: &Element, says: &str, number: bool) -> Element {
    let mut e = e.clone();
    let Some(b) = e.more.as_mut().and_then(|m| Arc::make_mut(m).body.as_mut()) else { return e };
    let fields = || b.paras.iter().flat_map(|p| &p.runs).filter(|r| r.field).count();
    if fields() == 0 {
        if !number && !says.is_empty() {
            b.retext(says);
        }
        return e;
    }
    for r in b.paras.iter_mut().flat_map(|p| &mut p.runs).filter(|r| r.field) {
        r.text = says.to_string();
        // Not a number to count on from here.
        r.field = false;
    }
    e
}

/// From an object's own coordinates to the canvas.
fn turned(page: &Page, b: R, angle: f32, flip: (bool, bool)) -> Transform {
    let (cx, cy) = (b.2 / 2.0, b.3 / 2.0);
    let t = Transform::from_translate(-cx, -cy).post_scale(if flip.0 { -1.0 } else { 1.0 }, if flip.1 { -1.0 } else { 1.0 });
    let t = if angle != 0.0 { t.post_rotate(angle) } else { t };
    t.post_translate(b.0 + cx, b.1 + cy).post_scale(page.z, page.z).post_translate(page.r.0, page.r.1)
}

fn element(stage: &mut Stage, cv: &mut Canvas, text: &mut Text, page: &Page, e: &Element, n: usize, deep: u32) {
    let Some(m) = e.more.as_deref() else { return };
    let hidden = |para: Option<usize>| page.show.builds.is_some_and(|b| b.iter().any(|h| h.0 == m.src && h.1 == para));
    if deep > 8 || hidden(None) {
        return;
    }
    let (b, flip) = frame(e);
    let reach = b.2.max(b.3) * if m.angle != 0.0 { 0.8 } else { 0.1 } + 20.0;
    let z = page.z;
    if !cv.visible(page.r.0 + (b.0 - reach) * z, page.r.1 + (b.1 - reach) * z, (b.2 + 2.0 * reach) * z, (b.3 + 2.0 * reach) * z) {
        return;
    }
    let t = turned(page, b, m.angle, flip);
    if let Some(tb) = &m.table {
        return table(stage, cv, text, page, e, tb, n);
    }
    let shape = outline(m, b.2, b.3, page.design.unit);
    let paths: Vec<(Path, &Outline)> = shape.paths.iter().filter_map(|o| Some((path(&o.cmds)?, o))).collect();
    let paths = if m.warp == "path" { Vec::new() } else { paths };
    if let (Some(s), true) = (&m.shadow, m.fill != Paint::None || e.kind == "image") {
        let mut c = color(s.color);
        if s.blur > 0.0 {
            c = fade(c, 0.6);
        }
        for (p, _) in paths.iter().filter(|p| p.1.shade != Shade::None) {
            cv.fill_path(p, &canvas::paint(c), FillRule::EvenOdd, t.post_translate(s.dx * z, s.dy * z), None);
        }
    }
    for (p, o) in &paths {
        if o.shade != Shade::None {
            stage.pour(cv, p, &m.fill, o.shade, page.pictures, (b.2, b.3), t);
            if e.kind == "image" {
                match e.src.strip_prefix("media:") {
                    Some(id) => {
                        let fill = Paint::Picture { id: id.into(), tile: None, alpha: m.alpha, crop: m.crop };
                        stage.pour(cv, p, &fill, Shade::Normal, page.pictures, (b.2, b.3), t);
                    }
                    None => cv.fill_path(p, &canvas::paint(fade(Color::from_rgba8(128, 128, 128, 255), 0.25)), FillRule::EvenOdd, t, None),
                }
            }
        }
    }
    if let Some(l) = m.line.as_ref().filter(|l| l.color[3] > 0) {
        for (p, o) in paths.iter().filter(|p| p.1.stroke) {
            line(cv, p, o, l, t, z);
        }
    }
    if let Some(c) = &m.chart {
        chart(cv, text, page, c, b);
    }
    if !m.parts.is_empty() {
        // Drawn in the size it was read with.
        let k = m.parts_w.filter(|w| *w > 0.0).map_or(1.0, |w| b.2 / w);
        let q = Page { r: (page.r.0 + b.0 * z, page.r.1 + b.1 * z, page.r.2 * k, page.r.3 * k), z: z * k, show: &Show::default(), ..*page };
        for e in &m.parts {
            element(stage, cv, text, &q, e, usize::MAX, deep + 1);
        }
    }
    let Some(body) = &m.body else { return };
    let typing = page.show.without_text.is_some_and(|w| w.0 == n && n != usize::MAX);
    if typing {
        return;
    }
    let q = text_box(e, page.design.unit);
    if m.hint && body.paras.iter().all(Para::is_empty) {
        let Some(h) = page.show.hints.filter(|_| n != usize::MAX) else { return };
        let kind = m.holder.as_ref().map_or("", |h| match h.0.as_str() {
            "title" | "ctrTitle" => "title",
            "subTitle" => "subtitle",
            _ => "",
        });
        let mut b = body.clone();
        b.retext(h(kind));
        b.all(&|c| c.color[3] = (u32::from(c.color[3]) * 2 / 5) as u8);
        return words(stage, cv, text, page, &b, q, (0.0, 0.0), 0.0, usize::MAX);
    }
    if !m.warp.is_empty() && !body.paras.iter().all(Para::is_empty) {
        let mut own = body.clone();
        if let Some(c) = m.fill.color().filter(|_| m.warp == "path") {
            own.all(&|k| k.color = c);
        }
        own.paras.iter_mut().for_each(|p| (p.bullet, p.left, p.right, p.first) = (None, 0.0, 0.0, 0.0));
        let q = (q.0 - b.0, q.1 - b.1, q.2, q.3);
        return bent(cv, text, z, &rich(&own, Some(page.number)), &rails(&m.warp, &shape, q), turned(page, b, m.angle, (false, false)));
    }
    let upto = page.show.builds.map_or(usize::MAX, |_| (0..body.paras.len()).find(|i| hidden(Some(*i))).unwrap_or(usize::MAX));
    // Turned with its shape, about the shape's middle; never mirrored.
    let angle = m.angle + if flip.1 { 180.0 } else { 0.0 };
    words(stage, cv, text, page, body, q, (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0), angle, upto);
}

/// The lines between which bent text stands in the box `q`: the upper and the lower one,
/// or only the one its letters stand on.
pub fn rails(kind: &str, shape: &geometry::Shape, q: R) -> (Vec<(f32, f32)>, Option<Vec<(f32, f32)>>) {
    let arc = |from: f32, turn: f32| {
        (0..=64)
            .map(|i| {
                let a = (from + turn * i as f32 / 64.0).to_radians();
                (q.0 + q.2 / 2.0 * (1.0 + a.cos()), q.1 + q.3 / 2.0 * (1.0 + a.sin()))
            })
            .collect::<Vec<_>>()
    };
    match kind {
        "path" => {
            let mut all: Vec<Vec<(f32, f32)>> = shape.paths.iter().map(|p| geometry::points(&p.cmds)).filter(|p| p.len() > 1).collect();
            match all.len() {
                0 => {}
                1 => return (all.remove(0), None),
                _ => {
                    let last = all.pop();
                    return (all.remove(0), last);
                }
            }
        }
        "textArchUp" | "textArchUpPour" | "textButton" | "textButtonPour" => return (arc(180.0, 180.0), None),
        "textArchDown" | "textArchDownPour" => return (arc(180.0, -180.0), None),
        "textCircle" | "textCirclePour" => return (arc(180.0, 360.0), None),
        _ => {}
    }
    (vec![(q.0, q.1), (q.0 + q.2, q.1)], Some(vec![(q.0, q.1 + q.3), (q.0 + q.2, q.1 + q.3)]))
}

/// A line of points by its length: where it is at a part of it.
struct Way(Vec<(f32, f32, f32)>);

impl Way {
    fn new(p: &[(f32, f32)]) -> Way {
        let mut far = 0.0;
        let mut out: Vec<(f32, f32, f32)> = Vec::with_capacity(p.len());
        for (x, y) in p {
            if let Some(l) = out.last() {
                far += (x - l.0).hypot(y - l.1);
            }
            out.push((*x, *y, far));
        }
        Way(out)
    }
    fn len(&self) -> f32 {
        self.0.last().map_or(0.0, |l| l.2)
    }
    fn at(&self, s: f32) -> (f32, f32) {
        if self.0.len() < 2 {
            return self.0.first().map_or((0.0, 0.0), |p| (p.0, p.1));
        }
        let i = self.0.partition_point(|p| p.2 < s).clamp(1, self.0.len() - 1);
        let (a, b) = (self.0[i - 1], self.0[i]);
        let k = if b.2 > a.2 { ((s - a.2) / (b.2 - a.2)).clamp(0.0, 1.0) } else { 0.0 };
        (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
    }
}

/// Text bent between two lines or along one, in the coordinates of `own`.
fn bent(cv: &mut Canvas, text: &mut Text, z: f32, t: &Rich, rails: &(Vec<(f32, f32)>, Option<Vec<(f32, f32)>>), own: Transform) {
    let one = Frame { wrap: false, ..Frame::new(1.0, 1.0) };
    let mut flat = t.clone();
    flat.paras.iter_mut().for_each(|p| p.align = 0);
    let w = richbox::layout(&flat, &one, &*text).width(&flat, &*text).max(1.0);
    let l = richbox::layout(t, &Frame { w, ..one }, &*text);
    let h = l.height.max(1.0);
    let top = Way::new(&rails.0);
    let low = rails.1.as_deref().map(Way::new);
    // Along one line the letters keep their size, unless the line is too short.
    let small = (top.len() / w).min(1.0);
    let k = match &low {
        Some(b) => (top.len().max(b.len()) / w).max(1.0),
        None => small,
    };
    let s = (z * cv.scale() * k).min(4096.0 / w.max(h));
    let Some(mut pm) = Pixmap::new((w * s).ceil().max(1.0) as u32, (h * s).ceil().max(1.0) as u32) else { return };
    let (dw, dh) = (pm.width(), pm.height());
    let mut c = Canvas::new(pm.as_mut(), 0, 0, dw, dh);
    richbox::paint(&mut c, text, t, &l, 0.0, 0.0, s, usize::MAX);
    let straight = low.is_some() && rails.0.len() == 2 && rails.1.as_ref().is_some_and(|r| r.len() == 2);
    let n = if straight { 1 } else { ((w * s / 4.0) as usize).clamp(1, 256) };
    let edge = |u: f32| match &low {
        Some(b) => (top.at(u * top.len()), b.at(u * b.len())),
        None => {
            let from = (top.len() - w * small) / 2.0;
            let at = from + u * w * small;
            let (p, a, b) = (top.at(at), top.at((at - 0.5).max(0.0)), top.at(at + 0.5));
            let d = (b.0 - a.0).hypot(b.1 - a.1).max(1e-3);
            let up = h * small / d;
            ((p.0 + (b.1 - a.1) * up, p.1 - (b.0 - a.0) * up), p)
        }
    };
    let mut a = edge(0.0);
    for i in 0..n {
        let u = (i + 1) as f32 / n as f32;
        let b = edge(u);
        let wide = f32::from(dw as u16) / n as f32;
        let tall = f32::from(dh as u16);
        let (ex, ey) = ((b.0 .0 - a.0 .0) / wide, (b.0 .1 - a.0 .1) / wide);
        let (fx, fy) = ((a.1 .0 - a.0 .0) / tall, (a.1 .1 - a.0 .1) / tall);
        let x0 = wide * i as f32;
        let lay = Transform::from_row(ex, ey, fx, fy, a.0 .0 - ex * x0, a.0 .1 - ey * x0);
        let mut p = PathBuilder::new();
        p.move_to(a.0 .0, a.0 .1);
        p.line_to(b.0 .0, b.0 .1);
        p.line_to(b.1 .0, b.1 .1);
        p.line_to(a.1 .0, a.1 .1);
        p.close();
        if let Some(p) = p.finish() {
            let mut ink = canvas::paint(Color::BLACK);
            ink.shader = Pattern::new(pm.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, lay);
            // Strips meet without a seam.
            ink.anti_alias = straight;
            cv.fill_path(&p, &ink, FillRule::Winding, own, None);
        }
        a = b;
    }
}

/// The pictures that stand for bullets: the paragraph of each and its picture.
pub fn picture_marks(b: &Body) -> Vec<(usize, String)> {
    let id = |p: &Para| match p.bullet.as_ref().map(|m| &m.mark) { Some(Mark::Picture(id)) => Some(id.clone()), _ => None };
    b.paras.iter().enumerate().filter_map(|(i, p)| Some((i, id(p)?))).collect()
}

/// Draws them beside the text laid out at (`x`, `y`), `z` pixels per unit.
#[allow(clippy::too_many_arguments)]
pub fn dots(stage: &mut Stage, cv: &mut Canvas, text: &Text, pictures: &Pictures, list: &[(usize, String)], t: &Rich, l: &Layout, (x, y): (f32, f32), z: f32, upto: usize) {
    for (n, id) in list.iter().filter(|p| p.0 < upto) {
        let Some(line) = l.lines.iter().find(|q| q.para == *n && q.first) else { continue };
        let (Some((left, _, look)), Some(pic)) = (l.bullet(t, line, text), pictures.get(id)) else { continue };
        let h = look.size * l.scale;
        let w = h * pic.width.max(1) as f32 / pic.height.max(1) as f32;
        // Its middle at that of the letters.
        let letters = t.paras[*n].spans.first().map_or(h, |s| s.1.size * l.scale);
        let top = line.y + line.base - letters * 0.36 - h / 2.0;
        let whole = Paint::Picture { id: id.clone(), tile: None, alpha: 1.0, crop: [0.0; 4] };
        if let Some(p) = path(&square(w, h).paths[0].cmds) {
            stage.pour(cv, &p, &whole, Shade::Normal, pictures, (w, h), Transform::from_scale(z, z).post_translate(x + left * z, y + top * z));
        }
    }
}

/// Text in the box `q`, turned by `angle` about `mid`.
#[allow(clippy::too_many_arguments)]
fn words(stage: &mut Stage, cv: &mut Canvas, text: &mut Text, page: &Page, b: &Body, q: R, mid: (f32, f32), angle: f32, upto: usize) {
    if b.paras.iter().all(Para::is_empty) {
        return;
    }
    let t = rich(b, Some(page.number));
    let z = page.z;
    let sideways = b.turn % 2 == 1;
    let (w, h) = if sideways { (q.3, q.2) } else { (q.2, q.3) };
    let f = filled(b, &t, w, h, &*text);
    let l = richbox::layout(&t, &f, &*text);
    let angle = angle.rem_euclid(360.0);
    let list = picture_marks(b);
    if angle == 0.0 && b.turn == 0 {
        let at = (page.r.0 + q.0 * z, page.r.1 + q.1 * z);
        richbox::paint(cv, text, &t, &l, at.0, at.1, z, upto);
        return dots(stage, cv, text, page.pictures, &list, &t, &l, at, z, upto);
    }
    // Drawn upright on a sheet of its own, then laid turned.
    let s = z * cv.scale();
    let wide = l.width(&t, &*text).max(w);
    let left = l.lines.iter().map(|l| l.x).fold(0.0, f32::min) - 2.0;
    let top = l.lines.iter().map(|l| l.y).fold(0.0, f32::min) - 2.0;
    let (pw, ph) = (wide - left + 4.0, l.lines.last().map_or(h, |l| l.y + l.h).max(h) - top + 4.0);
    let (dw, dh) = ((pw * s).ceil(), (ph * s).ceil());
    if !(1.0..=8192.0).contains(&dw) || !(1.0..=8192.0).contains(&dh) {
        return;
    }
    let Some(mut pm) = Pixmap::new(dw as u32, dh as u32) else { return };
    let mut c = Canvas::new(pm.as_mut(), 0, 0, dw as u32, dh as u32);
    richbox::paint(&mut c, text, &t, &l, -left * s, -top * s, s, upto);
    dots(stage, &mut c, text, page.pictures, &list, &t, &l, (-left * s, -top * s), s, upto);
    let own = Transform::from_scale(1.0 / s, 1.0 / s).post_translate(left, top);
    // From the text's upright box into its place in the shape.
    let own = match b.turn % 4 {
        1 => own.post_concat(Transform::from_row(0.0, 1.0, -1.0, 0.0, q.0 + q.2, q.1)),
        3 => own.post_concat(Transform::from_row(0.0, -1.0, 1.0, 0.0, q.0, q.1 + q.3)),
        2 => own.post_concat(Transform::from_row(-1.0, 0.0, 0.0, -1.0, q.0 + q.2, q.1 + q.3)),
        _ => own.post_translate(q.0, q.1),
    };
    let own = if angle != 0.0 { own.post_translate(-mid.0, -mid.1).post_rotate(angle).post_translate(mid.0, mid.1) } else { own };
    let own = own.post_scale(z, z).post_translate(page.r.0, page.r.1);
    cv.draw_pixmap(0, 0, pm.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() }, own, None);
}

fn table(stage: &mut Stage, cv: &mut Canvas, text: &mut Text, page: &Page, e: &Element, t: &Table, n: usize) {
    let z = page.z;
    let list = cells(e, &*text);
    let at = |r: &R| (page.r.0 + r.0 * z, page.r.1 + r.1 * z, r.2 * z, r.3 * z);
    for (r, c, q) in &list {
        let cell = &t.cells[*r][*c];
        if let Some(p) = path(&square(q.2, q.3).paths[0].cmds) {
            // Edges on whole pixels, so neighbours leave no gap.
            let d = at(q);
            match &cell.fill {
                Paint::None => {}
                Paint::Solid(k) => {
                    let (x0, y0, x1, y1) = (d.0.round(), d.1.round(), (d.0 + d.2).round(), (d.1 + d.3).round());
                    fill_rect(cv, x0, y0, x1 - x0, y1 - y0, color(*k));
                }
                f => stage.pour(cv, &p, f, Shade::Normal, page.pictures, (q.2, q.3), Transform::from_scale(z, z).post_translate(d.0, d.1)),
            }
        }
    }
    for (r, c, q) in &list {
        let cell = &t.cells[*r][*c];
        let d = at(q);
        let (x0, y0, x1, y1) = (d.0.round(), d.1.round(), (d.0 + d.2).round(), (d.1 + d.3).round());
        for (k, l) in cell.edges.iter().enumerate() {
            let Some(l) = l.as_ref().filter(|l| l.color[3] > 0) else { continue };
            let w = (l.width * z).max(1.0);
            let h = (w / 2.0).floor();
            let (x, y, a, b) = match k {
                0 => (x0 - h, y0, w, y1 - y0),
                1 => (x1 - h, y0, w, y1 - y0),
                2 => (x0, y0 - h, x1 - x0, w),
                _ => (x0, y1 - h, x1 - x0, w),
            };
            fill_rect(cv, x, y, a, b, color(l.color));
        }
        if page.show.without_text == Some((n, Some((*r, *c)))) {
            continue;
        }
        let i = cell.body.inset;
        let b = (q.0 + i[0], q.1 + i[1], (q.2 - i[0] - i[2]).max(4.0), (q.3 - i[1] - i[3]).max(1.0));
        words(stage, cv, text, page, &cell.body, b, (0.0, 0.0), 0.0, usize::MAX);
    }
}

fn chart(cv: &mut Canvas, text: &mut Text, page: &Page, c: &Chart, b: R) {
    let z = page.z;
    let r = (page.r.0 + b.0 * z, page.r.1 + b.1 * z, b.2 * z, b.3 * z);
    let drawn = |k: &str| match k {
        "bar" => plot::Kind::Bar,
        "line" => plot::Kind::Line,
        "area" => plot::Kind::Area,
        "pie" => plot::Kind::Pie,
        "doughnut" => plot::Kind::Ring,
        "scatter" => plot::Kind::Scatter,
        "radar" => plot::Kind::Radar,
        _ => plot::Kind::Column,
    };
    let kind = drawn(&c.kind);
    let _page = lite_ui::theme::unscaled();
    let mut series: Vec<plot::Series> = c.series.iter().map(|s| plot::Series { name: s.name.clone(), values: s.values.clone() }).collect();
    if c.shares {
        plot::shares(&mut series);
    }
    let up: Vec<plot::Axis> = c.up.iter().map(|a| plot::Axis { title: a.title.clone(), ends: a.ends }).collect();
    let second: Vec<bool> = c.series.iter().map(|s| s.second).collect();
    let mute: Vec<bool> = c.series.iter().map(|s| s.mute).collect();
    let joined: Vec<bool> = c.series.iter().map(|s| s.joined).collect();
    let kinds: Vec<plot::Kind> = c.series.iter().map(|s| if s.kind.is_empty() { kind } else { drawn(&s.kind) }).collect();
    let says = match c.says.as_str() {
        "value" => plot::Says::Value,
        "percent" => plot::Says::Percent,
        _ => plot::Says::Nothing,
    };
    let n = c.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    let names: Vec<String> = (0..n).map(|i| c.names.get(i).cloned().unwrap_or_else(|| (i + 1).to_string())).collect();
    let round = matches!(kind, plot::Kind::Pie | plot::Kind::Ring);
    // A pie's slices take the deck's accents.
    let colors: Vec<Option<Color>> = if round { (0..n).map(|i| Some(color(page.design.colors[4 + i % 6]))).collect() } else { c.series.iter().map(|s| s.color.map(color)).collect() };
    let xs: Vec<Vec<f64>> = c.series.iter().map(|s| s.xs.clone()).collect();
    // The ground under it: its own fill, or the slide's.
    let (ink, ground) = (color(page.design.colors[0]), color(page.design.colors[1]));
    plot::paint(cv, text, r, &Plot { kind, title: &c.title, categories: &names, series: &series, colors: &colors, stacked: c.stacked, legend: c.legend, xs: &xs, across: &c.across, up: &up, second: &second, kinds: &kinds, says, mute: &mute, joined: &joined, along: c.along, flip: (kind == plot::Kind::Bar) != c.reversed }, ground, ink, z, &|n| format!("{n}"), "");
}

/// Strokes a path, with its ends.
fn line(cv: &mut Canvas, p: &Path, o: &Outline, l: &Line, t: Transform, z: f32) {
    // Never thinner than most of a pixel.
    let w = l.width.max(0.7 / (z * cv.scale()).max(0.01));
    let paint = canvas::paint(color(l.color));
    let dash = if l.dash.iter().sum::<f32>() > 0.0 { StrokeDash::new(l.dash.iter().map(|d| d.max(0.01) * w).collect(), 0.0) } else { None };
    let stroke = Stroke { width: w, line_cap: if l.round { LineCap::Round } else { LineCap::Butt }, line_join: LineJoin::Round, dash, ..Stroke::default() };
    let open = !o.cmds.contains(&Cmd::Z);
    if !open || (l.head.0 == Tip::None && l.tail.0 == Tip::None) {
        return cv.stroke_path(p, &paint, &stroke, t, None);
    }
    let mut cmds = o.cmds.clone();
    let mut tips = Vec::new();
    for (end, tip) in [(false, l.head), (true, l.tail)] {
        let Some((at, from)) = ends(&cmds, end).filter(|_| tip.0 != Tip::None) else { continue };
        let (dx, dy) = (at.0 - from.0, at.1 - from.1);
        let len = dx.hypot(dy).max(0.001);
        let u = (dx / len, dy / len);
        let (tw, tl) = (tip.1 * w.max(1.2), tip.2 * w.max(1.2));
        let along = |a: f32, b: f32| (at.0 - u.0 * a - u.1 * b, at.1 - u.1 * a + u.0 * b);
        let mut b = PathBuilder::new();
        let mut poly = |v: &[(f32, f32)]| {
            for (i, q) in v.iter().enumerate() {
                let q = along(q.0, q.1);
                if i == 0 { b.move_to(q.0, q.1) } else { b.line_to(q.0, q.1) }
            }
        };
        let mut back = 0.0;
        match tip.0 {
            Tip::Open => poly(&[(tl, tw / 2.0), (0.0, 0.0), (tl, -tw / 2.0)]),
            Tip::Diamond => poly(&[(tl / 2.0, 0.0), (0.0, tw / 2.0), (-tl / 2.0, 0.0), (0.0, -tw / 2.0)]),
            Tip::Stealth => {
                back = tl * 0.6;
                poly(&[(0.0, 0.0), (tl, tw / 2.0), (tl * 0.65, 0.0), (tl, -tw / 2.0)]);
            }
            Tip::Oval => b.push_circle(at.0, at.1, tw / 2.0),
            _ => {
                back = tl * 0.9;
                poly(&[(0.0, 0.0), (tl, tw / 2.0), (tl, -tw / 2.0)]);
            }
        }
        let hollow = tip.0 == Tip::Open;
        if !hollow {
            b.close();
        }
        if let Some(q) = b.finish() {
            tips.push((q, hollow));
        }
        // The line stops inside its tip.
        let back = back.min(len * 0.9);
        let k = if end { cmds.len() - 1 } else { 0 };
        let moved = (at.0 - u.0 * back, at.1 - u.1 * back);
        match &mut cmds[k] {
            Cmd::M(x, y) | Cmd::L(x, y) | Cmd::C(_, _, _, _, x, y) => (*x, *y) = moved,
            Cmd::Z => {}
        }
    }
    if let Some(p) = path(&cmds) {
        cv.stroke_path(&p, &paint, &stroke, t, None);
    }
    for (q, hollow) in tips {
        if hollow {
            cv.stroke_path(&q, &paint, &Stroke { width: w, line_cap: LineCap::Round, ..Stroke::default() }, t, None);
        } else {
            cv.fill_path(&q, &paint, FillRule::Winding, t, None);
        }
    }
}

/// An end of an open path and the point it comes from.
fn ends(cmds: &[Cmd], last: bool) -> Option<((f32, f32), (f32, f32))> {
    // Each command's points in order.
    let points: Vec<(f32, f32)> = cmds.iter().flat_map(|c| match *c { Cmd::M(x, y) | Cmd::L(x, y) => vec![(x, y)], Cmd::C(a, b, c, d, x, y) => vec![(a, b), (c, d), (x, y)], Cmd::Z => vec![] }).collect();
    let mut v: Box<dyn Iterator<Item = &(f32, f32)>> = if last { Box::new(points.iter().rev()) } else { Box::new(points.iter()) };
    let at = *v.next()?;
    let from = *v.find(|p| (p.0 - at.0).abs() + (p.1 - at.1).abs() > 0.01)?;
    Some((at, from))
}

fn stops(v: &[(f32, Rgba)], shade: Shade) -> Vec<GradientStop> {
    v.iter().map(|s| GradientStop::new(s.0.clamp(0.0, 1.0), shaded(color(s.1), shade))).collect()
}

fn shaded(c: Color, s: Shade) -> Color {
    let (to, k) = match s {
        Shade::Lighter(k) => (1.0, k),
        Shade::Darker(k) => (0.0, k),
        _ => return c,
    };
    let m = |v: f32| (v * (1.0 - k) + to * k).clamp(0.0, 1.0);
    Color::from_rgba(m(c.red()), m(c.green()), m(c.blue()), c.alpha()).unwrap_or(c)
}

impl Stage {
    /// Fills `p`, in a box `size` large in page units that `t` brings to the canvas.
    #[allow(clippy::too_many_arguments)]
    pub fn pour(&mut self, cv: &mut Canvas, p: &Path, fill: &Paint, shade: Shade, pictures: &Pictures, size: (f32, f32), t: Transform) {
        let (w, h) = size;
        let mut paint = canvas::paint(Color::BLACK);
        match fill {
            Paint::None => return,
            Paint::Solid(c) => {
                if c[3] == 0 {
                    return;
                }
                paint = canvas::paint(shaded(color(*c), shade));
            }
            Paint::Linear(v, angle) => {
                let a = angle.to_radians();
                let (dx, dy) = (a.cos(), a.sin());
                let half = ((w * dx).abs() + (h * dy).abs()).max(0.01) / 2.0;
                let (cx, cy) = (w / 2.0, h / 2.0);
                match LinearGradient::new(Point::from_xy(cx - dx * half, cy - dy * half), Point::from_xy(cx + dx * half, cy + dy * half), stops(v, shade), SpreadMode::Pad, Transform::identity()) {
                    Some(s) => paint.shader = s,
                    None => paint = canvas::paint(shaded(color(v[0].1), shade)),
                }
            }
            Paint::Radial(v) => {
                let c = Point::from_xy(w / 2.0, h / 2.0);
                match RadialGradient::new(c, c, w.hypot(h).max(0.01) / 2.0, stops(v, shade), SpreadMode::Pad, Transform::identity()) {
                    Some(s) => paint.shader = s,
                    None => paint = canvas::paint(shaded(color(v[0].1), shade)),
                }
            }
            Paint::Picture { id, tile, alpha, crop } => {
                let Some(pic) = pictures.get(id) else { return };
                let s = cv.scale() * (t.sx * t.sx + t.ky * t.ky).sqrt();
                // Page units of a tile: the picture at 96 points an inch.
                let one = tile.map_or((w, h), |k| (pic.width as f32 * 0.75 * k.0 * self.point, pic.height as f32 * 0.75 * k.1 * self.point));
                let (pw, ph) = ((one.0 * s).round().max(1.0) as u32, (one.1 * s).round().max(1.0) as u32);
                let Some(pm) = self.cut(id, pic, pw, ph, *crop) else {
                    return cv.fill_path(p, &canvas::paint(fade(Color::from_rgba8(128, 128, 128, 255), 0.25)), FillRule::EvenOdd, t, None);
                };
                let fit = Transform::from_scale(one.0 / pm.width() as f32, one.1 / pm.height() as f32);
                paint.shader = Pattern::new(pm.as_ref().as_ref(), if tile.is_some() { SpreadMode::Repeat } else { SpreadMode::Pad }, FilterQuality::Bilinear, alpha.clamp(0.0, 1.0), fit);
                return cv.fill_path(p, &paint, FillRule::EvenOdd, t, None);
            }
        }
        cv.fill_path(p, &paint, FillRule::EvenOdd, t, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_lists() {
        assert_eq!((count("arabicPeriod", 3), count("alphaUcParenBoth", 28), count("romanLcParenR", 14)), ("3.".into(), "(BB)".into(), "xiv)".into()));
        let p = |level: u8, t: &str| Para { level, runs: vec![Run { text: t.into(), ..Run::default() }], bullet: Some(Bullet { mark: Mark::Count("arabicPeriod".into(), 1), color: None, size: 1.0 }), ..Para::default() };
        let b = Body { paras: vec![p(0, "a"), p(1, "b"), p(1, "c"), p(0, "d"), p(1, "e"), p(0, ""), p(0, "f")], ..Body::default() };
        let m: Vec<String> = marks(&b).into_iter().map(Option::unwrap_or_default).collect();
        assert_eq!(m, ["1.", "1.", "2.", "2.", "1.", "", "3."]);
    }

    #[test]
    fn a_slide_number_follows_its_slide() {
        let run = |t: &str, field| Run { text: t.into(), field, ..Run::default() };
        let b = Body { paras: vec![Para { runs: vec![run("Page 2 ", false), run("2", true)], ..Para::default() }], ..Body::default() };
        assert_eq!(rich(&b, Some((5, 2))).text, "Page 2 5");
        assert_eq!(rich(&b, None).text, "Page 2 2");
    }

    #[test]
    fn ends_of_lines() {
        let v = [Cmd::M(0.0, 0.0), Cmd::L(10.0, 0.0), Cmd::L(10.0, 0.0)];
        assert_eq!(ends(&v, true), Some(((10.0, 0.0), (0.0, 0.0))));
        assert_eq!(ends(&v, false), Some(((0.0, 0.0), (10.0, 0.0))));
    }
}
