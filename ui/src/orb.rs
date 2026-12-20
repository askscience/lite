//! The AI button: its gestures, its plate and its states, around the dot grid
//! ([`crate::dots`]). LiteAura: `sphere.js` (gestures and states), `sphere.css`
//! (the plates, borders and states) and the dock rules of `fullscreen.css`
//! (a round, icon-sized button).
//!
//! [`Gestures`] turns presses into LiteAura's vocabulary: a tap (fired 500 ms
//! after the release when no second tap came), a double tap (three ways to see
//! one, the late one included), a long press (400 ms) and its release. Only the
//! primary button counts: the app sends the others elsewhere (a right click is
//! the menu).
//!
//! [`Orb`] is the button itself: the plate of the theme's look (`orb.style`,
//! `orb.color`, `orb.border`, `orb.radius`), the dots of its effect
//! (`orb.effect`, `orb.react`), the state (muted while disabled or warming, the
//! error color for 2 s), the pressed look and the ring that breathes while the
//! agent asks something. The app hands it messages and pointer presses, calls
//! [`Orb::tick`] once a loop turn and repaints [`Orb::area`] when it says so.
//! At rest nothing runs: [`Orb::animating`] is false and no frame is asked for.

use resvg::tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Pixmap, PixmapPaint, Point, RadialGradient, Shader, SpreadMode, Transform,
};

use crate::canvas::{fill_ring, fill_rrect, paint as solid, rrect_path, Canvas};
use crate::color::fade;
use crate::dots::{Demo, Dots, Effect, Frame, React, Signal, Voice};
use crate::geom::R;
use crate::theme::{self, Theme};

/// A press held this long is a long press (LiteAura `LONG_PRESS_MS`).
pub const LONG_PRESS_MS: f64 = 400.0;
/// Two taps within this are a double tap; a single tap fires this long after
/// its release (LiteAura `DOUBLE_TAP_MS`).
pub const DOUBLE_TAP_MS: f64 = 500.0;
/// A second tap this soon after the single tap fired still makes a double tap
/// (LiteAura `LATE_DOUBLE_TAP_MS`).
pub const LATE_DOUBLE_TAP_MS: f64 = 300.0;
/// An error shows this long, then the button is idle again.
pub const ERROR_MS: f64 = 2000.0;
/// One breath of the ring while the agent asks.
pub const ASKS_MS: f64 = 2800.0;
/// The pressed look: `translateY(1px) scale(.94)`.
pub const PRESS_SCALE: f32 = 0.94;
/// How far the asks ring reaches outside the button (offset 7 + width 2).
pub const RING_REACH: f32 = 10.0;

// ---------- gestures ----------

/// What a press on the button meant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gesture {
    Tap,
    DoubleTap,
    LongPressStart,
    LongPressEnd,
}

/// LiteAura's gesture vocabulary on one button, on a millisecond clock (the
/// app passes [`crate::dots::now_ms`]). Call [`Gestures::poll`] each loop turn
/// and wake up by [`Gestures::deadline`].
#[derive(Clone, Debug, Default)]
pub struct Gestures {
    pressed: bool,
    press_timer: Option<f64>,
    press_start: f64,
    conversation: bool,
    long_fired: bool,
    last_tap_at: Option<f64>,
    single_timer: Option<(f64, f64)>,
    last_single_fired_at: Option<f64>,
    pending_double: bool,
}

impl Gestures {
    /// Whether the primary button is down on the button.
    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// A conversation is on (LiteAura `setConversationMode`): a long press then
    /// starts nothing new.
    pub fn set_conversation(&mut self, on: bool) {
        self.conversation = on;
    }

    /// The primary button went down on the button.
    pub fn press(&mut self, now: f64) {
        self.pressed = true;
        // A second press while a single tap is pending: a double tap in progress.
        if self.single_timer.take().is_some() {
            self.pending_double = true;
            self.last_tap_at = None;
        }
        self.press_start = now;
        self.long_fired = false;
        self.press_timer = Some(now + LONG_PRESS_MS);
    }

