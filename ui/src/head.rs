//! The head of a page: a picture that melts into the page's tone, with a small line, a
//! large title, a line under it and the page's actions, the first of them its key
//! button. The top of the window ([`crate::top`]) floats over it; scrolled away, the top
//! becomes a bar in one step ([`crate::top::scrolled`]) and nothing follows the scroll.
//!
//! [`Head`] lays the texts and the actions out, whatever the kind of picture
//! ([`Kind`]) and the width of the window. The picture is made once for each content,
//! size and theme, off the UI thread, by [`crate::backdrop::Backdrops`]; the tint it
//! gives is the window's.
//!
//! ```ignore
//! // at layout
//! self.head.layout(&self.text, w, &Content { kind: Kind::Right, eyebrow: "Album · 2026", title, sub,
//!     actions: vec![HeadAction::Key("ui/play", listen), HeadAction::Round("ui/shuffle", shuffle, false)], ..Content::default() });
//! hits.extend(self.head.actions.iter().enumerate().map(|(i, r)| (moved(*r), Hit::Head(i))));
//! // painting, `top` = where the head begins on the surface (minus the scroll)
//! let made = self.backs.head(0, cover_id, &self.head.spec(cv.scale()), || Box::new(move || decode(&path)));
//! self.head.paint(cv, &mut text, top, made.as_deref(), |i| fx.get(Hit::Head(i)));
//! // App::fd_ready, when the picture is there
//! if self.backs.take() { cx.set_tint(id, self.backs.tint(0)); cx.mark_all(id); }
//! ```
//!
//! A head with no picture ([`Kind::Plain`]) is the page's tone going over to the page.
//! The texts can be read on any picture, 4.5:1 for the line under the title and 3:1 for the
//! others, and the picture stays what it is: first the ink of the two small lines goes
//! towards the text's color, as far as it needs, and only what is still missing is veiled
//! with the page's color, close to the text.
//!
//! In plain greys (`style.content_color`) the picture is a small rounded one beside the
//! texts, or over them in a narrow window, and a graph a line at the right.

use resvg::tiny_skia::{Color, Pixmap};

use crate::access::{self, Info};
use crate::backdrop::{Backdrop, Fade, Look, Spec, Tones};
use crate::button::{Button, ButtonKind, IconButton, KEY, PILL_H, ROUND};
use crate::canvas::{fill_rect, Canvas};
use crate::chart::{self, Series};
use crate::chrome::NARROW;
use crate::color::{contrast, luminance, mix_ok, readable};
use crate::geom::R;
use crate::imageview::{self, Quality};
use crate::text::{baseline, wrap_balanced, Metrics, Spaced, Text, Weight, FIGURE_SPACING, TITLE_SPACING};
use crate::theme;
use crate::tint::Tint;

/// How the picture stands in the head.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    /// At the left, going over to the page towards the right and down; the texts in the
    /// right half. An album, an article, a book.
    #[default]
    Right,
    /// Over the whole width, the texts at the lower left: what is on stage.
    Full,
    /// A portrait at the right edge, the texts at the lower left: a person.
    Face,
    /// No picture: the page's tone. The texts are where [`Kind::Full`] has them.
    Plain,
}

