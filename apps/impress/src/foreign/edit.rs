//! Changing the objects of another program's slides: the looks of a selection, lists,
//! boxes and text that go with each other's size, and what the assistant asks for by
//! the fields of the plain slides.

use std::sync::Arc;

use lite_compat::odp::Slide;
use lite_impress_core::foreign::{self, *};
use lite_impress_core::model::{self, DeckSlide, Element};
use lite_impress_core::package::cover_crop;
use lite_ui::richbox::{self, Frame};
use lite_ui::text::Metrics;

use super::paint;
use crate::deck::State;

/// A cell of a table: row, column.
pub type At = Option<(usize, usize)>;

fn body(e: &Element, cell: At) -> Option<&Body> {
    let m = e.more.as_ref()?;
    match (&m.table, cell) {
        (Some(t), c) => t.cells.get(c.map_or(0, |c| c.0))?.get(c.map_or(0, |c| c.1)).map(|c| &c.body),
        _ => m.body.as_ref(),
    }
}

/// Whether text can be typed into it.
pub fn takes_text(e: &Element) -> bool {
    e.more.as_ref().is_some_and(|m| m.fixed.is_empty() && m.table.is_none()) && matches!(e.kind.as_str(), "text" | "shape") && !DeckSlide::is_line(e)
}

pub fn fixed(e: &Element) -> bool {
    e.more.as_ref().is_some_and(|m| !m.fixed.is_empty())
}

/// The looks at byte `at` of the text of an object or a cell, and those of its paragraph.
pub fn look(e: &Element, cell: At, at: usize) -> Option<(Chars, &Para)> {
    let b = body(e, cell)?;
    Some((b.look_at(at), b.paras.get(b.find(at).0)?))
}

/// Changes the texts of an object: of one cell, or of all of it.
fn bodies(e: &mut Element, cell: At, f: &dyn Fn(&mut Body)) {
    let Some(m) = &mut e.more else { return };
    let m = Arc::make_mut(m);
    match (&mut m.table, cell) {
        (Some(t), Some((r, c))) => t.cells.get_mut(r).and_then(|r| r.get_mut(c)).into_iter().for_each(|c| f(&mut c.body)),
        (Some(t), None) => t.cells.iter_mut().flatten().for_each(|c| f(&mut c.body)),
        _ => m.body.iter_mut().for_each(f),
    }
    foreign::plain(e);
}

/// Takes its text out, to tell whether the rest of it changed.
pub fn blank(e: &mut Element, cell: At) {
    bodies(e, cell, &|b| (b.paras, b.scale, b.closer) = (vec![Para::default()], 1.0, 0.0));
}

/// Changes the looks of the bytes `part` of a text, or of all of it.
pub fn restyle(e: &mut Element, cell: At, part: Option<(usize, usize)>, f: &dyn Fn(&mut Chars)) {
    bodies(e, cell, &|b| match part {
        Some((a, z)) => b.restyle(a, z, f),
        None => b.all(f),
    });
}

pub fn paras(e: &mut Element, cell: At, part: Option<(usize, usize)>, f: &dyn Fn(&mut Para)) {
    bodies(e, cell, &|b| match part {
        Some((a, z)) => b.paras_in(a, z).iter_mut().for_each(f),
        None => b.paras.iter_mut().for_each(f),
    });
}

/// Where the text stands in its box: 0 top, 1 middle, 2 bottom.
pub fn stand(e: &mut Element, cell: At, to: u8) {
    bodies(e, cell, &|b| b.valign = to);
}

/// Makes a paragraph an item of a list, or takes its mark off (`None`).
pub fn listed(p: &mut Para, mark: Option<Mark>, point: f32) {
    match mark {
        Some(mark) => {
            let old = p.bullet.take();
            if old.is_none() && p.first >= 0.0 {
                let room = (p.look_at(0).size * 1.2).max(12.0 * point);
                p.left += room;
                p.first = -room;
            }
            p.bullet = Some(Bullet { mark, color: old.as_ref().and_then(|b| b.color), size: old.map_or(1.0, |b| b.size) });
        }
        None => {
            p.bullet = None;
            p.left = (p.left + p.first.min(0.0)).max(0.0);
            p.first = 0.0;
        }
    }
}