    /// The primary button went up (or the press was cancelled).
    pub fn release(&mut self, now: f64) -> Option<Gesture> {
        if !self.pressed {
            return None;
        }
        self.pressed = false;
        // The long press fired during this gesture: releasing always ends it.
        if self.long_fired {
            self.long_fired = false;
            self.conversation = false;
            return Some(Gesture::LongPressEnd);
        }
        self.press_timer.take()?;
        if now - self.press_start >= LONG_PRESS_MS {
            return None;
        }
        if self.pending_double {
            self.pending_double = false;
            self.last_tap_at = None;
            return Some(Gesture::DoubleTap);
        }
        // A slow double click: the single tap just fired, the second is here.
        if self.last_single_fired_at.is_some_and(|t| now - t < LATE_DOUBLE_TAP_MS) {
            self.last_single_fired_at = None;
            self.last_tap_at = None;
            return Some(Gesture::DoubleTap);
        }
        if self.last_tap_at.is_some_and(|t| now - t < DOUBLE_TAP_MS) {
            self.single_timer = None;
            self.last_tap_at = None;
            return Some(Gesture::DoubleTap);
        }
        self.last_tap_at = Some(now);
        self.single_timer = Some((now + DOUBLE_TAP_MS, now));
        None
    }

    /// The timers: the long press starting, a single tap firing.
    pub fn poll(&mut self, now: f64) -> Option<Gesture> {
        if self.press_timer.is_some_and(|t| now >= t) {
            self.press_timer = None;
            if !self.conversation {
                self.conversation = true;
                self.long_fired = true;
                return Some(Gesture::LongPressStart);
            }
        }
        if let Some((at, id)) = self.single_timer {
            if now >= at {
                self.single_timer = None;
                if self.last_tap_at == Some(id) {
                    self.last_single_fired_at = Some(now);
                    self.last_tap_at = None;
                    return Some(Gesture::Tap);
                }
            }
        }
        None
    }

    /// When [`Gestures::poll`] has something to do next.
    pub fn deadline(&self) -> Option<f64> {
        match (self.press_timer, self.single_timer.map(|(t, _)| t)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

// ---------- the look ----------

/// The plate (theme key `orb.style`, LiteAura `orb_style`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Accent,
    /// The theme's own surface ("Dock" in LiteAura's settings).
    Bar,
    Dark,
    Light,
    Aurora,
}

pub const STYLES: &[&str] = &["accent", "bar", "dark", "light", "aurora"];
pub const COLORS: &[&str] = &["accent", "palette"];
pub const BORDERS: &[&str] = &["none", "hairline", "palette"];

/// The border (theme key `orb.border`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Border {
    None,
    Hairline,
    /// A ring of every accent.
    Palette,
}

/// Everything the theme says about the button.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub style: Style,
    /// The accent plate wears every accent (`orb.color` = `palette`).
    pub palette: bool,
    pub border: Border,
    /// 0 (square) to 0.5 (a circle on a square button).
    pub roundness: f32,
    pub effect: Effect,
    pub react: React,
    pub reduced: bool,
}

impl Look {
    pub fn from_theme(t: &Theme) -> Look {
        let style = match t.choice("orb.style") {
            "accent" => Style::Accent,
            "bar" => Style::Bar,
            "dark" => Style::Dark,
            "light" => Style::Light,
            _ => Style::Aurora,
        };
        let border = match t.choice("orb.border") {
            "none" => Border::None,
            "hairline" => Border::Hairline,
            _ => Border::Palette,
        };
        Look {
            style,
            palette: t.choice("orb.color") == "palette",
            border,
            roundness: (t.num("orb.radius") / 100.0).clamp(0.0, 0.5),
            effect: Effect::from_name(t.choice("orb.effect")),
            react: React::from_name(t.choice("orb.react")),
            reduced: reduced_motion(t),
        }
    }

    /// The corner radius on a `w`×`h` button.
    pub fn radius(&self, w: f32, h: f32) -> f32 {
        self.roundness * w.min(h)
    }
}

/// Reduced motion: the theme key `style.reduced_motion`, or animations turned
/// off (`style.animation_speed` 0).
pub fn reduced_motion(t: &Theme) -> bool {
    t.flag("style.reduced_motion") || t.num("style.animation_speed") <= 0.0
}