/// An action of a head: an icon by catalog name and what it is called.
#[derive(Clone, Debug, PartialEq)]
pub enum HeadAction {
    /// The page's main action, on the key button. The first one, and only one.
    Key(&'static str, String),
    /// The main action with its name on it, where an icon does not say enough ("Read"),
    /// with an icon or an empty name.
    Pill(&'static str, String),
    /// Another action, round and soft; the last value is whether it is on.
    Round(&'static str, String, bool),
}

/// What a head shows.
#[derive(Clone, Debug, Default)]
pub struct Content<'a> {
    pub kind: Kind,
    /// The small line over the title, in the accent. May be empty.
    pub eyebrow: &'a str,
    pub title: &'a str,
    /// A large light figure instead of the title (a clock, a load), and its unit.
    pub figure: (&'a str, &'a str),
    /// Size of the title; 0: 40, or 34 up to 960 px wide.
    pub title_size: f32,
    /// The line under the title. May be empty.
    pub sub: &'a str,
    /// Room for something of the app's own between the texts and the actions (a progress
    /// bar): its height with the space over it. It goes in [`Head::extra`].
    pub extra: f32,
    pub actions: Vec<HeadAction>,
    /// The least height; 0: 330, or 280 up to 960 px wide.
    pub min_height: f32,
}

const EYEBROW: f32 = 12.5;
const EYEBROW_H: f32 = 18.125;
const SUB: f32 = 14.0;
const SUB_H: f32 = 20.3;
const TITLE_LINE: f32 = 1.08;
const ACT_GAP: f32 = 8.0;
/// The texts of a head are at most this wide.
const TEXT_W: f32 = 560.0;
/// The side of the picture in plain greys, wide and narrow.
const SQUARE: f32 = 200.0;
const SQUARE_NARROW: f32 = 150.0;

/// A laid out head: where its parts are, from its top left corner. Keep one per page.
#[derive(Clone, Debug, Default)]
pub struct Head {
    /// Where it begins from the surface's left edge (beside a column); set it before
    /// [`Head::layout`]. Everything it gives is from there on already.
    pub x: f32,
    pub w: f32,
    pub h: f32,
    pub kind: Kind,
    /// Where the texts begin and how wide they may be.
    pub text: (f32, f32),
    pub extra: R,
    /// The actions, in the order given.
    pub actions: Vec<R>,
    /// In plain greys: the picture's square.
    square: Option<R>,
    kinds: Vec<HeadAction>,
    eyebrow: (f32, String),
    title: Vec<(f32, String)>,
    title_size: f32,
    /// How far its texts reach, in steps so that titles of about one length share a picture.
    reach: f32,
    figure: Option<(f32, f32, String, String)>,
    sub: Vec<(f32, String)>,
    /// How wide the eyebrow and the widest line under the title are.
    small: (f32, f32),
}

/// The size of a head's figure, wide and narrow, and its unit's share of it.
pub const FIGURE: f32 = 92.0;
pub const FIGURE_NARROW: f32 = 70.0;
const UNIT: f32 = 0.5;

impl Head {
    /// Lays it out over a page `w` wide.
    pub fn layout(&mut self, m: &impl Metrics, w: f32, c: &Content) {
        let narrow = w <= NARROW;
        let small = w <= 960.0;
        let grey = crate::tint::grey();
        let art = if !grey || c.kind == Kind::Plain { 0.0 } else if narrow { SQUARE_NARROW } else { SQUARE };
        let (top, side, bottom) = match (narrow, grey) {
            (true, false) => (64.0, 20.0, 20.0),
            (true, true) => (if art > 0.0 { 64.0 + art + 16.0 } else { 64.0 }, 20.0, 20.0),
            (false, false) => (74.0, 34.0, 26.0),
            (false, true) => (84.0, 34.0, 26.0),
        };
        let x = self.x + if art > 0.0 && !narrow { side + art + 28.0 } else if c.kind == Kind::Right && !narrow && !grey { side + (0.47 * (w - 2.0 * side)) } else { side };
        let tw = (self.x + w - side - x).min(TEXT_W).max(40.0);
        let size = if c.title_size > 0.0 { c.title_size } else if small { 34.0 } else { 40.0 };
        let line = theme::line(size * TITLE_LINE);

        // The texts, broken into lines.
        let mut cuts = Vec::new();
        wrap_balanced(&Spaced(m, TITLE_SPACING), c.title, size, Weight::Bold, tw, &mut cuts);
        let title = if c.title.is_empty() { Vec::new() } else { lines(m, c.title, &cuts, size, Weight::Bold, tw, 3) };
        let figure = (!c.figure.0.is_empty()).then_some(if narrow { FIGURE_NARROW } else { FIGURE });
        crate::text::wrap(m, c.sub, SUB, Weight::Regular, tw, &mut cuts);
        let sub = if c.sub.is_empty() { Vec::new() } else { lines(m, c.sub, &cuts, SUB, Weight::Regular, tw, 3) };

        // The actions, in as many rows as they need.
        let tall = |a: &HeadAction| match a {
            HeadAction::Key(..) => KEY,
            HeadAction::Pill(..) => PILL_H,
            HeadAction::Round(..) => ROUND,
        };
        let wide = |a: &HeadAction| match a {
            HeadAction::Pill(icon, name) => Button::new(name, ButtonKind::Primary).named(icon).width(m),
            a => tall(a),
        };
        self.actions.clear();
        let row_h = c.actions.iter().map(tall).fold(0.0, f32::max);
        let (mut ax, mut row) = (0.0, 0.0);
        for a in &c.actions {
            let aw = wide(a).min(tw);
            if ax > 0.0 && ax + aw > tw {
                (ax, row) = (0.0, row + row_h + ACT_GAP);
            }
            self.actions.push((x + ax, row + (row_h - tall(a)) / 2.0, aw, tall(a)));
            ax += aw + ACT_GAP;
        }
        let acts_h = if c.actions.is_empty() { 0.0 } else { 20.0 + row + row_h };

        let eyebrow_h = if c.eyebrow.is_empty() { 0.0 } else { theme::line(EYEBROW_H) + 6.0 };
        let title_h = title.len() as f32 * line + figure.map_or(0.0, theme::text_size);
        let sub_h = if sub.is_empty() { 0.0 } else { 7.0 + sub.len() as f32 * theme::line(SUB_H) };
        let all = eyebrow_h + title_h + sub_h + c.extra + acts_h;
        let least = if grey { if art > 0.0 && narrow { 0.0 } else { 300.0 } } else if c.min_height > 0.0 { c.min_height } else if small { 280.0 } else { 330.0 };
        // The texts stand at the bottom.
        let h = least.max(top + all + bottom).round();
        let mut y = h - bottom - all;
        self.square = (art > 0.0).then(|| (self.x + side, if narrow { 64.0 } else { h - bottom - art }, art, art));
        (self.w, self.h, self.kind, self.text, self.title_size) = (w, h, c.kind, (x, tw), size);
        self.eyebrow = (y, if c.eyebrow.is_empty() { String::new() } else { cut(m, c.eyebrow, EYEBROW, Weight::Bold, tw) });
        y += eyebrow_h;
        let wide = title.iter().map(|l| m.width(l, size, Weight::Bold)).chain(sub.iter().map(|l| m.width(l, SUB, Weight::Regular))).fold(0.0, f32::max);
        self.reach = ((wide / 60.0).ceil() * 60.0).min(tw);
        self.figure = figure.map(|size| (y, size, c.figure.0.to_string(), c.figure.1.to_string()));
        self.title = title.into_iter().enumerate().map(|(i, l)| (y + i as f32 * line, l)).collect();
        y += title_h + if sub.is_empty() { 0.0 } else { 7.0 };
        let n = sub.len() as f32;
        // In steps, so that most texts of a page share one picture.
        let step = |w: f32| ((w / 80.0).ceil() * 80.0).min(tw);
        self.small = (step(m.width(&self.eyebrow.1, EYEBROW, Weight::Bold)), step(sub.iter().map(|l| m.width(l, SUB, Weight::Regular)).fold(0.0, f32::max)));
        self.sub = sub.into_iter().enumerate().map(|(i, l)| (y + i as f32 * theme::line(SUB_H), l)).collect();
        y += n * theme::line(SUB_H);
        self.extra = (x, y, tw, c.extra);
        y += c.extra + 20.0;
        for r in &mut self.actions {
            r.1 += y;
        }
        self.kinds.clone_from(&c.actions);
    }

    /// What the picture is made from: give it to [`crate::backdrop::Backdrops::head`].
    pub fn spec(&self, scale: f32) -> Spec {
        if let Some(r) = self.square {
            let fade = Fade::Head(HeadFade { kind: self.kind, look: HeadLook::current(), spots: Default::default() });
            return Spec { w: r.2, h: r.3, scale, radius: theme::current().round(14.0), fade, look: Look { dark: false, veil: 1.0, grey: None } };
        }
        let (x, tw) = (self.text.0 - self.x, self.text.1);
        let mut spots = [Spot::default(); SPOTS];
        let lines = |l: &[(f32, String)], h: f32| match (l.first(), l.last()) {
            (Some(a), Some(b)) => (x, a.0, self.reach, b.0 + h - a.0),
            _ => R::default(),
        };
        spots[0] = Spot { r: if self.eyebrow.1.is_empty() { R::default() } else { (x, self.eyebrow.0, self.small.0, theme::line(EYEBROW_H)) }, ink: Ink::Accent, least: 3.0 };
        spots[1] = Spot { r: lines(&self.title, theme::line(self.title_size * TITLE_LINE)), ink: Ink::Text, least: 3.0 };
        if let Some((y, size, s, _)) = &self.figure {
            spots[1].r = (x, *y, tw.min(s.chars().count() as f32 * size * 0.55), *size);
        }
        let under = lines(&self.sub, theme::line(SUB_H));
        spots[2] = Spot { r: (under.0, under.1, under.2.min(self.small.1), under.3), ink: Ink::Muted, least: 4.8 };
        Spec { w: self.w, h: self.h, scale, radius: 0.0, fade: Fade::Head(HeadFade { kind: self.kind, look: HeadLook::current(), spots }), look: Look { dark: false, veil: 1.0, grey: None } }
    }

    /// Paints it from `top` on: `made` is its picture, `None` while there is none yet or
    /// the head is plain. `hover(i)` is action `i`'s, from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, top: f32, made: Option<&Backdrop>, hover: impl Fn(usize) -> f32) {
        let r = self.rect(top);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        // Until the next one is made this may be the picture of the other look.
        let made = made.filter(|b| self.square.is_some() == (b.pixmap.width() == b.pixmap.height()));
        match (self.square, made) {
            (Some(s), made) => {
                tone_down(cv, r);
                let s = (s.0, s.1 + r.1, s.2, s.3);
                match made {
                    Some(b) => b.paint(cv, s),
                    None => crate::canvas::fill_rrect(cv, s.0, s.1, s.2, s.3, theme::current().round(14.0), theme::current().color("palette.tone")),
                }
            }
            (None, Some(b)) => b.paint(cv, r),
            (None, None) => tone_down(cv, r),
        }
        self.over(cv, text, top, made.filter(|_| self.square.is_none()).map(|b| b.inks), hover);
    }

    /// Where its texts begin, from its top: over them there is room for an app's icon.
    pub fn texts(&self) -> f32 {
        self.eyebrow.0
    }

    /// Where it is on the surface with its top at `top`: all there is to paint again when
    /// its graph has a new value.
    pub fn rect(&self, top: f32) -> R {
        (self.x, top.round(), self.w, self.h)
    }

    /// Changes the large figure without laying the head out again (a clock that runs):
    /// the area to paint, for a head with its top at `top`. `None`: there is no figure.
    pub fn set_figure(&mut self, m: &impl Metrics, top: f32, figure: &str) -> Option<R> {
        let (x, tw) = self.text;
        let (y, size, shown, _) = self.figure.as_mut()?;
        let old = m.width(shown, *size, Weight::Light);
        shown.clear();
        shown.push_str(figure);
        let w = old.max(m.width(shown, *size, Weight::Light)).min(tw);
        // Light figures stand a little out of their line.
        Some((x - 4.0, top + *y - 4.0, w + 8.0, *size + 8.0))
    }

    /// Paints it with a live graph as its ground ([`Kind::Plain`]): `s` on a scale of
    /// `max`, coming out of the page's tone beside the texts. A new value costs the
    /// head's own area.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_chart(&self, cv: &mut Canvas, text: &mut Text, top: f32, s: &Series, max: f32, slots: usize, hover: impl Fn(usize) -> f32) {
        let r = self.rect(top);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        tone_down(cv, r);
        chart::area(cv, r, s, max, slots, Some((0.12, 0.55)));
        self.over(cv, text, top, None, hover);
    }

