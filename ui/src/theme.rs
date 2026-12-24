//! Themes: every color, size and switch of the look, read from JSON files.
//!
//! A theme is a set of keys such as `palette.accent` or `dock.radius`. Each key has
//! a kind and a default in a schema ([`Entry`]). lite-ui registers the keys of its
//! own controls ([`BASE`]); an application adds its own with [`register`].
//!
//! # Files
//!
//! - `$XDG_CONFIG_HOME/lite/theme.json` (or `~/.config/lite/theme.json`): the
//!   user's theme. `"extends"` names the theme it starts from; every other key
//!   overrides that theme.
//! - Themes by id: `<config>/lite/themes/<id>.json`, then
//!   `/usr/local/share/lite/themes/<id>.json`, `/usr/share/lite/themes/<id>.json`,
//!   then the built-in ones ([`add_builtin`]). A theme can extend another.
//!
//! Keys are written nested (`{"dock": {"radius": 20}}`) or flat
//! (`{"dock.radius": 20}`). Lines starting with `//` are comments.
//!
//! # Values
//!
//! - Colors: `"#rgb"`, `"#rrggbb"`, `"#rrggbbaa"`; a reference to another key,
//!   `"@accent"` (a palette key) or `"@dock.dot"` (any key); either one followed by
//!   an opacity, `"#000000/35%"`, `"@text/8%"`.
//! - Numbers, kept inside the range of their entry.
//! - Flags: `true` or `false`.
//!
//! A bad value never stops anything: the key keeps its default and a line on
//! stderr says which key and why.
//!
//! # Use
//!
//! ```no_run
//! let t = lite_ui::theme::current();
//! let accent = t.color("palette.accent");
//! let radius = t.num("style.radius");
//! ```
//!
//! [`Watcher`] tells when the files change; [`invalidate`] has them read again on
//! the next use ([`reload`] reads them at once). The app runtime ([`crate::app`])
//! does this and asks the app to repaint ([`crate::app::App::theme_changed`]).

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use resvg::tiny_skia::Color;
use serde_json::{Map, Value};

use crate::text::FxMap;
use crate::tint::Tint;

/// What a key holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Color,
    Number { min: f32, max: f32, step: f32 },
    Flag,
    /// One word out of a fixed list (`icons.set`).
    Choice(&'static [&'static str]),
}

/// One key of the schema: its name, kind and default (written as in a theme file).
#[derive(Debug)]
pub struct Entry {
    pub key: &'static str,
    pub kind: Kind,
    pub default: &'static str,
}

impl Entry {
    pub const fn color(key: &'static str, default: &'static str) -> Entry {
        Entry { key, kind: Kind::Color, default }
    }
    pub const fn number(key: &'static str, default: &'static str, min: f32, max: f32, step: f32) -> Entry {
        Entry { key, kind: Kind::Number { min, max, step }, default }
    }
    pub const fn flag(key: &'static str, default: &'static str) -> Entry {
        Entry { key, kind: Kind::Flag, default }
    }
    pub const fn choice(key: &'static str, default: &'static str, options: &'static [&'static str]) -> Entry {
        Entry { key, kind: Kind::Choice(options), default }
    }

    /// The section of the key: `dock` for `dock.radius`.
    pub fn section(&self) -> &'static str {
        self.key.split_once('.').map(|(s, _)| s).unwrap_or(self.key)
    }
}

