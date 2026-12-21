//! The dot grid of the AI button. LiteAura: `voiceDots.js` (and the marks of
//! `voiceDotGlyphs.js`, in [`glyphs`]).
//!
//! A grid of dots fills a rectangle (a bar, a round button) and follows the
//! assistant: the audio level while it listens or speaks, the tool it runs while
//! it works. What moves them is the [`Signal`]; how they move is the [`Effect`]:
//!
//! - `glyph`: a dot-matrix display. The level scrolls by like a scope, a tool
//!   draws its own mark dot by dot, thinking hops three dots (the default).
//! - `eq`: an equaliser mirrored from the centre; a scanner sweeps for tools.
//! - `ripple`: a halftone that swells with the voice and rings on every peak;
//!   a comet runs round the edge for tools.
//! - `firefly`: sparks gathered toward the stereo pan; a snake roams for tools.
//!
//! [`React`] says what the dots follow (the voice, the tools or both, tools
//! first), and the three looks cross-fade.
//!
//! At rest the grid draws one still frame of faint dots and sleeps: [`Dots::frame`]
//! answers [`Frame::Sleep`] and the app stops asking for frames, so an idle
//! button costs nothing. A change of state, step or level wakes it
//! ([`Dots::wake`]). The Settings preview runs [`Demo`] instead, which never
//! settles; the app pauses it while it is not on screen.
//!
//! Drawing is cheap: the dot centres are laid out once ([`Dots::resize`]), the
//! values are computed once per frame, and [`Dots::paint`] writes each dot's
//! pixels straight into the canvas (an anti-aliased disc, cut to the button's
//! rounded shape), with no path, no mask and no allocation.

pub mod glyphs;

use resvg::tiny_skia::Color;

use crate::canvas::Canvas;

/// The level bands (the bar has one level; each band wanders around it).
pub const BANDS: usize = 16;
/// Level samples kept for the scope, one every [`HISTORY_MS`].
pub const HISTORY: usize = 96;
pub const HISTORY_MS: f64 = 45.0;
/// One frame of the display LiteAura's per-frame constants were made for.
const FRAME_MS: f64 = 1000.0 / 60.0;

/// The assistant's state as the button shows it (LiteAura `voice:state`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Voice {
    Disabled,
    Warming,
    #[default]
    Idle,
    Listening,
    Conversation,
    Processing,
    Speaking,
    Error,
}

impl Voice {
    pub const ALL: [Voice; 8] = [
        Voice::Disabled,
        Voice::Warming,
        Voice::Idle,
        Voice::Listening,
        Voice::Conversation,
        Voice::Processing,
        Voice::Speaking,
        Voice::Error,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Voice::Disabled => "disabled",
            Voice::Warming => "warming",
            Voice::Idle => "idle",
            Voice::Listening => "listening",
            Voice::Conversation => "conversation",
            Voice::Processing => "processing",
            Voice::Speaking => "speaking",
            Voice::Error => "error",
        }
    }

    pub fn from_name(s: &str) -> Option<Voice> {
        Voice::ALL.into_iter().find(|v| v.name() == s)
    }

    /// The audio drives the dots: listening, in a conversation, speaking.
    pub fn audible(self) -> bool {
        matches!(self, Voice::Listening | Voice::Conversation | Voice::Speaking)
    }

    /// The button is muted and does not take taps (LiteAura `.disabled`).
    pub fn muted(self) -> bool {
        matches!(self, Voice::Disabled | Voice::Warming)
    }
}

/// How the dots move (theme key `orb.effect`, LiteAura `orb_effect`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Effect {
    #[default]
    Glyph,
    Eq,
    Ripple,
    Firefly,
}

impl Effect {
    pub const NAMES: &'static [&'static str] = &["glyph", "eq", "ripple", "firefly"];

    pub fn from_name(s: &str) -> Effect {
        match s {
            "eq" => Effect::Eq,
            "ripple" => Effect::Ripple,
            "firefly" => Effect::Firefly,
            _ => Effect::Glyph,
        }
    }

    /// How much a lit dot grows (LiteAura `fx.size`).
    fn size(self) -> f32 {
        match self {
            Effect::Glyph => 0.2,
            Effect::Eq => 0.25,
            Effect::Ripple => 0.85,
            Effect::Firefly => 0.45,
        }
    }
}

/// What the dots follow (theme key `orb.react`, LiteAura `orb_react`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum React {
    Voice,
    Tools,
    #[default]
    Both,
}

impl React {
    pub const NAMES: &'static [&'static str] = &["voice", "tools", "both"];

    pub fn from_name(s: &str) -> React {
        match s {
            "voice" => React::Voice,
            "tools" => React::Tools,
            _ => React::Both,
        }
    }
}

/// Which look drives the dots now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Idle,
    Audio,
    Tool,
}

/// What a frame did ([`Dots::frame`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    /// New values: repaint the dots.
    Draw,
    /// Nothing new this time (the demo's slow resting pace); keep ticking.
    Wait,
    /// At rest: the last frame stays, ask for no more until [`Dots::wake`].
    Sleep,
}

// ---------- helpers ----------

#[inline]
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// JavaScript's `Math.round` (halves go up, also below zero).
#[inline]
fn js_round(v: f32) -> f32 {
    (v + 0.5).floor()
}

/// LiteAura's integer hash of three numbers, 0..1.
fn hash(a: i32, b: i32, c: i32) -> f32 {
    let mut h = a.wrapping_mul(374_761_393).wrapping_add(b.wrapping_mul(668_265_263)).wrapping_add(c.wrapping_mul(2_147_483_647)) as u32;
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) as f64 / 4_294_967_295.0) as f32
}

/// A small random source (xorshift): `Math.random` without a crate.
#[derive(Clone, Debug)]
struct Rng(u32);

impl Rng {
    fn seeded() -> Rng {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1);
        Rng(t | 1)
    }

    fn next(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// A per-frame easing step of LiteAura (`v += (t - v) * k` each 60 Hz frame),
/// for a frame `dt` ms long: the same speed at any frame rate.
#[inline]
fn ease_k(k: f32, dt: f64) -> f32 {
    let frames = (dt / FRAME_MS).clamp(0.0, 30.0) as f32;
    1.0 - (1.0 - k).powf(frames)
}

/// Milliseconds on a clock shared by the whole process (the time every
/// animation of the grid is read from).
pub fn now_ms() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.0
}