    /// The texts and the actions. `veiled`: over a picture, with these inks for the eyebrow and the line under the title.
    fn over(&self, cv: &mut Canvas, text: &mut Text, top: f32, veiled: Option<[Color; 2]>, hover: impl Fn(usize) -> f32) {
        let th = theme::current();
        // On a plain ground there is no veil: the ink itself is made to be read.
        let page = th.color("palette.panel");
        let tone = if th.content_color() <= 0.0 { page } else { th.color("palette.tone") };
        let ink = |key: &str, y: f32| {
            readable(th.color(key), mix_ok(tone, page, (y / self.h.max(1.0)).clamp(0.0, 1.0)), 4.5)
        };
        let x = self.text.0;
        if !self.eyebrow.1.is_empty() {
            let (y, s) = &self.eyebrow;
            text.draw(cv, s, x, baseline(top + y, theme::line(EYEBROW_H), EYEBROW), EYEBROW, Weight::Bold, veiled.map_or_else(|| ink("palette.accent", *y), |v| v[0]));
        }
        let size = self.title_size;
        for (y, s) in &self.title {
            text.draw_spaced(cv, s, x, baseline(top + y, theme::line(size * TITLE_LINE), size), size, Weight::Bold, TITLE_SPACING, th.color("palette.text"));
        }
        if let Some((y, size, s, unit)) = &self.figure {
            let (at, ink) = (baseline(top + y, *size, *size), th.color("palette.text"));
            let end = text.draw_spaced(cv, s, x, at, *size, Weight::Light, FIGURE_SPACING, ink);
            text.draw(cv, unit, end, at, size * UNIT, Weight::Light, ink);
        }
        for (y, s) in &self.sub {
            text.draw(cv, s, x, baseline(top + y, theme::line(SUB_H), SUB), SUB, Weight::Regular, veiled.map_or_else(|| ink("palette.muted", *y), |v| v[1]));
        }
        for (i, (a, r)) in self.kinds.iter().zip(&self.actions).enumerate() {
            let r = (r.0, r.1 + top, r.2, r.3);
            let hv = hover(i);
            let (name, on) = match a {
                HeadAction::Key(_, n) | HeadAction::Pill(_, n) => (n, false),
                HeadAction::Round(_, n, on) => (n, *on),
            };
            access::add(cv, r, || Info::button(name).on(on));
            let _q = access::quiet(cv);
            match a {
                HeadAction::Key(icon, _) => IconButton::new(icon).key().paint(cv, r, hv),
                HeadAction::Pill(icon, name) => Button::new(name, ButtonKind::Primary).named(icon).paint(cv, text, r, hv),
                HeadAction::Round(icon, _, on) => IconButton::new(icon).soft().active(*on).paint(cv, r, hv),
            }
        }
    }
}