/// One level in or out.
pub fn indent(p: &mut Para, more: bool, point: f32) {
    let step = 27.0 * point;
    if more && p.level < 8 {
        p.level += 1;
        p.left += step;
    } else if !more && p.level > 0 {
        p.level -= 1;
        p.left = (p.left - step).max(-p.first).max(0.0);
    }
}

/// Fills an object, or its line, with a color of its own; text that goes with its ground
/// follows. `under`: the slide's ground.
pub fn fill(e: &mut Element, c: Option<Rgba>, under: Rgba, d: &Design) {
    let Some(m) = &mut e.more else { return };
    let m = Arc::make_mut(m);
    if let Some(t) = &mut m.table {
        for q in t.cells.iter_mut().flatten() {
            q.fill = c.map_or(Paint::None, Paint::Solid);
            q.body.all(&|k| k.stand_on(c.unwrap_or(under), d));
        }
    } else if !m.open {
        m.fill = c.map_or(Paint::None, Paint::Solid);
        if let Some(b) = &mut m.body {
            b.all(&|k| k.stand_on(c.unwrap_or(under), d));
        }
    }
    foreign::plain(e);
}

/// The ground a slide's objects stand on, as one color.
pub fn ground(st: &State, s: &DeckSlide) -> Rgba {
    let m = s.more.as_deref();
    let look = st.design.as_ref().and_then(|d| d.looks.get(m?.look));
    m.and_then(|m| m.ground.as_ref()).or(look.map(|l| &l.ground)).and_then(Paint::color).unwrap_or([255; 4])
}

/// After a change: text that shrinks gets the size its box has room for, a box that
/// grows gets as high as its text. Only by as much as the change asks for: the program
/// the deck comes from measures its fonts a little differently.
pub fn refit(was: &Element, e: &mut Element, unit: f64, m: &impl Metrics) {
    let (Some(a), Some(b)) = (&was.more, &e.more) else { return };
    if Arc::ptr_eq(a, b) && (was.w, was.h) == (e.w, e.h) {
        return;
    }
    let (Some(old), Some(now)) = (&a.body, &b.body) else { return };
    let size = |v: &Body| v.paras.iter().map(|p| p.len()).sum::<usize>();
    if old == now && (was.w, was.h) == (e.w, e.h) || (size(now) == 0 && size(old) == 0) {
        return;
    }
    let same_box = (was.w, was.h) == (e.w, e.h);
    match now.fit {
        Fit::None => {}
        Fit::Shrink => {
            let small = |e: &Element, v: &Body| {
                let r = paint::text_box(e, unit);
                let (w, h) = if v.turn % 2 == 1 { (r.3, r.2) } else { (r.2, r.3) };
                let f = Frame { valign: 0, wrap: v.wrap, columns: v.columns, gap: v.gap, closer: v.closer, ..Frame::new(w, h) };
                richbox::shrink(&paint::rich(v, None), &f, m)
            };
            let (k0, k1) = (small(was, old), small(e, now));
            let from = if old.scale > 0.0 { old.scale } else { k0 };
            let to = match (k0 < 1.0, k1 < 1.0) {
                (_, true) => (from * k1 / k0 * 1000.0).round() / 1000.0,
                (true, false) => 1.0,
                (false, false) => from,
            };
            let to = to.clamp(0.1, 1.0);
            if (to - now.scale).abs() > 0.0015 {
                if let Some(b) = Arc::make_mut(e.more.as_mut().expect("a rich object")).body.as_mut() {
                    b.scale = to;
                    if to == 1.0 {
                        b.closer = 0.0;
                    }
                }
            }
        }
        Fit::Grow if now.turn % 2 == 0 => {
            let (Some(n0), Some(n1)) = (paint::needed(was, unit, m), paint::needed(e, unit, m)) else { return };
            let h = e.h as f32;
            // Shrinks again only a box that was as high as its text.
            let to = if n1 > h + 0.5 || (same_box && n1 < n0 - 0.5 && h - n0 < 3.0) { n1 } else { return };
            let (d, a) = (f64::from(to) - e.h, f64::from(b.angle).to_radians());
            // The edge the text stands on stays where it is.
            let s = match now.valign { 0 => d / 2.0, 1 => 0.0, _ => -d / 2.0 };
            let (cx, cy) = (e.x + e.w / 2.0 - a.sin() * s, e.y + e.h / 2.0 + a.cos() * s);
            e.h += d;
            (e.x, e.y) = (cx - e.w / 2.0, cy - e.h / 2.0);
        }
        Fit::Grow => {}
    }
}

