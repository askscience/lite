//! An application over its own thread (experimental session, docs/boards.md): the thing
//! worked on has the whole window. Its tools come beside what is touched, as small widgets,
//! and go again; one that is touched grows. What waits for a decision stands in its place in
//! the work itself, in fog ([`Fog`]): near it the proposal shows, kept it becomes part of the
//! work. The thread of the changes is a thin line with the hour at the bottom, and rises
//! when the pointer comes to it.
//!
//! The application keeps its state and its actions: it says which widgets there are
//! ([`Tile`]), draws each with a [`Pen`], and gets back its own actions (`H`) when they
//! are touched ([`Out`]).

use std::time::Instant;

use crate::app::{Pointer, BTN_LEFT};
use crate::canvas::{clipped, corners, fill_circle, fill_rect, fill_rrect, shade_down, soft_shadow, zoomed};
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
/// Around the work, and the strip of the thread at rest and risen.
const EDGE: f32 = 9.0;
const REST: f32 = 28.0;
const RISEN: f32 = 134.0;
/// A place of the grid as a widget beside something.
const CELL: (f32, f32) = (206.0, 140.0);
/// How long a decision can be taken back, in seconds.
const BACK: f32 = 5.0;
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

/// What the assistant is called: the name the user gave it in Settings (docs/ai.md), or its own.
pub fn assistant() -> String {
    let file = crate::theme::config_dir().join("ai.json");
    let set = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    set.as_ref().and_then(|v| v["name"].as_str()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Laura").to_string()
}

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
    /// A tool that is there without being asked for.
    pub stays: bool,
    pub grow: Grow,
}

