//! An application as widgets over its own thread (experimental session, docs/thread.md):
//! the thing worked on is the large widget, its tools are small ones around it. A touch
//! makes a widget grow in its place, with only what it needs beside it; its title or Esc
//! puts it back. Under them lies the thread of the changes: the sides of the screen, the
//! arrows and the points themselves go back and on.
//!
//! The application keeps its state and its actions: it says which widgets there are
//! ([`Tile`]), draws each with a [`Pen`], and gets back its own actions (`H`) when they
//! are touched ([`Out`]).

use std::time::Instant;

use crate::app::{Pointer, BTN_LEFT};
use crate::canvas::{clipped, corners, fill_circle, fill_rect, fill_rrect, zoomed};
use crate::color::{fade, oklch, rgba, to_oklch};
use crate::text::baseline;
use crate::thread::{light, Sound};
use crate::tiny_skia::{Color, LineCap, Paint, PathBuilder, Stroke, Transform};
use crate::{access, icon, theme, Canvas, Text, Weight, R};

/// The grid of the board: five by four on a wide screen.
const COLS: f32 = 5.0;
const ROWS: f32 = 4.0;
const GAP: f32 = 14.0;
/// Between two dots, and between two points.
const PITCH: f32 = 6.9;
const STEP: f32 = 190.0;
/// A tool's drawing against that of the thing worked on. Never under [`READABLE`] on
/// the screen, however small it is.
const TOOL: f32 = 0.8;
const READABLE: f32 = 11.0 / 15.0;
const GROW: f32 = 0.45;
pub const RADIUS: f32 = 26.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Color,
    Dark,
    Light,
}

/// The accent the controls were last dressed with.
static HUE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl Look {
    pub fn of(id: &str) -> Look {
        match id {
            "dark" => Look::Dark,
            "light" => Look::Light,
            _ => Look::Color,
        }
    }

    fn file() -> Option<std::path::PathBuf> {
        let dir = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map(Into::into);
        dir.or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config"))).map(|d| d.join("lite/loom.look"))
    }

    /// The look the user chose on the thread, for every application.
    pub fn load() -> Look {
        Look::of(Look::file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default().trim())
    }

    /// Keeps it.
    pub fn save(id: &str) {
        if let Some(f) = Look::file() {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(f, id);
        }
    }

    /// Every control of lite-ui takes the colours of this look, with `hue` as the accent.
    pub fn dress(self, hue: u32) {
        HUE.store(hue, std::sync::atomic::Ordering::Relaxed);
        let s = Skin::of(hue, false, self);
        let light = self == Look::Light;
        let veil = if light { Color::BLACK } else { Color::WHITE };
        let menu = if light { Color::WHITE } else { hex(0x26272d) };
        theme::dress(vec![
            ("palette.background", self.ground()),
            ("palette.panel", s.ground),
            ("palette.field", s.ground),
            ("palette.tone", menu),
            ("palette.text", s.ink),
            ("palette.muted", s.muted),
            ("palette.faint", self.quiet()),
            ("palette.accent", s.accent),
            ("palette.on_accent", s.on),
            ("palette.veil", veil),
            ("palette.key", s.ink),
            ("palette.on_key", self.ground()),
            ("control.knob", if light { Color::WHITE } else { s.ink }),
        ]);
    }

    pub fn ground(self) -> Color {
        hex(if self == Look::Light { 0xebe9e5 } else { 0x08090c })
    }

    pub fn ink(self) -> Color {
        hex(if self == Look::Light { 0x17181c } else { 0xf5f4f2 })
    }

    pub fn muted(self) -> Color {
        hex(if self == Look::Light { 0x5d5e66 } else { 0x9d9ca1 })
    }

    pub fn quiet(self) -> Color {
        hex(if self == Look::Light { 0x74757c } else { 0x85868d })
    }

    /// A colour of the thread or of a clip, as this look can show it.
    pub fn tone(self, c: Color) -> Color {
        if self != Look::Light {
            return c;
        }
        let (l, ch, h) = to_oklch(c);
        oklch((l - 0.2).clamp(0.4, 0.62), ch, h)
    }
}

pub fn hex(v: u32) -> Color {
    rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0)
}

/// The colours of the widgets.
pub const TEAL: u32 = 0x4fd9b5;
pub const CORAL: u32 = 0xff8a6b;
pub const AMBER: u32 = 0xffbe55;
pub const BLUE: u32 = 0x7cc6ff;
pub const GREEN: u32 = 0x78e4a2;
pub const VIOLET: u32 = 0xcfa6ff;
pub const PINK: u32 = 0xff86b0;

/// Column, row, columns, rows; parts of one are allowed.
pub type Place = [f32; 4];

/// What a widget becomes when it is touched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grow {
    /// It stays as it is.
    Never,
    /// It takes the board, these stand in a column beside it.
    Beside(&'static [&'static str]),
    /// Everything has a place of its own.
    Places(&'static [(&'static str, Place)]),
}

/// A widget of the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub id: &'static str,
    pub at: Place,
    pub hue: u32,
    /// Filled with its colour, in the look with colours.
    pub filled: bool,
    /// Not once it has grown: it holds controls made for a plain ground.
    pub calm: bool,
    /// The thing worked on: drawn at full size.
    pub main: bool,
    pub grow: Grow,
}

impl Tile {
    pub const fn tool(id: &'static str, at: Place, hue: u32) -> Tile {
        Tile { id, at, hue, filled: false, calm: false, main: false, grow: Grow::Never }
    }

    pub const fn main(id: &'static str, at: Place, hue: u32) -> Tile {
        Tile { main: true, ..Tile::tool(id, at, hue) }
    }

    pub const fn filled(self) -> Tile {
        Tile { filled: true, ..self }
    }

    pub const fn calm(self) -> Tile {
        Tile { calm: true, ..self }
    }

    pub const fn grows(self, grow: Grow) -> Tile {
        Tile { grow, ..self }
    }
}

/// A point of the thread: what changed there.
#[derive(Clone, Debug, PartialEq)]
pub struct Knot {
    pub name: String,
    pub hue: u32,
}

/// What came of a touch or a key.
#[derive(Clone, Debug, PartialEq)]
pub enum Out<H> {
    /// An action was touched, `at` in parts of its area.
    Press(H, (f32, f32)),
    /// The same finger or button moved on, or was let go (`true`).
    Drag(H, (f32, f32), bool),
    /// Go to this point of the thread.
    Go(usize),
    /// Words written for the assistant.
    Say(String),
}

/// The colours of one widget.
#[derive(Clone, Copy, Debug)]
pub struct Skin {
    pub ground: Color,
    pub ink: Color,
    pub muted: Color,
    pub accent: Color,
    /// On the accent.
    pub on: Color,
    pub line: Color,
}