// ---------- the signal ----------

#[derive(Clone, Copy, Debug)]
struct Event {
    /// A peak of the level (else a new tool).
    peak: bool,
    t: f64,
    x: f32,
    s: f32,
}

/// A running tool: its mark ([`glyphs::GLYPHS`]) and when it started.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tool {
    pub glyph: usize,
    pub t0: f64,
}

/// What moves the dots: the state, the step (the running tool) and the audio
/// level, smoothed into bands, a history and peaks.
#[derive(Clone, Debug)]
pub struct Signal {
    pub voice: Voice,
    pub tool: Option<Tool>,
    /// A step line is up (the assistant is working).
    pub stepping: bool,
    pub level: f32,
    target: f32,
    pub pan: f32,
    level_at: f64,
    pub bands: [f32; BANDS],
    shape: [f32; BANDS],
    pub history: [f32; HISTORY],
    hist_at: f64,
    above: bool,
    events: Vec<Event>,
    last: Option<f64>,
    rng: Rng,
}

impl Default for Signal {
    fn default() -> Self {
        Signal::new()
    }
}

impl Signal {
    pub fn new() -> Signal {
        Signal {
            voice: Voice::Idle,
            tool: None,
            stepping: false,
            level: 0.0,
            target: 0.0,
            pan: 0.0,
            level_at: f64::NEG_INFINITY,
            bands: [0.0; BANDS],
            shape: [0.5; BANDS],
            history: [0.0; HISTORY],
            hist_at: f64::NEG_INFINITY,
            above: false,
            events: Vec::with_capacity(8),
            last: None,
            rng: Rng::seeded(),
        }
    }

    /// A new audio level (0..1) and stereo pan (-1..1), LiteAura `voice:level`.
    pub fn set_level(&mut self, level: f32, pan: f32, now: f64) {
        if level.is_finite() {
            self.target = clamp01(level);
            self.level_at = now;
        }
        if pan.is_finite() {
            self.pan += (pan.clamp(-1.0, 1.0) - self.pan) * 0.2;
        }
    }

    /// Drops the level at once (the mic closed).
    pub fn reset_level(&mut self) {
        self.target = 0.0;
        self.level = 0.0;
    }

    /// A step of the assistant, LiteAura `agent:step`: `Some(action)` while a
    /// tool runs (its mark starts over, even for the same tool again), `None`
    /// when the step line goes away.
    pub fn step(&mut self, action: Option<&str>, now: f64) {
        let Some(action) = action else {
            self.stepping = false;
            self.tool = None;
            return;
        };
        self.stepping = true;
        match glyphs::dot_glyph(action) {
            Some(glyph) => self.start_tool(glyph, now),
            None => self.tool = None,
        }
    }

    fn start_tool(&mut self, glyph: usize, now: f64) {
        self.tool = Some(Tool { glyph, t0: now });
        self.events.push(Event { peak: false, t: now, x: 0.0, s: 1.0 });
    }

    /// Whether the assistant is working (tool mode).
    pub fn toolish(&self) -> bool {
        self.tool.is_some() || self.stepping || self.voice == Voice::Processing
    }

    /// Advances the smoothing: level, bands, history and peaks (LiteAura `settle`).
    pub fn settle(&mut self, now: f64) {
        let dt = match self.last {
            Some(t) => (now - t).max(0.0),
            None => FRAME_MS,
        };
        self.last = Some(now);
        // The level events stop when the audio does: let it fall back on its own.
        if now - self.level_at > 160.0 {
            self.target = 0.0;
        }
        self.level += (self.target - self.level) * ease_k(0.35, dt);
        let kb = ease_k(0.4, dt);
        let walk = 0.18 * (dt / FRAME_MS).clamp(0.0, 3.0) as f32;
        for i in 0..BANDS {
            // The bar has one level, not a spectrum: each band wanders around it.
            self.shape[i] = (self.shape[i] + (self.rng.next() - 0.5) * walk).clamp(0.25, 1.0);
            let centre = 1.0 - (i as f32 / BANDS as f32) * 0.55;
            let t = self.level * self.shape[i] * centre * 1.25;
            self.bands[i] += (t - self.bands[i]) * kb;
        }
        let above = self.level > 0.55;
        if above && !self.above {
            self.events.push(Event { peak: true, t: now, x: self.pan, s: self.level });
        }
        self.above = above;
        self.events.retain(|e| now - e.t < 1600.0);
        if now - self.hist_at > HISTORY_MS {
            // One sample per 45 ms at any frame rate; after a long rest, start afresh.
            let gap = now - self.hist_at;
            let n = if gap.is_finite() { (gap / HISTORY_MS).floor() as usize } else { 1 }.clamp(1, HISTORY);
            for _ in 0..n {
                self.history.copy_within(1.., 0);
                self.history[HISTORY - 1] = self.level;
            }
            self.hist_at = if gap.is_finite() && gap < HISTORY_MS * HISTORY as f64 { self.hist_at + HISTORY_MS * n as f64 } else { now };
        }
    }
}

// ---------- the demo ----------

/// The Settings preview's looped exchange, LiteAura's demo signal.
pub const DEMO: [(&str, f64); 7] = [
    ("idle", 1400.0),
    ("listening", 3000.0),
    ("processing", 900.0),
    ("tool:search", 2000.0),
    ("tool:cloud", 1800.0),
    ("processing", 600.0),
    ("speaking", 3400.0),
];

/// Drives a [`Signal`] through [`DEMO`], with a made-up syllable level.
#[derive(Clone, Debug, Default)]
pub struct Demo {
    scene: Option<usize>,
    syllable_until: f64,
}

impl Demo {
    pub fn length() -> f64 {
        DEMO.iter().map(|(_, d)| d).sum()
    }

    /// The scene at `now` (an index in [`DEMO`]).
    pub fn scene_at(now: f64) -> usize {
        let mut t = now.rem_euclid(Demo::length());
        for (i, (_, d)) in DEMO.iter().enumerate() {
            if t < *d {
                return i;
            }
            t -= d;
        }
        0
    }