/// The keys of lite-ui's own controls.
pub const BASE: &[Entry] = &[
    // The palette: the few colors everything else refers to.
    Entry::color("palette.background", "#141720"),
    Entry::color("palette.panel", "#1a1d27"),
    Entry::color("palette.field", "#1e222d"),
    Entry::color("palette.text", "#eef2f7"),
    Entry::color("palette.muted", "#adb5be"),
    Entry::color("palette.faint", "#969dac"),
    Entry::color("palette.accent", "#6fa8ff"),
    Entry::color("palette.on_accent", "#0c1222"),
    Entry::color("palette.danger", "#f06060"),
    Entry::color("palette.shade", "#000000"),
    Entry::color("palette.veil", "#ffffff"),
    // The page's second tone (the head's top, the bar of a scrolled page, menus,
    // the player), the two soft fills laid over a page, and the key button.
    Entry::color("palette.tone", "#242a38"),
    Entry::color("palette.soft", "@veil/7%"),
    Entry::color("palette.soft2", "@veil/12%"),
    Entry::color("palette.key", "#ffffff"),
    Entry::color("palette.on_key", "#16181f"),
    // Color from the content: how much a page takes the hue of what it shows.
    Entry::choice("style.content_color", "full", crate::tint::STRENGTHS),
    // Shapes, text and motion.
    Entry::number("style.radius", "18", 0.0, 28.0, 1.0),
    Entry::number("style.control_radius", "11", 0.0, 20.0, 1.0),
    Entry::number("style.text_scale", "1", 0.8, 1.6, 0.05),
    Entry::number("style.animation_speed", "1", 0.0, 3.0, 0.25),
    Entry::flag("style.shadows", "true"),
    Entry::number("style.shadow_strength", "1", 0.0, 3.0, 0.25),
    Entry::color("style.edge", "@veil/10%"),
    // Motion ([`crate::motion`]): how long what lights up or leaves takes, what comes or
    // moves, a pane that slides (milliseconds); how far a menu travels; its curve.
    Entry::number("style.motion_fast", "110", 0.0, 400.0, 10.0),
    Entry::number("style.motion_normal", "180", 0.0, 600.0, 10.0),
    Entry::number("style.motion_slow", "260", 0.0, 800.0, 10.0),
    Entry::number("style.motion_distance", "8", 0.0, 32.0, 1.0),
    Entry::choice("style.motion_curve", "smooth", MOTION_CURVE),
    // Reduced motion (CSS `prefers-reduced-motion`): everything is just there.
    Entry::flag("style.reduced_motion", "false"),
    // Window bodies: their opacity where the compositor blurs what is behind
    // them (`style.blur`, [`crate::glass`]); without blur they are opaque.
    Entry::number("style.window_opacity", "1", 0.5, 1.0, 0.05),
    // Text: how glyph edges are smoothed. `rgb`/`bgr` use the screen's
    // subpixels (LCD panels in that order); `grayscale` suits every screen.
    Entry::choice("style.text_antialias", "grayscale", TEXT_ANTIALIAS),
    // Controls.
    Entry::color("control.hover", "@veil"),
    Entry::color("control.switch_off", "@soft2"),
    Entry::color("control.switch_on", "@accent"),
    Entry::color("control.knob", "#ffffff"),
    Entry::color("control.knob_shadow", "@shade/38%"),
    Entry::color("control.slider_track", "@soft2"),
    Entry::color("control.slider_fill", "@accent"),
    Entry::color("control.slider_inactive", "@accent/55%"),
    Entry::color("control.separator", "@veil/14%"),
    Entry::color("control.field", "@soft"),
    Entry::color("control.field_border", "@veil/0%"),
    Entry::color("control.field_focus", "@accent"),
    Entry::color("control.cursor", "@accent"),
    Entry::color("control.selection", "@accent/35%"),
    Entry::color("control.button", "@key"),
    Entry::color("control.button_hover", "@key/88%"),
    Entry::color("control.button_text", "@on_key"),
    Entry::color("control.button_secondary", "@soft2"),
    Entry::color("control.segment", "@soft"),
    Entry::color("control.segment_selected", "@accent"),
    Entry::color("control.scrollbar", "@veil/20%"),
    Entry::color("control.backdrop", "@shade/38%"),
    Entry::color("control.button_danger", "#d93a40"),
    Entry::color("control.button_danger_text", "#ffffff"),
    Entry::color("control.chip", "@soft"),
    Entry::color("control.chip_active", "@accent"),
    Entry::color("control.chip_text", "@on_accent"),
    // A light wash of the accent: a badge, a mark.
    Entry::color("control.accent_soft", "@accent/22%"),
    // A round soft button under the pointer; the shadow of a key button and of a menu.
    Entry::color("control.round_hover", "@veil/18%"),
    Entry::color("control.key_shadow", "@shade/25%"),
    Entry::color("control.menu", "@tone"),
    Entry::color("control.row_selected", "@soft2"),
    Entry::color("control.badge_danger", "@danger/20%"),
    Entry::color("control.check_ring", "@text/35%"),
    Entry::color("control.pane_shadow", "@shade/22%"),
    Entry::color("control.search", "@soft"),
    // The card of a settings group (lite_ui::layout).
    Entry::color("control.group", "@soft"),
    Entry::color("control.search_hover", "@veil/10%"),
    Entry::color("control.avatar_text", "#ffffff"),
    Entry::number("control.avatar_saturation", "0.42", 0.0, 1.0, 0.05),
    Entry::number("control.avatar_brightness", "0.62", 0.2, 1.0, 0.05),
    Entry::color("control.chart_line", "@accent"),
    Entry::color("control.chart_area", "@accent/22%"),
    Entry::color("control.chart_base", "@text/9%"),
    Entry::color("control.meter_track", "@soft2"),
    Entry::color("control.meter_fill", "@accent"),
    Entry::color("control.warn", "#d98a1c"),
    // The assistant's chat ([`crate::chat`]): tool and ask cards, the gauge.
    Entry::color("chat.card", "@veil/5%"),
    Entry::color("chat.card_edge", "@veil/10%"),
    Entry::color("chat.card_label", "@muted"),
    Entry::color("chat.code", "@shade/22%"),
    Entry::color("chat.ok", "#3fb96e"),
    Entry::color("chat.spinner_track", "@veil/14%"),
    Entry::color("chat.gauge_track", "@veil/16%"),
    Entry::color("chat.gauge_fill", "@accent"),
    // Icons ([`crate::icon`]): the set and the accent tint, like LiteAura's
    // Settings > Appearance.
    Entry::choice("icons.set", "slot-beauty", crate::icon::SETS),
    Entry::flag("icons.tint", "false"),
    // The AI button ([`crate::orb`]): LiteAura's voice bar settings (orb_style,
    // orb_color, orb_border, orb_radius, orb_effect, orb_react) and its plates.
    Entry::choice("orb.style", "aurora", crate::orb::STYLES),
    Entry::choice("orb.color", "accent", crate::orb::COLORS),
    Entry::choice("orb.border", "palette", crate::orb::BORDERS),
    Entry::number("orb.radius", "50", 0.0, 50.0, 1.0),
    Entry::choice("orb.effect", "glyph", crate::dots::Effect::NAMES),
    Entry::choice("orb.react", "both", crate::dots::React::NAMES),
    Entry::color("orb.second", "#be82ff"),
    Entry::color("orb.accent_ink", "@on_accent"),
    Entry::color("orb.accent_line", "@on_accent/38%"),
    Entry::color("orb.bar_plate", "@panel"),
    Entry::color("orb.bar_line", "@veil/10%"),
    Entry::color("orb.bar_ink", "@text"),
    Entry::color("orb.dark_plate", "#101115/88%"),
    Entry::color("orb.dark_line", "#ffffff/12%"),
    Entry::color("orb.dark_ink", "#f2f2f0"),
    Entry::color("orb.light_plate", "#ffffff/94%"),
    Entry::color("orb.light_line", "#000000/10%"),
    Entry::color("orb.light_ink", "#0b0b0c"),
    Entry::color("orb.aurora_plate", "#0e0f14/90%"),
    Entry::color("orb.aurora_glow", "@accent/38%"),
    Entry::color("orb.aurora_glow2", "@orb.second/34%"),
    Entry::color("orb.aurora_line", "#ffffff/10%"),
    Entry::color("orb.aurora_ink", "@accent"),
    Entry::color("orb.muted", "@muted"),
    Entry::color("orb.error", "@danger"),
    Entry::color("orb.ring", "@accent/70%"),
];

/// The words of `style.text_antialias`.
/// The words of `style.motion_curve`.
pub const MOTION_CURVE: &[&str] = &["smooth", "spring"];
pub const TEXT_ANTIALIAS: &[&str] = &["grayscale", "rgb", "bgr"];

/// A resolved value.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Val {
    C(Color),
    N(f32),
    F(bool),
    /// The position of a [`Kind::Choice`] word in its list.
    I(u8),
}

/// Shown for a key nobody registered, so the mistake is seen.
fn missing_color() -> Color {
    Color::from_rgba8(255, 0, 255, 255)
}

/// A theme with every key resolved.
#[derive(Debug)]
pub struct Theme {
    /// Display name of the theme the user's file extends.
    pub name: String,
    /// Id of the theme the user's file extends.
    pub base: String,
    vals: FxMap<&'static str, Val>,
    /// The value each key gets from the theme files, before resolving.
    specs: FxMap<String, Value>,
    /// The keys the user's file sets, as written there.
    user: FxMap<String, Value>,
    /// The keys a theme of the user's own sets (not one of the built-in ones).
    own: FxMap<String, ()>,
}

/// The radius the shapes of the look are drawn for: [`Theme::round`].
const RADIUS: f32 = 18.0;

impl Theme {
    /// Whether the person decided this key: in their file, or in the theme of their own
    /// that it starts from. Such a key is never changed by the color of the content.
    pub fn sets(&self, key: &str) -> bool {
        self.user.contains_key(key) || self.own.contains_key(key)
    }