impl Tile {
    pub const fn tool(id: &'static str, at: Place, hue: u32) -> Tile {
        Tile { id, at, hue, filled: false, calm: false, main: false, stays: false, grow: Grow::Never }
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

    pub const fn stays(self) -> Tile {
        Tile { stays: true, ..self }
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

/// Something in the work that waits for a decision.
#[derive(Clone, Debug, PartialEq)]
pub struct Fog<H> {
    /// Names it among the others, and in what comes back.
    pub id: u32,
    /// Where it is, in the window: the application paints it there as if it were decided.
    pub at: Vec<R>,
    /// The ground it stands on.
    pub ground: Color,
    pub hue: u32,
    /// What there is to decide, and what can be done. Nothing: it has been, for a moment.
    pub say: String,
    pub ways: Vec<(String, H)>,
    /// The question stands on the thing itself, at its foot (a picture).
    pub inside: bool,
}

/// What is known of one while it shows.
struct Cloud<H> {
    fog: Fog<H>,
    /// 1 in the fog, 0 clear.
    x: f32,
    /// The question and what can be touched on it.
    card: R,
    hits: Vec<(R, H)>,
    /// Decided: when, and whether it was kept.
    done: Option<(Instant, bool)>,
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
    /// The name of the document was touched, or another one beside it (from 1).
    Other(usize),
    /// All the tools are wanted: [`Loom::everything`] shows them.
    All,
    /// The entry with this number of what [`Loom::everything`] got.
    Run(u32),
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

    /// Small tools in rows, as many as they need: what each does, its picture, its name,
    /// whether it is on and whether it can do nothing now.
    pub fn tools(&mut self, v: Vec<(H, &'static str, impl AsRef<str>, bool, bool)>) {
        let own = self.skin;
        let each = 40.0;
        let cols = ((self.inner() + 8.0) / each).floor().max(1.0) as usize;
        for (i, (h, name, label, on, off)) in v.into_iter().enumerate() {
            let at = (self.pad + 16.0 + (i % cols) as f32 * each, self.y + 22.0 + (i / cols) as f32 * each);
            if off {
                crate::icon::draw(self.cv, name, at.0, at.1, 18.0, fade(own.ink, 0.3));
                continue;
            }
            if !on {
                (self.skin.accent, self.skin.on) = (own.line, own.ink);
            }
            self.round_at(at, 16.0, Mark::Icon(name), label.as_ref(), h);
            self.skin = own;
        }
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
    /// Beside everything.
    Off,
    Other(usize),
    /// The dots beside the name; the sheet of all the tools.
    Dots,
    Sheet,
}

/// Hours, minutes and seconds here.
fn clock() -> (i32, i32, i32) {
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as libc::time_t);
    // SAFETY: both point to values of this frame.
    unsafe { libc::localtime_r(&now, &mut t) };
    (t.tm_hour, t.tm_min, t.tm_sec)
}

/// One grain: its place, where it is drawn to, what it shows.
struct Grain {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    size: f32,
    alpha: f32,
    color: Color,
}

/// A number from 0 to 1 that is always the same for the same place.
fn chance(a: i32, b: i32, c: u32) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x9e37_79b1) ^ (b as u32).wrapping_mul(0x85eb_ca77) ^ c.wrapping_mul(0xc2b2_ae3d);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// The grains of what is painted in `r` on `ground`: in its own colours where it has some
/// (a picture, a clip), in `tone` where it is only ink. Of a picture all of it counts.
fn grains(cv: &mut Canvas, r: R, ground: Color, tone: Color, k: f32, picture: bool) -> Vec<Grain> {
    let (s, (ox, oy)) = (cv.scale(), cv.origin());
    let (pw, ph) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let g = [ground.red(), ground.green(), ground.blue()].map(|v| v * 255.0);
    let step = if picture { 8.5 } else { 5.5 } * k;
    // The same grains whatever part is painted: they stand on a grid of the area's own.
    let (nx, ny) = ((r.2 / step) as i32, (r.3 / step) as i32);
    let data = cv.data_mut();
    let mut v = Vec::new();
    for j in 0..=ny {
        for i in 0..=nx {
            let (a, b) = (chance(i, j, 1), chance(i, j, 2));
            let (x, y) = (r.0 + (i as f32 + a) * step, r.1 + (j as f32 + b) * step);
            if x >= r.0 + r.2 || y >= r.1 + r.3 {
                continue;
            }
            // The strongest of a few points around: a thin letter is not missed.
            let mut best = (0.0f32, [0.0f32; 3]);
            let reach = if picture { 1 } else { 3 };
            for (dx, dy) in [(0.0, 0.0), (0.35, 0.0), (-0.35, 0.0), (0.0, 0.35), (0.0, -0.35)].into_iter().take(reach * 2 - 1) {
                let (px, py) = (((x + dx * step) * s) as i32 - ox, ((y + dy * step) * s) as i32 - oy);
                if px < 0 || py < 0 || px >= pw || py >= ph {
                    continue;
                }
                let at = (py * pw + px) as usize * 4;
                let c = [0, 1, 2].map(|n| f32::from(data[at + n]));
                let far = c.iter().zip(g).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                if far > best.0 {
                    best = (far, c);
                }
            }
            if best.0 < 26.0 && !picture {
                continue;
            }
            let c = best.1;
            let plain = c.iter().copied().fold(0.0f32, f32::max) - c.iter().copied().fold(255.0f32, f32::min) < 34.0;
            // What is as dark as the ground is seen by the color of the question.
            let own = rgba(c[0] as u8, c[1] as u8, c[2] as u8, 1.0);
            let color = if !picture { if plain { tone } else { own } } else if best.0 < 60.0 { crate::color::mix(own, tone, 0.45) } else { own };
            // Most stay close, a few go far.
            let (turn, far) = (chance(i, j, 3) * std::f32::consts::TAU, chance(i, j, 4).powi(3) * 22.0 + 1.5);
            let far = if picture { far * 0.25 } else { far };
            v.push(Grain { x, y, dx: turn.cos() * far, dy: turn.sin() * far, size: 0.75 + chance(i, j, 5) * if picture { 1.9 } else { 1.0 }, alpha: 0.35 + 0.65 * chance(i, j, 6), color });
        }
    }
    v
}

/// Where widgets of these sizes stand beside `r`, all in `room`: in a column on its right or
/// its left, else in a row under or over it, else over its far end.
fn around(r: R, tools: &[(usize, (f32, f32))], room: R, g: f32) -> Vec<(usize, R)> {
    let wide = tools.iter().fold(0.0f32, |a, t| a.max(t.1 .0));
    let tall = tools.iter().map(|t| t.1 .1 + g).sum::<f32>() - g;
    let row = tools.iter().map(|t| t.1 .0 + g).sum::<f32>() - g;
    let high = tools.iter().fold(0.0f32, |a, t| a.max(t.1 .1));
    let (right, low) = (room.0 + room.2 - g, room.1 + room.3 - g);
    let column = |x: f32| {
        let mut y = (r.1 + r.3 / 2.0 - tall / 2.0).min(low - tall).max(room.1 + g);
        tools.iter().map(|(i, s)| { let at = (x, y, s.0, s.1); y += s.1 + g; (*i, at) }).collect::<Vec<_>>()
    };
    let line = |y: f32| {
        let mut x = r.0.min(right - row).max(room.0 + g);
        tools.iter().map(|(i, s)| { let at = (x, y, s.0, s.1); x += s.0 + g; (*i, at) }).collect::<Vec<_>>()
    };
    let fits = tall <= room.3 - 2.0 * g;
    if fits && r.0 + r.2 + g + wide <= right {
        column(r.0 + r.2 + g)
    } else if fits && r.0 - g - wide >= room.0 + g {
        column(r.0 - g - wide)
    } else if row <= room.2 - 2.0 * g && r.1 + r.3 + g + high <= low {
        line(r.1 + r.3 + g)
    } else if row <= room.2 - 2.0 * g && r.1 - g - high >= room.1 + g {
        line(r.1 - g - high)
    } else if fits {
        column(right - wide)
    } else {
        // In columns from the right, each as high as there is room for.
        let (mut x, mut y, mut of) = (right, room.1 + g, 0.0f32);
        tools
            .iter()
            .map(|(i, s)| {
                if y > room.1 + g && y + s.1 > low {
                    (x, y, of) = (x - of - g, room.1 + g, 0.0);
                }
                let at = ((x - s.0).max(room.0 + g), y, s.0, s.1);
                (y, of) = (y + s.1 + g, of.max(s.0));
                (*i, at)
            })
            .collect()
    }
}

/// The board of an application and its thread.
pub struct Loom<H> {
    pub look: Look,
    /// The work is on paper, light in every look: what lies on it has a light shadow.
    pub paper: bool,
    /// Nothing moves by itself.
    pub still: bool,
    /// The application gives all its tools when asked ([`Out::All`]).
    has_all: bool,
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
    /// What was touched and the tools that stand beside it.
    beside: Option<(R, Vec<&'static str>)>,
    /// How far the thread has risen, and whether it goes up.
    rise: f32,
    up: bool,
    clouds: Vec<Cloud<H>>,
    /// What waits has moved or gone: its question, that stood outside it, is painted away.
    moved: bool,
    /// The document and the others, over the thread when it has risen.
    others: Vec<String>,
    named: Vec<R>,
    /// The mark of all the tools beside the names, and their sheet while it is open.
    dots: R,
    all: Option<crate::all::All>,
    /// The minute the thread shows, and how many decisions could still be taken back.
    shown: (i32, usize),
}

impl<H: Clone + PartialEq> Loom<H> {
    pub fn new(look: Look) -> Loom<H> {
        crate::chrome::load_strings();
        Loom { look, paper: false, still: false, has_all: false, dots: R::default(), all: None, moved: false, sound: Sound::default(), w: 0.0, h: 0.0, k: 1.0, tall: false, cards: Vec::new(), grown: None, since: None, knots: Vec::new(), cur: 0, pos: 0.0, waves: 2.0, held: None, pointer: (-1.0, -1.0), wheel: 0.0, typed: String::new(), dirty: Vec::new(), looked: Instant::now(), quiet: 0, beside: None, rise: 0.0, up: false, clouds: Vec::new(), others: Vec::new(), named: Vec::new(), shown: (-1, 0) }
    }

    /// With the mark of all the tools beside its name: the application answers
    /// [`Out::All`] and [`Out::Run`].
    pub fn with_all(mut self) -> Loom<H> {
        self.has_all = true;
        self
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
            self.place_all();
        }
    }

    /// How large one of the board's units is in the window.
    pub fn unit(&self) -> f32 {
        self.k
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

    /// The board's area: the window, but for the thread at rest.
    fn room(&self) -> R {
        let e = EDGE * self.k;
        (e, e, self.w - 2.0 * e, self.h - e - REST * self.k)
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
        let Some(g) = self.grown else { return self.plain() };
        let of = |id: &str| -> Option<Place> {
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

    /// Nothing has grown: the thing worked on takes the room, in its own parts when there are
    /// more, and the tools stand beside what was touched or in the corner.
    fn plain(&self) -> Vec<Option<R>> {
        let room = self.room();
        let mains = || self.cards.iter().map(|c| c.tile).filter(|t| t.main && t.at[2] > 0.0);
        let (x0, y0) = mains().fold((COLS, ROWS), |a, t| (a.0.min(t.at[0]), a.1.min(t.at[1])));
        let (x1, y1) = mains().fold((0.0f32, 0.0f32), |a, t| (a.0.max(t.at[0] + t.at[2]), a.1.max(t.at[1] + t.at[3])));
        let (fx, fy) = (COLS / (x1 - x0).max(0.1), ROWS / (y1 - y0).max(0.1));
        let small = |t: &Tile| (t.at[2].max(1.0) * CELL.0 * self.small(), t.at[3].max(1.0) * CELL.1 * self.small());
        let g = GAP * self.k;
        let mut v: Vec<Option<R>> = self
            .cards
            .iter()
            .map(|c| (c.tile.main && c.tile.at[2] > 0.0).then(|| self.cell([(c.tile.at[0] - x0) * fx, (c.tile.at[1] - y0) * fy, c.tile.at[2] * fx, c.tile.at[3] * fy])))
            .collect();
        // Those that stay: from the lower right corner up.
        let mut low = room.1 + room.3 - g;
        for (i, c) in self.cards.iter().enumerate().rev().filter(|(_, c)| c.tile.stays && !c.tile.main) {
            let (w, h) = small(&c.tile);
            v[i] = Some((room.0 + room.2 - g - w, low - h, w, h));
            low -= h + g;
        }
        let Some((r, ids)) = &self.beside else { return v };
        let tools: Vec<(usize, (f32, f32))> = ids.iter().filter_map(|id| self.cards.iter().position(|c| c.tile.id == *id && !c.tile.main && !c.tile.stays)).map(|i| (i, small(&self.cards[i].tile))).collect();
        for (i, p) in around(*r, &tools, room, g) {
            v[i] = Some(p);
        }
        v
    }

    /// The scale of a small widget.
    fn small(&self) -> f32 {
        (self.k * TOOL).max(READABLE.min(self.k.max(READABLE)))
    }

    /// On a phone what has grown has the width, what it needs stands under it two by two.
    fn narrow(&self) -> Vec<Option<R>> {
        let Some(grown) = self.grown else { return self.plain() };
        let (x, y, w, h) = self.room();
        let g = GAP * self.k;
        let shown: Vec<bool> = self.wide().iter().map(Option::is_some).collect();
        let tools = self.cards.iter().zip(&shown).filter(|(c, s)| **s && c.tile.id != grown).count();
        let rows = tools.div_ceil(2) as f32;
        let tall = (150.0 * self.k).min((h * 0.55 - g * rows) / rows.max(1.0));
        let main = h - rows * (tall + g);
        let mut n = 0;
        self.cards
            .iter()
            .zip(&shown)
            .map(|(c, s)| {
                if !s {
                    return None;
                }
                Some(if c.tile.id == grown {
                    (x, y, w, main)
                } else {
                    n += 1;
                    let (col, row) = ((n - 1) % 2, (n - 1) / 2);
                    let alone = n == tools && col == 0;
                    let half = (w - g) / 2.0;
                    (x + col as f32 * (half + g), y + main + g + row as f32 * (tall + g), if alone { w } else { half }, tall)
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

    // What was touched.

    /// These tools stand beside `r`, what was touched in the work; what stood beside
    /// something else goes.
    pub fn touched(&mut self, r: R, tools: &[&'static str]) {
        let to = Some((r, tools.to_vec()));
        if to != self.beside {
            self.freeze();
            self.beside = to;
            self.lay(true);
            self.dirty.push((0.0, 0.0, self.w, self.h));
        }
    }

    /// The tools go.
    pub fn untouched(&mut self) {
        if self.beside.is_some() {
            self.freeze();
            self.beside = None;
            self.lay(true);
            self.dirty.push((0.0, 0.0, self.w, self.h));
        }
    }

    pub fn has_tools(&self) -> bool {
        self.beside.is_some()
    }

    /// The name of the document and of those it can change with.
    pub fn others(&mut self, v: Vec<String>) {
        self.others = v;
    }

    /// Where the names stand, once the thread has risen: a menu opens over it.
    pub fn names_area(&self) -> R {
        self.named.first().copied().unwrap_or((self.w / 2.0, self.h - RISEN * self.k, 1.0, 1.0))
    }

    /// The thread has risen over the foot of the window, or all the tools lie over it: the
    /// pointer is the board's there.
    pub fn over_thread(&self, y: f32) -> bool {
        self.all.is_some() || y > self.h - self.strip()
    }

    /// All that can be done, as the application tells it the top bar
    /// ([`crate::App::window_menu`]): over the board until one is chosen ([`Out::Run`]).
    pub fn everything(&mut self, entries: &[crate::chrome::MenuEntry]) {
        self.all = (!entries.is_empty()).then(|| crate::all::All::new(entries));
        self.up = false;
        self.place_all();
        self.dirty.push((0.0, 0.0, self.w, self.h));
    }

    fn place_all(&mut self) {
        let (room, unit) = (self.room(), self.small().max(0.74) * if self.tall { 1.25 } else { 1.12 });
        if let Some(a) = &mut self.all {
            a.place(room, unit);
        }
    }

    fn did(&mut self, d: crate::all::Did) -> Option<Out<H>> {
        use crate::all::Did;
        if d != Did::Nothing {
            self.all = None;
            self.dirty.push((0.0, 0.0, self.w, self.h));
        }
        match d {
            Did::Nothing | Did::Close => None,
            Did::Run(i) => Some(Out::Run(i)),
            Did::Say(s) => Some(Out::Say(s)),
        }
    }

    /// The sheet of all the tools is open.
    pub fn shows_all(&self) -> bool {
        self.all.is_some()
    }

    /// This key is the board's before anyone's: words are being written, or it is the one
    /// for all the tools.
    pub fn takes(&self, k: &crate::Key) -> bool {
        self.writing() || (self.has_all && k.code == crate::keys::code::F10 && !k.shift && !k.ctrl && !k.alt)
    }

    fn strip(&self) -> f32 {
        (REST + (RISEN - REST) * self.rise) * self.k
    }

    /// A widget, a question or the thread lies over the work here.
    pub fn covers(&self, x: f32, y: f32) -> bool {
        self.over_thread(y) || self.cards.iter().any(|c| c.shown && !c.tile.main && self.grown.is_none() && inside(c.to, x, y)) || self.clouds.iter().any(|c| inside(c.card, x, y))
    }

    // Fog.

    /// What waits for a decision now. One that is not named any more is forgotten.
    pub fn fogs(&mut self, v: Vec<Fog<H>>) {
        let mut old = std::mem::take(&mut self.clouds);
        self.moved |= old.iter().any(|c| c.card.2 > 0.0 && !v.iter().any(|f| f.id == c.fog.id && f.at == c.fog.at));
        self.clouds = v
            .into_iter()
            .map(|fog| match old.iter().position(|c| c.fog.id == fog.id) {
                Some(i) => Cloud { fog, ..old.swap_remove(i) },
                None => Cloud { fog, x: 1.0, card: R::default(), hits: Vec::new(), done: None },
            })
            .collect();
    }

    /// `id` was decided: kept, its fog goes; else it stays until the application takes it
    /// away. Both can be taken back for a few seconds ([`Loom::settled`]).
    pub fn decided(&mut self, id: u32, kept: bool) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.fog.id == id) {
            c.done = Some((Instant::now(), kept));
            self.dirty.push((0.0, 0.0, self.w, self.h));
        }
    }

    /// The decision was taken back.
    pub fn undecided(&mut self, id: u32) {
        if let Some(c) = self.clouds.iter_mut().find(|c| c.fog.id == id) {
            c.done = None;
            self.dirty.push((0.0, 0.0, self.w, self.h));
        }
    }

    /// Those that can not be taken back any more: the application forgets them.
    pub fn settled(&self) -> Vec<u32> {
        self.clouds.iter().filter(|c| c.done.is_some_and(|d| d.0.elapsed().as_secs_f32() > BACK)).map(|c| c.fog.id).collect()
    }

    /// When something changes by itself although nothing moves: the hour, a decision that
    /// stands.
    pub fn wake_in(&self) -> std::time::Duration {
        let left = self.clouds.iter().filter_map(|c| c.done).map(|d| BACK - d.0.elapsed().as_secs_f32()).fold(60.0f32, f32::min);
        let (_, _, sec) = clock();
        std::time::Duration::from_secs_f32(left.clamp(0.05, 60.0 - (sec as f32).min(59.0) + 0.1))
    }

    /// How far cloud `c` is going.
    fn goal(&self, c: &Cloud<H>) -> f32 {
        let (x, y) = self.pointer;
        let near = c.fog.at.iter().any(|r| inside(*r, x, y)) || inside(c.card, x, y);
        match c.done {
            Some((_, true)) => 0.0,
            Some(_) => 1.0,
            None => f32::from(!near || self.over_thread(y)),
        }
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
        self.moved || self.since.is_some() || self.sound.moving() || (self.rise - f32::from(self.up)).abs() > 0.004 || self.clouds.iter().any(|c| (c.x - self.goal(c)).abs() > 0.01) || (self.pos - self.cur as f32).abs() > 0.001 || matches!(self.held, Some(Held::Along { .. }))
    }

    /// The widgets are on their way.
    pub fn growing(&self) -> bool {
        self.since.is_some()
    }

    /// Goes on by `dt` seconds; whether something changed on the screen: [`Loom::dirty`].
    pub fn tick(&mut self, dt: f32) -> bool {
        let (was, grows) = (self.moving(), self.growing());
        let open = self.clouds.iter().filter(|c| c.done.is_some_and(|d| d.0.elapsed().as_secs_f32() <= BACK)).count();
        let now = (clock().1, open);
        let turned = now != self.shown && self.shown.0 >= 0;
        if std::mem::take(&mut self.moved) || grows || (turned && open < self.shown.1) {
            self.dirty.push((0.0, 0.0, self.w, self.h));
        } else if was || turned {
            self.dirty.push(self.thread_area());
        }
        self.shown = now;
        let dt = dt.min(0.1);
        self.sound.tick(dt);
        if !self.still {
            self.waves += dt * (1.1 + self.sound.height() * 3.0);
        }
        if !matches!(self.held, Some(Held::Along { .. })) {
            let d = self.cur as f32 - self.pos;
            self.pos = if self.still || d.abs() < 0.002 { self.cur as f32 } else { self.pos + d * (1.0 - 0.84f32.powf(dt * 60.0)) };
        }
        let ease = |to: f32, at: f32, part: f32| if self.still || (to - at).abs() < 0.01 { to } else { at + (to - at) * (1.0 - part.powf(dt * 60.0)) };
        self.rise = ease(f32::from(self.up), self.rise, 0.8);
        let goals: Vec<f32> = self.clouds.iter().map(|c| self.goal(c)).collect();
        for (c, to) in self.clouds.iter_mut().zip(goals) {
            let x = ease(to, c.x, 0.88);
            if x != c.x {
                c.x = x;
                self.dirty.extend(c.fog.at.iter().map(|r| (r.0 - 40.0, r.1 - 40.0, r.2 + 80.0, r.3 + 80.0)));
            }
        }
        if self.since.is_some_and(|s| self.still || s.elapsed().as_secs_f32() >= GROW) {
            self.since = None;
        }
        was || turned
    }

    /// The part of the screen with the thread, for what moves only there.
    pub fn thread_area(&self) -> R {
        let y = self.h - RISEN * self.k - 1.0;
        (0.0, y, self.w, self.h - y)
    }

    /// The part of the screen with the words over the thread.
    pub fn say_area(&self) -> R {
        self.thread_area()
    }

    /// The action at a place of the window: for the wheel and the right button.
    pub fn under(&self, x: f32, y: f32) -> Option<H> {
        self.found(x, y).filter(|_| self.all.is_none()).map(|f| f.0)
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
        self.h - (13.0 + 35.0 * self.rise) * self.k
    }

    fn part(r: R, x: f32, y: f32) -> (f32, f32) {
        ((x - r.0) / r.2.max(1.0), (y - r.1) / r.3.max(1.0))
    }

    /// The scale of a widget's drawing.
    fn scale(&self, t: &Tile) -> f32 {
        let full = if let Some(g) = self.grown { t.id == g } else { t.main };
        if full { self.k } else { self.small() }
    }

    fn found(&self, x: f32, y: f32) -> Option<(H, R)> {
        let c = self.top(x, y)?;
        let s = self.scale(&c.tile);
        let (px, py) = ((x - c.to.0) / s, (y - c.to.1) / s);
        // What was drawn last lies on top.
        c.hits.iter().rev().find(|h| inside(h.0, px, py)).map(|(r, h)| (h.clone(), (c.to.0 + r.0 * s, c.to.1 + r.1 * s, r.2 * s, r.3 * s)))
    }

    /// The widget that lies on top here: the tools are over the work.
    fn top(&self, x: f32, y: f32) -> Option<&Card<H>> {
        let at = |main: bool| self.cards.iter().rev().find(|c| c.shown && c.tile.main == main && inside(c.to, x, y));
        at(false).or_else(|| at(true))
    }

    fn near(&self, x: f32, y: f32) -> Option<usize> {
        if !self.up || y < self.mid() - 30.0 * self.k {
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

    /// Where the pointer is, also when what it does belongs to the application: the thread
    /// rises and the fog opens where it comes.
    pub fn see(&mut self, ev: &Pointer) {
        if self.all.is_some() {
            return;
        }
        let was = self.clouds.iter().map(|c| self.goal(c)).collect::<Vec<_>>();
        let up = self.up;
        match *ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } => {
                self.pointer = (x, y);
                self.lift(y);
            }
            Pointer::Leave => {
                self.pointer = (-1.0, -1.0);
                self.up = self.writing();
            }
            _ => {}
        }
        if up != self.up {
            self.dirty.push(self.thread_area());
        }
        if was != self.clouds.iter().map(|c| self.goal(c)).collect::<Vec<_>>() {
            // The question may come or go, too.
            self.dirty.push((0.0, 0.0, self.w, self.h));
        }
    }

    /// What the pointer or a finger did; the caller paints [`Loom::dirty`] again.
    pub fn pointer(&mut self, ev: &Pointer) -> Option<Out<H>> {
        if let Some(a) = &mut self.all {
            let (d, other) = a.pointer(ev);
            if other {
                self.dirty.push(a.area());
            }
            match ev {
                Pointer::Press { .. } => self.held = Some(Held::Sheet),
                Pointer::Release { .. } => self.held = None,
                _ => {}
            }
            return self.did(d);
        }
        let (grown, asleep) = (self.grown, !self.up);
        if !matches!(ev, Pointer::Press { .. }) {
            self.see(ev);
        }
        let out = self.touch(ev);
        if asleep && self.up {
            self.dirty.push(self.thread_area());
        }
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
                self.lift(y);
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
                self.up = self.writing();
                None
            }
            Pointer::Press { button, x, y } if button == BTN_LEFT => {
                self.pointer = (x, y);
                if self.over_thread(y) {
                    // A finger has no way to come near first.
                    let asleep = !self.up;
                    self.up = true;
                    if self.rise > 0.5 && inside(self.dots, x, y) {
                        self.held = Some(Held::Dots);
                        return None;
                    }
                    let name = self.named.iter().position(|r| inside(*r, x, y)).filter(|_| self.rise > 0.5);
                    self.held = Some(match name {
                        Some(i) => Held::Other(i),
                        None if asleep => Held::Off,
                        None => Held::Along { x, at: self.pos, moved: false },
                    });
                    return None;
                }
                if let Some((h, r)) = self.clouds.iter().rev().find_map(|c| c.hits.iter().find(|h| inside(h.0, x, y))).map(|(r, h)| (h.clone(), *r)) {
                    self.held = Some(Held::Hit(h.clone(), r));
                    return Some(Out::Press(h, Self::part(r, x, y)));
                }
                if let Some((h, r)) = self.found(x, y) {
                    self.held = Some(Held::Hit(h.clone(), r));
                    return Some(Out::Press(h, Self::part(r, x, y)));
                }
                self.held = Some(match self.top(x, y) {
                    Some(c) => Held::Card(c.tile.id, y < c.to.1 + 46.0 * self.scale(&c.tile)),
                    None => Held::Off,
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
                Held::Off => {
                    self.grow(None);
                    None
                }
                Held::Dots => inside(self.dots, x, y).then_some(Out::All),
                Held::Sheet => None,
                Held::Other(i) => self.named.get(i).is_some_and(|r| inside(*r, x, y)).then_some(Out::Other(i)),
            },
            Pointer::Scroll { dy } if self.over_thread(self.pointer.1) => {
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

    /// Near the bottom the thread rises, away from it it goes down.
    fn lift(&mut self, y: f32) {
        let foot = self.h - y;
        if foot < REST * self.k {
            self.up = true;
        } else if foot > RISEN * self.k && !matches!(self.held, Some(Held::Along { .. })) {
            self.up = self.writing();
        }
    }

    /// Words are being written: every key is theirs.
    pub fn writing(&self) -> bool {
        self.all.is_some() || !self.typed.is_empty()
    }

    /// A key for the board: Esc puts back what has grown, the arrows go along the
    /// thread, letters are words for the assistant. `Err`: it is not for the board. An
    /// application with keys of its own takes them first, unless it is [`Loom::writing`].
    pub fn key(&mut self, k: &crate::Key) -> Result<Option<Out<H>>, ()> {
        if let Some(a) = &mut self.all {
            let d = a.key(k);
            self.place_all();
            self.dirty.push((0.0, 0.0, self.w, self.h));
            return Ok(self.did(d));
        }
        if self.takes(k) && !self.writing() {
            return Ok(Some(Out::All));
        }
        let grown = self.grown;
        let was = self.writing();
        let out = self.typing(k);
        if was != self.writing() {
            self.up = self.writing();
        }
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
            code::ESC if self.beside.is_some() => {
                self.untouched();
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

    /// Paints it all: the inside of each widget by `draw`, then what waits for a decision and
    /// the thread. `title` names the document when the thread has risen, `say` stands on the
    /// thread in place of the hour (empty: the hour).
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, title: &str, say: &str, mut draw: impl FnMut(&str, &mut Pen<H>)) {
        let text_scale = theme::text_scale();
        let _own = theme::unscaled();
        cv.fill(self.look.ground());
        // The tools lie over the work.
        let plain = self.grown.is_none();
        let order = (0..self.cards.len()).filter(|i| self.cards[*i].tile.main).chain((0..self.cards.len()).filter(|i| !self.cards[*i].tile.main));
        let mut fogged = false;
        for i in order.collect::<Vec<_>>() {
            let over = plain && !self.cards[i].tile.main;
            if over && !fogged {
                fogged = true;
                self.paint_fog(cv);
            }
            self.paint_card(cv, text, text_scale, i, over, &mut draw);
        }
        if !fogged {
            self.paint_fog(cv);
        }
        self.paint_questions(cv, text);
        self.paint_foot(cv, text, title, say);
        if let Some(a) = &mut self.all {
            a.paint(cv, text, self.look, HUE.load(std::sync::atomic::Ordering::Relaxed));
        }
    }

    fn paint_card(&mut self, cv: &mut Canvas, text: &mut Text, text_scale: f32, i: usize, over: bool, draw: &mut impl FnMut(&str, &mut Pen<H>)) {
        let k = self.k;
        let c = &self.cards[i];
        if !c.shown {
            return;
        }
        let (r, to, tile, s) = (self.at(c), c.to, c.tile, self.scale(&c.tile));
        let far = if over { 30.0 * k } else { 0.0 };
        if !cv.visible(r.0 - far, r.1 - far, r.2 + 2.0 * far, r.3 + 2.0 * far) {
            return;
        }
        let mut skin = Skin::of(tile.hue, tile.filled && !(tile.calm && self.grown == Some(tile.id)), self.look);
        if over && !tile.filled && self.look != Look::Light {
            // It stands out from the work it lies on.
            skin.ground = hex(0x26272d);
        }
        let round = if over { 20.0 } else { 24.0 } * k;
        if over {
            soft_shadow(cv, (r.0, r.1, r.2, r.3, round), 26.0 * k, 9.0 * k, rgba(0, 0, 0, if self.paper || self.look == Look::Light { 0.16 } else { 0.42 }));
        }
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
        if tile.main || !over {
            corners(cv, r, round, self.look.ground());
        }
        if drawn {
            self.cards[i].hits = hits;
        }
    }

    /// What waits is made of the grains of what it would be: the drawing itself comes apart.
    fn paint_fog(&mut self, cv: &mut Canvas) {
        let Some(room) = self.cards.iter().find(|c| c.tile.main && c.shown).map(|_| self.room()) else { return };
        let (k, look) = (self.k, self.look);
        for c in &mut self.clouds {
            if c.x < 0.01 {
                continue;
            }
            let tone = look.tone(hex(c.fog.hue));
            for r in &c.fog.at {
                let reach = 26.0 * k;
                if !cv.visible(r.0 - reach, r.1 - reach, r.2 + 2.0 * reach, r.3 + 2.0 * reach) {
                    continue;
                }
                let grains = grains(cv, *r, c.fog.ground, tone, k, c.fog.inside);
                fill_rect(cv, r.0, r.1, r.2, r.3, fade(c.fog.ground, c.x * 0.96));
                clipped(cv, room, |cv| {
                    for g in &grains {
                        let away = (0.4 + 0.6 * c.x) * k;
                        crate::thread::dot(cv, g.x + g.dx * away, g.y + g.dy * away, g.size * k, g.color, unit(g.alpha * c.x));
                    }
                });
            }
        }
    }

    /// The questions, beside what they are about.
    fn paint_questions(&mut self, cv: &mut Canvas, text: &mut Text) {
        let (k, room, look, paper) = (self.k, self.room(), self.look, self.paper);
        let tools: Vec<R> = self.cards.iter().filter(|c| c.shown && !c.tile.main).map(|c| c.to).collect();
        // Beside tools only the one that is looked at asks, and so it is among several things.
        let many = self.clouds.len() > 1;
        let hidden: Vec<bool> = self.clouds.iter().map(|c| self.grown.is_some() || ((self.beside.is_some() || many && c.fog.inside) && c.done.is_none() && self.goal(c) > 0.5)).collect();
        for (c, hidden) in self.clouds.iter_mut().zip(hidden) {
            c.hits.clear();
            let over = c.done.is_some_and(|d| d.0.elapsed().as_secs_f32() > BACK);
            if hidden || over || c.fog.at.is_empty() || (c.fog.say.is_empty() && c.fog.ways.is_empty()) {
                c.card = R::default();
                continue;
            }
            let inside_ = c.fog.inside;
            let (size, pad, gap) = (if inside_ { 15.0 } else { 16.0 } * k, 16.0 * k, 18.0 * k);
            let of = c.fog.at.iter().skip(1).fold(c.fog.at[0], |a, r| {
                let (x, y) = (a.0.min(r.0), a.1.min(r.1));
                (x, y, (a.0 + a.2).max(r.0 + r.2) - x, (a.1 + a.3).max(r.1 + r.3) - y)
            });
            let most = if inside_ { (of.2 - 20.0 * k - 2.0 * pad).max(60.0 * k) } else { 236.0 * k };
            let mut lines = Vec::new();
            text.wrap(&c.fog.say, size, Weight::Regular, most, &mut lines);
            let wide = lines.iter().map(|(a, b)| text.width(c.fog.say[*a..*b].trim_end(), size, Weight::Regular)).fold(0.0, f32::max);
            // The ways in rows under the words.
            let (step, mut rows, mut x) = (size * 1.38, vec![Vec::new()], 0.0f32);
            for (i, w) in c.fog.ways.iter().enumerate() {
                let w = text.width(&w.0, size, Weight::Regular).min(most);
                if x > 0.0 && x + w > most {
                    rows.push(Vec::new());
                    x = 0.0;
                }
                rows.last_mut().unwrap().push((i, x, w));
                x += w + gap;
            }
            let each = size + 12.0 * k;
            let used = rows.iter().filter_map(|r| r.last()).map(|r| r.1 + r.2).fold(wide, f32::max);
            let ways = if c.fog.ways.is_empty() { 0.0 } else { rows.len() as f32 * each + 3.0 * k };
            let (w, h) = (used + 2.0 * pad, lines.len() as f32 * step + ways + 22.0 * k);
            let g = 10.0 * k;
            c.card = if inside_ {
                (of.0 + g, of.1 + of.3 - h - g, w, h)
            } else {
                // Where it covers the least of what it asks about, and no tool.
                let meets = |a: R, b: R| ((a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0)).max(0.0) * ((a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1)).max(0.0);
                let keep = |x: f32, y: f32| (x.min(room.0 + room.2 - w - g).max(room.0 + g), y.min(room.1 + room.3 - h - g).max(room.1 + g), w, h);
                [keep(of.0, of.1 + of.3 + g), keep(of.0 + of.2 + g, of.1), keep(of.0 - w - g, of.1), keep(of.0 + of.2 - w, of.1 - h - g), keep(of.0, of.1 - h - g)]
                    .into_iter()
                    .min_by(|a, b| {
                        let cost = |r: &R| meets(*r, of) + 3.0 * tools.iter().map(|t| meets(*r, *t)).sum::<f32>();
                        cost(a).total_cmp(&cost(b))
                    })
                    .unwrap()
            };
            let r = c.card;
            let light = look == Look::Light && !inside_;
            let (ground, ink) = if light { (Color::WHITE, hex(0x17181c)) } else if inside_ { (rgba(17, 18, 23, 0.85), Color::WHITE) } else { (hex(0x24252b), hex(0xf5f4f2)) };
            if !inside_ {
                soft_shadow(cv, (r.0, r.1, r.2, r.3, 20.0 * k), 28.0 * k, 9.0 * k, rgba(0, 0, 0, if light || paper { 0.16 } else { 0.4 }));
            }
            fill_rrect(cv, r.0, r.1, r.2, r.3, if inside_ { 16.0 } else { 20.0 } * k, ground);
            let mut y = r.1 + 11.0 * k;
            for (a, b) in &lines {
                text.draw(cv, c.fog.say[*a..*b].trim_end(), r.0 + pad, baseline(y, step, size), size, Weight::Regular, ink);
                y += step;
            }
            let tone = if light { look.tone(hex(c.fog.hue)) } else { hex(c.fog.hue) };
            y += 3.0 * k;
            for row in rows {
                for (i, x, w) in row {
                    let (name, h) = &c.fog.ways[i];
                    let base = baseline(y, each, size);
                    text.draw_fit(cv, name, r.0 + pad + x, base, size, Weight::Regular, tone, w + 1.0);
                    fill_rect(cv, r.0 + pad + x, base + 4.5 * k, w, 1.5 * k, fade(tone, 0.45));
                    let hit = (r.0 + pad + x - 7.0 * k, y - 2.0 * k, w + 14.0 * k, each + 4.0 * k);
                    access::add(cv, hit, || access::Info::button(name));
                    c.hits.push((hit, h.clone()));
                }
                y += each;
            }
        }
    }

    /// The thread, at rest with the hour on it; risen, with the names and what is written.
    fn paint_foot(&mut self, cv: &mut Canvas, text: &mut Text, title: &str, say: &str) {
        let (k, u) = (self.k, self.rise);
        let top = self.h - self.strip();
        if !cv.visible(0.0, top, self.w, self.h - top) {
            return;
        }
        // Risen, it comes out of the work little by little.
        let soft = 26.0 * k * u;
        if soft > 1.0 {
            shade_down(cv, (0.0, top, self.w, soft), 0.0, 0.0, self.look.ground(), 1.0, 1.0);
        }
        fill_rect(cv, 0.0, top + soft, self.w, self.h - top - soft, self.look.ground());
        self.paint_thread(cv, text);
        if u < 0.6 {
            let (h, m, _) = clock();
            let hour = format!("{h}:{m:02}");
            let s = text.fit(if say.is_empty() { &hour } else { say }, 14.0 * k, Weight::Regular, self.w * 0.6);
            let (w, mid, show) = (text.width(&s, 14.0 * k, Weight::Regular) + 20.0 * k, self.mid(), 1.0 - u / 0.6);
            fill_rrect(cv, (self.w - w) / 2.0, mid - 11.0 * k, w, 22.0 * k, 11.0 * k, fade(self.look.ground(), show));
            text.draw_center(cv, &s, self.w / 2.0, baseline(mid - 11.0 * k, 22.0 * k, 14.0 * k), 14.0 * k, Weight::Regular, fade(self.look.ink(), 0.85 * show));
        }
        self.named.clear();
        self.dots = R::default();
        if u < 0.4 {
            return;
        }
        let show = unit((u - 0.4) / 0.6);
        let (size, base) = (19.0 * k, baseline(top + 32.0 * k, 28.0 * k, 19.0 * k));
        if !self.typed.is_empty() {
            // Long words lose their start while they are written.
            let mut s = self.typed.as_str();
            while text.width(s, size, Weight::Light) > self.w * 0.8 {
                s = &s[s.chars().next().map_or(s.len(), char::len_utf8)..];
            }
            text.draw_center(cv, s, self.w / 2.0, base, size, Weight::Light, fade(self.look.ink(), show));
            let half = text.width(s, size, Weight::Light) / 2.0;
            fill_rrect(cv, self.w / 2.0 + half + 2.0 * k, base - size * 0.78, 1.5 * k, size * 0.95, 0.75 * k, self.look.tone(light()));
        } else {
            let s = text.fit(if say.is_empty() { crate::i18n::t("lite.loom.hint") } else { say }, size, Weight::Light, self.w * 0.8);
            text.draw_center(cv, &s, self.w / 2.0, base, size, Weight::Light, fade(self.look.quiet(), show));
        }
        // The names: this one in the middle of the row, first.
        let names: Vec<String> = std::iter::once(title.to_string()).chain(self.others.iter().cloned()).filter(|s| !s.is_empty()).collect();
        let (size, tall) = (15.0 * k, 28.0 * k);
        let mut v: Vec<(String, f32)> = Vec::new();
        for s in names {
            let s = text.fit(&s, size, Weight::Regular, 190.0 * k);
            let w = text.width(&s, size, Weight::Regular) + 26.0 * k;
            if v.iter().map(|n| n.1).sum::<f32>() + w > self.w - 100.0 * k {
                break;
            }
            v.push((s.to_string(), w));
        }
        let more = if self.has_all { 38.0 * k } else { 0.0 };
        let mut x = (self.w - v.iter().map(|n| n.1).sum::<f32>() - more) / 2.0;
        for (i, (s, w)) in v.into_iter().enumerate() {
            let r = (x, top + 5.0 * k, w, tall);
            if i == 0 {
                fill_rrect(cv, r.0, r.1, r.2, r.3, tall / 2.0, fade(self.look.ink(), 0.1 * show));
            }
            let ink = if i == 0 { self.look.ink() } else { self.look.muted() };
            text.draw_center(cv, &s, x + w / 2.0, baseline(r.1, tall, size), size, Weight::Regular, fade(ink, show));
            access::add(cv, r, || access::Info::button(&s).on(i == 0));
            self.named.push(r);
            x += w;
            if i == 0 && self.has_all {
                // All its tools, right after its name.
                let (r, mid) = ((x + 2.0 * k, r.1, 34.0 * k, tall), r.1 + tall / 2.0);
                for d in [-5.5, 0.0, 5.5] {
                    fill_circle(cv, r.0 + r.2 / 2.0 + d * k, mid, 1.7 * k, fade(self.look.ink(), 0.8 * show));
                }
                access::add(cv, r, || access::Info::button(crate::i18n::t("lite.loom.all")));
                self.dots = r;
                x += 38.0 * k;
            }
        }
    }

    fn paint_thread(&self, cv: &mut Canvas, text: &mut Text) {
        let (k, mid, cx) = (self.k, self.mid(), self.w / 2.0);
        let (half, risen) = (cx / k + 10.0, self.rise);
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
                // At rest a single line, with its points.
                let thin = if y == 0.0 { 1.0 } else if y.abs() < 2.0 { 0.35 * hot } else { 0.0 };
                let quiet = lit.max(warm).max(0.0) * calm * (thin + (1.0 - thin) * risen);
                let heard = Sound::lit(y, 4.4, reach).max(self.sound.rest(y)) * if y.abs() < 2.0 { 1.0 } else { risen };
                let v = quiet.max(heard);
                let alpha = unit(0.05 * risen + v * if x < 4.0 { 0.85 } else { 0.6 } * (0.62 + 0.38 * risen)) * edge;
                let (px, py) = (cx + x * k, mid + y * PITCH * k);
                if alpha > 0.02 && cv.visible(px - 4.0, py - 4.0, 8.0, 8.0) {
                    crate::thread::dot(cv, px, py, (0.85 + v * 1.45) * k, color, alpha);
                }
            }
            z += 1.0;
        }
        for (i, n) in self.knots.iter().enumerate().filter(|_| risen > 0.4) {
            let x = cx + (i as f32 - self.pos) * STEP * k;
            if x < 40.0 * k || x > self.w - 40.0 * k {
                continue;
            }
            let on = i == self.cur;
            let (w, c) = if on { (Weight::Medium, self.look.ink()) } else { (Weight::Regular, self.look.muted()) };
            let s = text.fit(&n.name, 14.0 * k, w, 170.0 * k);
            text.draw_center(cv, &s, x, baseline(mid + 20.0 * k, 24.0 * k, 14.0 * k), 14.0 * k, w, fade(c, unit((risen - 0.4) / 0.6)));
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
        Keep,
        Leave,
    }

    const TILES: [Tile; 4] = [
        Tile::main("film", [0.0, 0.0, 4.0, 3.0], BLUE).grows(Grow::Beside(&[])),
        Tile::tool("play", [4.0, 0.0, 1.0, 1.0], TEAL).filled(),
        Tile::tool("mix", [4.0, 1.0, 1.0, 2.0], AMBER).grows(Grow::Beside(&["play", "film"])),
        Tile::tool("line", [0.0, 3.0, 2.0, 1.0], PINK),
    ];
    const TOOLS: [&str; 3] = ["play", "mix", "line"];
    const SPOT: R = (300.0, 200.0, 120.0, 40.0);

    fn loom(w: f32, h: f32) -> Loom<Hit> {
        let mut l = Loom::new(Look::Color);
        l.still = true;
        l.set(&TILES);
        l.resize(w, h);
        l.knots(["One", "Two", "Three"].map(|n| Knot { name: n.into(), hue: TEAL }).to_vec(), 1);
        paint(&mut l);
        l
    }

    fn paint(l: &mut Loom<Hit>) -> Pixmap {
        l.tick(0.016);
        let (w, h) = (l.w as u32, l.h as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, w, h);
        l.paint(&mut cv, &mut Text::new(), "A film", "", |id, p| {
            p.title(id, "");
            match id {
                "play" => p.round(Mark::Play, "Play", Hit::Play),
                "mix" => p.slider("Level", "50%", 0.5, Hit::Level),
                "film" => p.window(|cv, _| fill_rect(cv, FOG.0, FOG.1, FOG.2, FOG.3, hex(CORAL))),
                _ => {}
            }
        });
        pm
    }

    fn press(l: &mut Loom<Hit>, x: f32, y: f32) -> (Option<Out<Hit>>, Option<Out<Hit>>) {
        l.pointer(&Pointer::Motion { x, y });
        paint(l);
        let a = l.pointer(&Pointer::Press { button: BTN_LEFT, x, y });
        let b = l.pointer(&Pointer::Release { button: BTN_LEFT, x, y });
        paint(l);
        (a, b)
    }

    fn apart(a: R, b: R) -> bool {
        a.0 + a.2 <= b.0 + 0.5 || b.0 + b.2 <= a.0 + 0.5 || a.1 + a.3 <= b.1 + 0.5 || b.1 + b.3 <= a.1 + 0.5
    }

    #[test]
    fn many_tools_never_cover_each_other() {
        let tools: Vec<(usize, (f32, f32))> = [(160.0, 300.0), (160.0, 105.0), (230.0, 110.0), (160.0, 100.0), (160.0, 110.0)].into_iter().enumerate().collect();
        let v = around((40.0, 0.0, 900.0, 560.0), &tools, (0.0, 0.0, 1024.0, 580.0), 8.0);
        assert_eq!(v.len(), 5);
        for (n, (_, a)) in v.iter().enumerate() {
            assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= 1024.0 && a.1 + a.3 <= 580.0, "{a:?}");
            for (_, b) in &v[..n] {
                assert!(a.0 >= b.0 + b.2 || b.0 >= a.0 + a.2 || a.1 >= b.1 + b.3 || b.1 >= a.1 + a.3, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn the_work_has_the_window_and_the_tools_come_beside_what_is_touched() {
        let mut l = loom(1140.0, 790.0);
        let film = l.area("film").unwrap();
        assert!(film.2 > 1110.0 && film.3 > 740.0, "{film:?}");
        assert!(TOOLS.iter().all(|t| l.area(t).is_none()));
        l.touched(SPOT, &["play", "mix"]);
        paint(&mut l);
        let r = l.area("play").unwrap();
        assert!(l.area("line").is_none() && apart(r, SPOT) && r.0 < SPOT.0 + SPOT.2 + 40.0);
        assert!(l.covers(r.0 + 5.0, r.1 + 5.0) && !l.covers(SPOT.0, SPOT.1));
        assert!(matches!(press(&mut l, r.0 + r.2 - 30.0, r.1 + r.3 - 30.0).0, Some(Out::Press(Hit::Play, _))));
        // On its title: it grows, only what it needs stays. Its title again puts it back.
        for grown in [Some("mix"), None] {
            let r = l.area("mix").unwrap();
            press(&mut l, r.0 + 60.0, r.1 + 20.0);
            assert_eq!(l.grown(), grown);
            assert!(l.area("line").is_none() && l.area("film").is_some());
        }
        l.untouched();
        assert!(l.area("mix").is_none());
    }

    #[test]
    fn a_slider_follows_the_finger() {
        let mut l = loom(1140.0, 790.0);
        l.touched(SPOT, &["mix"]);
        paint(&mut l);
        let r = l.area("mix").unwrap();
        let y = r.1 + 50.0;
        let Some(Out::Press(Hit::Level, a)) = l.pointer(&Pointer::Press { button: BTN_LEFT, x: r.0 + r.2 / 2.0, y }) else { panic!() };
        assert!((a.0 - 0.5).abs() < 0.02);
        let Some(Out::Drag(Hit::Level, b, false)) = l.pointer(&Pointer::Motion { x: r.0 + r.2 + 90.0, y }) else { panic!() };
        assert!(b.0 > 1.0);
        assert!(matches!(l.pointer(&Pointer::Release { button: BTN_LEFT, x: 0.0, y }), Some(Out::Drag(Hit::Level, _, true))));
    }

    #[test]
    fn the_thread_rises_and_its_points_go_along_it() {
        let mut l = loom(1140.0, 790.0);
        assert!(!l.over_thread(700.0) && l.over_thread(780.0));
        // Asleep, a touch only wakes it.
        l.pointer(&Pointer::Press { button: BTN_LEFT, x: 570.0 + STEP, y: 780.0 });
        assert_eq!(l.pointer(&Pointer::Release { button: BTN_LEFT, x: 570.0 + STEP, y: 780.0 }), None);
        paint(&mut l);
        assert!(l.over_thread(700.0));
        assert_eq!(press(&mut l, 570.0 + STEP, 742.0).1, Some(Out::Go(2)));
        assert_eq!(press(&mut l, 570.0, 676.0).1, Some(Out::Other(0)));
        press(&mut l, 570.0, 300.0);
        assert!(!l.over_thread(700.0));
        assert_eq!(l.key(&crate::Key { code: crate::keys::code::LEFT, ch: None, letter: None, ctrl: false, shift: false, alt: false }), Ok(Some(Out::Go(0))));
    }

    const FOG: R = (400.0, 300.0, 200.0, 120.0);

    #[test]
    fn what_waits_is_in_fog_until_one_is_near_or_keeps_it() {
        let mut l = loom(1140.0, 790.0);
        let fog = |say: &str| Fog { id: 7, at: vec![FOG], ground: hex(0x1a1b20), hue: CORAL, say: say.into(), ways: vec![("Keep it".into(), Hit::Keep), ("Leave it".into(), Hit::Leave)], inside: false };
        l.fogs(vec![fog("This is a guess.")]);
        let full = |pm: &Pixmap| {
            // Coral, more or less of it.
            (0..120u32).flat_map(|y| (0..200u32).map(move |x| (400 + x, 300 + y))).filter(|(x, y)| pm.pixel(*x, *y).is_some_and(|p| p.red() > 0x60)).count()
        };
        let away = full(&paint(&mut l));
        assert!(away > 300 && away < 9000, "grains, not the thing: {away}");
        l.pointer(&Pointer::Motion { x: 450.0, y: 350.0 });
        assert_eq!(full(&paint(&mut l)), 24000, "near, it shows");
        // Its question is beside it, and what one answers comes back.
        let card = l.clouds[0].card;
        assert!(apart(card, FOG) && card.2 > 80.0);
        let (r, _) = l.clouds[0].hits[0].clone();
        assert!(matches!(press(&mut l, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0).0, Some(Out::Press(Hit::Keep, _))));
        l.decided(7, true);
        l.pointer(&Pointer::Leave);
        assert_eq!(full(&paint(&mut l)), 24000, "kept, it is part of the work");
        assert!(l.settled().is_empty() && l.wake_in().as_secs_f32() <= BACK);
        l.undecided(7);
        assert!(full(&paint(&mut l)) < 9000);
        l.fogs(Vec::new());
        assert_eq!(full(&paint(&mut l)), 24000);
    }

    #[test]
    fn every_widget_has_room_on_every_screen() {
        for (w, h) in [(1140.0, 790.0), (1024.0, 600.0), (1366.0, 768.0), (2560.0, 1440.0), (390.0, 844.0), (800.0, 1280.0)] {
            for at in [(0.1, 0.1, 0.1, 0.05), (0.8, 0.8, 0.15, 0.05), (0.02, 0.4, 0.96, 0.1), (0.3, 0.5, 0.2, 0.02)] {
                let mut l = loom(w, h);
                l.touched((at.0 * w, at.1 * h, at.2 * w, at.3 * h), &TOOLS);
                for grown in [None, Some("mix"), Some("film")] {
                    l.grow(grown);
                    paint(&mut l);
                    let main = l.area("film");
                    let v: Vec<R> = TILES.iter().filter_map(|t| l.area(t.id)).collect();
                    assert_eq!(v.len(), match grown { None => 4, Some("mix") => 3, _ => 1 });
                    for (i, a) in v.iter().enumerate() {
                        assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= w + 0.5 && a.1 + a.3 <= h - REST * l.k + 0.5, "{w}x{h} {at:?} {grown:?} {a:?}");
                        assert!(a.2 > 90.0 && a.3 > 50.0, "{w}x{h} {grown:?} {a:?}");
                        assert!(v[..i].iter().filter(|b| grown.is_some() || Some(**b) != main).all(|b| apart(*a, *b)), "{w}x{h} {at:?} {grown:?} overlap {v:?}");
                    }
                }
            }
        }
    }
}