    /// Moves the signal to where the loop is at `now` (call before [`Dots::frame`]).
    pub fn drive(&mut self, sig: &mut Signal, now: f64) {
        let i = Demo::scene_at(now);
        if self.scene != Some(i) {
            self.scene = Some(i);
            let (name, _) = DEMO[i];
            let (kind, glyph) = name.split_once(':').unwrap_or((name, ""));
            sig.voice = if kind == "tool" { Voice::Processing } else { Voice::from_name(kind).unwrap_or(Voice::Idle) };
            sig.stepping = kind == "tool" || kind == "processing";
            match glyphs::index(glyph).filter(|_| kind == "tool") {
                Some(g) => sig.start_tool(g, now),
                None => sig.tool = None,
            }
        }
        if sig.voice.audible() {
            if now > self.syllable_until {
                let pause = sig.rng.next() < 0.22;
                sig.target = if pause { 0.02 } else { 0.3 + sig.rng.next() * 0.7 };
                let len = if pause { 120.0 + sig.rng.next() * 240.0 } else { 80.0 + sig.rng.next() * 140.0 };
                self.syllable_until = now + len as f64;
            }
            sig.level_at = now;
        }
    }
}

// ---------- the grid ----------

/// Where the dots sit in a `w`×`h` area.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    /// Taller than wide (a side rail): the grid runs along the long side.
    pub vertical: bool,
    pub cols: usize,
    pub rows: usize,
    pub pitch: f32,
    pub ox: f32,
    pub oy: f32,
    pub cx: f32,
    pub cy: f32,
    /// Length of the perimeter and each dot's place on it (-1 inside).
    perimeter: usize,
    per_index: Vec<i16>,
}

impl Grid {
    /// LiteAura's layout for an area of `w`×`h` logical pixels on an output of
    /// `scale` device pixels per logical one: the pitch stays near 7 device
    /// pixels (never under 3.5 logical), at least five rows, edge to edge with
    /// the first row half a pitch in.
    pub fn layout(w: f32, h: f32, scale: f32) -> Option<Grid> {
        if w < 4.0 || h < 4.0 {
            return None;
        }
        let vertical = h > w * 1.2;
        let (long, short) = if vertical { (h as f64, w as f64) } else { (w as f64, h as f64) };
        let target = (7.0 / scale.max(0.5) as f64).max(3.5);
        let rows = ((short / target + 0.5).floor() as usize).max(5);
        let pitch = short / rows as f64;
        let cols = (long / pitch).ceil().max(1.0) as usize;
        let mut g = Grid {
            vertical,
            cols,
            rows,
            pitch: pitch as f32,
            ox: ((long - (cols - 1) as f64 * pitch) / 2.0) as f32,
            oy: (pitch / 2.0) as f32,
            cx: (cols - 1) as f32 / 2.0,
            cy: (rows - 1) as f32 / 2.0,
            perimeter: 0,
            per_index: vec![-1; cols * rows],
        };
        // The perimeter, clockwise from the top left (the ripple's comet).
        let mut ring = Vec::new();
        for c in 0..cols {
            ring.push((c, 0));
        }
        for r in 1..rows {
            ring.push((cols - 1, r));
        }
        for c in (0..cols.saturating_sub(1)).rev() {
            ring.push((c, rows - 1));
        }
        for r in (1..rows - 1).rev() {
            ring.push((0, r));
        }
        for (i, &(c, r)) in ring.iter().enumerate() {
            g.per_index[r * cols + c] = i as i16;
        }
        g.perimeter = ring.len();
        Some(g)
    }

    pub fn len(&self) -> usize {
        self.cols * self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The centre of dot (`c`, `r`) in the area.
    pub fn center(&self, c: usize, r: usize) -> (f32, f32) {
        let along = self.ox + c as f32 * self.pitch;
        let across = self.oy + r as f32 * self.pitch;
        if self.vertical {
            (across, along)
        } else {
            (along, across)
        }
    }
}

// ---------- the renderer ----------

/// The firefly effect's own state.
#[derive(Clone, Debug)]
struct Firefly {
    v: Vec<f32>,
    snake: [(i32, i32); 6],
    len: usize,
    dir: Option<(i32, i32)>,
    step: f64,
    tick: i64,
    burst: f64,
}

impl Default for Firefly {
    fn default() -> Self {
        Firefly { v: Vec::new(), snake: [(0, 0); 6], len: 0, dir: None, step: 0.0, tick: i64::MIN, burst: f64::NEG_INFINITY }
    }
}

impl Firefly {
    fn snake_at(&self, i: usize, cols: usize, len: usize) -> f32 {
        // Later (older) parts win where the snake crosses itself, like a Map.set.
        let mut v = 0.0;
        for (k, &(x, y)) in self.snake[..self.len].iter().enumerate() {
            if (y as usize) * cols + x as usize == i {
                v = 1.0 - k as f32 / (len + 1) as f32;
            }
        }
        v
    }
}

/// The dot grid of one button: its layout, the cross-fade between looks, the
/// values of the last frame. The signal is the caller's, so one signal can
/// drive several grids.
#[derive(Clone, Debug)]
pub struct Dots {
    pub effect: Effect,
    pub react: React,
    /// Reduced motion: a still resting grid (LiteAura `prefers-reduced-motion`).
    pub reduced: bool,
    /// Never sleeps (the Settings preview).
    demo: bool,
    grid: Option<Grid>,
    w_audio: f32,
    w_tool: f32,
    seed: i32,
    vals: Vec<f32>,
    asleep: bool,
    last_draw: f64,
    last_step: Option<f64>,
    ff: Firefly,
    rng: Rng,
}

impl Dots {
    pub fn new(effect: Effect, react: React) -> Dots {
        let mut rng = Rng::seeded();
        let seed = (rng.next() * 1e6) as i32;
        Dots {
            effect,
            react,
            reduced: false,
            demo: false,
            grid: None,
            w_audio: 0.0,
            w_tool: 0.0,
            seed,
            vals: Vec::new(),
            asleep: true,
            last_draw: f64::NEG_INFINITY,
            last_step: None,
            ff: Firefly::default(),
            rng,
        }
    }

    /// A grid for the Settings preview: it never sleeps (drive it with [`Demo`]).
    pub fn demo(effect: Effect, react: React) -> Dots {
        let mut d = Dots::new(effect, react);
        d.demo = true;
        d.asleep = false;
        d
    }

    pub fn grid(&self) -> Option<&Grid> {
        self.grid.as_ref()
    }