    /// A corner of `r` px at the normal `style.radius`, rounder or squarer with it.
    pub fn round(&self, r: f32) -> f32 {
        (r * self.num("style.radius") / RADIUS).round()
    }

    /// The corner of a button, a chip or a switch `h` tall: a pill, unless the person
    /// chose the corners of controls (`style.control_radius`).
    pub fn pill(&self, h: f32) -> f32 {
        if self.sets("style.control_radius") {
            self.num("style.control_radius").min(h / 2.0)
        } else {
            h / 2.0
        }
    }

    /// The accent as an ink: for words and signs on a page, on its second tone or on a
    /// chosen row, where the accent of a light page alone is hard to read.
    pub fn accent_ink(&self) -> Color {
        use crate::color::{contrast, over, readable};
        let accent = self.color("palette.accent");
        let grounds = [over(self.color("palette.panel"), self.color("palette.soft2")), self.color("palette.tone")];
        match grounds.into_iter().min_by(|a, b| contrast(accent, *a).total_cmp(&contrast(accent, *b))) {
            Some(worst) if accent.alpha() == 1.0 => readable(accent, worst, 4.5),
            _ => accent,
        }
    }

    /// Light text on dark pages.
    pub fn is_dark(&self) -> bool {
        crate::color::luminance(self.color("palette.panel")) < crate::color::luminance(self.color("palette.text"))
    }

    /// How much of the content's color a page takes (`style.content_color`), 0 to 1.
    pub fn content_color(&self) -> f32 {
        crate::tint::strength(self.choice("style.content_color"))
    }

    pub fn color(&self, key: &str) -> Color {
        match self.vals.get(key) {
            Some(Val::C(c)) => *c,
            _ => missing(key, missing_color()),
        }
    }

    pub fn num(&self, key: &str) -> f32 {
        match self.vals.get(key) {
            Some(Val::N(n)) => *n,
            _ => missing(key, 0.0),
        }
    }

    /// How opaque window bodies are: `style.window_opacity` where the compositor
    /// blurs behind windows ([`crate::glass::compositor_blur`]), else 1. One
    /// value for every window, applied by the runtime under the app's own
    /// painting.
    pub fn window_opacity(&self) -> f32 {
        if crate::glass::compositor_blur() {
            self.num("style.window_opacity").clamp(0.5, 1.0)
        } else {
            1.0
        }
    }

    pub fn flag(&self, key: &str) -> bool {
        match self.vals.get(key) {
            Some(Val::F(b)) => *b,
            _ => missing(key, false),
        }
    }

    /// A [`Kind::Choice`] key: one of the words of its list.
    pub fn choice(&self, key: &str) -> &'static str {
        let options = match entry(key).map(|e| e.kind) {
            Some(Kind::Choice(o)) => o,
            _ => return missing(key, ""),
        };
        match self.vals.get(key) {
            Some(Val::I(i)) => options.get(*i as usize).copied().unwrap_or(""),
            _ => missing(key, ""),
        }
    }

    /// What decides the key: the user's file, else the theme files, else the default.
    pub fn spec(&self, key: &str) -> Value {
        if let Some(v) = self.specs.get(key) {
            return v.clone();
        }
        entry(key).map(default_value).unwrap_or(Value::Null)
    }

    /// The value the key would have without the user's file.
    pub fn base_spec(&self, key: &str) -> Value {
        if let Some(v) = self.specs.get(key).filter(|_| !self.user.contains_key(key)) {
            return v.clone();
        }
        preview(&self.base).and_then(|t| t.specs.get(key).cloned()).unwrap_or_else(|| entry(key).map(default_value).unwrap_or(Value::Null))
    }

    /// Whether the user's file sets this key.
    pub fn is_user(&self, key: &str) -> bool {
        self.user.contains_key(key)
    }

    /// The keys the user's file sets, with their values as written.
    pub fn user_values(&self) -> &FxMap<String, Value> {
        &self.user
    }
}

fn missing<T>(key: &str, v: T) -> T {
    debug_assert!(false, "theme key not registered: {key}");
    v
}

thread_local! {
    static SCHEMA: RefCell<Vec<&'static Entry>> = RefCell::new(BASE.iter().chain(crate::glass::ENTRIES).collect());
    static BUILTIN: RefCell<Vec<(&'static str, &'static str)>> = const { RefCell::new(Vec::new()) };
    static CURRENT: RefCell<Option<Rc<Theme>>> = const { RefCell::new(None) };
    /// The files changed since the theme was read: read them on the next use.
    static STALE: Cell<bool> = const { Cell::new(false) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
    /// The last generation given to a theme, worn ones too.
    static LAST: Cell<u64> = const { Cell::new(0) };
    /// The theme in the tones of a page, while its window is drawn ([`wear`]).
    static WORN: RefCell<Option<Rc<Worn>>> = const { RefCell::new(None) };
    /// The last few of them, for the generation they were made from.
    static TONED: RefCell<Vec<Rc<Worn>>> = const { RefCell::new(Vec::new()) };
    static TEXT_SCALE: Cell<f32> = const { Cell::new(1.0) };
    /// `style.text_antialias` as its index in [`TEXT_ANTIALIAS`].
    static TEXT_AA: Cell<u8> = const { Cell::new(0) };
    static ANIM_FACTOR: Cell<f32> = const { Cell::new(1.0) };
    static MOTION: Cell<Motion> = const { Cell::new(Motion { fast: 0.11, normal: 0.18, slow: 0.26, distance: 8.0, spring: false }) };
}

/// Adds keys to the schema (an application's own). Keys already there are kept.
pub fn register(entries: &'static [Entry]) {
    SCHEMA.with(|s| {
        let mut s = s.borrow_mut();
        for e in entries {
            if !s.iter().any(|x| x.key == e.key) {
                s.push(e);
            }
        }
    });
    // The next `current()` resolves the new keys too.
    CURRENT.with(|c| c.borrow_mut().take());
}

/// Adds a theme compiled into the program. The first one added is the one a
/// user's file without `extends` starts from.
pub fn add_builtin(id: &'static str, json: &'static str) {
    BUILTIN.with(|b| {
        let mut b = b.borrow_mut();
        if !b.iter().any(|(i, _)| *i == id) {
            b.push((id, json));
        }
    });
    CURRENT.with(|c| c.borrow_mut().take());
}

/// Every registered key, in registration order.
pub fn entries() -> Vec<&'static Entry> {
    SCHEMA.with(|s| s.borrow().clone())
}

/// The registered entry of `key`.
pub fn entry(key: &str) -> Option<&'static Entry> {
    SCHEMA.with(|s| s.borrow().iter().copied().find(|e| e.key == key))
}