/// [`refit`] for every object of a slide that is no longer as it was.
pub fn refit_all(was: &[Element], now: &mut [Element], unit: f64, m: &impl Metrics) {
    for e in now {
        if let Some(w) = was.iter().find(|w| w.id == e.id) {
            if (w.x, w.y) != (e.x, e.y) || (w.w, w.h) != (e.w, e.h) {
                if let Some(m) = e.more.as_mut().filter(|m| m.follows) {
                    // Has a place of its own now.
                    Arc::make_mut(m).follows = false;
                }
            }
            refit(w, e, unit, m);
        }
    }
}

/// A slide's layout for the text of a plain one.
pub fn look_for(d: &Design, layout: &str) -> usize {
    let count = |l: &Look, k: &[&str]| l.holders.iter().filter(|h| h.more.as_ref().and_then(|m| m.holder.as_ref()).is_some_and(|h| k.contains(&h.0.as_str()))).count();
    let shape = |l: &Look| (count(l, &["title", "ctrTitle"]).min(1), count(l, &["subTitle"]).min(1), count(l, &["body", "obj", ""]));
    let want: &[(usize, usize, usize)] = match layout {
        "title" => &[(1, 1, 0)],
        "section" | "quote" => &[(1, 0, 1), (1, 0, 0)],
        "two-column" => &[(1, 0, 2), (1, 0, 1)],
        "blank" => &[(0, 0, 0)],
        _ => &[(1, 0, 1)],
    };
    want.iter().find_map(|w| d.looks.iter().position(|l| shape(l) == *w)).unwrap_or(1.min(d.looks.len().saturating_sub(1)))
}

/// A slide written in the plain fields (title, bullets, columns...) as one of this deck:
/// a new one, or `old` with other text in its places. Its plain objects are adopted.
pub fn from_plain(st: &State, s: DeckSlide, old: Option<&DeckSlide>, objects: bool) -> DeckSlide {
    let Some(d) = st.design.as_deref() else { return s };
    let b: Slide = s.base;
    let mut out = match old {
        Some(o) => o.clone(),
        None => st.new_slide(look_for(d, &b.layout)),
    };
    let kind = |e: &Element| e.more.as_ref().and_then(|m| m.holder.as_ref()).map(|h| h.0.clone());
    if objects && old.is_some() {
        out.elements.retain(|e| kind(e).is_some());
    }
    let mut texts: Vec<Option<String>> = Vec::new();
    let some = |t: String| Some(t).filter(|t| !t.trim().is_empty());
    let title = some(b.title);
    texts.push(some(b.subtitle));
    texts.push(some(b.bullets.join("\n")));
    texts.extend(b.columns.iter().map(|c| some(c.join("\n"))));
    texts.push(some([b.body, b.attribution].iter().filter(|t| !t.trim().is_empty()).cloned().collect::<Vec<_>>().join("\n")));
    let mut texts = texts.into_iter().flatten();
    let mut heading = title;
    let mut bodies = 0;
    for e in &mut out.elements {
        let Some(k) = kind(e) else { continue };
        let t = match k.as_str() {
            "title" | "ctrTitle" => heading.take(),
            "subTitle" | "body" | "obj" | "" if takes_text(e) => {
                bodies += 1;
                texts.next()
            }
            _ => continue,
        };
        if let Some(t) = t {
            e.text = t;
            foreign::settle(e);
        }
    }
    // What found no place gets a text box under the others.
    let left: Vec<String> = heading.into_iter().chain(texts).collect();
    for (i, t) in left.into_iter().enumerate() {
        let e = Element { kind: "text".into(), text: t, x: 40.0, y: 60.0 + 70.0 * (i + bodies) as f64, w: 560.0, h: 60.0, size: 18.0 * d.point, ..Element::default() };
        out.elements.extend(model::canonical_element(e).map(|e| adopt(e, d)));
    }
    if objects {
        out.elements.extend(s.elements.into_iter().map(|e| adopt(e, d)));
    }
    if !b.notes.is_empty() || old.is_none() {
        out.base.notes = b.notes;
    }
    if b.transition != "none" || old.is_none() {
        out.base.transition = b.transition;
    }
    out
}