/// `s` broken at `cuts` into at most `max` lines, the last one cut short when there is
/// more.
fn lines(m: &impl Metrics, s: &str, cuts: &[(usize, usize)], size: f32, w: Weight, room: f32, max: usize) -> Vec<String> {
    let mut out: Vec<String> = cuts.iter().take(max).filter_map(|&(a, b)| s.get(a..b)).map(str::to_string).collect();
    if cuts.len() > max {
        if let (Some(last), Some(&(a, _))) = (out.last_mut(), cuts.get(max - 1)) {
            *last = cut(m, s.get(a..).unwrap_or_default(), size, w, room);
        }
    }
    // A word wider than the page.
    for l in &mut out {
        if m.width(l, size, w) > room {
            *l = cut(m, l, size, w, room);
        }
    }
    out
}

fn cut(m: &impl Metrics, s: &str, size: f32, w: Weight, room: f32) -> String {
    match crate::text::cut_with(m, s, size, w, room) {
        Some(i) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// The page's tone going over to the page, down `r`: a plain head, and the top of a page
/// that has none.
pub fn tone_down(cv: &mut Canvas, r: R) {
    let th = theme::current();
    let (tone, page) = (th.color("palette.tone"), th.color("palette.panel"));
    if th.content_color() <= 0.0 {
        return fill_rect(cv, r.0, r.1, r.2, r.3, page);
    }
    let see_through = see_through();
    let clip = cv.clip();
    // The bands count from the top of `r`: a part painted alone has the very colors of
    // the whole, and so has one that scrolled.
    let top = r.1.floor();
    let (y0, y1) = (top.max(clip.1.floor()), (r.1 + r.3).min((clip.1 + clip.3).ceil()));
    let mut y = top + ((y0 - top) / 2.0).floor() * 2.0;
    while y < y1 {
        // Rows of one color: a dark tone has fewer shades than rows.
        let t = ((y + 1.0 - r.1) / r.3.max(1.0)).clamp(0.0, 1.0);
        let c = mix_ok(tone, page, t);
        fill_rect(cv, r.0, y, r.2, 2.0_f32.min(y1 - y), if see_through { crate::color::fade(tone, 1.0 - t) } else { c });
        y += 2.0;
    }
}

/// [`tone_down`] for a page whose content scrolls while its ground stays, as a column
/// under a field does: a step of the scroll paints the ground again where it is
/// ([`crate::slide`]).
pub fn still_tone(cv: &mut Canvas, r: R) {
    if theme::current().content_color() > 0.0 {
        crate::slide::fixed(cv, r, false);
    }
    tone_down(cv, r);
}

/// Whether something shows through the page of a window.
fn see_through() -> bool {
    theme::base().window_opacity() < 0.999
}

// ---------- the picture ----------

/// The most lines of text a picture is veiled for.
const SPOTS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Ink {
    #[default]
    Text,
    Muted,
    Accent,
}

/// Where a text is, and the contrast it needs there.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct Spot {
    r: R,
    ink: Ink,
    least: f32,
}

/// What of the theme a head depends on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct HeadLook {
    dark: bool,
    strength: f32,
    /// The page shows what is behind the window.
    see_through: bool,
    /// Page, tone, text, muted, accent where the person or the theme sets them.
    own: [Option<Color>; 5],
}

const KEYS: [&str; 5] = ["palette.panel", "palette.tone", "palette.text", "palette.muted", "palette.accent"];

impl HeadLook {
    fn current() -> HeadLook {
        let th = theme::base();
        let k = th.content_color();
        HeadLook { dark: th.is_dark(), strength: k, see_through: see_through(), own: KEYS.map(|key| (k <= 0.0 || th.sets(key)).then(|| th.color(key))) }
    }

    /// Page, tone, text, muted and accent of a head in `tint`.
    fn colors(&self, tint: Tint) -> [Color; 5] {
        let p = tint.palette(self.dark, self.strength);
        let made = [p.page, p.tone, p.text, p.muted, p.accent];
        std::array::from_fn(|i| self.own[i].unwrap_or(made[i]))
    }