impl Skin {
    pub fn of(hue: u32, filled: bool, look: Look) -> Skin {
        let hue = hex(hue);
        match look {
            Look::Color if filled => {
                let ink = hex(0x15161a);
                Skin { ground: hue, ink, muted: fade(ink, 0.76), accent: ink, on: Color::WHITE, line: fade(ink, 0.15) }
            }
            Look::Light => Skin { ground: Color::WHITE, ink: hex(0x17181c), muted: hex(0x5f6068), accent: oklch(0.56, 0.16, to_oklch(hue).2), on: Color::WHITE, line: rgba(0, 0, 0, 0.1) },
            _ => Skin { ground: hex(if look == Look::Color { 0x1a1b20 } else { 0x16171b }), ink: hex(0xf5f4f2), muted: hex(0xa7a6a9), accent: hue, on: hex(0x131418), line: rgba(255, 255, 255, 0.08) },
        }
    }
}

/// Draws the inside of a widget, `w` by `h` of its own units from its corner, and keeps
/// what can be touched.
pub struct Pen<'p, 'c, 'd, H> {
    pub cv: &'p mut Canvas<'c>,
    pub text: &'p mut Text,
    pub w: f32,
    pub h: f32,
    pub skin: Skin,
    pub look: Look,
    /// It has grown.
    pub big: bool,
    /// Room at the edges.
    pub pad: f32,
    /// Where the next thing goes, from the top.
    pub y: f32,
    /// Its corner in the window, its scale, and the person's text size.
    from: (f32, f32),
    zoom: f32,
    text_scale: f32,
    /// Its width and its edges, while it is drawn in columns.
    whole: Option<(f32, f32)>,
    hits: &'d mut Vec<(R, H)>,
}

