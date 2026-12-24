//! The start page of an office app: its recent documents as cards with a picture of
//! their first page, on the app's own tint.
//!
//! The pictures are drawn once for each state of a file ([`crate::files::Store::page_picture`]),
//! off the UI thread, and only those of the cards in view are asked for. Leaving the page
//! lets go of them.

use std::os::fd::BorrowedFd;

use lite_ui::backdrop::{self, Backdrops, Fade, Load, Look, Spec};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{fill_rrect, Canvas};
use lite_ui::feedback::Empty;
use lite_ui::media::{self, Card};
use lite_ui::scroll::Scroll;
use lite_ui::text::{baseline, Weight, TITLE_SPACING};
use lite_ui::{chrome, geom, head, i18n, inside, parts, theme, top, Text, R};

use crate::files::{self, Recent};
use crate::widget::Kind;

/// Where the title begins and the page's tone ends.
const TITLE_Y: f32 = 74.0;
const TONE_H: f32 = 330.0;
/// The least width of a card with a sheet or a slide on it.
const WIDE_MIN: f32 = 214.0;
/// And of one with a page.
const WORD_MIN: f32 = 176.0;

/// What is under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    File(u8),
    /// The button of the empty page.
    Open,
}

pub struct Start {
    pub docs: Vec<Recent>,
    subs: Vec<String>,
    pub scroll: Scroll,
    backs: Option<Backdrops>,
    w: f32,
    h: f32,
    cols: usize,
    card: (f32, f32),
    /// The first card's top, from the page's.
    top: f32,
    empty: Empty,
    open: Option<R>,
}

/// When a document was last used: the hour of today, else the day.
fn when(at: i64) -> String {
    let day = |at| files::local_time(at, "%F");
    files::local_time(at, if day(at) == day(files::now()) { "%H:%M" } else { "%x" })
}

fn title_size(w: f32) -> f32 {
    if w <= 960.0 { 34.0 } else { 40.0 }
}

impl Default for Start {
    fn default() -> Start {
        Start { docs: Vec::new(), subs: Vec::new(), scroll: Scroll::default(), backs: None, w: 0.0, h: 0.0, cols: 1, card: (1.0, 1.0), top: 0.0, empty: Empty::default(), open: None }
    }
}

impl Start {
    /// Reads the recent documents again.
    pub fn load(&mut self, kind: &Kind) {
        self.docs = kind.store.recent();
        self.subs = self.docs.iter().map(|d| {
            let dir = d.path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if dir.is_empty() { when(d.at) } else { format!("{} \u{b7} {dir}", when(d.at)) }
        }).collect();
        if self.backs.is_none() {
            self.backs = Backdrops::new().ok();
        }
    }

    /// Lets go of the pictures: another page shows.
    pub fn leave(&mut self) {
        (self.backs, self.docs, self.subs) = (None, Vec::new(), Vec::new());
    }

    pub fn layout(&mut self, text: &Text, kind: &Kind, w: f32, h: f32) {
        (self.w, self.h) = (w, h);
        let pad = parts::page_pad(w);
        let min = if w <= chrome::NARROW { media::CARD_MIN_NARROW } else if kind.shape == media::Shape::Wide { WIDE_MIN } else { WORD_MIN };
        // Larger where there is room for more than a row of them.
        let min = min.max(w / 6.5);
        let (cols, cw) = media::grid(w - 2.0 * pad, min, media::GAP);
        (self.cols, self.card) = (cols, (cw, media::art_height(cw, kind.shape) + theme::line(media::CARD_TEXT_H)));
        self.top = TITLE_Y + theme::line(title_size(w) * 1.08) + 18.0;
        let rows = self.docs.len().div_ceil(cols) as f32;
        let all = if rows > 0.0 { self.top + rows * (self.card.1 + media::GAP) - media::GAP + 24.0 } else { 0.0 };
        self.scroll.layout(all, h);
        self.open = self.docs.is_empty().then(|| {
            let (area, ew) = (self.empty_area(), (w - 2.0 * pad).clamp(40.0, 420.0));
            let eh = self.empty.layout(text, "", ew);
            let y = area.1 + ((area.3 - eh) / 2.0).clamp(24.0, 120.0);
            let bw = Button::new(i18n::t("lite.office.open"), ButtonKind::Primary).named("ui/folder-open").width(text);
            Empty::action((((w - ew) / 2.0).round(), y.round(), ew, eh), eh, bw)
        });
    }

    fn empty_area(&self) -> R {
        (0.0, top::H, self.w, (self.h - top::H).max(0.0))
    }

    /// Whether the title went under the top.
    pub fn scrolled(&self) -> bool {
        self.scroll.offset() > TITLE_Y - top::H
    }

    /// Where card `i` is now.
    pub fn file(&self, i: usize) -> R {
        let pad = parts::page_pad(self.w);
        let x = media::grid_x(pad, self.w - 2.0 * pad, self.cols, media::GAP, i % self.cols);
        (x, (self.top + (i / self.cols) as f32 * (self.card.1 + media::GAP) - self.scroll.offset()).round(), self.card.0, self.card.1)
    }