    /// How much of the picture shows.
    fn picture(&self) -> f32 {
        if self.strength < 0.9 {
            0.8
        } else {
            1.0
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct HeadFade {
    pub(crate) kind: Kind,
    pub(crate) look: HeadLook,
    pub(crate) spots: [Spot; SPOTS],
}

/// The picture at the top of a page with its texts in the middle of it, as the start page
/// of the browser has: whole down to two fifths of its height, then it melts into the
/// page. Its texts are white and centered in `texts`; behind them the picture melts later,
/// and gets darker, by as much as they need. For [`crate::backdrop::Backdrops::head`]; in plain greys there is none.
pub fn stage(w: f32, h: f32, scale: f32, texts: R) -> Spec {
    let fade = Fade::Stage(StageFade { look: HeadLook { see_through: false, ..HeadLook::current() }, texts });
    Spec { w, h, scale, radius: 0.0, fade, look: Look { dark: false, veil: 1.0, grey: None } }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct StageFade {
    look: HeadLook,
    texts: R,
}

/// What a white text on a stage has at least.
const ON_STAGE: f32 = 3.1;

pub(crate) fn compose_stage(picture: &Pixmap, spec: &Spec, f: &StageFade) -> Option<Backdrop> {
    let (s, w, h) = (spec.scale, spec.w, spec.h);
    let (dw, dh) = ((w * s).round().max(1.0) as u32, (h * s).round().max(1.0) as u32);
    let tint = Tint::of_picture(picture);
    let [page, tone, text, muted, accent] = f.look.colors(tint);
    // Cut above and below: a little under the middle, where a landscape has its ground.
    let tall = picture.width() as f32 * h < picture.height() as f32 * w;
    let mut out = crate::backdrop::cover_at(picture, dw, dh, if tall { 0.6 } else { 0.5 })?;
    let rgb = |c: Color| [c.red() * 255.0, c.green() * 255.0, c.blue() * 255.0];
    let opacity = f.look.picture();
    // How much of the picture shows at `t` of the height, and what it melts into.
    let line = |y: usize| {
        let t = (y as f32 + 0.5) / s / h;
        (opacity * down(0.4, 0.96, t), rgb(mix_ok(tone, page, t)))
    };
    // What the white texts need: first the picture melts later behind them, and where that
    // is still too light it gets darker.
    let (tx, ty, tw, th) = f.texts;
    let cells = ((tx * s).max(0.0) as usize, ((tx + tw) * s).min(dw as f32) as usize);
    let rows = ((ty * s).max(0.0) as usize, ((ty + th) * s).min(dh as f32) as usize);
    let (mut stay, mut dark) = (0.0f32, 0.0f32);
    for y in (rows.0..rows.1).step_by(3) {
        let row = &out.data()[y * dw as usize * 4..][cells.0 * 4..cells.1.max(cells.0) * 4];
        let n = (row.len() / 4).max(1) as f32;
        let sum = row.as_chunks::<4>().0.iter().fold([0.0f32; 3], |a, p| std::array::from_fn(|c| a[c] + p[c] as f32));
        let (m, ground) = line(y);
        let shown = |m: f32, k: f32| {
            let c: [f32; 3] = std::array::from_fn(|c| ((sum[c] / n * m + ground[c] * (1.0 - m)) * (1.0 - k) / 255.0).clamp(0.0, 1.0));
            contrast(Color::WHITE, Color::from_rgba(c[0], c[1], c[2], 1.0).unwrap_or(Color::BLACK)) >= ON_STAGE
        };
        let step = |i: i32| i as f32 / 40.0;
        let r = (0..40).map(step).find(|r| shown(m + (1.0 - m) * r, 0.0)).unwrap_or(1.0);
        stay = stay.max(r);
        dark = dark.max((0..32).map(step).find(|&k| shown(m + (1.0 - m) * r, k)).unwrap_or(0.8));
    }
    // As wide as the page and soft to its ends, so that no edge of it shows.
    let (cx, cy, rx, ry) = (tx + tw / 2.0, ty + th / 2.0, (w * 0.6).max(tw), th * 0.8);
    for (y, d) in out.data_mut().chunks_exact_mut(dw as usize * 4).enumerate() {
        let (m, ground) = line(y);
        let dy = (((y as f32 + 0.5) / s - cy).abs() - th / 2.0).max(0.0) / ry;
        let veiled = (stay > 0.0 || dark > 0.0) && dy < 1.0;
        for (x, d) in d.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let g = if veiled {
                let dx = ((x as f32 + 0.5) / s - cx).abs() / rx;
                ease(1.0 - dy) * ease(((1.0 - dx) / 0.75).clamp(0.0, 1.0))
            } else {
                0.0
            };
            let (m, k) = (m + (1.0 - m) * stay * g, 1.0 - dark * g);
            let under = 1.0 - m * d[3] as f32 / 255.0;
            for c in 0..3 {
                d[c] = ((d[c] as f32 * m + ground[c] * under) * k + 0.5).min(255.0) as u8;
            }
            d[3] = 255;
        }
    }
    let on_accent = tint.palette(f.look.dark, f.look.strength).on_accent;
    Some(Backdrop { pixmap: out, tones: Tones { ground: page, text, muted, accent, on_accent }, tint: Some(tint), inks: [accent, muted] })
}

/// From 1 at `a` to 0 at `b`, straight.
fn down(a: f32, b: f32, x: f32) -> f32 {
    1.0 - ((x - a) / (b - a)).clamp(0.0, 1.0)
}

/// Lays the whole picture out as a head.
pub(crate) fn compose(picture: &Pixmap, spec: &Spec, f: &HeadFade) -> Option<Backdrop> {
    let s = spec.scale;
    let (w, h) = (spec.w, spec.h);
    if f.look.strength <= 0.0 {
        // Plain greys: the picture as it is, small and round at the corners.
        let mut out = crate::backdrop::cover(picture, (w * s).round() as u32, (h * s).round() as u32)?;
        crate::canvas::round_corners(&mut out, spec.radius * s);
        let [ground, _, text, muted, accent] = f.look.colors(Tint::new(0.0, 0.0));
        return Some(Backdrop { pixmap: out, tones: Tones { ground, text, muted, accent, on_accent: ground }, tint: None, inks: [accent, muted] });
    }
    let (dw, dh) = ((w * s).round().max(1.0) as u32, (h * s).round().max(1.0) as u32);
    let tint = Tint::of_picture(picture);
    let [page, tone, text, muted, accent] = f.look.colors(tint);
    let narrow = w <= NARROW;
    let face = f.kind == Kind::Face;

    // The picture where it stands, on nothing.
    let mut out = Pixmap::new(dw, dh)?;
    {
        let (fw, fh, pw, ph) = (dw as f32, dh as f32, picture.width() as f32, picture.height() as f32);
        let k = if face && !narrow { 1.18 * fh / ph } else { (fw / pw).max(fh / ph) };
        let (ax, ay) = if face { (1.0, 0.3) } else { (0.5, 0.6) };
        let at = ((fw - pw * k) * ax, (fh - ph * k) * ay, pw * k, ph * k);
        let mut cv = Canvas::new(out.as_mut(), 0, 0, dw, dh);
        imageview::paint_scaled(&mut cv, picture.as_ref(), at, (0.0, 0.0, fw, fh), Quality::Best);
    }

    let rgb = |c: Color| [c.red() * 255.0, c.green() * 255.0, c.blue() * 255.0];
    let (page_c, tone_c) = (rgb(page), rgb(tone));
    // How much of it shows, across and down.
    let across: Vec<f32> = (0..dw)
        .map(|x| {
            let x = (x as f32 + 0.5) / s / w;
            match f.kind {
                _ if narrow => 1.0,
                Kind::Right => down(0.22, 0.62, x),
                Kind::Face => 1.0 - down(0.55, 0.84, x),
                _ => 1.0,
            }
        })
        .collect();
    let opacity = f.look.picture();
    let stage = matches!(f.kind, Kind::Full | Kind::Face) && !narrow;
    let tops = if narrow { 90.0 } else { 96.0 };
    for (y, line) in out.data_mut().chunks_exact_mut(dw as usize * 4).enumerate() {
        let py = (y as f32 + 0.5) / s;
        let t = py / h;
        let ground = rgb(mix_ok(tone, page, t));
        let my = opacity
            * match f.kind {
                _ if narrow => down(0.38, 0.82, t),
                Kind::Right => down(0.45, 1.0, t),
                Kind::Face => down(0.5, 1.0, t),
                _ => down(0.30, 0.98, t),
            };
        let top = 0.82 * down(0.0, tops, py);
        // A narrow head goes to the page under its texts.
        let low = if !narrow {
            0.0
        } else if t < 0.58 {
            0.8 * (1.0 - down(0.28, 0.58, t))
        } else {
            0.8 + 0.2 * (1.0 - down(0.58, 0.96, t))
        };
        for (x, d) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let m = my * across[x];
            let under = 1.0 - m * d[3] as f32 / 255.0;
            // A light round the lower left corner, in the page's color.
            let glow = if stage {
                let dx = ((x as f32 + 0.5) / s - 0.08 * w) / (0.62 * w);
                let dy = (py - h) / (1.05 * h);
                let r = (dx * dx + dy * dy).sqrt();
                if r < 0.12 {
                    1.0
                } else if r < 0.48 {
                    1.0 - 0.38 * (r - 0.12) / 0.36
                } else {
                    0.62 * down(0.48, 0.82, r)
                }
            } else {
                low
            };
            for c in 0..3 {
                let v = d[c] as f32 * m + ground[c] * under;
                let v = v + (page_c[c] - v) * glow;
                d[c] = (v + (tone_c[c] - v) * top + 0.5) as u8;
            }
            d[3] = 255;
        }
    }
    let inks = veil(&mut out, s, f, page, [text, muted, accent]);
    if f.look.see_through {
        // The page shows what is behind it: the head ends on nothing, not on its color.
        for (y, line) in out.data_mut().chunks_exact_mut(dw as usize * 4).enumerate() {
            let a = (down(0.55, 1.0, (y as f32 + 0.5) / dh as f32) * 256.0) as u32;
            if a < 256 {
                line.iter_mut().for_each(|v| *v = ((*v as u32 * a) >> 8) as u8);
            }
        }
    }
    let dark = f.look.dark;
    let on_accent = tint.palette(dark, f.look.strength).on_accent;
    Some(Backdrop { pixmap: out, tones: Tones { ground: page, text, muted, accent, on_accent }, tint: Some(tint), inks })
}

/// How far a veil goes from its text, up, down, left and right, before it is gone.
#[derive(Clone, Copy)]
struct Reach {
    up: f32,
    down: f32,
    left: f32,
    right: f32,
    /// Gone at the corners as well, as round as a light.
    round: bool,
}

/// Lays the page's color over the picture under each text, no more than it needs. Returns
/// the inks of the eyebrow and of the line under the title.
fn veil(out: &mut Pixmap, s: f32, f: &HeadFade, page: Color, inks: [Color; 3]) -> [Color; 2] {
    let wide = out.width() as f32 / s > NARROW;
    let [text, muted, accent] = inks;
    let light = luminance(text) > luminance(page);
    // Full under the text and gone far from it, so that it is part of the melting and not
    // a mark round the words: it goes on to the side where the picture ends. Over the texts
    // the picture is what the page is about, so there it ends soon.
    let (left, right) = match f.kind {
        _ if !wide => (f32::MAX, 120.0),
        Kind::Right => (170.0, f32::MAX),
        _ => (f32::MAX, 260.0),
    };
    // The ink itself, as far towards the text's as the ground asks.
    let toward = |ink: Color, ground: Color, least: f32| (0..=20).map(|i| crate::color::mix(ink, text, i as f32 / 20.0)).find(|c| contrast(*c, ground) >= least + 0.1).unwrap_or(text);
    let (mut lay, mut under) = (Vec::new(), muted);
    for spot in f.spots.iter().filter(|s| s.ink != Ink::Accent) {
        if let Some(ground) = worst(out, s, spot.r, light) {
            let (ink, up) = if spot.ink == Ink::Muted {
                under = toward(under, ground, spot.least);
                (under, 40.0)
            } else {
                (text, 30.0)
            };
            lay.push((spot.r, missing(ink, ground, page, spot.least), Reach { up, down: 96.0, left, right, round: false }));
        }
    }
    lay_page(out, s, page, &lay);

    // The eyebrow, on what is there now.
    let Some((spot, ground)) = f.spots.iter().filter(|s| s.ink == Ink::Accent).find_map(|p| Some((p, worst(out, s, p.r, light)?))) else { return [accent, under] };
    let ink = toward(accent, ground, spot.least);
    let left = if wide && f.kind == Kind::Right { 100.0 } else { f32::MAX };
    lay_page(out, s, page, &[(spot.r, missing(ink, ground, page, spot.least), Reach { up: 44.0, down: 44.0, left, right: 170.0, round: true })]);
    [ink, under]
}

/// How much of `page` has to lie over `ground` for `ink` to have a contrast of `least`.
fn missing(ink: Color, ground: Color, page: Color, least: f32) -> f32 {
    (0..=50).map(|i| i as f32 / 50.0).find(|&k| contrast(ink, crate::color::mix(ground, page, k)) >= least + 0.1).unwrap_or(1.0)
}

/// The grey as light as the hundredth worst pixel in `r` for a `light` ink or a dark one:
/// one star does not veil a night sky. `None` where there is nothing.
fn worst(out: &Pixmap, s: f32, r: R, light: bool) -> Option<Color> {
    let (w, h) = (out.width() as usize, out.height() as usize);
    if r.2 <= 0.0 || r.3 <= 0.0 {
        return None;
    }
    let (x0, x1) = (((r.0 * s) as usize).min(w), (((r.0 + r.2) * s) as usize).min(w));
    let (y0, y1) = (((r.1 * s).max(0.0) as usize).min(h), (((r.1 + r.3) * s) as usize).min(h));
    let data = out.data();
    let mut seen = [0u32; 256];
    let mut n = 0u32;
    // The grey that is as light.
    let key = |p: &[u8; 4]| {
        let sq = |v: u8| v as f32 * v as f32;
        (0.2126 * sq(p[0]) + 0.7152 * sq(p[1]) + 0.0722 * sq(p[2])).sqrt() as usize
    };
    for y in y0..y1 {
        for p in data[(y * w + x0) * 4..(y * w + x1) * 4].as_chunks::<4>().0 {
            seen[key(p).min(255)] += 1;
            n += 1;
        }
    }
    let mut left = n / 100;
    let mut past = |i: usize| {
        let out = seen[i] > left;
        left = left.saturating_sub(seen[i]);
        out
    };
    let v = if light { (0..256).rev().find(|&i| past(i)) } else { (0..256).find(|&i| past(i)) }? as u8;
    Some(Color::from_rgba8(v, v, v, 255))
}

/// Lays `page` over `out` with these strengths, the strongest where they meet.
fn lay_page(out: &mut Pixmap, s: f32, page: Color, spots: &[(R, f32, Reach)]) {
    let w = out.width() as usize;
    let page = [page.red() * 255.0, page.green() * 255.0, page.blue() * 255.0];
    let spots: Vec<_> = spots.iter().filter(|(_, k, _)| *k > 0.0).collect();
    if spots.is_empty() {
        return;
    }
    // How far each column is from the text, 0 to 1.
    let sides: Vec<Vec<f32>> = spots
        .iter()
        .map(|(r, _, to)| {
            (0..w)
                .map(|x| {
                    let px = (x as f32 + 0.5) / s;
                    ((r.0 - px).max(0.0) / to.left).max((px - r.0 - r.2).max(0.0) / to.right).min(1.0)
                })
                .collect()
        })
        .collect();
    for (y, line) in out.data_mut().chunks_exact_mut(w * 4).enumerate() {
        let py = (y as f32 + 0.5) / s;
        let near: Vec<(&[f32], f32, f32, bool)> = spots
            .iter()
            .zip(&sides)
            .filter_map(|((r, k, to), side)| {
                let d = ((r.1 - py).max(0.0) / to.up).max((py - r.1 - r.3).max(0.0) / to.down);
                (d < 1.0).then_some((side.as_slice(), d, *k, to.round))
            })
            .collect();
        if near.is_empty() {
            continue;
        }
        for (x, d) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let one = |&(side, d, k, round): &(&[f32], f32, f32, bool)| {
                let e = side[x];
                k * if round { ease(1.0 - d.hypot(e).min(1.0)) } else { ease(1.0 - d) * ease(1.0 - e) }
            };
            let a = near.iter().map(one).fold(0.0, f32::max);
            if a > 0.003 {
                for c in 0..3 {
                    let v = d[c] as f32;
                    d[c] = (v + (page[c] - v) * a + 0.5) as u8;
                }
            }
        }
    }
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgba;

    /// Every character is half its size wide.
    struct Half;
    impl Metrics for Half {
        fn adv(&self, _: char, size: f32, _: Weight) -> f32 {
            size / 2.0
        }
    }

    fn album() -> Content<'static> {
        Content {
            eyebrow: "Album · 2026",
            title: "Slow light",
            sub: "Marta Vale · 9 songs",
            actions: vec![HeadAction::Key("ui/play", "Listen".into()), HeadAction::Round("ui/heart", "Like".into(), false)],
            ..Content::default()
        }
    }