/// A theme in the tones of a [`Tint`].
struct Worn {
    tint: Tint,
    /// The generation of the theme it was made from, and its own.
    from: u64,
    generation: u64,
    theme: Rc<Theme>,
}

/// Puts the theme back as it was when it goes ([`wear`]).
pub struct Wearing(Option<Option<Rc<Worn>>>);

impl Drop for Wearing {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            WORN.with(|w| *w.borrow_mut() = before);
        }
    }
}

/// How many toned themes are kept: a page, the one before it and a window more.
const TONED_KEPT: usize = 6;

/// Until the guard goes, [`current`] is the theme in the tones of `tint`: every control
/// drawn or colored meanwhile takes them. The runtime does it around the painting of a
/// window that has a tint ([`crate::app::Cx::set_tint`]); code that prepares colors
/// outside of it does it itself. `None`, or `style.content_color` grey: the theme as it
/// is. The keys the person set themselves stay ([`Theme::sets`]).
pub fn wear(tint: Option<Tint>) -> Wearing {
    let base = base();
    let k = base.content_color();
    let Some(tint) = tint.filter(|_| k > 0.0) else {
        return Wearing(Some(WORN.with(|w| w.borrow_mut().take())));
    };
    let from = GENERATION.with(|g| g.get());
    let worn = TONED.with(|t| {
        let mut t = t.borrow_mut();
        t.retain(|w| w.from == from);
        if let Some(i) = t.iter().position(|w| w.tint == tint) {
            let w = t.remove(i);
            t.push(w.clone());
            return w;
        }
        if t.len() >= TONED_KEPT {
            t.remove(0);
        }
        let w = Rc::new(Worn { tint, from, generation: next_generation(), theme: Rc::new(toned(&base, tint, k)) });
        t.push(w.clone());
        w
    });
    Wearing(Some(WORN.with(|w| w.borrow_mut().replace(worn))))
}

/// `base` with its palette in the tones of `tint`.
fn toned(base: &Theme, tint: Tint, k: f32) -> Theme {
    let p = tint.palette(base.is_dark(), k);
    let mut specs = base.specs.clone();
    for (key, c) in p.keys() {
        if !base.sets(key) {
            specs.insert(key.to_string(), Value::String(to_hex(c)));
        }
    }
    let vals = values(&specs);
    Theme { name: base.name.clone(), base: base.base.clone(), vals, specs, user: base.user.clone(), own: base.own.clone() }
}

/// `base` in plain greys where the person set no color of their own; the accent stays.
fn greyed(base: &Theme) -> Theme {
    let mut specs = base.specs.clone();
    for (key, c) in crate::tint::Palette::grey(base.is_dark()).keys() {
        if !base.sets(key) && !key.ends_with("accent") {
            specs.insert(key.to_string(), Value::String(to_hex(c)));
        }
    }
    let vals = values(&specs);
    Theme { name: base.name.clone(), base: base.base.clone(), vals, specs, user: base.user.clone(), own: base.own.clone() }
}

fn next_generation() -> u64 {
    LAST.with(|l| {
        l.set(l.get() + 1);
        l.get()
    })
}

/// The theme of the files, whatever the window being drawn wears.
pub fn base() -> Rc<Theme> {
    // Not while a window is drawn: its caches would see two themes in one picture.
    if WORN.with(|w| w.borrow().is_some()) {
        if let Some(t) = CURRENT.with(|c| c.borrow().clone()) {
            return t;
        }
    }
    unworn()
}

/// [`generation`] of [`base`].
pub fn base_generation() -> u64 {
    base();
    GENERATION.with(|g| g.get())
}

/// The theme in use, read from the files the first time.
pub fn current() -> Rc<Theme> {
    if let Some(t) = WORN.with(|w| w.borrow().as_ref().map(|w| w.theme.clone())) {
        return t;
    }
    unworn()
}

fn unworn() -> Rc<Theme> {
    if STALE.with(|s| s.replace(false)) {
        reload();
    }
    if let Some(t) = CURRENT.with(|c| c.borrow().clone()) {
        return t;
    }
    let t = Rc::new(load().unwrap_or_else(|e| {
        eprintln!("lite-ui theme: {e}; using the defaults");
        resolve(String::new(), String::new(), FxMap::default(), FxMap::default())
    }));
    set_current(t.clone());
    t
}

fn set_current(t: Rc<Theme>) {
    let t = if t.content_color() <= 0.0 { Rc::new(greyed(&t)) } else { t };
    TEXT_SCALE.with(|s| s.set(t.num("style.text_scale")));
    let aa = TEXT_ANTIALIAS.iter().position(|w| *w == t.choice("style.text_antialias")).unwrap_or(0);
    TEXT_AA.with(|a| a.set(aa as u8));
    let speed = t.num("style.animation_speed");
    ANIM_FACTOR.with(|a| a.set(if speed <= 0.0 || t.flag("style.reduced_motion") { 0.0 } else { 1.0 / speed }));
    MOTION.with(|m| {
        m.set(Motion {
            fast: t.num("style.motion_fast") / 1000.0,
            normal: t.num("style.motion_normal") / 1000.0,
            slow: t.num("style.motion_slow") / 1000.0,
            distance: t.num("style.motion_distance"),
            spring: t.choice("style.motion_curve") == "spring",
        })
    });
    let next = next_generation();
    GENERATION.with(|g| g.set(next));
    CURRENT.with(|c| *c.borrow_mut() = Some(t));
}

/// A theme of `json` alone, for a test on this thread ([`test_put`] puts one back).
#[cfg(test)]
pub(crate) fn test_set(json: &str) {
    let mut user = FxMap::default();
    flatten(&parse(json).expect("json"), "", &mut user);
    test_put(Rc::new(resolve(String::new(), String::new(), FxMap::default(), user)));
}

#[cfg(test)]
pub(crate) fn test_put(t: Rc<Theme>) {
    set_current(t);
}

/// Has the theme read on its first use on this thread, also when that is a measure of
/// text: a layout made before anything was drawn would else ignore the text size.
pub(crate) fn start() {
    if CURRENT.with(|c| c.borrow().is_none()) {
        STALE.with(|s| s.set(true));
    }
}

/// Marks the theme files as changed: they are read again the next time the theme is
/// used. An app that is not on screen then pays nothing for an edit.
pub fn invalidate() {
    crate::glass::invalidate();
    STALE.with(|s| s.set(true));
}