/// The dots' color on this look (`muted`/`error` as the state says).
pub fn ink(t: &Theme, look: &Look, error: bool) -> Color {
    if error && look.style != Style::Accent {
        return t.color("orb.error");
    }
    t.color(match look.style {
        Style::Accent => "orb.accent_ink",
        Style::Bar => "orb.bar_ink",
        Style::Dark => "orb.dark_ink",
        Style::Light => "orb.light_ink",
        Style::Aurora => "orb.aurora_ink",
    })
}

fn gradient(a: Color, b: Color, r: R) -> Option<Shader<'static>> {
    LinearGradient::new(
        Point::from_xy(r.0, r.1),
        Point::from_xy(r.0 + r.2, r.1 + r.3),
        vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)],
        SpreadMode::Pad,
        Transform::identity(),
    )
}

/// An elliptic glow from (`x`, `y`): radii `rx`×`ry`, `color` fading out at `stop`.
fn glow(x: f32, y: f32, rx: f32, ry: f32, color: Color, stop: f32) -> Option<Shader<'static>> {
    RadialGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(0.0, 0.0),
        1.0,
        vec![GradientStop::new(0.0, color), GradientStop::new(stop, fade(color, 0.0))],
        SpreadMode::Pad,
        Transform::from_scale(rx, ry).post_translate(x, y),
    )
}

/// Paints the plate of `look` over `r` (border included, inside the box like
/// CSS `border-box`). `muted`: the disabled body; `error`: the error body.
pub fn plate(cv: &mut Canvas, r: R, look: &Look, muted: bool, error: bool) {
    let t = theme::current();
    let rad = look.radius(r.2, r.3);
    let Some(shape) = rrect_path(r.0, r.1, r.2, r.3, rad) else { return };
    let fill = |cv: &mut Canvas, shader: Shader<'static>| {
        let mut p = solid(Color::BLACK);
        p.shader = shader;
        cv.fill_path(&shape, &p, FillRule::Winding, Transform::identity(), None);
    };
    match look.style {
        Style::Accent if muted => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("orb.muted")),
        Style::Accent if error => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("orb.error")),
        Style::Accent if look.palette => match gradient(t.color("palette.accent"), t.color("orb.second"), r) {
            Some(g) => fill(cv, g),
            None => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("palette.accent")),
        },
        Style::Accent => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("palette.accent")),
        Style::Bar => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("orb.bar_plate")),
        Style::Dark => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("orb.dark_plate")),
        Style::Light => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("orb.light_plate")),
        Style::Aurora => {
            // Dark, lit by the accent from one corner and the second color from the other.
            fill_rrect(cv, r.0, r.1, r.2, r.3, rad, t.color("orb.aurora_plate"));
            if let Some(g) = glow(r.0, r.1, r.2 * 1.2, r.3 * 1.6, t.color("orb.aurora_glow"), 0.62) {
                fill(cv, g);
            }
            if let Some(g) = glow(r.0 + r.2, r.1 + r.3, r.2 * 1.2, r.3 * 1.6, t.color("orb.aurora_glow2"), 0.60) {
                fill(cv, g);
            }
        }
    }
    let inner = (r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (rad - 1.0).max(0.0));
    let outer = (r.0, r.1, r.2, r.3, rad);
    match look.border {
        Border::None => {}
        Border::Hairline => {
            let line = match look.style {
                Style::Accent => "orb.accent_line",
                Style::Bar => "orb.bar_line",
                Style::Dark => "orb.dark_line",
                Style::Light => "orb.light_line",
                Style::Aurora => "orb.aurora_line",
            };
            fill_ring(cv, outer, inner, t.color(line));
        }
        Border::Palette if look.style == Style::Accent => {}
        Border::Palette => {
            let mut pb = resvg::tiny_skia::PathBuilder::new();
            for (x, y, w, h, rr) in [outer, inner] {
                if let Some(p) = rrect_path(x, y, w, h, rr) {
                    pb.push_path(&p);
                }
            }
            if let (Some(ring), Some(g)) = (pb.finish(), gradient(t.color("palette.accent"), t.color("orb.second"), r)) {
                let mut p = solid(Color::BLACK);
                p.shader = g;
                cv.fill_path(&ring, &p, FillRule::EvenOdd, Transform::identity(), None);
            }
        }
    }
}