    /// Lays the dots out for a `w`×`h` area (logical pixels, `scale` device
    /// pixels each). A sleeping grid gets its still frame again at `now`.
    pub fn resize(&mut self, w: f32, h: f32, scale: f32, now: f64) {
        let g = Grid::layout(w, h, scale);
        if g == self.grid {
            return;
        }
        self.grid = g;
        let n = self.grid.as_ref().map_or(0, Grid::len);
        self.vals.clear();
        self.vals.resize(n, 0.0);
        if self.asleep {
            self.compute(now, false, Mode::Idle, &Signal::new());
        }
    }

    /// Something can move the dots again: run frames until they settle.
    pub fn wake(&mut self) {
        if self.asleep {
            self.asleep = false;
            self.last_step = None;
        }
    }

    /// Whether frames are wanted.
    pub fn awake(&self) -> bool {
        !self.asleep
    }

    /// Changes the effect; the firefly state starts over and a sleeping grid
    /// gets a still frame of the new effect.
    pub fn set_effect(&mut self, e: Effect) {
        if e != self.effect {
            self.effect = e;
            self.ff = Firefly::default();
            self.rest(now_ms());
        }
    }

    /// A sleeping grid draws its still frame again (after a change of effect or
    /// of reduced motion); a running one picks the change up by itself.
    pub fn rest(&mut self, now: f64) {
        if self.asleep {
            self.w_audio = 0.0;
            self.w_tool = 0.0;
            self.compute(now, false, Mode::Idle, &Signal::new());
        }
    }

    /// The look the signal asks for, by [`React`] (tools win over the audio).
    pub fn mode(&self, sig: &Signal) -> Mode {
        let toolish = sig.toolish();
        let audible = sig.voice.audible();
        match self.react {
            React::Voice if audible => Mode::Audio,
            React::Voice => Mode::Idle,
            React::Tools if toolish => Mode::Tool,
            React::Tools => Mode::Idle,
            React::Both if toolish => Mode::Tool,
            React::Both if audible => Mode::Audio,
            React::Both => Mode::Idle,
        }
    }

    /// The cross-fade weights (audio, tool).
    pub fn weights(&self) -> (f32, f32) {
        (self.w_audio, self.w_tool)
    }

    /// One frame at `now`: settles the signal and computes the dots. A sleeping
    /// grid does nothing.
    pub fn frame(&mut self, sig: &mut Signal, now: f64) -> Frame {
        if self.asleep {
            return Frame::Sleep;
        }
        sig.settle(now);
        if self.grid.is_none() {
            return Frame::Wait;
        }
        let mode = self.mode(sig);
        let settled = mode == Mode::Idle && self.w_audio < 0.01 && self.w_tool < 0.01;
        if settled && !self.demo {
            // The last moving frame stays on screen: freeze it there.
            self.asleep = true;
            return Frame::Sleep;
        }
        // At rest the demo's shimmer needs a dozen frames a second, not sixty.
        if settled && now - self.last_draw < if self.reduced { 1000.0 } else { 80.0 } {
            return Frame::Wait;
        }
        self.last_draw = now;
        self.compute(now, true, mode, sig);
        Frame::Draw
    }

    fn compute(&mut self, now: f64, step: bool, mode: Mode, sig: &Signal) {
        let Some(g) = self.grid.take() else { return };
        if step {
            let dt = self.last_step.map_or(FRAME_MS, |t| (now - t).max(0.0));
            self.last_step = Some(now);
            let k = ease_k(0.12, dt);
            self.w_audio += ((mode == Mode::Audio) as u8 as f32 - self.w_audio) * k;
            self.w_tool += ((mode == Mode::Tool) as u8 as f32 - self.w_tool) * k;
            if self.effect == Effect::Firefly {
                self.firefly_frame(&g, now, dt, sig, mode);
            }
        }
        let w_idle = 1.0 - self.w_audio.max(self.w_tool);
        let mut vals = std::mem::take(&mut self.vals);
        for r in 0..g.rows {
            for c in 0..g.cols {
                let mut v: f32 = 0.0;
                if w_idle > 0.01 {
                    v = v.max(self.idle(c, r, &g, now) * w_idle);
                }
                if self.w_audio > 0.01 {
                    v = v.max(self.audio(c, r, &g, now, sig) * self.w_audio);
                }
                if self.w_tool > 0.01 {
                    v = v.max(self.tool(c, r, &g, now, sig) * self.w_tool);
                }
                vals[r * g.cols + c] = v;
            }
        }
        self.vals = vals;
        self.grid = Some(g);
    }

    /// The value of every dot in the last frame, row by row.
    pub fn values(&self) -> &[f32] {
        &self.vals
    }

    // ----- the effects: per-dot intensity 0..1 for each look -----

    fn idle(&self, c: usize, r: usize, g: &Grid, now: f64) -> f32 {
        if self.effect == Effect::Firefly {
            return self.ff.v.get(r * g.cols + c).copied().unwrap_or(0.0) * 0.6;
        }
        // A slow, faint wave across the grid (still under reduced motion).
        if self.reduced {
            return 0.06;
        }
        0.1 * (0.5 + 0.5 * ((now / 900.0) as f32 - c as f32 * 0.35 - r as f32 * 0.2).sin())
    }

    fn audio(&self, c: usize, r: usize, g: &Grid, now: f64, sig: &Signal) -> f32 {
        let (cf, rf) = (c as f32, r as f32);
        match self.effect {
            Effect::Glyph => {
                let k = HISTORY as isize - g.cols as isize + c as isize;
                let lv = if k >= 0 { sig.history[k as usize] } else { 0.0 };
                clamp01(lv * (g.rows as f32 / 2.0 + 0.4) - (rf - g.cy).abs() + 0.15)
            }
            Effect::Eq => {
                let half = (g.cols as f32 - 1.0) / 2.0;
                let band = (((cf - half).abs() / half.max(1.0)) * 15.99).floor().min(15.0) as usize;
                let h = sig.bands[band] * 1.25 * (g.rows as f32 / 2.0 + 0.5);
                clamp01(h - (rf - g.cy).abs() + 0.2)
            }
            Effect::Ripple => {
                let cols = g.cols as f32;
                let px = g.cx + sig.pan * cols * 0.3;
                let d = (cf - px).hypot((rf - g.cy) * 1.4);
                let mut v = sig.level * (-(d * d) / (cols * 1.8)).exp();
                for e in sig.events.iter().filter(|e| e.peak) {
                    let age = ((now - e.t) / 1000.0) as f32;
                    let dd = (cf - (g.cx + e.x * cols * 0.3)).hypot((rf - g.cy) * 1.4) - age * cols * 0.9;
                    v += e.s * (-(dd * dd) / 1.4).exp() * (1.0 - age / 1.1).max(0.0) * 0.8;
                }
                clamp01(v)
            }
            Effect::Firefly => self.ff.v.get(r * g.cols + c).copied().unwrap_or(0.0),
        }
    }