impl<H: Clone> Pen<'_, '_, '_, H> {
    pub fn inner(&self) -> f32 {
        self.w - 2.0 * self.pad
    }

    /// Draws in the window's own coordinates, at the text size the person chose: for the
    /// controls an application had already, on the part of the widget it gave them.
    pub fn window(&mut self, draw: impl FnOnce(&mut Canvas, &mut Text)) {
        let own = theme::text_scale();
        theme::set_text_scale(self.text_scale);
        let text = &mut *self.text;
        let (z, (x, y)) = (1.0 / self.zoom, self.from);
        // Back to exactly one: pictures are then copied, not drawn again.
        let z = [z, z.next_up(), z.next_down()].into_iter().find(|z| self.zoom * z == 1.0).unwrap_or(z);
        zoomed(self.cv, (-x * z, -y * z), z, |cv| draw(cv, text));
        theme::set_text_scale(own);
    }

    /// What follows is drawn in column `i` of `n`, from `y`.
    pub fn column(&mut self, i: usize, n: usize, y: f32) {
        let (w, pad) = *self.whole.get_or_insert((self.w, self.pad));
        let each = (w - pad * (n + 1) as f32) / n as f32;
        self.pad = pad + i as f32 * (each + pad);
        self.w = each + 2.0 * self.pad;
        self.y = y;
    }

    /// The whole width again.
    pub fn whole(&mut self) {
        if let Some((w, pad)) = self.whole.take() {
            (self.w, self.pad) = (w, pad);
        }
    }

    pub fn hit(&mut self, r: R, name: &str, on: bool, h: H) {
        access::add(self.cv, r, || access::Info::button(name).on(on));
        self.hits.push((r, h));
    }

    /// Something that slides: the whole area moves it.
    pub fn hold(&mut self, r: R, name: &str, value: f32, h: H) {
        access::add(self.cv, r, || access::Info::new(access::Role::Slider, name).value(value));
        self.hits.push((r, h));
    }

    pub fn title(&mut self, s: &str, sub: &str) {
        let (x, w) = (self.pad, self.inner());
        let base = baseline(self.y, 23.0, 17.0);
        let room = if sub.is_empty() { 0.0 } else { self.text.width(sub, 15.0, Weight::Regular).min(w * 0.55) };
        self.text.draw_fit(self.cv, s, x, base, 17.0, Weight::Medium, self.skin.ink, w - room - if room > 0.0 { 10.0 } else { 0.0 });
        if room > 0.0 {
            let s = self.text.fit(sub, 15.0, Weight::Regular, room);
            self.text.draw_right(self.cv, &s, x + w, base, 15.0, Weight::Regular, self.skin.muted);
        }
        self.y += 27.0;
    }

    /// A large thin number or word, smaller when it does not fit.
    pub fn number(&mut self, s: &str) {
        let mut size = 40.0;
        while size > 20.0 && self.text.width(s, size, Weight::Light) > self.inner() {
            size -= 1.0;
        }
        self.text.draw_fit(self.cv, s, self.pad, baseline(self.y, 44.0, size), size, Weight::Light, self.skin.ink, self.inner());
        self.y += 46.0;
    }

    /// A small line at the foot, `right` left free.
    pub fn foot(&mut self, s: &str, right: f32) {
        self.text.draw_fit(self.cv, s, self.pad, baseline(self.h - self.pad - 18.0, 20.0, 15.0), 15.0, Weight::Regular, self.skin.muted, self.inner() - right);
    }

    /// Words on as many lines as there is room for.
    pub fn words(&mut self, s: &str, size: f32, low: f32) {
        let (step, mut v) = (size * 1.4, Vec::new());
        self.text.wrap(s, size, Weight::Regular, self.inner(), &mut v);
        let most = (((self.h - low - self.y) / step).floor() as usize).max(1);
        for (i, (a, b)) in v.iter().take(most).enumerate() {
            let base = baseline(self.y, step, size);
            if i + 1 == most && v.len() > most {
                self.text.draw_fit(self.cv, s[*a..].trim(), self.pad, base, size, Weight::Regular, self.skin.ink, self.inner());
            } else {
                self.text.draw(self.cv, s[*a..*b].trim_end(), self.pad, base, size, Weight::Regular, self.skin.ink);
            }
            self.y += step;
        }
    }

    /// One of a few choices, or something on or off.
    pub fn choice(&mut self, s: &str, sub: &str, on: bool, h: H) {
        let (r, x) = ((self.pad - 6.0, self.y, self.inner() + 12.0, 32.0), self.pad);
        let cy = self.y + 16.0;
        if on {
            fill_circle(self.cv, x + 10.0, cy, 10.0, self.skin.accent);
        } else {
            ring(self.cv, (x + 10.0, cy), 9.0, 0.0, 1.0, 2.0, self.skin.accent);
        }
        let base = baseline(self.y, 32.0, 17.0);
        let room = self.text.width(sub, 15.0, Weight::Regular);
        self.text.draw_fit(self.cv, s, x + 32.0, base, 17.0, Weight::Regular, self.skin.ink, self.inner() - 32.0 - room - 6.0);
        self.text.draw_right(self.cv, sub, x + self.inner(), base, 15.0, Weight::Regular, self.skin.muted);
        self.hit(r, s, on, h);
        self.y += 32.0;
    }

    /// Small words to touch, in rows; they end at the foot when `low`.
    pub fn chips(&mut self, v: &[(&str, bool, H)], low: bool) {
        let (gap, tall) = (7.0, 32.0);
        let mut rows: Vec<Vec<(usize, f32, f32)>> = vec![Vec::new()];
        let mut x = 0.0;
        for (i, c) in v.iter().enumerate() {
            let w = (self.text.width(c.0, 15.0, Weight::Regular) + 26.0).min(self.inner());
            if x > 0.0 && x + w > self.inner() {
                rows.push(Vec::new());
                x = 0.0;
            }
            rows.last_mut().unwrap().push((i, x, w));
            x += w + gap;
        }
        if low {
            self.y = self.y.max(self.h - self.pad - rows.len() as f32 * (tall + gap) + gap);
        }
        for row in rows {
            for (i, x, w) in row {
                let (s, on, h) = &v[i];
                let r = (self.pad + x, self.y, w, tall);
                fill_rrect(self.cv, r.0, r.1, r.2, r.3, 16.0, if *on { self.skin.accent } else { self.skin.line });
                let ink = if *on { self.skin.on } else { self.skin.ink };
                let s = self.text.fit(s, 15.0, Weight::Regular, w - 20.0);
                self.text.draw_center(self.cv, &s, r.0 + w / 2.0, baseline(r.1, tall, 15.0), 15.0, Weight::Regular, ink);
                self.hit(r, &s, *on, h.clone());
            }
            self.y += tall + gap;
        }
    }

    /// The one thing the widget does, at its foot on the right (or the left).
    pub fn button(&mut self, s: &str, right: bool, h: H) -> f32 {
        let w = self.text.width(s, 15.0, Weight::Medium) + 34.0;
        let x = if right { self.w - self.pad - w } else { self.pad };
        let y = self.h - self.pad - 34.0;
        fill_rrect(self.cv, x, y, w, 34.0, 17.0, self.skin.accent);
        self.text.draw(self.cv, s, x + 17.0, baseline(y, 34.0, 15.0), 15.0, Weight::Medium, self.skin.on);
        self.hit((x, y, w, 34.0), s, false, h);
        w
    }

    /// A round button at the foot on the right, with the middle of an icon.
    pub fn round(&mut self, mark: Mark, name: &str, h: H) {
        let r = 23.0;
        let (cx, cy) = (self.w - self.pad - r, self.h - self.pad - r);
        self.round_at((cx, cy), r, mark, name, h);
    }

    pub fn round_at(&mut self, (cx, cy): (f32, f32), r: f32, mark: Mark, name: &str, h: H) {
        fill_circle(self.cv, cx, cy, r, self.skin.accent);
        let (on, u) = (self.skin.on, r / 23.0);
        match mark {
            Mark::Record => fill_circle(self.cv, cx, cy, 9.0 * u, on),
            Mark::Stop => fill_rrect(self.cv, cx - 8.0 * u, cy - 8.0 * u, 16.0 * u, 16.0 * u, 4.0 * u, on),
            Mark::Pause => {
                fill_rrect(self.cv, cx - 7.0 * u, cy - 8.0 * u, 5.0 * u, 16.0 * u, 1.5 * u, on);
                fill_rrect(self.cv, cx + 2.0 * u, cy - 8.0 * u, 5.0 * u, 16.0 * u, 1.5 * u, on);
            }
            Mark::Play => {
                let mut b = PathBuilder::new();
                b.move_to(cx - 5.5 * u, cy - 8.5 * u);
                b.line_to(cx + 9.0 * u, cy);
                b.line_to(cx - 5.5 * u, cy + 8.5 * u);
                b.close();
                if let Some(p) = b.finish() {
                    self.cv.fill_path(&p, &crate::canvas::paint(on), crate::tiny_skia::FillRule::Winding, Transform::identity(), None);
                }
            }
            Mark::Icon(name) => {
                icon::draw(self.cv, name, cx, cy, 20.0 * u, on);
            }
        }
        self.hit((cx - r, cy - r, 2.0 * r, 2.0 * r), name, false, h);
    }

    /// A line to slide along, with its name and value over it.
    /// Left out where the widget has no room for all of it.
    pub fn slider(&mut self, s: &str, value: &str, part: f32, h: H) {
        if self.y + 38.0 > self.h {
            return;
        }
        let (x, w, y) = (self.pad, self.inner(), self.y);
        let base = baseline(y, 22.0, 16.0);
        self.text.draw_right(self.cv, value, x + w, base, 16.0, Weight::Regular, self.skin.muted);
        self.text.draw_fit(self.cv, s, x, base, 16.0, Weight::Regular, self.skin.ink, w - self.text.width(value, 16.0, Weight::Regular) - 8.0);
        fill_rrect(self.cv, x, y + 28.0, w, 6.0, 3.0, self.skin.line);
        fill_rrect(self.cv, x, y + 28.0, (w * part.clamp(0.0, 1.0)).max(6.0), 6.0, 3.0, self.skin.accent);
        self.hold((x, y, w, 44.0), s, part, h);
        self.y += 45.0;
    }

    /// Something to turn, `r` its size, with its name under it.
    pub fn knob(&mut self, (cx, cy): (f32, f32), r: f32, s: &str, part: f32, h: H) {
        let part = part.clamp(0.0, 1.0);
        ring(self.cv, (cx, cy), r, 0.625, 0.75, r * 0.2, self.skin.line);
        ring(self.cv, (cx, cy), r, 0.625, 0.75 * part, r * 0.2, self.skin.accent);
        let a = (0.625 + 0.75 * part - 0.25) * std::f32::consts::TAU;
        fill_circle(self.cv, cx + a.cos() * r * 0.5, cy + a.sin() * r * 0.5, r * 0.11, self.skin.ink);
        self.text.draw_center(self.cv, s, cx, baseline(cy + r + 2.0, 20.0, 14.0), 14.0, Weight::Regular, self.skin.muted);
        self.hold((cx - r * 1.3, cy - r * 1.2, r * 2.6, r * 2.4 + 20.0), s, part, h);
    }

    /// Bars of a sound, the newest on the right.
    pub fn bars(&mut self, r: R, v: &[f32], color: Color) {
        let n = ((r.2 / 7.0) as usize).max(1);
        let each = r.2 / n as f32;
        for i in 0..n {
            let l = (v.len() + i).checked_sub(n).and_then(|j| v.get(j)).copied().unwrap_or(0.0);
            let tall = (l.clamp(0.0, 1.0).sqrt() * r.3).max(3.0);
            fill_rrect(self.cv, r.0 + i as f32 * each, r.1 + (r.3 - tall) / 2.0, each - 3.0, tall, 1.6, color);
        }
    }
}