/// Reads the theme files again. True when the theme changed; a file that does not
/// parse leaves the current theme as it is.
pub fn reload() -> bool {
    match load() {
        Ok(t) => {
            let same = CURRENT.with(|c| c.borrow().as_ref().is_some_and(|o| o.vals == t.vals && o.user == t.user && o.base == t.base));
            if !same {
                set_current(Rc::new(t));
            }
            // The wallpaper copy behind glass areas follows the shell settings.
            crate::glass::reload() | !same
        }
        Err(e) => {
            eprintln!("lite-ui theme: {e}; keeping the current theme");
            false
        }
    }
}

/// Counts theme changes, for caches drawn with theme colors.
pub fn generation() -> u64 {
    if let Some(g) = WORN.with(|w| w.borrow().as_ref().map(|w| w.generation)) {
        return g;
    }
    current();
    GENERATION.with(|g| g.get())
}

/// `style.text_scale`, read on every text call without a lookup. Text sizes are
/// changed by it while drawing and measuring ([`text_size`]); code that places lines by
/// hand uses [`line`].
#[inline]
pub fn text_scale() -> f32 {
    if STALE.with(|s| s.get()) {
        current();
    }
    TEXT_SCALE.with(|s| s.get())
}

/// Above this size the text grows less than `style.text_scale` says, down to
/// [`LARGE_SHARE`] of it from `LARGE` up: a title is easy to read as it is, and with
/// all of the growth it would push out what stands around it.
const SMALL: f32 = 15.0;
const LARGE: f32 = 32.0;
const LARGE_SHARE: f32 = 0.35;

/// The size text of `size` is drawn at, with the user's text size.
#[inline]
pub fn text_size(size: f32) -> f32 {
    let k = text_scale();
    if k == 1.0 {
        return size;
    }
    if k < 1.0 || size <= SMALL {
        return size * k;
    }
    let t = ((size - SMALL) / (LARGE - SMALL)).min(1.0);
    size * (1.0 + (k - 1.0) * (1.0 - t * (1.0 - LARGE_SHARE)))
}

/// Text at the size asked for, whatever the user's text size, until the guard goes:
/// for the content of a document (a slide, a sheet's cells, a printed page), which has
/// its own sizes and its own zoom.
///
/// ```
/// let _g = lite_ui::theme::unscaled();
/// assert_eq!(lite_ui::theme::text_size(20.0), 20.0);
/// ```
pub fn unscaled() -> Unscaled {
    let was = text_scale();
    TEXT_SCALE.with(|s| s.set(1.0));
    Unscaled(was)
}

/// Puts the user's text size back when it goes ([`unscaled`]).
pub struct Unscaled(f32);

impl Drop for Unscaled {
    fn drop(&mut self) {
        TEXT_SCALE.with(|s| s.set(self.0));
    }
}

/// Sets the text size of this thread, for a worker that measures text (it reads no
/// theme): the value of [`text_scale`] on the window's thread.
pub fn set_text_scale(k: f32) {
    TEXT_SCALE.with(|s| s.set(k));
}

/// The height of a line that is `h` tall at the normal text size: taller with larger
/// text, so lines never run into each other, and never shorter.
#[inline]
pub fn line(h: f32) -> f32 {
    let k = text_scale();
    if k <= 1.0 {
        h
    } else {
        (h * k).round()
    }
}

/// `style.text_antialias`, read on every text call without a lookup: 0 grayscale,
/// 1 rgb, 2 bgr.
#[inline]
pub(crate) fn text_antialias() -> u8 {
    if STALE.with(|s| s.get()) {
        current();
    }
    TEXT_AA.with(|a| a.get())
}

/// The theme's motion values (`style.motion_*`), seconds and pixels.
#[derive(Clone, Copy)]
struct Motion {
    fast: f32,
    normal: f32,
    slow: f32,
    distance: f32,
    spring: bool,
}

fn motion() -> Motion {
    if STALE.with(|s| s.get()) {
        current();
    }
    MOTION.with(|m| m.get())
}

/// How long a motion of `dur` takes with this theme: the standard durations of
/// [`crate::anim`] are the theme's own, all of them follow its speed.
pub(crate) fn anim_dur(dur: std::time::Duration) -> std::time::Duration {
    let (m, f) = (motion(), anim_factor());
    let own = if dur == crate::anim::FAST {
        m.fast
    } else if dur == crate::anim::NORMAL {
        m.normal
    } else if dur == crate::anim::SLOW {
        m.slow
    } else {
        dur.as_secs_f32()
    };
    std::time::Duration::from_secs_f32((own * f).max(0.0))
}

/// How far a menu travels as it opens (`style.motion_distance`).
pub(crate) fn motion_distance() -> f32 {
    motion().distance
}

/// Whether what moves swings a little (`style.motion_curve`).
pub(crate) fn motion_spring() -> bool {
    motion().spring
}

/// How much longer animations last: 1 / `style.animation_speed`; 0 when off or with
/// `style.reduced_motion`.
#[inline]
pub(crate) fn anim_factor() -> f32 {
    if STALE.with(|s| s.get()) {
        current();
    }
    ANIM_FACTOR.with(|a| a.get())
}

// ---------- files ----------

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}

/// `$XDG_CONFIG_HOME/lite`, or `~/.config/lite`.
pub fn config_dir() -> PathBuf {
    std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".config")).join("lite")
}

/// The user's theme file.
pub fn user_file() -> PathBuf {
    config_dir().join("theme.json")
}

/// Where the user's own saved themes go.
pub fn user_themes_dir() -> PathBuf {
    config_dir().join("themes")
}

/// Where theme `id` may keep icons of its own: `<theme dir>/<id>/icons/`, in the
/// order themes are looked up ([`crate::icon`] reads them).
pub fn icon_dirs(id: &str) -> Vec<PathBuf> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return Vec::new();
    }
    theme_dirs().iter().map(|d| d.join(id).join("icons")).collect()
}

fn theme_dirs() -> [PathBuf; 3] {
    [user_themes_dir(), PathBuf::from("/usr/local/share/lite/themes"), PathBuf::from("/usr/share/lite/themes")]
}

/// The text of theme `id`: a file, else a built-in theme.
fn source(id: &str) -> Option<String> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return None;
    }
    for dir in theme_dirs() {
        if let Ok(s) = std::fs::read_to_string(dir.join(format!("{id}.json"))) {
            return Some(s);
        }
    }
    BUILTIN.with(|b| b.borrow().iter().find(|(i, _)| *i == id).map(|(_, j)| j.to_string()))
}

fn default_base() -> String {
    BUILTIN.with(|b| b.borrow().first().map(|(i, _)| i.to_string())).unwrap_or_default()
}