    fn tool(&self, c: usize, r: usize, g: &Grid, now: f64, sig: &Signal) -> f32 {
        let thinking = sig.tool.is_none();
        let (cf, rf) = (c as f32, r as f32);
        match self.effect {
            Effect::Glyph => {
                let Some(tool) = sig.tool else {
                    // Three dots hopping in the middle, like "is typing".
                    let mid = js_round(g.cx);
                    for k in -1i32..=1 {
                        if cf != mid + (k * 2) as f32 {
                            continue;
                        }
                        let hop = ((now / 160.0) as f32 - (k + 1) as f32 * 0.9).sin().max(0.0);
                        if rf == js_round(g.cy - hop * 1.2) {
                            return 0.9;
                        }
                    }
                    return 0.0;
                };
                let gw = glyphs::width(tool.glyph) as f32;
                let ox = js_round(g.cx - (gw - 1.0) / 2.0);
                let oy = js_round(g.cy - 2.0);
                if cf < ox || rf < oy {
                    return 0.0;
                }
                let (gx, gy) = ((cf - ox) as usize, (rf - oy) as usize);
                if !glyphs::lit(tool.glyph, gx, gy) {
                    return 0.0;
                }
                // The mark assembles dot by dot, then a scan line runs across it.
                let appear = clamp01(((now - tool.t0) as f32 - hash(c as i32, r as i32, self.seed) * 320.0) / 120.0);
                let scan = ((now / 9.0) % (gw as f64 + 8.0)) as f32 - 4.0;
                clamp01(appear * (0.7 + (-((gx as f32 - scan).powi(2)) / 1.2).exp() * 0.35))
            }
            Effect::Eq => {
                let period = if thinking { 2200.0 } else { 1300.0 };
                let ph = ((now % period) / period) as f32;
                let pos = (if ph < 0.5 { ph * 2.0 } else { 2.0 - ph * 2.0 }) * (g.cols as f32 - 1.0);
                let d = (pos - cf) * if ph < 0.5 { 1.0 } else { -1.0 }; // > 0: behind the head
                let mut v = if d < -0.6 {
                    0.0
                } else if d < 0.6 {
                    1.0
                } else {
                    (-(d - 0.6) / 2.2).exp()
                };
                if thinking {
                    v *= 0.55;
                }
                let flash = sig.tool.map_or(0.0, |t| (-((now - t.t0) / 160.0) as f32).exp() * 0.8);
                v.max(flash)
            }
            Effect::Ripple => {
                let n = g.perimeter as f64;
                let head = (now / if thinking { 70.0 } else { 38.0 }) % n;
                let i = g.per_index[r * g.cols + c];
                let mut v = 0.0;
                if i >= 0 {
                    let back = ((head - i as f64 + n) % n) as f32;
                    let len = if thinking { 4.0 } else { 9.0 };
                    v = if back < len { (1.0 - back / len).powf(1.5) } else { 0.0 };
                }
                let cols = g.cols as f32;
                for e in sig.events.iter().filter(|e| !e.peak) {
                    let age = ((now - e.t) / 1000.0) as f32;
                    let dd = (cf - g.cx).hypot((rf - g.cy) * 1.4) - age * cols * 1.1;
                    v += (-(dd * dd) / 1.6).exp() * (1.0 - age / 0.9).max(0.0);
                }
                clamp01(v * if thinking { 0.7 } else { 1.0 })
            }
            Effect::Firefly => {
                let i = r * g.cols + c;
                let len = if thinking { 3 } else { 6 };
                self.ff.snake_at(i, g.cols, len).max(self.ff.v.get(i).copied().unwrap_or(0.0))
            }
        }
    }