/// The middle of a round button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Play,
    Pause,
    Stop,
    Record,
    Icon(&'static str),
}

/// A part of a circle's line, from `start` turns (0 is up) on for `part`.
pub fn ring(cv: &mut Canvas, (cx, cy): (f32, f32), r: f32, start: f32, part: f32, wide: f32, color: Color) {
    if part <= 0.001 {
        return;
    }
    let n = (part * 72.0).ceil() as usize;
    let mut b = PathBuilder::new();
    for i in 0..=n {
        let a = (start + part * i as f32 / n as f32 - 0.25) * std::f32::consts::TAU;
        let p = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { b.move_to(p.0, p.1) } else { b.line_to(p.0, p.1) }
    }
    if part >= 0.999 {
        b.close();
    }
    if let Some(p) = b.finish() {
        let mut paint = Paint { anti_alias: true, ..Default::default() };
        paint.set_color(color);
        cv.stroke_path(&p, &paint, &Stroke { width: wide, line_cap: LineCap::Round, ..Default::default() }, Transform::identity(), None);
    }
}

fn unit(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn settle(x: f32) -> f32 {
    1.0 - (1.0 - unit(x)).powi(4)
}

fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

fn between(a: R, b: R, t: f32) -> R {
    let f = |a: f32, b: f32| a + (b - a) * t;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2), f(a.3, b.3))
}

struct Card<H> {
    tile: Tile,
    from: R,
    to: R,
    shown: bool,
    hits: Vec<(R, H)>,
}

enum Held<H> {
    /// An action, its area on the screen.
    Hit(H, R),
    /// The thread is pulled along.
    Along { x: f32, at: f32, moved: bool },
    /// On a widget where nothing else is.
    Card(&'static str, bool),
    Side(i32),
}

/// The board of an application and its thread.
pub struct Loom<H> {
    pub look: Look,
    /// Nothing moves by itself.
    pub still: bool,
    /// What sounds, for the dots.
    pub sound: Sound,
    w: f32,
    h: f32,
    k: f32,
    tall: bool,
    cards: Vec<Card<H>>,
    grown: Option<&'static str>,
    since: Option<Instant>,
    knots: Vec<Knot>,
    cur: usize,
    pos: f32,
    waves: f32,
    held: Option<Held<H>>,
    pointer: (f32, f32),
    wheel: f32,
    typed: String,
    dirty: Vec<R>,
    /// When it last asked which look is chosen.
    looked: Instant,
    /// How many quiet peaks in a row.
    quiet: u8,
}

impl<H: Clone + PartialEq> Loom<H> {
    pub fn new(look: Look) -> Loom<H> {
        crate::chrome::load_strings();
        Loom { look, still: false, sound: Sound::default(), w: 0.0, h: 0.0, k: 1.0, tall: false, cards: Vec::new(), grown: None, since: None, knots: Vec::new(), cur: 0, pos: 0.0, waves: 2.0, held: None, pointer: (-1.0, -1.0), wheel: 0.0, typed: String::new(), dirty: Vec::new(), looked: Instant::now(), quiet: 0 }
    }

    /// The widgets there are now. Those that stay go to their new place.
    pub fn set(&mut self, tiles: &[Tile]) {
        if self.cards.len() == tiles.len() && self.cards.iter().zip(tiles).all(|(c, t)| c.tile == *t) {
            return;
        }
        if self.grown.is_some_and(|g| !tiles.iter().any(|t| t.id == g && t.grow != Grow::Never)) {
            self.grown = None;
        }
        let now: Vec<(&str, R)> = self.cards.iter().filter(|c| c.shown).map(|c| (c.tile.id, self.at(c))).collect();
        self.cards = tiles
            .iter()
            .map(|t| {
                let from = now.iter().find(|n| n.0 == t.id).map(|n| n.1);
                Card { tile: *t, from: from.unwrap_or_default(), to: from.unwrap_or_default(), shown: from.is_some(), hits: Vec::new() }
            })
            .collect();
        self.lay(true);
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        if (w, h) != (self.w, self.h) {
            (self.w, self.h) = (w, h);
            self.tall = w < h * 0.9;
            self.k = if self.tall { (w / 600.0).min(h / 1100.0) } else { (w / 1140.0).min(h / 790.0) }.clamp(0.5, 1.8);
            self.lay(false);
        }
    }

    pub fn grown(&self) -> Option<&'static str> {
        self.grown
    }

    /// Makes a widget grow, or puts all back in place.
    pub fn grow(&mut self, id: Option<&str>) {
        let to = id.and_then(|id| self.cards.iter().find(|c| c.tile.id == id && c.tile.grow != Grow::Never)).map(|c| c.tile.id);
        if to != self.grown {
            self.freeze();
            self.grown = to;
            self.lay(true);
        }
    }

    /// The points of the thread and the one looked at.
    pub fn knots(&mut self, v: Vec<Knot>, cur: usize) {
        self.cur = cur.min(v.len().saturating_sub(1));
        self.knots = v;
        if self.still {
            self.pos = self.cur as f32;
        }
    }

    fn at(&self, c: &Card<H>) -> R {
        let u = self.since.map_or(1.0, |s| if self.still { 1.0 } else { settle(s.elapsed().as_secs_f32() / GROW) });
        between(c.from, c.to, u)
    }

    fn freeze(&mut self) {
        let v: Vec<R> = self.cards.iter().map(|c| self.at(c)).collect();
        self.cards.iter_mut().zip(v).for_each(|(c, r)| c.from = r);
    }

    /// The board's area: under the title, over the words and the thread.
    fn room(&self) -> R {
        let side = if self.tall { 24.0 } else { 51.0 } * self.k;
        (side, 86.0 * self.k, self.w - 2.0 * side, self.h - (86.0 + 132.0) * self.k)
    }

    fn cell(&self, p: Place) -> R {
        let (x, y, w, h) = self.room();
        let g = GAP * self.k;
        let (cw, rh) = ((w + g) / COLS, (h + g) / ROWS);
        // On whole pixels: what fills a widget ends where it does.
        let (x0, y0) = ((x + p[0] * cw).round(), (y + p[1] * rh).round());
        (x0, y0, (x + (p[0] + p[2]) * cw - g).round() - x0, (y + (p[1] + p[3]) * rh - g).round() - y0)
    }