/// The asks ring at phase `p` (0..1 of a breath) around `r` of corner `rad`:
/// 2 px of `color` at an offset breathing 2 → 7 px while it fades out.
pub fn asks_ring(cv: &mut Canvas, r: R, rad: f32, color: Color, p: f32) {
    let half = if p < 0.5 { p * 2.0 } else { 2.0 - p * 2.0 };
    let e = half * half * (3.0 - 2.0 * half); // ease-in-out
    let off = 2.0 + 5.0 * e;
    let c = fade(color, 1.0 - e);
    if c.alpha() < 0.004 {
        return;
    }
    let o = off + 2.0;
    fill_ring(
        cv,
        (r.0 - o, r.1 - o, r.2 + 2.0 * o, r.3 + 2.0 * o, rad + o),
        (r.0 - off, r.1 - off, r.2 + 2.0 * off, r.3 + 2.0 * off, rad + off),
        c,
    );
}

// ---------- the button ----------

/// The plate drawn once for a size, a look and a state.
#[derive(Clone, PartialEq, Debug)]
struct PlateKey {
    w: u32,
    h: u32,
    gen: u64,
    muted: bool,
    error: bool,
}

/// The frame pace while the dots move: the display's own (0), or at most one
/// frame per this many ms. `LITE_DOTS_FPS` sets it; else machines with two
/// physical cores or fewer (the netbook's Atom: two cores, four threads) take 30
/// frames a second, which halves the dock's and the compositor's work.
pub fn default_interval() -> f64 {
    if let Some(fps) = std::env::var("LITE_DOTS_FPS").ok().and_then(|v| v.trim().parse::<f64>().ok()) {
        return if fps > 0.0 { 1000.0 / fps } else { 0.0 };
    }
    if physical_cores() <= 2 {
        1000.0 / 30.0
    } else {
        0.0
    }
}

/// Cores without counting hyper-threads: the distinct sibling sets in sysfs, or
/// the threads the system offers when sysfs says nothing.
fn physical_cores() -> usize {
    let mut sets: Vec<String> = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/sys/devices/system/cpu") {
        for e in dir.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if !name.strip_prefix("cpu").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
                continue;
            }
            let topo = e.path().join("topology");
            let list = std::fs::read_to_string(topo.join("core_cpus_list")).or_else(|_| std::fs::read_to_string(topo.join("thread_siblings_list")));
            if let Ok(list) = list {
                let list = list.trim().to_string();
                if !sets.contains(&list) {
                    sets.push(list);
                }
            }
        }
    }
    if sets.is_empty() {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
    } else {
        sets.len()
    }
}

/// The AI button: plate, dots, state, gestures.
pub struct Orb {
    pub sig: Signal,
    pub dots: Dots,
    pub gestures: Gestures,
    look: Look,
    look_gen: u64,
    state: Voice,
    error_at: f64,
    asks: bool,
    asks_t0: f64,
    plate: Option<(PlateKey, Pixmap)>,
    size: (f32, f32),
    /// Frame pace ([`default_interval`]).
    pub interval: f64,
    last_frame: f64,
    demo: Option<Demo>,
    /// The demo is out of view: no frames.
    paused: bool,
}

impl Default for Orb {
    fn default() -> Self {
        Orb::new()
    }
}

impl Orb {
    pub fn new() -> Orb {
        let look = Look::from_theme(&theme::current());
        let mut dots = Dots::new(look.effect, look.react);
        dots.reduced = look.reduced;
        Orb {
            sig: Signal::new(),
            dots,
            gestures: Gestures::default(),
            look,
            look_gen: theme::generation(),
            state: Voice::Idle,
            error_at: 0.0,
            asks: false,
            asks_t0: 0.0,
            plate: None,
            size: (0.0, 0.0),
            interval: default_interval(),
            last_frame: f64::NEG_INFINITY,
            demo: None,
            paused: false,
        }
    }

    /// The Settings preview: LiteAura's demo exchange, looped.
    pub fn demo() -> Orb {
        let mut o = Orb::new();
        o.dots = Dots::demo(o.look.effect, o.look.react);
        o.dots.reduced = o.look.reduced;
        o.demo = Some(Demo::default());
        o
    }

    pub fn look(&self) -> &Look {
        &self.look
    }

    /// Overrides the theme's look (the Settings preview of a choice).
    pub fn set_look(&mut self, look: Look) {
        if look != self.look {
            self.look = look;
            self.dots.react = look.react;
            self.dots.reduced = look.reduced;
            self.dots.set_effect(look.effect);
            self.dots.rest(crate::dots::now_ms());
            self.plate = None;
        }
    }