    #[test]
    fn the_parts_are_where_the_look_wants_them() {
        let mut h = Head::default();
        h.layout(&Half, 1180.0, &album());
        assert_eq!(h.h, 330.0);
        assert!((h.text.0 - 556.64).abs() < 0.1, "{:?}", h.text);
        assert!((h.eyebrow.0 - 135.4).abs() < 0.2, "{}", h.eyebrow.0);
        assert!((h.title[0].0 - 159.5).abs() < 0.2 && (h.sub[0].0 - 209.7).abs() < 0.2);
        assert_eq!(h.actions[0].1, 250.0);
        assert_eq!((h.actions[1].0 - h.actions[0].0, h.actions[1].1), (62.0, 256.0));
        // Narrow: from the left, lower.
        h.layout(&Half, 390.0, &album());
        assert_eq!((h.h, h.text), (280.0, (20.0, 350.0)));
        assert_eq!(h.actions[0].1, 206.0);
    }

    #[test]
    fn a_long_title_makes_it_taller_and_ends() {
        let mut h = Head::default();
        let title = "A quiet street gets its trees back after forty years of nothing but parked cars and dust";
        h.layout(&Half, 390.0, &Content { title, sub: &"word ".repeat(200), ..album() });
        assert_eq!((h.title.len(), h.sub.len()), (3, 3));
        assert!(h.sub[2].1.ends_with('…'));
        assert!(h.eyebrow.0 >= 63.4);
        let last = h.actions[1];
        assert!((last.1 + last.3 + 6.0 + 20.0 - h.h).abs() < 1.0);
        // Many actions take another row.
        let many = (0..12).map(|_| HeadAction::Round("ui/more", "More".into(), false)).collect();
        h.layout(&Half, 390.0, &Content { actions: many, ..album() });
        assert!(h.actions.iter().all(|r| r.0 + r.2 <= 370.5));
        assert!(h.actions[11].1 > h.actions[0].1);
    }