    /// The places on a wide screen, as the application says them.
    fn wide(&self) -> Vec<Option<R>> {
        let of = |id: &str| -> Option<Place> {
            // A widget without a width is only there beside one that has grown.
            let Some(g) = self.grown else { return self.cards.iter().find(|c| c.tile.id == id).map(|c| c.tile.at).filter(|p| p[2] > 0.0) };
            match self.cards.iter().find(|c| c.tile.id == g)?.tile.grow {
                Grow::Places(v) => v.iter().find(|p| p.0 == id).map(|p| p.1),
                Grow::Beside(v) => {
                    let main = if v.is_empty() { [0.0, 0.0, COLS, ROWS] } else { [0.0, 0.0, COLS - 1.0, ROWS] };
                    let each = ROWS / v.len().max(1) as f32;
                    if id == g { Some(main) } else { v.iter().position(|b| *b == id).map(|i| [COLS - 1.0, i as f32 * each, 1.0, each]) }
                }
                Grow::Never => None,
            }
        };
        self.cards.iter().map(|c| of(c.tile.id).map(|p| self.cell(p))).collect()
    }

    /// On a phone: the thing worked on over the whole width, the tools two by two.
    fn narrow(&self) -> Vec<Option<R>> {
        let (x, y, w, h) = self.room();
        let g = GAP * self.k;
        let shown: Vec<bool> = self.wide().iter().map(Option::is_some).collect();
        let large = |c: &Card<H>| if let Some(g) = self.grown { c.tile.id == g } else { c.tile.main };
        let mains = self.cards.iter().zip(&shown).filter(|(c, s)| **s && large(c)).count().max(1) as f32;
        let tools = self.cards.iter().zip(&shown).filter(|(c, s)| **s && !large(c)).count();
        let rows = tools.div_ceil(2) as f32;
        let tall = (150.0 * self.k).min((h * 0.55 - g * rows) / rows.max(1.0));
        let main = (h - rows * (tall + g) - g * (mains - 1.0)) / mains;
        let (mut m, mut n) = (0.0, 0);
        self.cards
            .iter()
            .zip(&shown)
            .map(|(c, s)| {
                if !s {
                    return None;
                }
                Some(if large(c) {
                    m += 1.0;
                    (x, y + (m - 1.0) * (main + g), w, main)
                } else {
                    n += 1;
                    let (col, row) = ((n - 1) % 2, (n - 1) / 2);
                    let alone = n == tools && col == 0;
                    let half = (w - g) / 2.0;
                    (x + col as f32 * (half + g), y + mains * (main + g) + row as f32 * (tall + g), if alone { w } else { half }, tall)
                })
            })
            .collect()
    }

    fn lay(&mut self, moves: bool) {
        if self.w < 1.0 {
            return;
        }
        let places = if self.tall { self.narrow() } else { self.wide() };
        let drop = 40.0 * self.k;
        for (c, p) in self.cards.iter_mut().zip(places) {
            match p {
                Some(r) => {
                    if !c.shown || !moves {
                        c.from = if moves { (r.0, r.1 + drop, r.2, r.3) } else { r };
                    }
                    c.to = r;
                }
                None => c.hits.clear(),
            }
            c.shown = p.is_some();
        }
        self.since = moves.then(Instant::now);
    }

    // Time.

    /// The peak of what sounds (0 to 1), some thirty times a second: the thread moves with
    /// it, and rests when it is quiet for a while.
    pub fn hear(&mut self, peak: f32) {
        let p = (peak.clamp(0.0, 1.0).sqrt() * 110.0) as i8;
        self.quiet = if p < 12 { self.quiet.saturating_add(1) } else { 0 };
        if self.quiet > 15 {
            return self.sound.end();
        }
        // As many points as the thread shows in the time between two peaks.
        let wave: Vec<i8> = (0..18).map(|i| if i % 2 == 0 { p } else { -p }).collect();
        self.sound.hear(&wave, true);
    }

    /// It moves by itself: frames follow the display.
    pub fn moving(&self) -> bool {
        self.since.is_some() || self.sound.moving() || (self.pos - self.cur as f32).abs() > 0.001 || matches!(self.held, Some(Held::Along { .. }))
    }

    /// The widgets are on their way.
    pub fn growing(&self) -> bool {
        self.since.is_some()
    }

    /// Goes on by `dt` seconds; whether something changed on the screen.
    pub fn tick(&mut self, dt: f32) -> bool {
        let was = self.moving();
        let dt = dt.min(0.1);
        self.sound.tick(dt);
        if !self.still {
            self.waves += dt * (1.1 + self.sound.height() * 3.0);
        }
        if !matches!(self.held, Some(Held::Along { .. })) {
            let d = self.cur as f32 - self.pos;
            self.pos = if self.still || d.abs() < 0.002 { self.cur as f32 } else { self.pos + d * (1.0 - 0.84f32.powf(dt * 60.0)) };
        }
        if self.since.is_some_and(|s| self.still || s.elapsed().as_secs_f32() >= GROW) {
            self.since = None;
        }
        was
    }

    /// The part of the screen with the thread, for what moves only there.
    pub fn thread_area(&self) -> R {
        let y = self.h - 100.0 * self.k;
        (0.0, y, self.w, self.h - y)
    }

    /// The part of the screen with the words over the thread.
    pub fn say_area(&self) -> R {
        (0.0, self.h - 134.0 * self.k, self.w, 46.0 * self.k)
    }

    /// The action at a place of the window: for the wheel and the right button.
    pub fn under(&self, x: f32, y: f32) -> Option<H> {
        self.found(x, y).map(|f| f.0)
    }

    /// Where a widget stands, when it shows.
    pub fn area(&self, id: &str) -> Option<R> {
        self.cards.iter().find(|c| c.tile.id == id && c.shown).map(|c| c.to)
    }

    /// What a widget has under its first `head` units, inside its edges, in the window:
    /// for controls that are drawn there as they are ([`Pen::window`]).
    pub fn body(&self, id: &str, head: f32) -> Option<R> {
        let c = self.cards.iter().find(|c| c.tile.id == id && c.shown)?;
        let (s, r) = (self.scale(&c.tile), c.to);
        let pad = 18.0 * s;
        Some((r.0 + pad, r.1 + head * s, r.2 - 2.0 * pad, r.3 - head * s - pad * 0.8))
    }

    // Hands.

    fn mid(&self) -> f32 {
        self.h - 48.0 * self.k
    }

    fn sides(&self) -> f32 {
        (if self.tall { 16.0 } else { 40.0 }) * self.k
    }

    fn part(r: R, x: f32, y: f32) -> (f32, f32) {
        ((x - r.0) / r.2.max(1.0), (y - r.1) / r.3.max(1.0))
    }