/// Parses a theme file: JSON with `//` comment lines.
pub fn parse(text: &str) -> Result<Map<String, Value>, String> {
    let clean: Vec<&str> = text.lines().map(|l| if l.trim_start().starts_with("//") { "" } else { l }).collect();
    match serde_json::from_str::<Value>(&clean.join("\n")) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err("the file is not a JSON object".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// `{"bar": {"height": 30}}` and `{"bar.height": 30}` both become `bar.height`.
/// `name` and `extends` at the top are not keys.
fn flatten(m: &Map<String, Value>, prefix: &str, out: &mut FxMap<String, Value>) {
    for (k, v) in m {
        if prefix.is_empty() && (k == "name" || k == "extends") {
            continue;
        }
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        match v {
            Value::Object(inner) => flatten(inner, &key, out),
            _ => {
                out.insert(key, v.clone());
            }
        }
    }
}

/// The keys of theme `id` and the ones it extends; returns its display name.
/// `own` gets the keys of those that are not built in.
fn chain(id: &str, depth: u8, out: &mut FxMap<String, Value>, own: &mut FxMap<String, ()>) -> Result<String, String> {
    let text = source(id).ok_or_else(|| format!("no theme named {id:?}"))?;
    let m = parse(&text).map_err(|e| format!("theme {id}: {e}"))?;
    if let Some(parent) = m.get("extends").and_then(Value::as_str) {
        if depth < 8 && parent != id {
            if let Err(e) = chain(parent, depth + 1, out, own) {
                eprintln!("lite-ui theme: {e}");
            }
        }
    }
    if !BUILTIN.with(|b| b.borrow().iter().any(|(i, _)| *i == id)) {
        let mut keys = FxMap::default();
        flatten(&m, "", &mut keys);
        own.extend(keys.into_keys().map(|k| (k, ())));
    }
    flatten(&m, "", out);
    Ok(m.get("name").and_then(Value::as_str).unwrap_or(id).to_string())
}

fn load() -> Result<Theme, String> {
    let path = user_file();
    let user_map = match std::fs::read_to_string(&path) {
        Ok(t) => parse(&t).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(_) => Map::new(),
    };
    let base = user_map.get("extends").and_then(Value::as_str).map(str::to_string).unwrap_or_else(default_base);
    let (mut specs, mut own) = (FxMap::default(), FxMap::default());
    let name = if base.is_empty() {
        String::new()
    } else {
        chain(&base, 0, &mut specs, &mut own).unwrap_or_else(|e| {
            eprintln!("lite-ui theme: {e}");
            base.clone()
        })
    };
    let mut user = FxMap::default();
    flatten(&user_map, "", &mut user);
    Ok(Theme { own, ..resolve(name, base, specs, user) })
}

/// Theme `id` on its own, without the user's file: for previews.
pub fn preview(id: &str) -> Option<Theme> {
    let (mut specs, mut own) = (FxMap::default(), FxMap::default());
    let name = chain(id, 0, &mut specs, &mut own).ok()?;
    Some(Theme { own, ..resolve(name, id.to_string(), specs, FxMap::default()) })
}

/// A theme that can be chosen.
#[derive(Clone, Debug)]
pub struct ThemeInfo {
    pub id: String,
    pub name: String,
    /// Saved by the user (in [`user_themes_dir`]), so it can be deleted.
    pub user: bool,
}

/// Built-in themes first, then the files, each id once.
pub fn list() -> Vec<ThemeInfo> {
    let mut out: Vec<ThemeInfo> = Vec::new();
    let mut add = |id: String, user: bool| {
        if out.iter().any(|t| t.id == id) {
            return;
        }
        let name = source(&id).and_then(|s| parse(&s).ok()).and_then(|m| m.get("name").and_then(Value::as_str).map(str::to_string)).unwrap_or_else(|| id.clone());
        out.push(ThemeInfo { id, name, user });
    };
    for id in BUILTIN.with(|b| b.borrow().iter().map(|(i, _)| i.to_string()).collect::<Vec<_>>()) {
        add(id, false);
    }
    for (i, dir) in theme_dirs().iter().enumerate() {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut ids: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string))
            .collect();
        ids.sort();
        for id in ids {
            add(id, i == 0);
        }
    }
    out
}

// ---------- writing ----------

/// Nests flat keys back into sections, sorted, for a readable file.
fn nest(values: &FxMap<String, Value>) -> Map<String, Value> {
    let mut keys: Vec<&String> = values.keys().collect();
    keys.sort();
    let mut out = Map::new();
    for k in keys {
        let v = values[k].clone();
        match k.split_once('.') {
            Some((section, rest)) => {
                let s = out.entry(section.to_string()).or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(m) = s {
                    m.insert(rest.to_string(), v);
                }
            }
            None => {
                out.insert(k.clone(), v);
            }
        }
    }
    out
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Writes the user's theme: theme `base` with `values` (flat keys) on top. The
/// file is rewritten whole, so comments in it are lost.
pub fn write_user(base: &str, values: &FxMap<String, Value>) -> std::io::Result<()> {
    let mut m = Map::new();
    m.insert("extends".into(), Value::String(base.to_string()));
    m.extend(nest(values));
    write_atomic(&user_file(), &(serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default() + "\n"))
}

/// Turns a display name into a file id: `My blue` gives `my-blue`.
pub fn id_for(name: &str) -> String {
    let mut id = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            id.push(c);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_string()
}

/// Saves the theme in use, the user's changes included, as a new theme `name` in
/// [`user_themes_dir`]. Returns its id.
pub fn save_as(name: &str) -> std::io::Result<String> {
    let id = id_for(name);
    if id.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty name"));
    }
    let t = current();
    let mut m = Map::new();
    m.insert("name".into(), Value::String(name.trim().to_string()));
    if !t.base.is_empty() && t.base != id {
        m.insert("extends".into(), Value::String(t.base.clone()));
    }
    m.extend(nest(&t.user));
    write_atomic(&user_themes_dir().join(format!("{id}.json")), &(serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default() + "\n"))?;
    Ok(id)
}

/// Deletes a theme the user saved.
pub fn delete(id: &str) -> std::io::Result<()> {
    if id_for(id) != id {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad id"));
    }
    std::fs::remove_file(user_themes_dir().join(format!("{id}.json")))
}

// ---------- resolving ----------

fn default_value(e: &Entry) -> Value {
    match e.kind {
        Kind::Color => Value::String(e.default.to_string()),
        Kind::Number { .. } => e.default.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number).unwrap_or(Value::Null),
        Kind::Flag => Value::Bool(e.default == "true"),
        Kind::Choice(_) => Value::String(e.default.to_string()),
    }
}

struct Resolver<'a> {
    index: FxMap<&'static str, &'static Entry>,
    specs: &'a FxMap<String, Value>,
    vals: FxMap<&'static str, Val>,
}

