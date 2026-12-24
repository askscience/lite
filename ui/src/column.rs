//! A scrolling column of controls: the side panels and settings pages of
//! LiteAura's windows (`traveler-panel`, `scanprint-side`), which stack
//! headings, list rows, buttons, segments and hints.
//!
//! The app describes the column from the top down whenever its state changes;
//! each call lays its part out at once, so painting only draws what is in the
//! damaged area and hit testing uses the same rectangles. The controls are
//! lite-ui's own ([`crate::button`], [`crate::data`], [`crate::tabs`], ...).
//!
//! ```ignore
//! col.begin(panel);                                         // keeps the scroll
//! col.heading(&text, "Recent");
//! for (i, p) in recent.iter().enumerate() {
//!     col.row(&text, "ui/pin", &p.name, &p.address, false, Some(Hit::Recent(i)));
//! }
//! col.buttons(&text, &[(Button::new("Start", ButtonKind::Primary), Hit::Start)]);
//! col.end();
//! col.paint(cv, &mut text, |k| fx.get(k), |cv, text, k, r| paint_field(cv, text, k, r));
//! let hit = col.hit(x, y);
//! ```

use std::time::Instant;

use crate::button::{self, Button, ButtonKind};
use crate::canvas::{clipped, fill_rrect, Canvas};
use crate::chart;
use crate::data;
use crate::feedback::{self, Empty, Tone};
use crate::field::ToggleRow;
use crate::geom::R;
use crate::icon;
use crate::icons::IconFn;
use crate::media;
use crate::menu::Select;
use crate::parts::{self, PageTitle};
use crate::scroll::Scroll;
use crate::tabs;
use crate::text::{baseline, Text, Weight};
use crate::theme;
use crate::widgets;

/// Room at the left and right of the column.
pub const PAD: f32 = 14.0;
const GAP: f32 = 10.0;
const ROW_H: f32 = parts::ROW_ONE;
const ROW_SUB_H: f32 = parts::ROW_TWO;
const BTN_H: f32 = 34.0;
const TOOL: f32 = 34.0;
const SEG_H: f32 = 32.0;
const SECTION_H: f32 = 32.0;
const SLIDER_H: f32 = 44.0;
/// Room at both ends of a slider's track, for its knob.
const KNOB: f32 = 8.0;
/// Height of a [`Column::field`].
pub const FIELD_H: f32 = 36.0;

/// How a paragraph looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ink {
    Title,
    Text,
    Muted,
    Danger,
}

impl Ink {
    fn look(self) -> (f32, f32, Weight, &'static str) {
        match self {
            Ink::Title => (18.0, 23.0, Weight::Medium, "palette.text"),
            Ink::Text => (13.5, 19.0, Weight::Regular, "palette.text"),
            Ink::Muted => (12.5, 17.0, Weight::Regular, "palette.muted"),
            Ink::Danger => (12.5, 17.0, Weight::Regular, "palette.danger"),
        }
    }
}

