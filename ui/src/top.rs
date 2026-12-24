//! The top of a window: one part for every app, so that the same thing is at the same
//! place everywhere. From left to right:
//!
//! 1. Close and Full screen, which the runtime paints ([`crate::chrome`]);
//! 2. the strip of the app's pages, an icon and a name each (in a narrow window only the
//!    chosen one keeps its name); it stays while the page scrolls and is left out when
//!    the app has one page;
//! 3. Back, while there is somewhere to go back to;
//! 4. once the page is scrolled, a small picture and the title of what is open (not in a
//!    narrow window);
//! 5. at the right: search, the page's actions, More (what does not fit), Settings, and
//!    the round key button that makes something new.
//!
//! An app says what it has with a [`Fill`] and cannot place anything itself. The top
//! floats over the page ([`crate::head`]) with nothing behind it; scrolled, it stands on
//! the page's tone. There is no line under it.
//!
//! ```ignore
//! let fill = Fill { pages: &[(Hit::Home, "Home", "ui/home"), (Hit::Library, "Library", "ui/music")], page: 0,
//!     search: Some((Hit::Search, "Search")), settings: Some((Hit::Settings, "Settings")), ..Fill::default() };
//! self.top.layout(&self.text, w, &fill);
//! cx.set_window_controls(id, Some(top::CY));
//! for (r, k) in self.top.hits() { hits.push((r, k.unwrap_or(Hit::More))) }
//! // painting, after the page:
//! let scrolled = top::scrolled(self.scroll.offset());
//! self.top.paint(cv, &mut text, &fill, scrolled.then_some(Mini { picture: cover, title }), scrolled, |k| fx.get(k), fx.get(Hit::More));
//! self.top.paint_menu(cv, &mut text, &fill, |i| fx.get(Hit::MoreRow(i)));   // over everything
//! // a press on More: self.top.toggle_menu(&self.text, &fill, (w, h)); on a row: menu_action(&fill, i)
//! ```
//!
//! A search that is open takes the place of its icon as a field: give
//! [`Fill::searching`] and paint a [`crate::field`] in [`Top::field`]. In a narrow window
//! it takes the strip's place too.

use resvg::tiny_skia::Pixmap;

use crate::access::{self, Info};
use crate::button::{IconButton, ICON, KEY_REACH, KEY_SMALL};
use crate::canvas::{fill_rect, Canvas};
use crate::chrome;
use crate::compact::{Action, Align, Toolbar};
use crate::geom::R;
use crate::media;
use crate::tabs::{Names, Pages};
use crate::text::{baseline, Metrics, Text, Weight};
use crate::theme;

/// The height of the top, and the middle of its row.
pub const H: f32 = 54.0;
pub const CY: f32 = 27.0;
/// How far a page scrolls before the top becomes a bar.
pub const SCROLLED: f32 = 210.0;
/// The height of an open search field.
pub const FIELD_H: f32 = 34.0;
const FIELD_W: f32 = 280.0;
const GAP: f32 = 4.0;
const MINI: f32 = 32.0;
const TITLE: f32 = 14.0;

/// Whether a page scrolled by `offset` has the bar on top instead of its head.
pub fn scrolled(offset: f32) -> bool {
    offset > SCROLLED
}

/// What an app puts in the top of its window. `K` is what a press on it gives.
#[derive(Clone, Debug)]
pub struct Fill<'a, K> {
    /// The app's pages: key, name, icon by catalog name. One page or none: no strip.
    pub pages: &'a [(K, &'a str, &'a str)],
    /// The page that is open.
    pub page: usize,
    pub back: Option<(K, &'a str)>,
    /// The search button: key and name.
    pub search: Option<(K, &'a str)>,
    /// The search is open: a field in its place.
    pub searching: bool,
    /// What the open page can do. [`Action::in_menu`]: always under More.
    pub actions: Vec<Action<'a, K>>,
    pub settings: Option<(K, &'a str)>,
    /// The key button for a new one: key, icon by name, name.
    pub new: Option<(K, &'a str, &'a str)>,
}

impl<K> Default for Fill<'_, K> {
    fn default() -> Self {
        Fill { pages: &[], page: 0, back: None, search: None, searching: false, actions: Vec::new(), settings: None, new: None }
    }
}

/// What is open, for the bar of a scrolled page.
#[derive(Clone, Copy, Debug)]
pub struct Mini<'a> {
    /// A picture of [`MINI_PX`] px a side with its corners cut, or any other.
    pub picture: Option<&'a Pixmap>,
    pub title: &'a str,
}