impl Resolver<'_> {
    fn key(&mut self, key: &str, depth: u8) -> Option<Val> {
        let e = *self.index.get(key)?;
        if let Some(v) = self.vals.get(e.key) {
            return Some(*v);
        }
        let spec = self.specs.get(e.key);
        let v = match spec.map(|s| self.value(e, s, depth)) {
            Some(Ok(v)) => v,
            other => {
                if let Some(Err(why)) = other {
                    eprintln!("lite-ui theme: {}: {why}; using the default", e.key);
                }
                match self.value(e, &default_value(e), depth) {
                    Ok(v) => v,
                    Err(_) => match e.kind {
                        Kind::Color => Val::C(missing_color()),
                        Kind::Number { min, .. } => Val::N(min),
                        Kind::Flag => Val::F(false),
                        Kind::Choice(_) => Val::I(0),
                    },
                }
            }
        };
        self.vals.insert(e.key, v);
        Some(v)
    }

    fn value(&mut self, e: &Entry, spec: &Value, depth: u8) -> Result<Val, String> {
        match e.kind {
            Kind::Color => {
                let s = spec.as_str().ok_or("a color is a string such as \"#6fa8ff\"")?;
                self.color(s, depth).map(Val::C)
            }
            Kind::Number { min, max, .. } => {
                let n = spec.as_f64().ok_or("not a number")? as f32;
                Ok(Val::N(n.clamp(min, max)))
            }
            Kind::Flag => spec.as_bool().map(Val::F).ok_or_else(|| "not true or false".into()),
            Kind::Choice(options) => {
                let s = spec.as_str().ok_or("not a word")?;
                match options.iter().position(|o| *o == s) {
                    Some(i) => Ok(Val::I(i as u8)),
                    None => Err(format!("{s:?} is not one of {}", options.join(", "))),
                }
            }
        }
    }

    fn color(&mut self, s: &str, depth: u8) -> Result<Color, String> {
        let s = s.trim();
        let (head, opacity) = match s.split_once('/') {
            Some((h, o)) => (h.trim(), Some(parse_opacity(o)?)),
            None => (s, None),
        };
        let mut c = if let Some(name) = head.strip_prefix('@') {
            if depth > 8 {
                return Err("references go too deep (a loop?)".into());
            }
            let key = if name.contains('.') { name.to_string() } else { format!("palette.{name}") };
            match self.key(&key, depth + 1) {
                Some(Val::C(c)) => c,
                Some(_) => return Err(format!("{key} is not a color")),
                None => return Err(format!("no key {key}")),
            }
        } else {
            parse_hex(head)?
        };
        if let Some(o) = opacity {
            c.apply_opacity(o);
        }
        Ok(c)
    }
}

/// Reads a color as written in a theme file (`#rrggbb`, `@accent/20%`...) against
/// the current theme: for editors that check what the user types.
pub fn check_color(spec: &str) -> Result<Color, String> {
    let s = spec.trim();
    let (head, opacity) = match s.split_once('/') {
        Some((h, o)) => (h.trim(), Some(parse_opacity(o)?)),
        None => (s, None),
    };
    let mut c = if let Some(name) = head.strip_prefix('@') {
        let key = if name.contains('.') { name.to_string() } else { format!("palette.{name}") };
        match entry(&key) {
            Some(e) if e.kind == Kind::Color => current().color(&key),
            Some(_) => return Err(format!("{key} is not a color")),
            None => return Err(format!("no key {key}")),
        }
    } else {
        parse_hex(head)?
    };
    if let Some(o) = opacity {
        c.apply_opacity(o);
    }
    Ok(c)
}

/// `40%` or `0.4`.
fn parse_opacity(s: &str) -> Result<f32, String> {
    let s = s.trim();
    let v = match s.strip_suffix('%') {
        Some(p) => p.trim().parse::<f32>().map(|v| v / 100.0),
        None => s.parse::<f32>(),
    };
    v.map(|v| v.clamp(0.0, 1.0)).map_err(|_| format!("bad opacity {s:?}"))
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_hex(s: &str) -> Result<Color, String> {
    let h = s.strip_prefix('#').ok_or_else(|| format!("{s:?} is not a color"))?;
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("x"), 16);
    let nib = |i: usize| u8::from_str_radix(h.get(i..i + 1).unwrap_or("x"), 16).map(|v| v * 17);
    let (r, g, b, a) = match h.len() {
        3 => (nib(0), nib(1), nib(2), Ok(255)),
        6 => (byte(0), byte(2), byte(4), Ok(255)),
        8 => (byte(0), byte(2), byte(4), byte(6)),
        _ => return Err(format!("{s:?} is not #rgb, #rrggbb or #rrggbbaa")),
    };
    match (r, g, b, a) {
        (Ok(r), Ok(g), Ok(b), Ok(a)) => Ok(Color::from_rgba8(r, g, b, a)),
        _ => Err(format!("{s:?} has a non-hex digit")),
    }
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn to_hex(c: Color) -> String {
    let c = c.to_color_u8();
    if c.alpha() == 255 {
        format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue(), c.alpha())
    }
}

fn resolve(name: String, base: String, mut specs: FxMap<String, Value>, user: FxMap<String, Value>) -> Theme {
    for (k, v) in &user {
        specs.insert(k.clone(), v.clone());
    }
    for k in specs.keys() {
        if entry(k).is_none() {
            eprintln!("lite-ui theme: unknown key {k}");
        }
    }
    let vals = values(&specs);
    Theme { name, base, vals, specs, user, own: FxMap::default() }
}

/// Every key of the schema with the values `specs` gives.
fn values(specs: &FxMap<String, Value>) -> FxMap<&'static str, Val> {
    let schema = entries();
    let mut r = Resolver { index: schema.iter().map(|e| (e.key, *e)).collect(), specs, vals: FxMap::default() };
    for e in &schema {
        r.key(e.key, 0);
    }
    r.vals
}

// ---------- watching ----------

/// Wakes up when a file in the config folder (or its `themes`) changes.
pub struct Watcher {
    fd: OwnedFd,
}