    /// Reads the theme again when it changed; true when the look changed.
    pub fn sync_theme(&mut self) -> bool {
        let g = theme::generation();
        if g == self.look_gen {
            return false;
        }
        self.look_gen = g;
        self.plate = None;
        let look = Look::from_theme(&theme::current());
        self.set_look(look);
        true
    }

    pub fn state(&self) -> Voice {
        self.state
    }

    /// A new state from the assistant. An error goes back to idle by itself
    /// after [`ERROR_MS`].
    pub fn set_state(&mut self, v: Voice, now: f64) {
        if v == Voice::Error {
            self.error_at = now;
        }
        if v == self.state {
            return;
        }
        if v.muted() != self.state.muted() || (v == Voice::Error) != (self.state == Voice::Error) {
            self.plate = None;
        }
        if !v.audible() {
            self.sig.reset_level();
        }
        self.gestures.set_conversation(v == Voice::Conversation);
        self.state = v;
        self.sig.voice = v;
        self.dots.wake();
    }

    /// A step (`Some(action)`) or none (`None`).
    pub fn step(&mut self, action: Option<&str>, now: f64) {
        self.sig.step(action, now);
        self.dots.wake();
    }

    /// The audio level and pan.
    pub fn level(&mut self, level: f32, pan: f32, now: f64) {
        self.sig.set_level(level, pan, now);
        self.dots.wake();
    }

    /// The agent waits for an answer while the chat is closed: the ring breathes.
    pub fn set_asks(&mut self, on: bool, now: f64) {
        if on != self.asks {
            self.asks = on;
            self.asks_t0 = now;
        }
    }

    pub fn asks(&self) -> bool {
        self.asks
    }

    /// The demo is on screen or not.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Lays the dots out for a button of `w`×`h` (border included).
    pub fn resize(&mut self, w: f32, h: f32, now: f64) {
        if (w, h) == self.size && self.dots.grid().is_some() {
            return;
        }
        self.size = (w, h);
        self.plate = None;
        self.dots.resize(w - 2.0, h - 2.0, 1.0, now);
    }

    /// Whether frames are wanted: the dots move, the demo plays, the ring breathes.
    pub fn animating(&self) -> bool {
        if self.paused {
            return false;
        }
        self.dots.awake() || (self.asks && !self.look.reduced)
    }

    /// The next time [`Orb::tick`] has work: the error ending, the gestures,
    /// the next capped frame.
    pub fn deadline(&self, now: f64) -> Option<f64> {
        let mut at = self.gestures.deadline();
        let mut put = |t: f64| at = Some(at.map_or(t, |a: f64| a.min(t)));
        if self.state == Voice::Error {
            put(self.error_at + ERROR_MS);
        }
        if self.animating() && self.interval > 0.0 {
            put((self.last_frame + self.interval).max(now));
        }
        at
    }

    /// One loop turn: the error timeout, the demo, the next frame. True when the
    /// button must be repainted.
    pub fn tick(&mut self, now: f64) -> bool {
        let mut repaint = false;
        if self.state == Voice::Error && now - self.error_at >= ERROR_MS {
            self.set_state(Voice::Idle, now);
            repaint = true;
        }
        if !self.animating() {
            return repaint;
        }
        // Paced: at most one frame per interval (a millisecond early is in time).
        if self.interval > 0.0 && now - self.last_frame < self.interval - 1.0 {
            return repaint;
        }
        self.last_frame = now;
        if let Some(d) = self.demo.as_mut() {
            d.drive(&mut self.sig, now);
            // The demo plays its own states: the plate follows them.
            self.state = self.sig.voice;
        }
        match self.dots.frame(&mut self.sig, now) {
            Frame::Draw => true,
            Frame::Wait | Frame::Sleep => repaint || (self.asks && !self.look.reduced),
        }
    }

    /// The area a repaint of the button at `r` must cover (the ring included).
    pub fn area(&self, r: R) -> R {
        crate::geom::inflate(r, if self.asks { RING_REACH + 1.0 } else { 2.0 })
    }