/// The side of the small picture and the radius of its corners.
pub const MINI_PX: f32 = MINI;
pub const MINI_R: f32 = 8.0;

/// The laid out top; keep one per window.
#[derive(Clone, Debug)]
pub struct Top<K> {
    w: f32,
    pages: Pages,
    keys: Vec<K>,
    back: Option<(R, K)>,
    search: Option<(R, K)>,
    /// Where an open search field goes.
    pub field: Option<R>,
    /// The page's actions and their More menu.
    pub bar: Toolbar<K>,
    settings: Option<(R, K)>,
    new: Option<(R, K)>,
    mini: (f32, f32),
    /// The search and Settings that had to go under More.
    folded: (bool, bool),
}

impl<K: Copy + PartialEq> Default for Top<K> {
    fn default() -> Self {
        let mut bar = Toolbar::new(Align::End);
        bar.gap = GAP;
        Top { w: 0.0, pages: Pages::default(), keys: Vec::new(), back: None, search: None, field: None, bar, settings: None, new: None, mini: (0.0, 0.0), folded: (false, false) }
    }
}

impl<K: Copy + PartialEq> Top<K> {
    /// Lays the top of a window `w` wide out.
    pub fn layout(&mut self, m: &impl Metrics, w: f32, fill: &Fill<K>) {
        const STEP: f32 = ICON + GAP;
        self.w = w;
        let narrow = w <= chrome::NARROW;
        let y = CY - ICON / 2.0;
        let start = chrome::inset(w);
        let mut right = w - chrome::left(w);
        self.new = fill.new.map(|(k, ..)| {
            right -= KEY_SMALL;
            let r = (right, CY - KEY_SMALL / 2.0, KEY_SMALL, KEY_SMALL);
            right -= GAP;
            (r, k)
        });
        let room = right - start;
        let shown = fill.actions.iter().filter(|a| !a.in_menu).count() as f32;
        let hidden = shown < fill.actions.len() as f32;
        let back = if fill.back.is_some() { STEP } else { 0.0 };
        let settings = if fill.settings.is_some() { STEP } else { 0.0 };
        let find = if fill.searching { 124.0 } else if fill.search.is_some() { STEP } else { 0.0 };
        let more = if fill.actions.is_empty() { 0.0 } else { STEP };

        // How much of the strip's names shows, and what goes under More with the actions:
        // first the names, then Settings, then the search.
        let items: Vec<(&str, &str)> = fill.pages.iter().map(|(_, n, i)| (*n, *i)).collect();
        let strip = items.len() > 1 && !(narrow && fill.searching);
        self.pages = Pages::default();
        self.keys.clear();
        self.folded = (false, false);
        if strip {
            let place = |names| Pages::place(m, &items, fill.page, start, CY, names);
            let least = GAP + back + settings + find + more;
            let all = GAP + back + settings + find + shown * STEP + if hidden { STEP } else { 0.0 };
            let (wide, one) = (place(Names::All), place(Names::Chosen));
            self.pages = if !narrow && wide.r.2 + all <= room {
                wide
            } else if one.r.2 + least <= room {
                one
            } else {
                let mut bare = place(Names::None);
                if bare.r.2 + least > room {
                    self.folded.1 = settings > 0.0;
                    if bare.r.2 + GAP + back + find + STEP > room {
                        self.folded.0 = fill.search.is_some() && !fill.searching;
                    }
                    let left = room - GAP - back - STEP - if self.folded.0 { 0.0 } else { find };
                    if bare.r.2 > left {
                        bare.squeeze(left);
                    }
                }
                bare
            };
            self.keys.extend(fill.pages.iter().map(|p| p.0));
        }
        let mut x = start + if strip { self.pages.r.2 + GAP } else { 0.0 };
        self.back = fill.back.map(|(k, _)| {
            let r = (x, y, ICON, ICON);
            x += STEP;
            (r, k)
        });
        self.settings = fill.settings.filter(|_| !self.folded.1).map(|(k, _)| {
            right -= ICON;
            let r = (right, y, ICON, ICON);
            right -= GAP;
            (r, k)
        });
        // The actions, then the search before them; what does not fit goes under More.
        let acts = self.acts(fill);
        let find = if self.folded.0 { 0.0 } else { find };
        // Room for More at least, whatever else is there.
        let left = (x + find).min(right - more).max(x);
        self.bar.layout(m, &acts, (left, y, (right - left).max(0.0), ICON), true);
        if let Some(a) = self.bar.area() {
            right = a.0 - GAP;
        }
        self.search = None;
        self.field = None;
        if fill.searching {
            let fw = if narrow { right - x } else { (right - x).min(FIELD_W) }.max(0.0);
            self.field = Some((right - fw, CY - FIELD_H / 2.0, fw, FIELD_H));
            right -= fw + GAP;
        } else if let Some((k, _)) = fill.search.filter(|_| !self.folded.0) {
            right -= ICON;
            self.search = Some(((right, y, ICON, ICON), k));
            right -= GAP;
        }
        // The small picture and the title, in what is left.
        let mx = x + 12.0;
        self.mini = (mx, if narrow { 0.0 } else { (right - 8.0 - mx).max(0.0) });
    }