impl Watcher {
    pub fn new() -> Option<Watcher> {
        use rustix::fs::inotify::{add_watch, init, CreateFlags, WatchFlags};
        let dir = config_dir();
        let themes = user_themes_dir();
        std::fs::create_dir_all(&themes).ok()?;
        let fd = init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC).ok()?;
        // Not CREATE: a new file is reported again when it is closed after writing.
        let flags = WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO | WatchFlags::DELETE;
        add_watch(&fd, &dir, flags).ok()?;
        add_watch(&fd, &themes, flags).ok()?;
        Some(Watcher { fd })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Drains the pending events; true when one may concern a theme file.
    pub fn changed(&self) -> bool {
        let mut buf = [0u8; 4096];
        let mut any = false;
        loop {
            match rustix::io::read(&self.fd, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    // Event names are NUL-padded file names: look for a name ending
                    // in ".json" (not "theme.json.tmp", written before a rename).
                    any |= buf[..n].windows(6).any(|w| w == b".json\0");
                    // The shell settings name the wallpaper (glass areas copy it).
                    any |= buf[..n].windows(14).any(|w| w == b"settings.conf\0");
                }
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(json: &str) -> Theme {
        let mut user = FxMap::default();
        flatten(&parse(json).unwrap(), "", &mut user);
        resolve(String::new(), String::new(), FxMap::default(), user)
    }

    #[test]
    fn text_sizes_follow_the_setting() {
        start();
        set_text_scale(1.0);
        assert_eq!((text_size(13.0), line(24.0)), (13.0, 24.0));
        set_text_scale(1.6);
        // Small text grows by all of it, titles by less, and never past a larger size.
        assert!((text_size(12.0) - 12.0 * 1.6).abs() < 0.01);
        assert!(text_size(48.0) < 48.0 * 1.6);
        let mut last = 0.0;
        for i in 8..80 {
            let s = text_size(i as f32);
            assert!(s > last && s >= i as f32, "{i}: {s} after {last}");
            last = s;
        }
        assert_eq!(line(20.0), 32.0);
        // Rows never get lower than they were drawn for.
        set_text_scale(0.8);
        assert_eq!(line(20.0), 20.0);
        assert!((text_size(20.0) - 16.0).abs() < 0.01);
        {
            let _g = unscaled();
            assert_eq!((text_size(20.0), text_scale()), (20.0, 1.0));
        }
        assert_eq!(text_scale(), 0.8);
        set_text_scale(1.0);
    }

    #[test]
    fn defaults_and_references() {
        let t = theme("{}");
        assert_eq!(t.color("palette.accent"), parse_hex("#6fa8ff").unwrap());
        assert_eq!(t.color("control.switch_on"), t.color("palette.accent"));
        assert_eq!(t.num("style.radius"), 18.0);
        assert!(t.flag("style.shadows"));
    }

    #[test]
    fn a_window_wears_the_tones_of_its_page() {
        test_set(r##"{"style": {"radius": 9}}"##);
        let plain = current();
        let g = generation();
        let warm = Tint::new(25.0, 0.05);
        {
            let _w = wear(Some(warm));
            let t = current();
            assert_ne!(t.color("palette.panel"), plain.color("palette.panel"));
            assert_eq!(t.color("control.switch_on"), t.color("palette.accent"), "controls follow");
            assert_eq!(t.num("style.radius"), 9.0, "the person's own values stay");
            assert_eq!(base().color("palette.panel"), plain.color("palette.panel"));
            let worn = generation();
            assert_ne!(worn, g);
            {
                let _sober = wear(None);
                assert_eq!(generation(), g);
            }
            assert_eq!(generation(), worn);
        }
        assert_eq!(generation(), g);
        let again = {
            let _w = wear(Some(warm));
            generation()
        };
        let _w = wear(Some(warm));
        assert_eq!(generation(), again, "kept, not made again");
    }

    #[test]
    fn a_persons_accent_and_grey_win_over_the_content() {
        test_set(r##"{"palette": {"accent": "#ff00aa"}}"##);
        {
            let _w = wear(Some(Tint::new(160.0, 0.06)));
            assert_eq!(current().color("palette.accent"), parse_hex("#ff00aa").unwrap());
        }
        test_set(r##"{"style": {"content_color": "grey"}, "palette": {"tone": "#103050"}}"##);
        let g = generation();
        let _w = wear(Some(Tint::new(160.0, 0.06)));
        assert_eq!(generation(), g);
        let t = current();
        assert_eq!(t.color("palette.panel"), parse_hex("#1e1e1e").unwrap());
        assert_eq!(t.color("palette.tone"), parse_hex("#103050").unwrap(), "the person's own stays");
        assert_eq!(t.color("palette.accent"), parse_hex("#6fa8ff").unwrap(), "the theme's accent too");
        assert!(crate::tint::grey());
        test_set(r##"{"palette": {"panel": "#ffffff", "text": "#000000"}, "style": {"content_color": "grey"}}"##);
        assert_eq!(current().color("palette.tone"), parse_hex("#e4e4e4").unwrap(), "a light theme gives the light greys");
    }

    #[test]
    fn overrides_follow_the_palette() {
        let t = theme(
            r##"{
            // a comment line
            "palette": { "accent": "#ff0000" },
            "control.selection": "@accent/50%",
            "style": { "radius": 99, "shadows": false }
        }"##,
        );
        assert_eq!(t.color("control.switch_on"), parse_hex("#ff0000").unwrap());
        let sel = t.color("control.selection").to_color_u8();
        assert_eq!((sel.red(), sel.alpha()), (255, 128));
        assert_eq!(t.num("style.radius"), 28.0, "clamped to the range");
        assert!(!t.flag("style.shadows"));
    }

    #[test]
    fn bad_values_fall_back() {
        let t = theme(r##"{ "palette": { "accent": "blue", "text": "@nothing" }, "style": { "radius": "big" } }"##);
        assert_eq!(t.color("palette.accent"), parse_hex("#6fa8ff").unwrap());
        assert_eq!(t.color("palette.text"), parse_hex("#eef2f7").unwrap());
        assert_eq!(t.num("style.radius"), 18.0);
    }

    #[test]
    fn loops_do_not_hang() {
        let t = theme(r#"{ "palette": { "accent": "@text", "text": "@accent" } }"#);
        let _ = t.color("palette.accent");
    }

    #[test]
    fn choices() {
        let t = theme("{}");
        assert_eq!(t.choice("icons.set"), "slot-beauty");
        assert!(!t.flag("icons.tint"));
        let t = theme(r#"{ "icons": { "set": "infinity", "tint": true } }"#);
        assert_eq!(t.choice("icons.set"), "infinity");
        assert!(t.flag("icons.tint"));
        let t = theme(r#"{ "icons.set": "nothing" }"#);
        assert_eq!(t.choice("icons.set"), "slot-beauty", "an unknown word keeps the default");
    }

    #[test]
    fn hex_forms() {
        assert_eq!(parse_hex("#fff").unwrap(), Color::WHITE);
        assert_eq!(to_hex(parse_hex("#12345678").unwrap()), "#12345678");
        assert!(parse_hex("123456").is_err());
        assert_eq!(id_for("  My Blue theme! "), "my-blue-theme");
    }
}