/// Cuts a picture `size` large so that it fills its box.
pub fn cover(e: &mut Element, size: (u32, u32)) {
    let c = cover_crop(e.w, e.h, size.0, size.1);
    if let Some(m) = &mut e.more {
        Arc::make_mut(m).crop = [c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32];
    }
}

/// Colors by name in what was changed: as the deck has them.
pub fn named(e: &mut Element, d: &Design) {
    if e.more.is_none() {
        return;
    }
    for c in [&mut e.fill, &mut e.stroke, &mut e.color] {
        if !c.starts_with('#') && c != "none" && !c.is_empty() {
            *c = color_in(d, c).map_or_else(|| "none".into(), foreign::hex);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::text::Weight;

    /// Every letter is half as wide as high.
    struct Half;
    impl Metrics for Half {
        fn adv(&self, _: char, size: f32, _: Weight) -> f32 {
            size / 2.0
        }
    }

    fn boxed(text: &str, fit: Fit) -> Element {
        let mut b = Body { inset: [0.0; 4], fit, paras: vec![Para { end: Chars { size: 10.0, ..Chars::default() }, ..Para::default() }], ..Body::default() };
        b.retext(text);
        let more = More { src: 0, body: Some(b), alpha: 1.0, ..More::default() };
        let mut e = Element { id: "a".into(), kind: "text".into(), w: 100.0, h: 24.0, y: 50.0, more: Some(Arc::new(more)), ..Element::default() };
        foreign::plain(&mut e);
        e
    }

    fn typed(e: &Element, t: &str) -> Element {
        let mut n = Element { text: t.into(), ..e.clone() };
        foreign::settle(&mut n);
        refit(e, &mut n, 1.0, &Half);
        n
    }

    #[test]
    fn a_box_grows_with_its_text() {
        let e = boxed("one\ntwo", Fit::Grow);
        let n = typed(&e, "one\ntwo\nthree");
        assert_eq!((n.y, n.h), (50.0, 36.0));
        assert_eq!(typed(&n, "one").h, 12.0);
        // One with room to spare keeps it.
        let mut wide = e.clone();
        wide.h = 80.0;
        assert_eq!(typed(&wide, "one").h, 80.0);
        let mut low = e;
        Arc::make_mut(low.more.as_mut().unwrap()).body.as_mut().unwrap().valign = 2;
        foreign::plain(&mut low);
        assert_eq!(typed(&low, "one\ntwo\nthree").y, 38.0);
    }

    #[test]
    fn text_shrinks_from_the_size_its_file_says() {
        let mut e = boxed("one\ntwo\nthree\nfour", Fit::Shrink);
        Arc::make_mut(e.more.as_mut().unwrap()).body.as_mut().unwrap().scale = 0.45;
        let scale = |e: &Element| e.more.as_ref().unwrap().body.as_ref().unwrap().scale;
        assert_eq!(scale(&typed(&e, "one\ntwo\nthree\nfive")), 0.45, "as much text, as large");
        assert!(scale(&typed(&e, "one\ntwo\nthree\nfour\nfive")) < 0.4);
        assert_eq!(scale(&typed(&e, "one")), 1.0);
    }

    #[test]
    fn lists_and_levels() {
        let mut p = Para::default();
        listed(&mut p, Some(Mark::Text("\u{2022}".into())), 1.0);
        assert!(p.left > 0.0 && p.left == -p.first);
        let left = p.left;
        indent(&mut p, true, 1.0);
        assert_eq!((p.level, p.left), (1, left + 27.0));
        listed(&mut p, Some(Mark::Count("arabicPeriod".into(), 1)), 1.0);
        assert_eq!(p.left, left + 27.0, "another mark, the same place");
        indent(&mut p, false, 1.0);
        indent(&mut p, false, 1.0);
        listed(&mut p, None, 1.0);
        assert_eq!((p.level, p.left, p.first, p.bullet), (0, 0.0, 0.0, None));
    }

    #[test]
    fn looks_of_a_part() {
        let mut e = boxed("one two", Fit::None);
        restyle(&mut e, None, Some((4, 7)), &|c| c.bold = true);
        assert!(!e.bold && look(&e, None, 5).unwrap().0.bold && !look(&e, None, 3).unwrap().0.bold);
        restyle(&mut e, None, None, &|c| c.bold = true);
        assert!(e.bold);
    }
}