    /// The actions of the bar: the page's, and the search and Settings where they had to
    /// go under More.
    fn acts<'a>(&self, fill: &Fill<'a, K>) -> Vec<Action<'a, K>> {
        let folded = |on: bool, what: Option<(K, &'a str)>, icon| what.filter(|_| on).map(|(k, name)| Action::named(k, icon, name).in_menu());
        let search = folded(self.folded.0, fill.search, "ui/search");
        let settings = folded(self.folded.1, fill.settings, "ui/settings");
        search.into_iter().chain(fill.actions.iter().copied()).chain(settings).collect()
    }

    /// Opens the More menu, or closes it: the area to paint again.
    pub fn toggle_menu(&mut self, m: &impl Metrics, fill: &Fill<K>, window: (f32, f32)) -> Option<R> {
        self.bar.toggle_menu(m, &self.acts(fill), window)
    }

    /// What row `i` of the open menu does.
    pub fn menu_action(&self, fill: &Fill<K>, i: usize) -> Option<K> {
        self.bar.menu_action(&self.acts(fill), i)
    }

    /// Paints the More menu while it is open, over everything.
    pub fn paint_menu(&self, cv: &mut Canvas, text: &mut Text, fill: &Fill<K>, hover: impl Fn(usize) -> f32) {
        if self.bar.menu_open() {
            self.bar.paint_menu(cv, text, &self.acts(fill), hover);
        }
    }

    /// All that can be pressed and its key; `None` is the More button. An open menu
    /// ([`Toolbar::menu_rows`] of [`Top::bar`]) lies over it.
    pub fn hits(&self) -> impl Iterator<Item = (R, Option<K>)> + '_ {
        let one = [self.back, self.search, self.settings, self.new].into_iter().flatten().map(|(r, k)| (r, Some(k)));
        self.pages.cells.iter().zip(&self.keys).map(|(r, k)| (*r, Some(*k))).chain(one).chain(self.bar.hits())
    }

    /// Where `k` is, to paint it again or to open something under it.
    pub fn rect_of(&self, k: K) -> Option<R> {
        self.hits().find(|(_, x)| *x == Some(k)).map(|(r, _)| r)
    }

    /// The whole top, to paint it again.
    pub fn area(&self) -> R {
        (0.0, 0.0, self.w, H)
    }

    /// Paints it over the page. With `bar` it stands on the page's tone (the page is
    /// scrolled, or has no head); `mini` is what it shows then. `hover(key)` and `more`
    /// go from 0 to 1.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, fill: &Fill<K>, mini: Option<Mini>, bar: bool, hover: impl Fn(K) -> f32, more: f32) {
        let th = theme::current();
        crate::slide::fixed(cv, (0.0, 0.0, self.w, H), bar && th.color("palette.tone").alpha() >= 1.0);
        // The shadow of its key button falls on the page.
        let foot = self.new.map_or(H, |(r, _)| r.1 + r.3 + KEY_REACH);
        if foot > H {
            crate::slide::fixed(cv, (0.0, H, self.w, foot - H), false);
        }
        if !cv.visible(0.0, 0.0, self.w, H.max(foot)) {
            return;
        }
        if bar {
            fill_rect(cv, 0.0, 0.0, self.w, H, th.color("palette.tone"));
        }
        let items: Vec<(&str, &str)> = fill.pages.iter().map(|(_, n, i)| (*n, *i)).collect();
        self.pages.paint(cv, text, &items, fill.page, |i| self.keys.get(i).map_or(0.0, |k| hover(*k)));
        let named = |cv: &mut Canvas, r: R, name: &str| access::add(cv, r, || Info::button(name));
        for (at, icon, name) in [
            (self.back, "ui/chevron-left", fill.back.map(|b| b.1)),
            (self.search, "ui/search", fill.search.map(|b| b.1)),
            (self.settings, "ui/settings", fill.settings.map(|b| b.1)),
        ] {
            if let (Some((r, k)), Some(name)) = (at, name) {
                named(cv, r, name);
                let _q = access::quiet(cv);
                IconButton::new(icon).paint(cv, r, hover(k));
            }
        }
        self.bar.paint(cv, text, &self.acts(fill), &hover, more);
        if let (Some((r, k)), Some((_, icon, name))) = (self.new, fill.new) {
            named(cv, r, name);
            let _q = access::quiet(cv);
            IconButton::new(icon).key().paint(cv, r, hover(k));
        }
        if let Some(m) = mini.filter(|_| bar && self.mini.1 > 60.0) {
            let (mut x, mut room) = self.mini;
            if let Some(p) = m.picture {
                media::artwork(cv, (x, CY - MINI / 2.0, MINI, MINI), Some(p), "", media::Shape::Square);
                x += MINI + 10.0;
                room -= MINI + 10.0;
            }
            text.draw_fit(cv, m.title, x, baseline(0.0, H, TITLE), TITLE, Weight::Bold, th.color("palette.text"), room);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            7.0
        }
    }

    const PAGES: [(u8, &str, &str); 3] = [(1, "Home", "ui/home"), (2, "Library", "ui/music"), (3, "Radio", "ui/broadcast")];

    fn fill() -> Fill<'static, u8> {
        Fill {
            pages: &PAGES,
            page: 1,
            search: Some((10, "Search")),
            actions: vec![Action::named(11, "ui/refresh", "Refresh"), Action::named(12, "ui/list", "Queue")],
            settings: Some((13, "Settings")),
            new: Some((14, "ui/plus", "New")),
            ..Fill::default()
        }
    }

    fn overlap(t: &Top<u8>) -> bool {
        let r: Vec<R> = t.hits().map(|h| h.0).chain(t.field).collect();
        r.iter().enumerate().any(|(i, a)| r[i + 1..].iter().any(|b| a.0 + a.2 > b.0 + 0.01 && b.0 + b.2 > a.0 + 0.01))
    }

    #[test]
    fn everything_is_at_its_place() {
        let mut t = Top::default();
        t.layout(&Fixed, 1180.0, &fill());
        assert_eq!(t.rect_of(1).unwrap().0, 101.0);
        // Search, the actions, Settings, new: 14 px from the edge, 4 between them.
        assert_eq!(t.rect_of(14), Some((1124.0, 6.0, 42.0, 42.0)));
        assert_eq!(t.rect_of(13), Some((1086.0, 10.0, 34.0, 34.0)));
        assert_eq!(t.rect_of(12), Some((1048.0, 10.0, 34.0, 34.0)));
        assert_eq!(t.rect_of(10), Some((972.0, 10.0, 34.0, 34.0)));
        assert!(!overlap(&t));
        // Back does not move the strip.
        t.layout(&Fixed, 1180.0, &Fill { back: Some((9, "Back")), ..fill() });
        assert_eq!(t.rect_of(1).unwrap().0, 101.0);
        assert_eq!(t.rect_of(9).unwrap().0, t.pages.r.0 + t.pages.r.2 + GAP);
        assert!(!overlap(&t));
    }

    #[test]
    fn it_fits_a_phone() {
        for w in [320.0, 360.0, 390.0, 640.0, 700.0, 960.0] {
            for searching in [false, true] {
                for back in [None, Some((9, "Back"))] {
                    let mut t = Top::default();
                    t.layout(&Fixed, w, &Fill { searching, back, ..fill() });
                    assert!(!overlap(&t), "{w} {searching}");
                    assert!(t.hits().all(|(r, _)| r.0 >= chrome::inset(w) - 0.5 && r.0 + r.2 <= w), "{w} {searching}");
                    assert!(t.rect_of(13).is_some() || t.bar.folded.contains(&13));
                    assert!(searching || t.rect_of(10).is_some() || t.bar.folded.contains(&10));
                }
            }
        }
        // Two actions do not fit beside the strip: they are under More.
        let mut t = Top::default();
        t.layout(&Fixed, 390.0, &fill());
        assert!(t.bar.more.is_some());
        // With room to spare the open page keeps its name.
        t.layout(&Fixed, 620.0, &fill());
        assert!(t.rect_of(2).unwrap().2 > t.rect_of(1).unwrap().2);
    }

    #[test]
    fn one_page_has_no_strip() {
        let mut t = Top::default();
        t.layout(&Fixed, 1180.0, &Fill { pages: &PAGES[..1], page: 0, ..fill() });
        assert!(t.rect_of(1).is_none());
        assert_eq!(t.mini.0, chrome::inset(1180.0) + 12.0);
    }
}