    /// The firefly's step: sparks fade, new ones light up toward the pan, a burst
    /// greets every new tool and a snake roams while a tool runs.
    fn firefly_frame(&mut self, g: &Grid, now: f64, dt: f64, sig: &Signal, mode: Mode) {
        let n = g.len();
        let ff = &mut self.ff;
        if ff.v.len() != n {
            ff.v.clear();
            ff.v.resize(n, 0.0);
            ff.len = 0;
            ff.step = 0.0;
        }
        let decay = 0.92f32.powf((dt / FRAME_MS).clamp(0.0, 30.0) as f32);
        for v in &mut ff.v {
            *v *= decay;
        }
        let tick = (now / 40.0).floor() as i64;
        if tick != ff.tick {
            ff.tick = tick;
            let cols = g.cols as f32;
            // Sparks: as many as the level, gathered toward the pan.
            let px = g.cx + sig.pan * cols * 0.35;
            let rate = 0.006 + sig.level * 0.16;
            let t = tick as i32;
            for r in 0..g.rows {
                for c in 0..g.cols {
                    let bias = (-((c as f32 - px).powi(2)) / (cols * 2.5)).exp();
                    let p = if mode == Mode::Idle { 0.004 } else { rate * (0.35 + 0.65 * bias) * self.w_audio };
                    let i = r * g.cols + c;
                    if hash(c as i32, r as i32, t) < p {
                        ff.v[i] = ff.v[i].max(0.6 + 0.4 * hash(r as i32, c as i32, t));
                    }
                }
            }
            // A burst of sparks on every new tool.
            for e in sig.events.iter().filter(|e| !e.peak) {
                if e.t > ff.burst {
                    ff.burst = e.t;
                    for v in &mut ff.v {
                        if self.rng.next() < 0.45 {
                            *v = 1.0;
                        }
                    }
                }
            }
        }
        // The snake roams while a tool runs; it shortens and slows while thinking.
        let thinking = sig.tool.is_none();
        let len = if thinking { 3 } else { 6 };
        if self.w_tool > 0.05 && now - ff.step > if thinking { 150.0 } else { 70.0 } {
            ff.step = now;
            let head = if ff.len > 0 { ff.snake[0] } else { (g.cx.floor() as i32, g.cy.floor() as i32) };
            if ff.dir.is_none() || self.rng.next() < 0.28 {
                const DIRS: [(i32, i32); 6] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 0), (-1, 0)];
                ff.dir = Some(DIRS[((self.rng.next() * 6.0) as usize).min(5)]);
            }
            let mut dir = ff.dir.unwrap_or((1, 0));
            let (cols, rows) = (g.cols as i32, g.rows as i32);
            let mut nx = head.0 + dir.0;
            let mut ny = head.1 + dir.1;
            if nx < 0 || nx >= cols {
                dir = (-dir.0, 0);
                nx = head.0 + dir.0;
            }
            if ny < 0 || ny >= rows {
                dir = (if dir.0 == 0 { 1 } else { dir.0 }, 0);
                ny = head.1;
                nx = (head.0 + dir.0).clamp(0, cols - 1);
            }
            ff.dir = Some(dir);
            let keep = ff.len.min(len - 1);
            ff.snake.copy_within(0..keep, 1);
            ff.snake[0] = (nx.clamp(0, cols - 1), ny.clamp(0, rows - 1));
            ff.len = keep + 1;
        }
        ff.len = ff.len.min(len);
    }

    // ----- painting -----

    /// Paints the dots of the last frame in `area` (the inside of the button, the
    /// grid's `w`×`h`), cut to a rounded rectangle of `radius` filling it.
    /// `press` scales everything about the centre and moves it `dy` down (the
    /// pressed look); `ink` is the dots' color, `opacity` the button's.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, cv: &mut Canvas, area: crate::R, radius: f32, press: f32, dy: f32, ink: Color, opacity: f32) {
        let Some(g) = &self.grid else { return };
        if !cv.visible(area.0 - 1.0, area.1 - 1.0 + dy, area.2 + 2.0, area.3 + 2.0) {
            return;
        }
        let (mx, my) = (area.0 + area.2 / 2.0, area.1 + area.3 / 2.0);
        // Dots are drawn in device pixels: sharp at any scale.
        let k = cv.scale();
        let clip = Shape {
            cx: mx * k,
            cy: (my + dy) * k,
            hw: area.2 / 2.0 * press * k,
            hh: area.3 / 2.0 * press * k,
            r: (radius * press).min(area.2.min(area.3) / 2.0 * press) * k,
        };
        let r_min = g.pitch * 0.17;
        let r_max = g.pitch * (0.25 + 0.22 * self.effect.size());
        let (ox, oy) = cv.origin();
        let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
        let stride = rw as usize * 4;
        let base = ink.premultiply();
        let data = cv.data_mut();
        for r in 0..g.rows {
            for c in 0..g.cols {
                let v = self.vals[r * g.cols + c];
                let (px, py) = g.center(c, r);
                let x = mx + (area.0 + px - mx) * press;
                let y = my + dy + (area.1 + py - my) * press;
                let rad = (r_min + (r_max - r_min) * v) * press;
                disc(data, stride, (ox, oy, rw, rh), x * k, y * k, rad * k, &clip, base, (0.2 + 0.8 * v) * opacity);
            }
        }
    }
}

/// A rounded rectangle by its centre, half sizes and radius: the clip of the dots.
struct Shape {
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    r: f32,
}

impl Shape {
    /// How much of the pixel centred at (`x`, `y`) is inside (0..1).
    #[inline]
    fn coverage(&self, x: f32, y: f32) -> f32 {
        let qx = (x - self.cx).abs() - (self.hw - self.r);
        let qy = (y - self.cy).abs() - (self.hh - self.r);
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        let outside = (ox * ox + oy * oy).sqrt();
        let d = outside + qx.max(qy).min(0.0) - self.r;
        (0.5 - d).clamp(0.0, 1.0)
    }
}