    pub fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::File(i) => Some(self.file(i as usize)).filter(|_| (i as usize) < self.docs.len()),
            Hit::Open => self.open,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.open.is_some_and(|r| inside(r, x, y)) {
            return Some(Hit::Open);
        }
        (0..self.docs.len()).find(|&i| inside(self.file(i), x, y)).map(|i| Hit::File(i as u8))
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.backs.as_ref().map(Backdrops::fd)
    }

    /// Takes the pictures that were made; whether the page has to be painted again.
    pub fn take(&mut self) -> bool {
        self.backs.as_mut().is_some_and(Backdrops::take)
    }

    /// Paints the page; the window's top goes over it.
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, kind: &Kind, hover: impl Fn(Hit) -> f32) {
        let off = self.scroll.offset();
        head::tone_down(cv, (0.0, -off, self.w, TONE_H));
        if self.docs.is_empty() {
            self.empty.paint_in(cv, text, self.empty_area(), kind.glyph, i18n::t(kind.empty), "");
            if let Some(r) = self.open {
                Button::new(i18n::t("lite.office.open"), ButtonKind::Primary).named("ui/folder-open").paint(cv, text, r, hover(Hit::Open));
            }
            return;
        }
        let (pad, size) = (parts::page_pad(self.w), title_size(self.w));
        let line = theme::line(size * 1.08);
        let s = text.fit(i18n::t(kind.title), size, Weight::Bold, self.w - 2.0 * pad);
        text.draw_spaced(cv, &s, pad, baseline(TITLE_Y - off, line, size), size, Weight::Bold, TITLE_SPACING, theme::current().color("palette.text"));
        let spec = Spec { w: self.card.0, h: media::art_height(self.card.0, kind.shape), scale: cv.scale(), radius: kind.shape.radius(self.card.0), fade: Fade::None, look: Look { dark: false, veil: 1.0, grey: None } };
        for i in 0..self.docs.len() {
            let r = self.file(i);
            if r.1 + r.3 < 0.0 || r.1 > self.h || !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
                continue;
            }
            let (d, h) = (&self.docs[i], hover(Hit::File(i as u8)));
            let art = self.backs.as_mut().and_then(|b| {
                let (path, store, draw) = (d.path.clone(), kind.store, kind.first_page);
                let id = format!("{} {:?}", path.display(), files::mtime(&path));
                b.get(i as u64, &id, &spec, || Box::new(move |w, h| store.page_picture(&path, draw).and_then(|pm| backdrop::cover_at(&pm, w, h, 0.0))) as Load)
            });
            if art.is_some() {
                // Paper on a light page has an edge.
                let e = geom::inflate((r.0, (r.1 - media::LIFT * h).round(), r.2, spec.h), 1.0);
                fill_rrect(cv, e.0, e.1, e.2, e.3, spec.radius + 1.0, theme::current().color("palette.soft2"));
            }
            Card { art: art.as_ref().map(|b| &b.pixmap), icon: kind.glyph, title: &d.title, sub: &self.subs[i], shape: kind.shape, below: true, lifts: true, hover: h, ..Card::default() }.paint(cv, text, r);
        }
        self.scroll.paint_bar(cv, (0.0, top::H, self.w, self.h - top::H));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Store;
    use lite_ui::media::Shape;

    fn kind(shape: Shape) -> Kind {
        Kind { app: "lite-test", store: Store { app: "test" }, icon: |_, _, _, _, _| {}, glyph: "ui/doc", hue: lite_ui::widget::Hue::Blue, tint: lite_ui::tint::Tint::new(250.0, 0.05), slide: false, shape, title: "Recent", empty: "None", first_page: |_| None }
    }

    #[test]
    fn the_cards_are_side_by_side_and_all_can_be_reached() {
        let text = Text::new();
        for (w, h) in [(320.0, 480.0), (640.0, 600.0), (1024.0, 600.0), (1920.0, 1080.0)] {
            for shape in [Shape::Square, Shape::Wide] {
                let mut s = Start::default();
                s.docs = (0..50).map(|i| Recent { path: format!("/x/{i}.odt").into(), title: i.to_string(), at: 0 }).collect();
                s.layout(&text, &kind(shape), w, h);
                let all: Vec<R> = (0..50).map(|i| s.file(i)).collect();
                for (i, a) in all.iter().enumerate() {
                    assert!(a.0 >= 0.0 && a.0 + a.2 <= w && a.1 > top::H, "{w} {i} {a:?}");
                    assert!(all[i + 1..].iter().all(|b| a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1), "{w} {i}");
                    assert_eq!(s.hit(a.0 + 2.0, a.1 + 2.0), Some(Hit::File(i as u8)));
                }
                assert!(!s.scrolled());
                s.scroll.jump(f32::MAX);
                let last = s.file(49);
                assert!(last.1 + last.3 <= h && last.1 > 0.0 && s.scrolled(), "{w} {last:?}");
            }
        }
    }

    #[test]
    fn an_empty_page_has_its_button() {
        let text = Text::new();
        let mut s = Start::default();
        s.layout(&text, &kind(Shape::Square), 320.0, 400.0);
        let r = s.rect_of(Hit::Open).unwrap();
        assert!(r.0 >= 0.0 && r.0 + r.2 <= 320.0 && r.1 + r.3 <= 400.0, "{r:?}");
        assert_eq!(s.hit(r.0 + 5.0, r.1 + 5.0), Some(Hit::Open));
    }
}