    /// The scale of a widget's drawing.
    fn scale(&self, t: &Tile) -> f32 {
        let full = if let Some(g) = self.grown { t.id == g } else { t.main };
        if full { self.k } else { (self.k * TOOL).max(READABLE.min(self.k.max(READABLE))) }
    }

    fn found(&self, x: f32, y: f32) -> Option<(H, R)> {
        let c = self.cards.iter().rev().find(|c| c.shown && inside(c.to, x, y))?;
        let s = self.scale(&c.tile);
        let (px, py) = ((x - c.to.0) / s, (y - c.to.1) / s);
        // What was drawn last lies on top.
        c.hits.iter().rev().find(|h| inside(h.0, px, py)).map(|(r, h)| (h.clone(), (c.to.0 + r.0 * s, c.to.1 + r.1 * s, r.2 * s, r.3 * s)))
    }

    fn near(&self, x: f32, y: f32) -> Option<usize> {
        if y < self.mid() - 30.0 * self.k {
            return None;
        }
        let i = self.pos + (x - self.w / 2.0) / (STEP * self.k);
        let n = i.round();
        (n >= 0.0 && (n as usize) < self.knots.len() && (i - n).abs() < 0.42).then_some(n as usize)
    }

    fn by(&self, d: i32) -> Option<usize> {
        let to = self.cur as i32 + d;
        (to >= 0 && (to as usize) < self.knots.len()).then_some(to as usize)
    }

    /// Something is held here: what the pointer does belongs to the board.
    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// What to paint again after [`Loom::pointer`] or [`Loom::key`].
    pub fn dirty(&mut self) -> Vec<R> {
        std::mem::take(&mut self.dirty)
    }

    /// The side the pointer lights up.
    fn lit(&self) -> i32 {
        let (x, y) = self.pointer;
        if x < 0.0 || y > self.mid() - 40.0 * self.k { 0 } else if x < self.sides() { -1 } else if x > self.w - self.sides() { 1 } else { 0 }
    }

    /// What the pointer or a finger did; the caller paints [`Loom::dirty`] again.
    pub fn pointer(&mut self, ev: &Pointer) -> Option<Out<H>> {
        let (lit, grown) = (self.lit(), self.grown);
        let out = self.touch(ev);
        // Another look may have been chosen on the thread meanwhile.
        if self.looked.elapsed().as_secs() >= 1 {
            self.looked = Instant::now();
            let look = Look::load();
            if look != self.look {
                self.look = look;
                look.dress(HUE.load(std::sync::atomic::Ordering::Relaxed));
                self.dirty.push((0.0, 0.0, self.w, self.h));
            }
        }
        let whole = (0.0, 0.0, self.w, self.h);
        if grown != self.grown || matches!(out, Some(Out::Go(_) | Out::Press(..) | Out::Drag(_, _, true))) {
            self.dirty.push(whole);
        }
        if lit != self.lit() {
            let s = self.sides() + 1.0;
            self.dirty.extend([(0.0, 0.0, s, self.h), (self.w - s, 0.0, s, self.h)]);
        }
        match &self.held {
            Some(Held::Hit(_, r)) => {
                let at = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                self.dirty.extend(self.cards.iter().find(|c| c.shown && inside(c.to, at.0, at.1)).map(|c| c.to));
            }
            Some(Held::Along { .. }) => self.dirty.push(self.thread_area()),
            _ => {}
        }
        out
    }