enum Cell<K> {
    Title(Box<PageTitle>),
    Group(String),
    Pairs(Vec<(String, String)>),
    Meter(String, f32, chart::Tone, String),
    Heading(String),
    Section(String, bool),
    Para(String, Vec<(usize, usize)>, Ink),
    Row { icon: &'static str, title: String, sub: String, active: bool, accent: bool, trail: f32 },
    Button { label: String, icon: Option<IconFn>, kind: ButtonKind, disabled: bool },
    Tool { icon: &'static str, active: bool },
    Segment { labels: Vec<String>, icons: Vec<IconFn>, chosen: usize, keys: Vec<K>, show: bool },
    Toggle(ToggleRow, bool),
    Slider { label: String, value: String, at: f32 },
    Select { value: String, open: bool, disabled: bool },
    Card { title: String, side: String, badge: String, sub: String, chosen: bool },
    Stat(String, String),
    Empty { state: Empty, icon: IconFn, title: String, body: String },
    Progress(f32),
    Spinner,
    Field,
    Passage { time: String, text: String, lines: Vec<(usize, usize)>, chosen: bool },
    /// Only a place to press (a segment).
    Zone,
}

struct Placed<K> {
    r: R,
    cell: Cell<K>,
    key: Option<K>,
}

pub struct Column<K> {
    items: Vec<Placed<K>>,
    view: R,
    y: f32,
    /// Room kept free at the right ([`Column::keep`]).
    after: f32,
    /// On a page: from the view's edge to the content, over [`PAD`], and its width.
    shift: f32,
    page_w: Option<f32>,
    pub scroll: Scroll,
    born: Instant,
    spins: bool,
}

impl<K: Copy + PartialEq> Default for Column<K> {
    fn default() -> Self {
        Column { items: Vec::new(), view: (0.0, 0.0, 0.0, 0.0), y: 0.0, after: 0.0, shift: 0.0, page_w: None, scroll: Scroll::default(), born: Instant::now(), spins: false }
    }
}

impl<K: Copy + PartialEq> Column<K> {
    /// Starts the column over in `view`; the scroll stays where it is.
    pub fn begin(&mut self, view: R) {
        self.items.clear();
        self.view = view;
        self.y = PAD;
        self.after = 0.0;
        (self.shift, self.page_w) = (0.0, None);
        self.spins = false;
    }

    /// The same for a page: its content starts `pad` from the view's edge and is `most`
    /// wide at the most, while the scroll bar stays at the edge.
    pub fn begin_page(&mut self, view: R, pad: f32, most: f32) {
        self.begin(view);
        self.shift = pad - PAD;
        self.page_w = Some((view.2 - 2.0 * pad).min(most));
    }

    /// Ends it: the scroll takes the new height.
    pub fn end(&mut self) {
        self.scroll.layout(self.y + PAD, self.view.3);
    }

    pub fn view(&self) -> R {
        self.view
    }

    /// The height of what was laid out.
    pub fn height(&self) -> f32 {
        self.y + PAD
    }

    /// The width of its content.
    pub fn width(&self) -> f32 {
        (self.page_w.unwrap_or(self.view.2 - 2.0 * PAD) - self.after).max(40.0)
    }

    /// Keeps `w` free at the right of what follows, for a tool beside it
    /// ([`Column::tool_at`]); 0 ends it.
    pub fn keep(&mut self, w: f32) {
        self.after = w;
    }

    /// Where the next control goes.
    pub fn top(&self) -> f32 {
        self.y
    }

    fn put(&mut self, r: R, cell: Cell<K>, key: Option<K>) {
        self.items.push(Placed { r, cell, key });
    }

    /// Extra room.
    pub fn gap(&mut self, h: f32) {
        self.y += h;
    }

    /// The title of a page, large, with a muted word after it (may be empty).
    pub fn title(&mut self, text: &Text, title: &str, aside: &str, size: f32) {
        let mut t = Box::new(PageTitle::default());
        t.layout(text, (0.0, 0.0, self.width()), size, title, aside, 0);
        let h = t.h;
        self.put((PAD, self.y, self.width(), h), Cell::Title(t), None);
        self.y += h + GAP;
    }

    /// The title of a group of a page, in full color.
    pub fn group(&mut self, title: &str) {
        self.y += 14.0;
        self.put((PAD, self.y, self.width(), 28.0), Cell::Group(title.into()), None);
        self.y += 28.0 + 6.0;
    }

    /// Names and their values in two columns.
    pub fn pairs(&mut self, list: &[(&str, &str)]) {
        let h = list.len() as f32 * theme::line(parts::PAIR_ROW);
        self.put((PAD, self.y, self.width(), h), Cell::Pairs(list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()), None);
        self.y += h + GAP;
    }

    /// A name, a line filled to `frac` and a value.
    pub fn meter(&mut self, label: &str, frac: f32, tone: chart::Tone, value: &str) {
        self.put((PAD, self.y, self.width(), parts::METER_ROW), Cell::Meter(label.into(), frac, tone, value.into()), None);
        self.y += parts::METER_ROW;
    }

    /// The small title of a group.
    pub fn heading(&mut self, title: &str) {
        self.y += 6.0;
        self.put((PAD, self.y, self.width(), 18.0), Cell::Heading(title.into()), None);
        self.y += 18.0 + 6.0;
    }

    /// The title of a group that folds: a press on it opens or closes it (the
    /// app keeps which are open, and lays out what an open one holds).
    pub fn section(&mut self, title: &str, open: bool, key: K) {
        self.put((PAD - 6.0, self.y, self.width() + 12.0, SECTION_H), Cell::Section(title.into(), open), Some(key));
        self.y += SECTION_H + 4.0;
    }

    /// Wrapped text; line breaks are kept.
    pub fn para(&mut self, text: &Text, s: &str, ink: Ink) {
        if s.is_empty() {
            return;
        }
        let (size, line, weight, _) = ink.look();
        let (w, mut lines, mut part) = (self.width(), Vec::new(), Vec::new());
        let mut at = 0;
        for p in s.split('\n') {
            text.wrap(p, size, weight, w, &mut part);
            if part.is_empty() {
                lines.push((at, at));
            }
            lines.extend(part.iter().map(|&(a, b)| (a + at, b + at)));
            at += p.len() + 1;
        }
        let h = lines.len() as f32 * line;
        self.put((PAD, self.y, w, h), Cell::Para(s.into(), lines, ink), None);
        self.y += h + 6.0;
    }

    /// A list row: an icon, a title and, when not empty, a second line.
    pub fn row(&mut self, icon: &'static str, title: &str, sub: &str, active: bool, key: Option<K>) {
        self.row_full(icon, title, sub, active, false, None, key);
    }

    /// A row with a small button at its end (`trail`), or with its icon in the
    /// accent.
    #[allow(clippy::too_many_arguments)]
    pub fn row_full(&mut self, icon: &'static str, title: &str, sub: &str, active: bool, accent: bool, trail: Option<(&'static str, K)>, key: Option<K>) {
        let h = if sub.is_empty() { ROW_H } else { ROW_SUB_H };
        let r = (PAD - 6.0, self.y, self.width() + 12.0, h);
        let room = if trail.is_some() { TOOL + 4.0 } else { 0.0 };
        self.put(r, Cell::Row { icon, title: title.into(), sub: sub.into(), active, accent, trail: room }, key);
        if let Some((icon, k)) = trail {
            self.put((r.0 + r.2 - TOOL - 4.0, r.1 + (h - TOOL) / 2.0, TOOL, TOOL), Cell::Tool { icon, active: false }, Some(k));
        }
        self.y += h + 2.0;
    }

    /// Buttons and round tools in a row, wrapping.
    pub fn buttons(&mut self, text: &Text, buttons: &[(Button, K)], tools: &[(&'static str, bool, K)]) {
        let w = self.width();
        let mut x = PAD;
        let mut place = |y: &mut f32, bw: f32| {
            if x > PAD && x + bw > PAD + w {
                x = PAD;
                *y += BTN_H + 6.0;
            }
            let r = (x, *y, bw.min(w), BTN_H);
            x += bw + 6.0;
            r
        };
        let mut y = self.y;
        for (b, k) in buttons {
            let r = place(&mut y, b.width(text));
            self.put(r, Cell::Button { label: b.label.into(), icon: b.icon, kind: b.kind, disabled: b.disabled }, (!b.disabled).then_some(*k));
        }
        for (icon, active, k) in tools {
            let r = place(&mut y, TOOL);
            self.put(r, Cell::Tool { icon, active: *active }, Some(*k));
        }
        self.y = y + BTN_H + GAP;
    }

    /// One button across the column.
    pub fn wide_button(&mut self, b: Button, key: K) {
        let r = (PAD, self.y, self.width(), BTN_H + 4.0);
        self.put(r, Cell::Button { label: b.label.into(), icon: b.icon, kind: b.kind, disabled: b.disabled }, (!b.disabled).then_some(key));
        self.y += r.3 + GAP;
    }

    /// Mutually exclusive choices. With icons, the labels go when they do not fit; names
    /// alone go on as many lines as it takes to read them.
    pub fn segment(&mut self, text: &Text, choices: &[(&str, Option<IconFn>, K)], chosen: usize) {
        let r = (PAD, self.y, self.width(), SEG_H);
        let icons: Vec<IconFn> = choices.iter().filter_map(|c| c.1).collect();
        if icons.is_empty() && choices.len() > 1 {
            let widest = choices.iter().map(|c| text.width(c.0, 13.0, Weight::Medium)).fold(0.0, f32::max) + 14.0;
            let line = (1..=choices.len()).map(|lines| choices.len().div_ceil(lines)).find(|n| *n == 1 || widest <= r.2 / *n as f32).unwrap_or(1);
            if line < choices.len() {
                for (i, part) in choices.chunks(line).enumerate() {
                    self.segment(text, part, chosen.wrapping_sub(i * line));
                    self.y -= GAP - 6.0;
                }
                self.y += GAP - 6.0;
                return;
            }
        }
        let show = icons.len() == choices.len() && {
            let t: Vec<tabs::Tab> = choices.iter().zip(&icons).map(|(c, i)| tabs::Tab { label: c.0, icon: *i }).collect();
            tabs::labels_fit(text, r, &t)
        };
        let keys: Vec<K> = choices.iter().map(|c| c.2).collect();
        self.put(r, Cell::Segment { labels: choices.iter().map(|c| c.0.into()).collect(), icons, chosen, keys: keys.clone(), show }, None);
        for (i, k) in keys.into_iter().enumerate() {
            self.put(tabs::rect(r, choices.len(), i), Cell::Zone, Some(k));
        }
        self.y += SEG_H + GAP;
    }

    /// A switch with its label and hint.
    pub fn toggle(&mut self, text: &Text, label: &str, hint: &str, on: bool, key: K) {
        let mut t = ToggleRow::new(label, hint);
        let h = t.layout(text, self.width());
        self.put((PAD, self.y, self.width(), h), Cell::Toggle(t, on), Some(key));
        self.y += h + 4.0;
    }

    /// A labelled slider with its value written at the right; `at` goes from 0 to
    /// 1. A press or a drag on it reads [`Column::slider_at`].
    pub fn slider(&mut self, label: &str, value: &str, at: f32, key: K) {
        self.put((PAD, self.y, self.width(), SLIDER_H), Cell::Slider { label: label.into(), value: value.into(), at }, Some(key));
        self.y += SLIDER_H + 4.0;
    }

    /// Where on the slider of `key` the pointer at `x` is, 0 to 1.
    pub fn slider_at(&self, key: K, x: f32) -> Option<f32> {
        let p = self.items.iter().find(|p| p.key == Some(key) && matches!(p.cell, Cell::Slider { .. }))?;
        let r = self.on_screen(p.r);
        Some(((x - r.0 - KNOB) / (r.2 - 2.0 * KNOB).max(1.0)).clamp(0.0, 1.0))
    }

    /// A closed select with the chosen value; the app opens its [`crate::menu::Menu`]
    /// at [`Column::rect_of`].
    pub fn select(&mut self, value: &str, open: bool, disabled: bool, key: K) {
        self.put((PAD, self.y, self.width(), FIELD_H), Cell::Select { value: value.into(), open, disabled }, (!disabled).then_some(key));
        self.y += FIELD_H + 8.0;
    }

    /// A choice card: a big title, a muted text at the right, a badge and a
    /// second line (a route: its time, its distance, "Fastest", its roads).
    pub fn card(&mut self, title: &str, side: &str, badge: &str, sub: &str, chosen: bool, key: K) {
        let h = if sub.is_empty() && badge.is_empty() { 44.0 } else { 62.0 };
        self.put((PAD, self.y, self.width(), h), Cell::Card { title: title.into(), side: side.into(), badge: badge.into(), sub: sub.into(), chosen }, Some(key));
        self.y += h + 6.0;
    }

    /// Figures side by side, each over its label.
    pub fn stats(&mut self, list: &[(String, &str)]) {
        let w = (self.width() - 6.0 * (list.len().max(1) - 1) as f32) / list.len().max(1) as f32;
        for (i, (v, l)) in list.iter().enumerate() {
            self.put((PAD + i as f32 * (w + 6.0), self.y, w, 54.0), Cell::Stat(v.clone(), (*l).into()), None);
        }
        self.y += 54.0 + GAP;
    }

    /// An empty state.
    pub fn empty(&mut self, text: &Text, icon: IconFn, title: &str, body: &str) {
        let mut state = Empty::default();
        self.y += 18.0;
        // Under the middle of the page, not of the column its text stands in.
        let w = (self.view.2 - 2.0 * (PAD + self.shift) - self.after).max(40.0);
        let h = state.layout(text, body, w);
        self.put((PAD, self.y, w, h), Cell::Empty { state, icon, title: title.into(), body: body.into() }, None);
        self.y += h + 18.0;
    }

    /// A progress bar, `f` from 0 to 1.
    pub fn progress(&mut self, f: f32) {
        self.put((PAD, self.y + 4.0, self.width(), 6.0), Cell::Progress(f), None);
        self.y += 14.0 + GAP;
    }

    /// A turning circle while something loads. The app repaints
    /// [`Column::spinner_rect`] on each frame while there is one.
    pub fn spinner(&mut self) {
        self.put((PAD + self.width() / 2.0 - 14.0, self.y + 10.0, 28.0, 28.0), Cell::Spinner, None);
        self.y += 48.0;
        self.spins = true;
    }

    /// Room `h` tall that the app paints itself (a text field), `after` px
    /// short of the right edge.
    pub fn field(&mut self, h: f32, after: f32, key: K) -> R {
        let r = (PAD, self.y, self.width() - after, h);
        self.put(r, Cell::Field, Some(key));
        self.y += h + 8.0;
        r
    }

    /// `n` places side by side, at least `min` wide and `gap` apart, that the app
    /// paints itself (pictures, colours); `h` gives their height from their width.
    pub fn tiles(&mut self, n: usize, min: f32, gap: f32, h: impl Fn(f32) -> f32, key: impl Fn(usize) -> K) {
        if n == 0 {
            return;
        }
        let (cols, w) = crate::media::grid(self.width(), min, gap);
        let h = h(w);
        for i in 0..n {
            let r = (PAD + (i % cols) as f32 * (w + gap), self.y + (i / cols) as f32 * (h + gap), w, h);
            self.put(r, Cell::Field, Some(key(i)));
        }
        self.y += n.div_ceil(cols) as f32 * (h + gap) - gap + GAP;
    }

    /// A passage of a transcript: when it is said, which is a key of its own, and
    /// its wrapped words. A press on the words chooses it.
    pub fn passage(&mut self, text: &Text, time: &str, words: &str, chosen: bool, at: K, key: K) {
        let tw = text.width(time, 12.0, Weight::Medium).max(34.0) + 12.0;
        let mut lines = Vec::new();
        text.wrap(words, 13.5, Weight::Regular, (self.width() - tw - 6.0).max(60.0), &mut lines);
        let h = lines.len().max(1) as f32 * 19.0 + 12.0;
        let r = (PAD - 6.0, self.y, self.width() + 12.0, h);
        self.put(r, Cell::Passage { time: time.into(), text: words.into(), lines, chosen }, Some(key));
        self.put((r.0, r.1, tw, h), Cell::Zone, Some(at));
        self.y += h + 2.0;
    }

    /// A round tool at a place of its own, in the column's coordinates.
    pub fn tool_at(&mut self, cx: f32, cy: f32, icon: &'static str, active: bool, key: K) {
        self.put((cx - TOOL / 2.0, cy - TOOL / 2.0, TOOL, TOOL), Cell::Tool { icon, active }, Some(key));
    }

    /// Whether something in it turns.
    pub fn spins(&self) -> bool {
        self.spins
    }

    fn on_screen(&self, r: R) -> R {
        (self.view.0 + self.shift + r.0, self.view.1 + r.1 - self.scroll.offset(), r.2, r.3)
    }

    pub fn spinner_rect(&self) -> Option<R> {
        self.items.iter().find(|p| matches!(p.cell, Cell::Spinner)).map(|p| self.on_screen(p.r))
    }

    /// The key under a point of the surface.
    pub fn hit(&self, x: f32, y: f32) -> Option<K> {
        if !crate::inside(self.view, x, y) {
            return None;
        }
        self.items.iter().rev().filter(|p| p.key.is_some()).find(|p| crate::inside(self.on_screen(p.r), x, y)).and_then(|p| p.key)
    }

    /// Where the control of `key` is on the surface.
    pub fn rect_of(&self, key: K) -> Option<R> {
        self.items.iter().find(|p| p.key == Some(key)).map(|p| self.on_screen(p.r))
    }

    /// Brings the control of `key` into view.
    pub fn reveal(&mut self, key: K) -> bool {
        match self.items.iter().find(|p| p.key == Some(key)).map(|p| p.r) {
            Some(r) => self.scroll.reveal(r.1 - PAD, r.1 + r.3 + PAD),
            None => false,
        }
    }

    /// Paints what the damaged area shows. `field` paints a
    /// [`Column::field`]'s own control.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(K) -> f32, mut field: impl FnMut(&mut Canvas, &mut Text, K, R)) {
        let v = self.view;
        let turn = feedback::spinner_angle(self.born.elapsed());
        clipped(cv, v, |cv| {
            for p in &self.items {
                let r = self.on_screen(p.r);
                if cv.visible(r.0 - 8.0, r.1, r.2 + 16.0, r.3) {
                    self.paint_cell(cv, text, p, r, &hover, &mut field, turn);
                }
            }
        });
        self.scroll.paint_bar(cv, v);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_cell(&self, cv: &mut Canvas, text: &mut Text, p: &Placed<K>, r: R, hover: &impl Fn(K) -> f32, field: &mut impl FnMut(&mut Canvas, &mut Text, K, R), turn: f32) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let h = p.key.map_or(0.0, hover);
        let cy = r.1 + r.3 / 2.0;
        match &p.cell {
            Cell::Zone => {}
            Cell::Title(t) => {
                cv.shifted(r.0, 0.0, |cv| t.paint(cv, text, r.1));
            }
            Cell::Group(s) => media::heading(cv, text, r.0, baseline(r.1, r.3, media::HEADING), s, r.2),
            Cell::Pairs(list) => {
                let list: Vec<(&str, &str)> = list.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                parts::pairs(cv, text, r.0, r.1, r.2, parts::PAIR_ROW, &list);
            }
            Cell::Meter(label, frac, tone, value) => parts::meter_row(cv, text, r, label, *frac, *tone, value),
            Cell::Heading(s) => {
                text.draw_fit(cv, s, r.0, r.1 + 13.0, 12.5, Weight::Medium, muted, r.2);
            }
            Cell::Section(s, open) => {
                widgets::highlight(cv, r, crate::data::row_radius(), 0.06, h);
                let arrow = if *open { "ui/chevron-down" } else { "ui/chevron-right" };
                icon::draw(cv, arrow, r.0 + 14.0, cy, 14.0, muted);
                text.draw_fit(cv, s, r.0 + 28.0, (cy + 4.5).round(), 13.0, Weight::Medium, fg, r.2 - 36.0);
            }
            Cell::Passage { time, text: s, lines, chosen } => {
                if *chosen {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, data::selected_fill());
                } else {
                    data::row_hover(cv, r, h);
                }
                text.draw(cv, time, r.0 + 6.0, r.1 + 20.0, 12.0, Weight::Medium, accent);
                let left = r.0 + text.width(time, 12.0, Weight::Medium).max(34.0) + 14.0;
                for (i, &(a, b)) in lines.iter().enumerate() {
                    text.draw(cv, s.get(a..b).unwrap_or(""), left, r.1 + 20.0 + i as f32 * 19.0, 13.5, Weight::Regular, fg);
                }
            }
            Cell::Para(s, lines, ink) => {
                let (size, line, weight, color) = ink.look();
                let c = th.color(color);
                for (i, &(a, b)) in lines.iter().enumerate() {
                    text.draw(cv, s.get(a..b).unwrap_or(""), r.0, (r.1 + i as f32 * line + line * 0.75).round(), size, weight, c);
                }
            }
            Cell::Row { icon, title, sub, active, accent: tint, trail } => {
                if *active || p.key.is_some() {
                    data::row_ground(cv, r, *active, h);
                }
                icon::draw(cv, icon, r.0 + 22.0, cy, data::NAV_ICON, if *tint { accent } else { fg });
                parts::row_text(cv, text, r, r.0 + data::NAV_LABEL_X, r.2 - data::NAV_LABEL_X - 8.0 - trail, title, sub, *active);
            }
            Cell::Button { label, icon, kind, disabled } => Button { label, icon: *icon, glyph: "", kind: *kind, size: button::BUTTON_TEXT, disabled: *disabled }.paint(cv, text, r, h),
            Cell::Tool { icon, active } => {
                let (cx, c) = (r.0 + r.2 / 2.0, if *active { accent } else { muted });
                button::icon_button(cv, cx, cy, r.2, h);
                icon::draw(cv, icon, cx, cy, 18.0, c);
            }
            Cell::Segment { labels, icons, chosen, keys, show } => {
                let hv = |i: usize| hover(keys[i]);
                if icons.len() == labels.len() {
                    let t: Vec<tabs::Tab> = labels.iter().zip(icons).map(|(l, i)| tabs::Tab { label: l, icon: *i }).collect();
                    tabs::paint(cv, text, r, &t, *chosen, *show, hv);
                } else {
                    let l: Vec<&str> = labels.iter().map(String::as_str).collect();
                    widgets::segmented(cv, text, r, &l, *chosen, hv);
                }
            }
            Cell::Toggle(t, on) => t.paint(cv, text, r, if *on { 1.0 } else { 0.0 }, h),
            Cell::Slider { label, value, at } => {
                let vx = text.draw_right(cv, value, r.0 + r.2, r.1 + 16.0, 12.5, Weight::Regular, muted);
                text.draw_fit(cv, label, r.0, r.1 + 16.0, 13.5, Weight::Regular, fg, vx - r.0 - 8.0);
                widgets::slider(cv, r.0 + KNOB, r.0 + r.2 - KNOB, r.1 + 32.0, *at, true);
            }
            Cell::Select { value, open, disabled } => Select::new(value).open(*open).disabled(*disabled).paint(cv, text, r, h),
            Cell::Card { title, side, badge, sub, chosen } => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, if *chosen { data::selected_fill() } else { th.color("control.button_secondary") });
                widgets::highlight(cv, r, 10.0, 0.06, h);
                let one = sub.is_empty() && badge.is_empty();
                let ty = if one { cy + 5.0 } else { r.1 + 25.0 };
                let sx = text.draw_right(cv, side, r.0 + r.2 - 12.0, ty.round(), 12.5, Weight::Regular, muted);
                text.draw_fit(cv, title, r.0 + 12.0, ty.round(), 16.0, Weight::Medium, if *chosen { accent } else { fg }, sx - r.0 - 20.0);
                let mut x = r.0 + 12.0;
                if !badge.is_empty() {
                    let w = feedback::badge_width(text, badge);
                    feedback::badge(cv, text, x + w, r.1 + 44.0, badge, Tone::Accent);
                    x += w + 8.0;
                }
                text.draw_fit(cv, sub, x, r.1 + 48.0, 12.0, Weight::Regular, muted, r.0 + r.2 - 12.0 - x);
            }
            Cell::Stat(v, l) => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, th.color("control.button_secondary"));
                text.draw_fit(cv, v, r.0 + 10.0, r.1 + 25.0, 15.0, Weight::Medium, fg, r.2 - 16.0);
                text.draw_fit(cv, l, r.0 + 10.0, r.1 + 43.0, 11.5, Weight::Regular, muted, r.2 - 16.0);
            }
            Cell::Empty { state, icon, title, body } => state.paint(cv, text, r, *icon, title, body),
            Cell::Progress(f) => feedback::progress(cv, r, *f, false),
            Cell::Spinner => feedback::spinner(cv, r.0 + r.2 / 2.0, cy, 22.0, turn, muted),
            Cell::Field => {
                if let Some(k) = p.key {
                    field(cv, text, k, r);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_follow_the_scroll_and_a_rows_button_wins_over_the_row() {
        let mut c: Column<u8> = Column::default();
        c.begin((100.0, 50.0, 300.0, 100.0));
        for i in 0..10 {
            c.row_full("ui/pin", "Place", "Street", false, false, Some(("ui/trash", 100 + i)), Some(i));
        }
        c.end();
        assert_eq!(c.hit(150.0, 50.0 + PAD + 10.0), Some(0));
        assert_eq!(c.hit(100.0 + 300.0 - PAD - 4.0, 50.0 + PAD + 26.0), Some(100));
        assert_eq!(c.hit(150.0, 200.0), None, "outside the view");
        c.scroll.jump(54.0);
        assert_eq!(c.hit(150.0, 50.0 + PAD + 10.0), Some(1));
        assert!(c.rect_of(9).unwrap().1 > 150.0);
        assert!(c.reveal(9));
    }

    #[test]
    fn names_too_long_for_one_line_take_more() {
        let text = Text::new();
        let mut c: Column<u8> = Column::default();
        c.begin((0.0, 0.0, 240.0, 300.0));
        c.segment(&text, &[("A", None, 0), ("B", None, 1), ("C", None, 2), ("D", None, 3)], 0);
        assert_eq!(c.rect_of(0).unwrap().1, c.rect_of(3).unwrap().1);
        c.segment(&text, &[("Whole", None, 10), ("Bottom right corner", None, 11), ("Corner", None, 12), ("Half", None, 13)], 1);
        c.end();
        let y = |k| c.rect_of(k).unwrap().1;
        assert!(y(10) < y(11) && y(11) < y(12) && y(12) < y(13));
        let r = c.rect_of(13).unwrap();
        assert_eq!(c.hit(r.0 + 5.0, r.1 + 5.0), Some(13));
    }

    #[test]
    fn a_slider_reads_the_pointer_along_its_track() {
        let mut c: Column<u8> = Column::default();
        c.begin((100.0, 0.0, 228.0, 300.0));
        c.slider("Size", "240", 0.5, 1);
        c.select("Default", false, false, 2);
        c.select("None", false, true, 3);
        c.end();
        // The track runs from the padding and the knob on: 122 to 306.
        assert_eq!([c.slider_at(1, 122.0), c.slider_at(1, 214.0), c.slider_at(1, 900.0)], [Some(0.0), Some(0.5), Some(1.0)]);
        assert_eq!((c.slider_at(2, 200.0), c.rect_of(3)), (None, None));
        assert_eq!(c.hit(200.0, PAD + SLIDER_H + 14.0), Some(2));
    }
}