    /// Paints the button at `r` (whole pixels), at `now` for the ring.
    pub fn paint(&mut self, cv: &mut Canvas, r: R, now: f64) {
        if !cv.visible(r.0 - RING_REACH, r.1 - RING_REACH, r.2 + 2.0 * RING_REACH, r.3 + 2.0 * RING_REACH) {
            return;
        }
        let t = theme::current();
        let muted = self.state.muted();
        let error = self.state == Voice::Error;
        let opacity = if muted { 0.45 } else { 1.0 };
        let pressed = self.gestures.pressed();
        let (press, dy) = if pressed { (PRESS_SCALE, 1.0) } else { (1.0, 0.0) };
        let rad = self.look.radius(r.2, r.3);
        if self.asks {
            let p = if self.look.reduced { 0.0 } else { (((now - self.asks_t0) % ASKS_MS) / ASKS_MS) as f32 };
            asks_ring(cv, r, rad, t.color("orb.ring"), p);
        }
        // The plate, drawn once per size, theme and state.
        let key = PlateKey { w: r.2.round() as u32, h: r.3.round() as u32, gen: theme::generation(), muted, error };
        if self.plate.as_ref().map(|(k, _)| k) != Some(&key) {
            self.plate = Pixmap::new(key.w.max(1), key.h.max(1)).map(|mut pm| {
                let mut c = Canvas::new(pm.as_mut(), 0, 0, key.w, key.h);
                plate(&mut c, (0.0, 0.0, r.2, r.3), &self.look, muted, error);
                (key, pm)
            });
        }
        if let Some((_, pm)) = &self.plate {
            let mut p = PixmapPaint { opacity, ..PixmapPaint::default() };
            if pressed {
                p.quality = resvg::tiny_skia::FilterQuality::Bilinear;
                let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                let tr = Transform::from_translate(-r.2 / 2.0, -r.3 / 2.0).post_scale(press, press).post_translate(cx, cy + dy);
                cv.draw_pixmap(0, 0, pm.as_ref(), &p, tr, None);
            } else {
                cv.draw_pixmap(r.0 as i32, r.1 as i32, pm.as_ref(), &p, Transform::identity(), None);
            }
        }
        let inner = (r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0);
        let ink = ink(&t, &self.look, error);
        self.dots.paint(cv, inner, (rad - 1.0).max(0.0), press, dy, ink, opacity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_fires_after_the_double_tap_window() {
        let mut g = Gestures::default();
        g.press(0.0);
        assert!(g.pressed());
        assert_eq!(g.release(100.0), None);
        assert_eq!(g.deadline(), Some(600.0));
        assert_eq!(g.poll(599.0), None);
        assert_eq!(g.poll(600.0), Some(Gesture::Tap));
        assert_eq!(g.deadline(), None);
    }

    #[test]
    fn double_tap_three_ways() {
        // 1. A second press while the single tap is pending, resolved on release.
        let mut g = Gestures::default();
        g.press(0.0);
        g.release(80.0);
        g.press(300.0);
        assert_eq!(g.poll(650.0), None, "the pending tap is cancelled");
        assert_eq!(g.release(680.0), Some(Gesture::DoubleTap));
        assert_eq!(g.poll(2000.0), None);
        // 2. The late path: the single tap already fired, a tap 300 ms after.
        let mut g = Gestures::default();
        g.press(0.0);
        g.release(50.0);
        assert_eq!(g.poll(550.0), Some(Gesture::Tap));
        g.press(700.0);
        assert_eq!(g.release(749.0), Some(Gesture::DoubleTap));
        // Too late: a new single tap.
        let mut g = Gestures::default();
        g.press(0.0);
        g.release(50.0);
        assert_eq!(g.poll(550.0), Some(Gesture::Tap));
        g.press(800.0);
        assert_eq!(g.release(860.0), None);
        assert_eq!(g.poll(1360.0), Some(Gesture::Tap));
        // 3. A second release within 500 ms of the first tap (no pending timer).
        let mut g = Gestures::default();
        g.last_tap_at = Some(0.0);
        g.press(100.0);
        assert_eq!(g.release(200.0), Some(Gesture::DoubleTap));
    }

    #[test]
    fn long_press_and_release() {
        let mut g = Gestures::default();
        g.press(0.0);
        assert_eq!(g.deadline(), Some(400.0));
        assert_eq!(g.poll(399.0), None);
        assert_eq!(g.poll(400.0), Some(Gesture::LongPressStart));
        assert_eq!(g.release(1500.0), Some(Gesture::LongPressEnd));
        assert_eq!(g.poll(5000.0), None);
        // In a conversation the long press starts nothing.
        let mut g = Gestures::default();
        g.set_conversation(true);
        g.press(0.0);
        assert_eq!(g.poll(400.0), None);
        assert_eq!(g.release(900.0), None);
        // A release without a press means nothing.
        assert_eq!(Gestures::default().release(10.0), None);
    }

    #[test]
    fn states_and_sleep() {
        theme::register(theme::BASE);
        let mut o = Orb::new();
        o.interval = 0.0;
        o.resize(36.0, 36.0, 0.0);
        assert!(!o.animating(), "idle sleeps");
        o.set_state(Voice::Processing, 10.0);
        assert!(o.animating());
        assert!(o.tick(20.0));
        // Back to idle: frames until the dots settle, then nothing.
        o.set_state(Voice::Idle, 30.0);
        let mut t = 30.0;
        while o.animating() {
            t += 16.0;
            o.tick(t);
            assert!(t < 10_000.0);
        }
        assert!(!o.tick(t + 16.0));
        // An error goes back to idle after two seconds.
        o.set_state(Voice::Error, 100_000.0);
        assert_eq!(o.deadline(100_000.0).map(|d| d >= 102_000.0), Some(true));
        o.tick(101_000.0);
        assert_eq!(o.state(), Voice::Error);
        assert!(o.tick(102_000.0));
        assert_eq!(o.state(), Voice::Idle);
        // The ring breathes while the agent asks, unless motion is reduced.
        o.set_asks(true, 0.0);
        assert!(o.animating());
        o.look.reduced = true;
        assert!(!o.animating() || o.dots.awake());
    }

    #[test]
    fn counts_physical_cores() {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let cores = physical_cores();
        assert!(cores >= 1 && cores <= threads, "{cores} cores, {threads} threads");
    }

    #[test]
    fn capped_frames() {
        theme::register(theme::BASE);
        let mut o = Orb::new();
        o.interval = 1000.0 / 30.0;
        o.resize(36.0, 36.0, 0.0);
        o.set_state(Voice::Processing, 0.0);
        assert!(o.tick(0.0));
        // The next display frame is too soon; the one after is in time.
        assert!(!o.tick(16.7));
        assert!(o.tick(33.4));
        assert!(o.deadline(40.0).is_some_and(|d| (d - 66.73).abs() < 0.01));
    }

    #[test]
    fn paints_every_style() {
        theme::register(theme::BASE);
        let mut o = Orb::new();
        o.resize(36.0, 36.0, 0.0);
        for style in [Style::Accent, Style::Bar, Style::Dark, Style::Light, Style::Aurora] {
            for border in [Border::None, Border::Hairline, Border::Palette] {
                let look = Look { style, border, ..*o.look() };
                o.set_look(look);
                let mut pm = Pixmap::new(56, 56).unwrap();
                o.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 56, 56), (10.0, 10.0, 36.0, 36.0), 0.0);
                let a = |x: usize, y: usize| pm.data()[(y * 56 + x) * 4 + 3];
                // A circle: the middle painted, the corner of the box not.
                assert!(a(28, 28) > 100, "{style:?}");
                assert_eq!(a(11, 11), 0, "{style:?}");
            }
        }
    }

    /// `cargo test --release -p lite-ui bench_orb -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_orb() {
        theme::register(theme::BASE);
        let mut o = Orb::new();
        o.interval = 0.0;
        o.resize(44.0, 44.0, 0.0);
        o.set_state(Voice::Processing, 0.0);
        let mut t = 0.0;
        for _ in 0..30 {
            t += 16.0;
            o.tick(t);
        }
        let mut pm = Pixmap::new(48, 48).unwrap();
        let n = 20000;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            o.paint(&mut Canvas::new(pm.as_mut(), 18, 15, 300, 100), (20.0, 17.0, 44.0, 44.0), t);
        }
        let paint = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            t += 16.0;
            o.tick(t);
        }
        let tick = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        eprintln!("orb 44 px: paint {paint:.1} us, tick {tick:.1} us");
    }
}