    fn touch(&mut self, ev: &Pointer) -> Option<Out<H>> {
        match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let (k, most) = (self.k, self.knots.len().saturating_sub(1) as f32);
                match &mut self.held {
                    Some(Held::Hit(h, r)) => return Some(Out::Drag(h.clone(), Self::part(*r, x, y), false)),
                    Some(Held::Along { x: x0, at, moved }) => {
                        *moved |= (x - *x0).abs() > 6.0 * k;
                        if *moved {
                            self.pos = (*at - (x - *x0) / (STEP * k)).clamp(0.0, most);
                        }
                    }
                    _ => {}
                }
                None
            }
            Pointer::Leave => {
                self.pointer = (-1.0, -1.0);
                None
            }
            Pointer::Press { button, x, y } if button == BTN_LEFT => {
                self.pointer = (x, y);
                if let Some((h, r)) = self.found(x, y) {
                    self.held = Some(Held::Hit(h.clone(), r));
                    return Some(Out::Press(h, Self::part(r, x, y)));
                }
                let card = self.cards.iter().find(|c| c.shown && inside(c.to, x, y));
                self.held = Some(if let Some(c) = card {
                    let head = y < c.to.1 + 46.0 * self.scale(&c.tile);
                    Held::Card(c.tile.id, head)
                } else if y > self.mid() - 40.0 * self.k {
                    Held::Along { x, at: self.pos, moved: false }
                } else if x < self.sides() {
                    Held::Side(-1)
                } else if x > self.w - self.sides() {
                    Held::Side(1)
                } else {
                    Held::Side(0)
                });
                None
            }
            Pointer::Release { button, x, y } if button == BTN_LEFT => match self.held.take()? {
                Held::Hit(h, r) => Some(Out::Drag(h, Self::part(r, x, y), true)),
                Held::Along { moved: true, .. } => Some(Out::Go((self.pos.round().max(0.0) as usize).min(self.knots.len().checked_sub(1)?))),
                Held::Along { .. } => self.near(x, y).map(Out::Go),
                Held::Card(id, head) => {
                    if self.grown == Some(id) {
                        if head {
                            self.grow(None);
                        }
                    } else if inside(self.area(id)?, x, y) {
                        self.grow(Some(id));
                    }
                    None
                }
                Held::Side(0) => {
                    self.grow(None);
                    None
                }
                Held::Side(d) => self.by(d).map(Out::Go),
            },
            Pointer::Scroll { dy } if self.pointer.1 > self.mid() - 60.0 * self.k => {
                self.wheel += dy;
                if self.wheel.abs() < 40.0 {
                    return None;
                }
                let d = if self.wheel > 0.0 { 1 } else { -1 };
                self.wheel = 0.0;
                self.by(d).map(Out::Go)
            }
            _ => None,
        }
    }

    /// Words are being written: every key is theirs.
    pub fn writing(&self) -> bool {
        !self.typed.is_empty()
    }

    /// A key for the board: Esc puts back what has grown, the arrows go along the
    /// thread, letters are words for the assistant. `Err`: it is not for the board. An
    /// application with keys of its own takes them first, unless it is [`Loom::writing`].
    pub fn key(&mut self, k: &crate::Key) -> Result<Option<Out<H>>, ()> {
        let grown = self.grown;
        let out = self.typing(k);
        self.dirty.push(if grown != self.grown || matches!(out, Ok(Some(_))) { (0.0, 0.0, self.w, self.h) } else { self.say_area() });
        out
    }

    fn typing(&mut self, k: &crate::Key) -> Result<Option<Out<H>>, ()> {
        use crate::keys::code;
        if self.writing() {
            match k.code {
                code::ESC => self.typed.clear(),
                code::BACKSPACE => {
                    self.typed.pop();
                }
                code::ENTER => return Ok(Some(Out::Say(std::mem::take(&mut self.typed).trim().to_string()))),
                _ if k.alt => return Err(()),
                _ => self.typed.extend(k.text()),
            }
            return Ok(None);
        }
        match k.code {
            code::ESC if self.grown.is_some() => {
                self.grow(None);
                Ok(None)
            }
            code::LEFT => Ok(self.by(-1).map(Out::Go)),
            code::RIGHT => Ok(self.by(1).map(Out::Go)),
            _ => match k.text().filter(|c| !k.alt && !c.is_whitespace()) {
                Some(c) => {
                    self.typed.push(c);
                    Ok(None)
                }
                None => Err(()),
            },
        }
    }

    // Drawing.

    /// Paints it all: `title` at the top, `say` over the thread (empty: that one may
    /// speak or write), the inside of each widget by `draw`.
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, title: &str, say: &str, mut draw: impl FnMut(&str, &mut Pen<H>)) {
        let text_scale = theme::text_scale();
        let _own = theme::unscaled();
        let k = self.k;
        cv.fill(self.look.ground());
        let (x, top, wide, _) = self.room();
        if cv.visible(0.0, 0.0, self.w, top) {
            text.draw_fit(cv, title, x, baseline(20.0 * k, 47.0 * k, 36.0 * k), 36.0 * k, Weight::Regular, self.look.ink(), wide);
        }
        for i in 0..self.cards.len() {
            let c = &self.cards[i];
            if !c.shown {
                continue;
            }
            let (r, to, tile, s) = (self.at(c), c.to, c.tile, self.scale(&c.tile));
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let skin = Skin::of(tile.hue, tile.filled && !(tile.calm && self.grown == Some(tile.id)), self.look);
            let round = RADIUS * k;
            fill_rrect(cv, r.0, r.1, r.2, r.3, round, skin.ground);
            // The inside has its last size from the start: it is uncovered while it grows.
            let (mut hits, mut drawn) = (Vec::new(), false);
            let (look, big) = (self.look, self.grown == Some(tile.id));
            clipped(cv, r, |cv| {
                drawn = true;
                zoomed(cv, (r.0, r.1), s, |cv| {
                    let pad = if s < k { 17.0 } else { 20.0 };
                    let mut pen = Pen { cv, text: &mut *text, w: to.2 / s, h: to.3 / s, skin, look, big, pad, y: pad * 0.75, from: (to.0, to.1), zoom: s, text_scale, whole: None, hits: &mut hits };
                    draw(tile.id, &mut pen);
                });
            });
            corners(cv, r, round, self.look.ground());
            if drawn {
                self.cards[i].hits = hits;
            }
        }
        self.paint_thread(cv, text);
        let (size, base) = (23.0 * k, baseline(self.h - 128.0 * k, 34.0 * k, 23.0 * k));
        if self.writing() {
            // Long words lose their start while they are written.
            let mut s = self.typed.as_str();
            while text.width(s, size, Weight::Light) > self.w * 0.8 {
                s = &s[s.chars().next().map_or(s.len(), char::len_utf8)..];
            }
            text.draw_center(cv, s, self.w / 2.0, base, size, Weight::Light, self.look.ink());
            let half = text.width(s, size, Weight::Light) / 2.0;
            fill_rrect(cv, self.w / 2.0 + half + 2.0 * k, base - size * 0.78, 1.5 * k, size * 0.95, 0.75 * k, self.look.tone(light()));
        } else {
            let (s, color) = if say.is_empty() { (crate::i18n::t("lite.loom.hint"), self.look.quiet()) } else { (say, self.look.ink()) };
            // A long sentence is smaller rather than cut.
            let size = size * (self.w * 0.8 / text.width(s, size, Weight::Light).max(1.0)).clamp(0.65, 1.0);
            let s = text.fit(s, size, Weight::Light, self.w * 0.8);
            text.draw_center(cv, &s, self.w / 2.0, base, size, Weight::Light, color);
        }
        self.paint_sides(cv);
    }

    fn paint_sides(&self, cv: &mut Canvas) {
        let (x, y) = self.pointer;
        let side = self.sides();
        if x < 0.0 || y > self.mid() - 40.0 * self.k || (x >= side && x <= self.w - side) {
            return;
        }
        let left = x < side;
        if self.by(if left { -1 } else { 1 }).is_none() {
            return;
        }
        for i in 0..24 {
            let each = side / 24.0;
            let at = if left { i as f32 * each } else { self.w - (i + 1) as f32 * each };
            fill_rect(cv, at, 0.0, each, self.h, fade(light(), 0.25 * (1.0 - i as f32 / 24.0)));
        }
    }

    fn paint_thread(&self, cv: &mut Canvas, text: &mut Text) {
        let (k, mid, cx) = (self.k, self.mid(), self.w / 2.0);
        let half = cx / k + 10.0;
        let base = self.look.tone(light());
        let gone = self.pos * STEP;
        let mut z = ((-half + gone) / PITCH).ceil();
        while z * PITCH - gone < half {
            let x = z * PITCH - gone;
            let near = ((x + gone) / STEP).round().clamp(0.0, self.knots.len().max(1) as f32 - 1.0);
            let knot = self.knots.get(near as usize);
            let d = x + gone - near * STEP;
            let on = knot.is_some() && near as usize == self.cur;
            let hot = if knot.is_some() { (-(d * d) / if on { 420.0 } else { 150.0 }).exp() } else { 0.0 };
            let color = knot.filter(|_| hot > 0.25).map_or(base, |n| self.look.tone(hex(n.hue)));
            let edge = unit((half - x.abs()) / 90.0);
            let reach = self.sound.reach(x.abs(), PITCH);
            let calm = 1.0 - 0.8 * self.sound.height();
            for row in 0..9 {
                let y = row as f32 - 4.0;
                let wave = (z * 0.42 - self.waves).sin() * 0.45 + (z * 0.19 + self.waves * 0.6).sin() * 1.0;
                let lit = unit(1.0 - (y - wave).abs() / 1.5);
                let warm = hot * (1.0 - y.abs() / if on { 5.0 } else { 2.6 });
                let quiet = lit.max(warm).max(0.0) * calm;
                let heard = Sound::lit(y, 4.4, reach).max(self.sound.rest(y));
                let v = quiet.max(heard);
                let alpha = unit(0.05 + v * if x < 4.0 { 0.85 } else { 0.6 }) * edge;
                let (px, py) = (cx + x * k, mid + y * PITCH * k);
                if alpha > 0.02 && cv.visible(px - 4.0, py - 4.0, 8.0, 8.0) {
                    crate::thread::dot(cv, px, py, (0.85 + v * 1.45) * k, color, alpha);
                }
            }
            z += 1.0;
        }
        for (i, n) in self.knots.iter().enumerate() {
            let x = cx + (i as f32 - self.pos) * STEP * k;
            if x < 40.0 * k || x > self.w - 40.0 * k {
                continue;
            }
            let on = i == self.cur;
            let (w, c) = if on { (Weight::Medium, self.look.ink()) } else { (Weight::Regular, self.look.muted()) };
            let s = text.fit(&n.name, 14.0 * k, w, 170.0 * k);
            text.draw_center(cv, &s, x, baseline(mid + 20.0 * k, 24.0 * k, 14.0 * k), 14.0 * k, w, c);
            access::add(cv, (x - 60.0 * k, mid - 34.0 * k, 120.0 * k, 78.0 * k), || access::Info::button(&n.name).on(on));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiny_skia::Pixmap;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Hit {
        Play,
        Level,
    }

    const TILES: [Tile; 4] = [
        Tile::main("film", [0.0, 0.0, 4.0, 3.0], BLUE).grows(Grow::Beside(&[])),
        Tile::tool("play", [4.0, 0.0, 1.0, 1.0], TEAL).filled(),
        Tile::tool("mix", [4.0, 1.0, 1.0, 3.0], AMBER).grows(Grow::Beside(&["play", "film"])),
        Tile::tool("line", [0.0, 3.0, 4.0, 1.0], PINK),
    ];

    fn loom(w: f32, h: f32) -> Loom<Hit> {
        let mut l = Loom::new(Look::Color);
        l.still = true;
        l.set(&TILES);
        l.resize(w, h);
        l.knots(["One", "Two", "Three"].map(|n| Knot { name: n.into(), hue: TEAL }).to_vec(), 1);
        paint(&mut l);
        l
    }

    fn paint(l: &mut Loom<Hit>) {
        let (w, h) = (l.w as u32, l.h as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, w, h);
        l.paint(&mut cv, &mut Text::new(), "A film", "Say it", |id, p| {
            p.title(id, "");
            match id {
                "play" => p.round(Mark::Play, "Play", Hit::Play),
                "mix" => p.slider("Level", "50%", 0.5, Hit::Level),
                _ => {}
            }
        });
    }

    fn press(l: &mut Loom<Hit>, x: f32, y: f32) -> (Option<Out<Hit>>, Option<Out<Hit>>) {
        let a = l.pointer(&Pointer::Press { button: BTN_LEFT, x, y });
        let b = l.pointer(&Pointer::Release { button: BTN_LEFT, x, y });
        paint(l);
        (a, b)
    }

    #[test]
    fn a_touch_is_an_action_or_makes_the_widget_grow() {
        let mut l = loom(1140.0, 790.0);
        let r = l.area("play").unwrap();
        let (cx, cy) = (r.0 + r.2 - 30.0, r.1 + r.3 - 30.0);
        assert!(matches!(press(&mut l, cx, cy).0, Some(Out::Press(Hit::Play, _))));
        assert_eq!(l.grown(), None);
        // On its title: it grows, only what it needs stays.
        let r = l.area("mix").unwrap();
        press(&mut l, r.0 + 30.0, r.1 + 20.0);
        assert_eq!(l.grown(), Some("mix"));
        assert!(l.area("line").is_none() && l.area("film").is_some());
        assert!(l.area("mix").unwrap().2 > 4.0 * r.2 - 1.0);
        // Its title again puts it back.
        let r = l.area("mix").unwrap();
        press(&mut l, r.0 + 60.0, r.1 + 20.0);
        assert_eq!(l.grown(), None);
        assert!(l.area("line").is_some());
    }

    #[test]
    fn a_slider_follows_the_finger() {
        let mut l = loom(1140.0, 790.0);
        let r = l.area("mix").unwrap();
        let y = r.1 + 50.0;
        let Some(Out::Press(Hit::Level, a)) = l.pointer(&Pointer::Press { button: BTN_LEFT, x: r.0 + r.2 / 2.0, y }) else { panic!() };
        assert!((a.0 - 0.5).abs() < 0.02);
        let Some(Out::Drag(Hit::Level, b, false)) = l.pointer(&Pointer::Motion { x: r.0 + r.2 + 90.0, y }) else { panic!() };
        assert!(b.0 > 1.0);
        assert!(matches!(l.pointer(&Pointer::Release { button: BTN_LEFT, x: 0.0, y }), Some(Out::Drag(Hit::Level, _, true))));
    }

    #[test]
    fn the_sides_and_the_points_go_along_the_thread() {
        let mut l = loom(1140.0, 790.0);
        assert_eq!(press(&mut l, 5.0, 300.0).1, Some(Out::Go(0)));
        assert_eq!(press(&mut l, 1135.0, 300.0).1, Some(Out::Go(2)));
        assert_eq!(press(&mut l, 570.0 + STEP, 742.0).1, Some(Out::Go(2)));
        l.knots(l.knots.clone(), 0);
        assert_eq!(press(&mut l, 5.0, 300.0).1, None);
    }

    #[test]
    fn every_widget_has_room_on_every_screen() {
        for (w, h) in [(1140.0, 790.0), (1024.0, 600.0), (1366.0, 768.0), (2560.0, 1440.0), (390.0, 844.0), (800.0, 1280.0)] {
            let mut l = loom(w, h);
            for grown in [None, Some("mix"), Some("film")] {
                l.grow(grown);
                paint(&mut l);
                let v: Vec<R> = TILES.iter().filter_map(|t| l.area(t.id)).collect();
                assert_eq!(v.len(), match grown { None => 4, Some("mix") => 3, _ => 1 });
                for (i, a) in v.iter().enumerate() {
                    assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= w + 0.5 && a.1 + a.3 <= h - 100.0 * l.k, "{w}x{h} {grown:?} {a:?}");
                    assert!(a.2 > 90.0 && a.3 > 50.0, "{w}x{h} {grown:?} {a:?}");
                    assert!(v[..i].iter().all(|b| a.0 + a.2 <= b.0 + 0.5 || b.0 + b.2 <= a.0 + 0.5 || a.1 + a.3 <= b.1 + 0.5 || b.1 + b.3 <= a.1 + 0.5), "{w}x{h} {grown:?} overlap");
                }
            }
        }
    }
}