    fn made(kind: Kind, w: f32, c: [Color; 2], dark: bool) -> (Head, Backdrop) {
        let mut pm = Pixmap::new(120, 120).unwrap();
        for (i, p) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = c[(i / 7) % 2].to_color_u8();
            *p = [c.red(), c.green(), c.blue(), 255];
        }
        let mut h = Head::default();
        h.layout(&Half, w, &Content { kind, ..album() });
        let mut spec = h.spec(1.0);
        let Fade::Head(f) = &mut spec.fade else { unreachable!() };
        f.look = HeadLook { dark, strength: 1.0, see_through: false, own: [None; 5] };
        let f = *f;
        let b = compose(&pm, &spec, &f).unwrap();
        (h, b)
    }

    #[test]
    fn the_texts_can_be_read_on_any_picture() {
        let some = [Color::WHITE, Color::BLACK, rgba(255, 220, 0, 1.0), rgba(20, 60, 220, 1.0), rgba(128, 128, 128, 1.0)];
        for dark in [true, false] {
            for kind in [Kind::Right, Kind::Full, Kind::Face] {
                for w in [390.0, 960.0, 1180.0] {
                    for a in some {
                        for b in some {
                            let (h, b2) = made(kind, w, [a, b], dark);
                            let at = |y: f32, n: u32| {
                                let y = (y + 9.0) as u32;
                                (0..n).map(|i| b2.pixmap.pixel(h.text.0 as u32 + 2 + i * 4, y).unwrap()).map(|p| rgba(p.red(), p.green(), p.blue(), 1.0)).collect::<Vec<_>>()
                            };
                            let low = |ink: Color, y: f32, n: u32| at(y, n).into_iter().map(|c| contrast(ink, c)).fold(99.0, f32::min);
                            let (e, s) = (low(b2.inks[0], h.eyebrow.0, 18), low(b2.inks[1], h.sub[0].0, 36));
                            assert!(low(b2.tones.text, h.title[0].0, 36) > 2.8);
                            assert!(e > 2.8 && s > 4.3, "{kind:?} {w} dark {dark}: {e} {s} on {a:?} {b:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn over_the_eyebrow_the_picture_is_itself() {
        let orange = rgba(230, 120, 40, 1.0);
        for dark in [true, false] {
            for w in [390.0, 960.0] {
                let (h, b) = made(Kind::Full, w, [orange, Color::WHITE], dark);
                let mut spec = h.spec(1.0);
                let Fade::Head(f) = &mut spec.fade else { unreachable!() };
                f.look = HeadLook { dark, strength: 1.0, see_through: false, own: [None; 5] };
                f.spots = Default::default();
                let f = *f;
                let mut pm = Pixmap::new(120, 120).unwrap();
                for (i, p) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let c = [orange, Color::WHITE][(i / 7) % 2].to_color_u8();
                    *p = [c.red(), c.green(), c.blue(), 255];
                }
                let bare = compose(&pm, &spec, &f).unwrap();
                let rows = (h.eyebrow.0 - 45.0) as usize * w as usize * 4;
                assert!(rows > 0 && b.pixmap.data()[..rows] == bare.pixmap.data()[..rows], "{w} dark {dark}");
                assert!(!dark || b.pixmap.data() != bare.pixmap.data());
            }
        }
    }

    #[test]
    fn in_greys_the_picture_is_a_small_square_beside_the_texts() {
        theme::test_set(r##"{"style": {"content_color": "grey"}}"##);
        let mut h = Head::default();
        h.layout(&Half, 1180.0, &album());
        assert_eq!((h.h, h.text.0, h.square), (300.0, 262.0, Some((34.0, 74.0, 200.0, 200.0))));
        let s = h.spec(2.0);
        let mut pm = Pixmap::new(60, 40).unwrap();
        pm.fill(rgba(200, 60, 50, 1.0));
        let made = crate::backdrop::compose(&pm, &s).unwrap();
        assert_eq!((made.pixmap.width(), made.pixmap.height(), made.tint), (400, 400, None));
        assert_eq!(made.pixmap.pixel(200, 200).unwrap().red(), 200, "as it is");
        h.layout(&Half, 390.0, &album());
        let sq = h.square.unwrap();
        assert!(h.eyebrow.0 >= sq.1 + sq.3, "under the picture where it is narrow");
        h.layout(&Half, 1180.0, &Content { kind: Kind::Plain, ..album() });
        assert_eq!((h.square, h.text.0), (None, 34.0));
        theme::test_set("{}");
    }

    #[test]
    fn white_texts_read_on_a_stage() {
        for c in [Color::WHITE, Color::from_rgba8(160, 175, 215, 255), Color::BLACK] {
            let mut pm = Pixmap::new(60, 40).unwrap();
            pm.fill(c);
            let made = compose_stage(&pm, &stage(120.0, 100.0, 1.0, (40.0, 40.0, 40.0, 20.0)), &StageFade { look: HeadLook { dark: false, strength: 1.0, see_through: false, own: [None; 5] }, texts: (40.0, 40.0, 40.0, 20.0) }).unwrap();
            let p = made.pixmap.pixel(60, 50).unwrap();
            assert!(contrast(Color::WHITE, Color::from_rgba8(p.red(), p.green(), p.blue(), 255)) >= 3.0, "{c:?}: {p:?}");
            // Whole at the top, the page at the foot.
            let (top, foot, page) = (made.pixmap.pixel(2, 2).unwrap(), made.pixmap.pixel(2, 99).unwrap(), made.tones.ground.to_color_u8());
            assert!((top.red() as i32 - c.to_color_u8().red() as i32).abs() <= 2, "{top:?}");
            assert!((foot.red() as i32 - page.red() as i32).abs() <= 3, "{foot:?} {page:?}");
        }
    }

    #[test]
    fn it_goes_over_to_the_page() {
        let orange = rgba(230, 120, 40, 1.0);
        let (h, b) = made(Kind::Right, 1180.0, [orange, orange], true);
        let px = |x: u32, y: u32| {
            let p = b.pixmap.pixel(x, y).unwrap();
            [p.red() as i32, p.green() as i32, p.blue() as i32]
        };
        // Itself at the left, no trace of it at the right and at the bottom.
        assert!(px(40, 120)[0] > 215);
        let near = |a: [i32; 3], b: [i32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 3);
        assert!(near(px(900, 100), px(1170, 100)));
        let page = b.tones.ground.to_color_u8();
        assert!(near(px(40, h.h as u32 - 1), [page.red() as i32, page.green() as i32, page.blue() as i32]));
        assert!((20.0..80.0).contains(&b.tint.unwrap().hue));
        // A portrait leaves the left half alone.
        let (_, f) = made(Kind::Face, 1180.0, [orange, orange], true);
        assert!(f.pixmap.pixel(400, 150).unwrap().red() < 120 && f.pixmap.pixel(1100, 150).unwrap().red() > 200);
    }
}