/// One anti-aliased disc of premultiplied `color` × `alpha`, cut to `clip`,
/// blended into the raw pixels of a canvas area (`rect` = its origin and size).
#[inline]
#[allow(clippy::too_many_arguments)]
fn disc(data: &mut [u8], stride: usize, rect: (i32, i32, i32, i32), cx: f32, cy: f32, rad: f32, clip: &Shape, color: resvg::tiny_skia::PremultipliedColor, alpha: f32) {
    let (ox, oy, rw, rh) = rect;
    let x0 = ((cx - rad - 1.0).floor() as i32 - ox).max(0);
    let y0 = ((cy - rad - 1.0).floor() as i32 - oy).max(0);
    let x1 = ((cx + rad + 1.0).ceil() as i32 - ox).min(rw);
    let y1 = ((cy + rad + 1.0).ceil() as i32 - oy).min(rh);
    if x0 >= x1 || y0 >= y1 || alpha <= 0.0 {
        return;
    }
    let (cr, cg, cb, ca) = (color.red(), color.green(), color.blue(), color.alpha());
    for j in y0..y1 {
        let fy = (j + oy) as f32 + 0.5;
        let row = j as usize * stride;
        for i in x0..x1 {
            let fx = (i + ox) as f32 + 0.5;
            let (dx, dy) = (fx - cx, fy - cy);
            let cov = rad + 0.5 - (dx * dx + dy * dy).sqrt();
            if cov <= 0.0 {
                continue;
            }
            let a = cov.min(1.0) * alpha * clip.coverage(fx, fy);
            if a <= 0.002 {
                continue;
            }
            let k = row + i as usize * 4;
            let px = &mut data[k..k + 4];
            let sa = ca * a;
            let inv = 1.0 - sa;
            px[0] = (cr * a * 255.0 + px[0] as f32 * inv + 0.5).min(255.0) as u8;
            px[1] = (cg * a * 255.0 + px[1] as f32 * inv + 0.5).min(255.0) as u8;
            px[2] = (cb * a * 255.0 + px[2] as f32 * inv + 0.5).min(255.0) as u8;
            px[3] = (sa * 255.0 + px[3] as f32 * inv + 0.5).min(255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    #[test]
    fn layout_follows_liteaura() {
        // A 32 px dock circle at scale 1: 5x5, pitch 6.4, half a pitch in.
        let g = Grid::layout(32.0, 32.0, 1.0).unwrap();
        assert_eq!((g.cols, g.rows), (5, 5));
        assert!((g.pitch - 6.4).abs() < 1e-5);
        assert!((g.oy - 3.2).abs() < 1e-5 && (g.ox - 3.2).abs() < 1e-5);
        assert_eq!((g.cx, g.cy), (2.0, 2.0));
        // Scale 2: a finer grid, not bigger dots.
        let g = Grid::layout(32.0, 32.0, 2.0).unwrap();
        assert_eq!((g.cols, g.rows), (9, 9));
        // A bar: five rows, columns along it.
        let g = Grid::layout(64.0, 24.0, 1.0).unwrap();
        assert_eq!(g.rows, 5);
        assert_eq!(g.cols, (64.0f32 / (24.0 / 5.0)).ceil() as usize);
        assert!(!g.vertical);
        // A side rail stands it up.
        let g = Grid::layout(24.0, 64.0, 1.0).unwrap();
        assert!(g.vertical);
        let (x, y) = g.center(g.cols - 1, 0);
        assert!(x < 5.0 && y > 55.0, "{x} {y}");
        // Too small: no grid.
        assert!(Grid::layout(3.0, 30.0, 1.0).is_none());
        // The perimeter goes round once.
        let g = Grid::layout(32.0, 32.0, 1.0).unwrap();
        assert_eq!(g.perimeter, 16);
        assert_eq!(g.per_index[2 * 5 + 2], -1);
        assert_eq!(g.per_index[0], 0);
    }

    #[test]
    fn mode_by_react() {
        let mut sig = Signal::new();
        let mut d = Dots::new(Effect::Glyph, React::Both);
        assert_eq!(d.mode(&sig), Mode::Idle);
        sig.voice = Voice::Listening;
        assert_eq!(d.mode(&sig), Mode::Audio);
        sig.step(Some("web_search"), 0.0);
        // Tools win over the audio.
        assert_eq!(d.mode(&sig), Mode::Tool);
        d.react = React::Voice;
        assert_eq!(d.mode(&sig), Mode::Audio);
        d.react = React::Tools;
        sig.step(None, 0.0);
        assert_eq!(d.mode(&sig), Mode::Idle);
        sig.voice = Voice::Processing;
        assert_eq!(d.mode(&sig), Mode::Tool);
        d.react = React::Voice;
        assert_eq!(d.mode(&sig), Mode::Idle);
        // A step with a tool sets its mark; an unknown tool gets the spark.
        sig.step(Some("frobnicate"), 5.0);
        assert_eq!(sig.tool, Some(Tool { glyph: glyphs::SPARK, t0: 5.0 }));
    }

    #[test]
    fn cross_fades_and_sleeps() {
        let mut sig = Signal::new();
        let mut d = Dots::new(Effect::Glyph, React::Both);
        d.resize(34.0, 34.0, 1.0, 0.0);
        // Asleep from the start, with a still frame of faint dots.
        assert!(!d.awake());
        assert_eq!(d.frame(&mut sig, 0.0), Frame::Sleep);
        assert!(d.values().iter().all(|v| (0.0..=0.1).contains(v)));
        // Processing wakes it: the tool look fades in over a few frames.
        sig.voice = Voice::Processing;
        d.wake();
        let mut t = 0.0;
        assert_eq!(d.frame(&mut sig, t), Frame::Draw);
        let w1 = d.weights().1;
        assert!(w1 > 0.1 && w1 < 0.2, "{w1}");
        for _ in 0..60 {
            t += FRAME_MS;
            d.frame(&mut sig, t);
        }
        assert!(d.weights().1 > 0.99);
        // The same fade at 30 frames a second: the clock, not the frame count.
        let mut d30 = Dots::new(Effect::Glyph, React::Both);
        d30.resize(34.0, 34.0, 1.0, 0.0);
        d30.wake();
        let mut s30 = Signal::new();
        s30.voice = Voice::Processing;
        let mut t30 = 0.0;
        d30.frame(&mut s30, 0.0);
        let mut d60 = Dots::new(Effect::Glyph, React::Both);
        d60.resize(34.0, 34.0, 1.0, 0.0);
        d60.wake();
        let mut s60 = Signal::new();
        s60.voice = Voice::Processing;
        d60.frame(&mut s60, 0.0);
        for k in 1..=10 {
            t30 += 2.0 * FRAME_MS;
            d30.frame(&mut s30, t30);
            d60.frame(&mut s60, (2 * k - 1) as f64 * FRAME_MS);
            d60.frame(&mut s60, (2 * k) as f64 * FRAME_MS);
        }
        assert!((d30.weights().1 - d60.weights().1).abs() < 1e-3);
        // Back to idle: it fades out, then sleeps and stops drawing.
        sig.voice = Voice::Idle;
        let mut frames = 0;
        loop {
            t += FRAME_MS;
            match d.frame(&mut sig, t) {
                Frame::Draw => frames += 1,
                Frame::Sleep => break,
                Frame::Wait => {}
            }
            assert!(frames < 200, "never settled");
        }
        assert!(frames > 20);
        assert!(!d.awake());
        assert_eq!(d.frame(&mut sig, t + 1000.0), Frame::Sleep);
        // The demo never sleeps; at rest it draws a dozen frames a second.
        let mut demo = Dots::demo(Effect::Glyph, React::Both);
        demo.resize(34.0, 34.0, 1.0, 0.0);
        let mut s = Signal::new();
        assert_eq!(demo.frame(&mut s, 1000.0), Frame::Draw);
        assert_eq!(demo.frame(&mut s, 1016.0), Frame::Wait);
        assert_eq!(demo.frame(&mut s, 1081.0), Frame::Draw);
    }

    #[test]
    fn glyph_tool_and_thinking() {
        let mut sig = Signal::new();
        let mut d = Dots::new(Effect::Glyph, React::Both);
        d.resize(34.0, 34.0, 1.0, 0.0);
        d.wake();
        sig.voice = Voice::Processing;
        // Thinking: three hopping dots in columns 0, 2, 4 of a 5x5 grid.
        for k in 0..40 {
            d.frame(&mut sig, k as f64 * FRAME_MS);
        }
        let lit: Vec<usize> = d.values().iter().enumerate().filter(|(_, v)| **v > 0.5).map(|(i, _)| i % 5).collect();
        assert!(!lit.is_empty() && lit.iter().all(|c| [0, 2, 4].contains(c)), "{lit:?}");
        // A tool: its mark appears dot by dot (all lit after 440 ms).
        sig.step(Some("calendar_add"), 1000.0);
        d.frame(&mut sig, 1000.0);
        d.frame(&mut sig, 1500.0);
        let spark = glyphs::index("calendar").unwrap();
        for r in 0..5 {
            for c in 0..5 {
                let v = d.values()[r * 5 + c];
                assert_eq!(v > 0.5, glyphs::lit(spark, c, r), "dot {c},{r} = {v}");
            }
        }
    }

    #[test]
    fn every_effect_runs_and_stays_in_range() {
        for e in [Effect::Glyph, Effect::Eq, Effect::Ripple, Effect::Firefly] {
            let mut sig = Signal::new();
            let mut d = Dots::new(e, React::Both);
            d.resize(50.0, 50.0, 1.0, 0.0);
            d.wake();
            let mut demo = Demo::default();
            let mut t = 0.0;
            while t < Demo::length() * 1.2 {
                demo.drive(&mut sig, t);
                d.frame(&mut sig, t);
                assert!(d.values().iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)), "{e:?} at {t}");
                t += 33.0;
            }
        }
    }

    #[test]
    fn signal_smooths_and_peaks() {
        let mut sig = Signal::new();
        let mut t = 0.0;
        for _ in 0..30 {
            sig.set_level(0.9, 0.0, t);
            sig.settle(t);
            t += FRAME_MS;
        }
        assert!(sig.level > 0.85);
        assert_eq!(sig.events.iter().filter(|e| e.peak).count(), 1);
        assert!(sig.history[HISTORY - 1] > 0.5);
        // No level events for 160 ms: it falls back on its own.
        for _ in 0..40 {
            sig.settle(t);
            t += FRAME_MS;
        }
        assert!(sig.level < 0.05);
        // Old events go after 1.6 s.
        sig.settle(t + 2000.0);
        assert!(sig.events.is_empty());
    }

    #[test]
    fn demo_plays_the_exchange() {
        assert_eq!(Demo::length(), 13100.0);
        assert_eq!(Demo::scene_at(0.0), 0);
        assert_eq!(Demo::scene_at(1400.0), 1);
        assert_eq!(Demo::scene_at(4500.0), 2);
        assert_eq!(Demo::scene_at(5400.0), 3);
        assert_eq!(Demo::scene_at(13100.0 + 10.0), 0);
        let mut sig = Signal::new();
        let mut demo = Demo::default();
        demo.drive(&mut sig, 5400.0);
        assert_eq!(sig.voice, Voice::Processing);
        assert_eq!(sig.tool.map(|t| glyphs::GLYPHS[t.glyph].0), Some("search"));
        demo.drive(&mut sig, 10000.0);
        assert_eq!(sig.voice, Voice::Speaking);
        assert!(sig.tool.is_none());
    }

    #[test]
    fn paints_inside_the_shape() {
        let mut d = Dots::new(Effect::Glyph, React::Both);
        d.resize(34.0, 34.0, 1.0, 0.0);
        let mut pm = Pixmap::new(40, 40).unwrap();
        let white = Color::from_rgba8(255, 255, 255, 255);
        d.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 40, 40), (3.0, 3.0, 34.0, 34.0), 17.0, 1.0, 0.0, white, 1.0);
        let px = |x: usize, y: usize| pm.data()[(y * 40 + x) * 4 + 3];
        // The centre dot is drawn, the corner dots are cut by the circle.
        assert!(px(20, 20) > 0);
        assert_eq!(px(6, 6), 0);
        // Faint at rest: alpha about 0.2 to 0.28.
        assert!(px(20, 20) < 90, "{}", px(20, 20));
    }

    /// Paint cost: the direct discs against tiny-skia circles cut by a mask.
    /// `cargo test --release -p lite-ui bench_paint -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_paint() {
        use resvg::tiny_skia::{FillRule, Mask, PathBuilder, Transform};
        for side in [34.0f32, 42.0, 50.0] {
            let mut d = Dots::new(Effect::Ripple, React::Both);
            d.resize(side, side, 1.0, 0.0);
            d.wake();
            let mut sig = Signal::new();
            sig.voice = Voice::Speaking;
            let mut t = 0.0;
            for _ in 0..30 {
                sig.set_level(0.8, 0.0, t);
                d.frame(&mut sig, t);
                t += 16.0;
            }
            let n = 20000;
            let s = side as u32 + 4;
            let mut pm = Pixmap::new(s, s).unwrap();
            let ink = Color::from_rgba8(111, 168, 255, 255);
            let area = (2.0, 2.0, side, side);
            let t0 = std::time::Instant::now();
            for _ in 0..n {
                d.paint(&mut Canvas::new(pm.as_mut(), 0, 0, s, s), area, side / 2.0, 1.0, 0.0, ink, 1.0);
            }
            let direct = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            // tiny-skia: a path per dot, cut by a circle mask made once.
            let mut mask = Mask::new(s, s).unwrap();
            let clip = PathBuilder::from_circle(2.0 + side / 2.0, 2.0 + side / 2.0, side / 2.0).unwrap();
            mask.fill_path(&clip, FillRule::Winding, true, Transform::identity());
            let g = d.grid().unwrap().clone();
            let (r_min, r_max) = (g.pitch * 0.17, g.pitch * (0.25 + 0.22 * 0.85));
            let t0 = std::time::Instant::now();
            for _ in 0..n {
                for r in 0..g.rows {
                    for c in 0..g.cols {
                        let v = d.values()[r * g.cols + c];
                        let (x, y) = g.center(c, r);
                        let mut paint = crate::canvas::paint(ink);
                        paint.shader = resvg::tiny_skia::Shader::SolidColor(Color::from_rgba(0.43, 0.66, 1.0, 0.2 + 0.8 * v).unwrap());
                        if let Some(p) = PathBuilder::from_circle(2.0 + x, 2.0 + y, r_min + (r_max - r_min) * v) {
                            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), Some(&mask));
                        }
                    }
                }
            }
            let skia = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            eprintln!("{side} px, {} dots: direct {direct:.2} us, tiny-skia {skia:.2} us per frame", g.len());
        }
    }
}
