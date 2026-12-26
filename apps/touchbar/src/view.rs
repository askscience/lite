//! What the bar shows and where: painted with lite-ui on a black ground, because the
//! panel is an OLED and black is a pixel that is off. One finger works it: every target
//! is as tall as the bar, a slider is as wide as the bar allows.

use std::rc::Rc;

use lite_core::theme::{accent, app_icon, c};
use lite_ui::assistant::Assistant;
use lite_ui::canvas::{clipped, fill_circle, fill_rrect};
use lite_ui::color::{fade, mix, on_dark, over, rgba};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{icon, media, Canvas, Text, Weight, R};

/// The height of the bar in logical pixels: two device pixels each, as on the main screen.
pub const H: f32 = 30.0;
const EDGE: f32 = 1.0;
const RADIUS: f32 = 8.0;
const GAP: f32 = 4.0;
/// Between two groups.
const APART: f32 = 12.0;
const KEY: f32 = 40.0;
const APP: f32 = 36.0;
const TEXT: f32 = 12.5;
const ICON: f32 = 17.0;
/// The cover of what plays, made at twice this in device pixels.
pub const COVER: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Sound,
    Screen,
    Keyboard,
}

/// What the whole bar is, over the home row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Home,
    Slide(Level),
    /// What plays, opened: its buttons and its time.
    Player,
    /// Fn is held.
    Keys,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Assistant,
    App(usize),
    /// A control of the window in use, by its place in [`State::controls`].
    Control(usize),
    Track,
    Previous,
    Toggle,
    Next,
    Seek,
    Level(Level),
    Slider,
    Mute,
    Clock,
    Back,
    F(u8),
}

pub struct Slot {
    pub name: String,
    /// An icon of the library, for an app of Lite's; else the entry's own.
    pub glyph: Option<String>,
    pub app: Option<lite_core::apps::App>,
    pub running: bool,
    pub focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Control {
    /// What the app gets back.
    pub id: u32,
    pub label: String,
    pub icon: Option<String>,
    pub on: bool,
    pub disabled: bool,
    /// The one thing the window is for (play, record): in the app's color.
    pub main: bool,
}

pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub cover: Option<Rc<Pixmap>>,
    /// Seconds, when the player says them.
    pub time: Option<(f32, f32)>,
}

pub struct Battery {
    pub percent: u32,
    pub charging: bool,
    pub icon: &'static str,
    pub low: bool,
}

#[derive(Default)]
pub struct State {
    pub mode: Mode,
    pub assistant: Assistant,
    pub apps: Vec<Slot>,
    /// The app in use and its color.
    pub hue: Option<Color>,
    pub controls: Vec<Control>,
    pub track: Option<Track>,
    /// 0 to 1, and whether it is muted.
    pub sound: Option<(f32, bool)>,
    pub screen: Option<f32>,
    pub keyboard: Option<f32>,
    pub battery: Option<Battery>,
    pub clock: String,
    pub pressed: Option<Hit>,
    /// How far the row of apps and controls is pushed to the left.
    pub scroll: f32,
}

/// Where everything is: painted and touched from the same boxes.
#[derive(Default, Clone, Debug)]
pub struct Layout {
    pub w: f32,
    pub zones: Vec<(Hit, R)>,
    /// The part between the assistant and what never moves, and how wide its content is.
    pub strip: R,
    pub full: f32,
}

fn key(x: f32, w: f32) -> R {
    (x, EDGE, w, H - 2.0 * EDGE)
}

pub fn time(s: f32) -> String {
    let s = s.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Control {
    fn width(&self, text: &Text, labels: bool) -> f32 {
        let says = (labels || self.icon.is_none()).then(|| text.width(&self.label, TEXT, Weight::Medium));
        match (self.icon.is_some(), says) {
            (true, Some(w)) => 10.0 + ICON + 6.0 + w + 12.0,
            (false, Some(w)) => w + 22.0,
            _ => KEY,
        }
    }
}

/// The controls that fit: with their names when there is room, else the icons alone.
fn labels(s: &State, text: &Text, room: f32) -> bool {
    s.controls.iter().map(|k| k.width(text, true) + GAP).sum::<f32>() <= room
}

impl Layout {
    pub fn of(s: &State, text: &Text, w: f32) -> Layout {
        let mut l = Layout { w, ..Layout::default() };
        match s.mode {
            Mode::Home => l.home(s, text),
            Mode::Keys => {
                let each = (w - GAP * 11.0) / 12.0;
                l.zones.extend((0..12).map(|i| (Hit::F(i as u8 + 1), key(i as f32 * (each + GAP), each))));
            }
            Mode::Slide(level) => {
                l.zones.push((Hit::Back, key(0.0, KEY)));
                let mut end = w;
                if level == Level::Sound {
                    end -= KEY;
                    l.zones.push((Hit::Mute, key(end, KEY)));
                    end -= GAP;
                }
                l.zones.push((Hit::Slider, key(KEY + GAP, end - KEY - GAP)));
            }
            Mode::Player => {
                l.zones.push((Hit::Back, key(0.0, KEY)));
                let mut x = KEY + GAP;
                for hit in [Hit::Previous, Hit::Toggle, Hit::Next] {
                    l.zones.push((hit, key(x, KEY + 12.0)));
                    x += KEY + 12.0 + GAP;
                }
                l.zones.push((Hit::Seek, key(x + 270.0, w - x - 270.0)));
                l.strip = (x + APART, 0.0, 270.0 - APART, H);
            }
        }
        l
    }

    fn home(&mut self, s: &State, text: &Text) {
        self.zones.push((Hit::Assistant, key(0.0, 66.0)));
        // From the right: the clock with the battery, the light and the sound, what plays.
        let mut x = self.w;
        let mut put = |zones: &mut Vec<(Hit, R)>, hit, w: f32, gap: f32| {
            x -= w;
            zones.push((hit, key(x, w)));
            x -= gap;
            x
        };
        let mut end = put(&mut self.zones, Hit::Clock, clock_width(s, text), APART);
        for (level, there) in [(Level::Sound, s.sound.is_some()), (Level::Screen, s.screen.is_some())] {
            if there {
                end = put(&mut self.zones, Hit::Level(level), KEY, GAP);
            }
        }
        if s.track.is_some() {
            end = put(&mut self.zones, Hit::Toggle, KEY - 6.0, 0.0);
            end = put(&mut self.zones, Hit::Track, 150.0, 0.0) + end * 0.0;
        }
        let start = 66.0 + APART;
        self.strip = (start, 0.0, (end - APART - start).max(0.0), H);
        let mut x = start - s.scroll;
        for i in 0..s.apps.len() {
            self.zones.push((Hit::App(i), key(x, APP)));
            x += APP;
        }
        if !s.controls.is_empty() {
            x += APART;
            let named = labels(s, text, start + self.strip.2 - x);
            for (i, k) in s.controls.iter().enumerate() {
                let w = k.width(text, named);
                self.zones.push((Hit::Control(i), key(x, w)));
                x += w + GAP;
            }
        }
        self.full = x + s.scroll - start - if s.controls.is_empty() { 0.0 } else { GAP };
    }

    pub fn rect(&self, hit: Hit) -> Option<R> {
        self.zones.iter().find(|z| z.0 == hit).map(|z| z.1)
    }

    /// What a finger at `x` is on. What scrolls answers only where it shows.
    pub fn at(&self, x: f32) -> Option<Hit> {
        self.zones
            .iter()
            .filter(|(hit, _)| !matches!(hit, Hit::App(_) | Hit::Control(_)) || (x >= self.strip.0 && x < self.strip.0 + self.strip.2))
            .find(|(_, r)| x >= r.0 - GAP / 2.0 && x < r.0 + r.2 + GAP / 2.0)
            .map(|z| z.0)
    }

    /// How far the strip can be pushed.
    pub fn overflow(&self) -> f32 {
        (self.full - self.strip.2).max(0.0)
    }
}

fn clock_width(s: &State, text: &Text) -> f32 {
    let clock = text.width(&s.clock, 13.0, Weight::Medium);
    let battery = s.battery.as_ref().map_or(0.0, |b| ICON + 5.0 + text.width(&format!("{}%", b.percent), TEXT, Weight::Regular) + 12.0);
    battery + clock + 8.0
}

struct Ink {
    text: Color,
    dim: Color,
    plate: Color,
    accent: Color,
}

impl Ink {
    fn now() -> Ink {
        let black = rgba(0, 0, 0, 1.0);
        // A light theme's ink is dark: here the ground is black in every theme.
        Ink { text: rgba(240, 243, 250, 1.0), dim: rgba(240, 243, 250, 0.62), plate: rgba(255, 255, 255, 0.11), accent: on_dark(accent(), black) }
    }
}

fn plate(cv: &mut Canvas, r: R, color: Color, pressed: bool) {
    fill_rrect(cv, r.0, r.1, r.2, r.3, RADIUS, if pressed { over(color, rgba(255, 255, 255, 0.18)) } else { color });
}

fn middle(size: f32) -> f32 {
    lite_ui::text::baseline(0.0, H, size)
}

pub fn paint(cv: &mut Canvas, text: &mut Text, s: &State, l: &Layout) {
    let ink = Ink::now();
    cv.fill(rgba(0, 0, 0, 1.0));
    match s.mode {
        Mode::Home => home(cv, text, s, l, &ink),
        Mode::Keys => {
            for (hit, r) in &l.zones {
                if let Hit::F(n) = hit {
                    plate(cv, *r, ink.plate, s.pressed == Some(*hit));
                    text.draw_center(cv, &format!("F{n}"), r.0 + r.2 / 2.0, middle(13.0), 13.0, Weight::Medium, ink.text);
                }
            }
        }
        Mode::Slide(level) => slide(cv, text, s, l, level, &ink),
        Mode::Player => player(cv, text, s, l, &ink),
    }
}

fn round(cv: &mut Canvas, l: &Layout, s: &State, ink: &Ink, hit: Hit, glyph: &str) {
    if let Some(r) = l.rect(hit) {
        plate(cv, r, ink.plate, s.pressed == Some(hit));
        icon::draw(cv, glyph, r.0 + r.2 / 2.0, H / 2.0, ICON, ink.text);
    }
}

fn home(cv: &mut Canvas, text: &mut Text, s: &State, l: &Layout, ink: &Ink) {
    if let Some(r) = l.rect(Hit::Assistant) {
        plate(cv, r, over(rgba(18, 19, 24, 1.0), fade(ink.accent, 0.16)), s.pressed == Some(Hit::Assistant));
        s.assistant.paint(cv, r, RADIUS, s.assistant.ink(ink.accent));
    }
    let hue = on_dark(s.hue.unwrap_or(ink.accent), rgba(0, 0, 0, 1.0));
    let named = l.zones.iter().any(|(h, r)| matches!(h, Hit::Control(i) if s.controls[*i].icon.is_some() && r.2 > KEY));
    clipped(cv, l.strip, |cv| {
        for (hit, r) in &l.zones {
            match hit {
                Hit::App(i) => app(cv, text, &s.apps[*i], *r, s.pressed == Some(*hit), hue, ink),
                Hit::Control(i) => control(cv, text, &s.controls[*i], *r, named, s.pressed == Some(*hit), hue, ink),
                _ => {}
            }
        }
    });
    if let (Some(t), Some(r), Some(b)) = (&s.track, l.rect(Hit::Track), l.rect(Hit::Toggle)) {
        plate(cv, (r.0, r.1, r.2 + b.2, r.3), ink.plate, s.pressed == Some(Hit::Track));
        cover(cv, t, (r.0 + 3.0, (H - COVER) / 2.0, COVER, COVER));
        let (x, room) = (r.0 + r.3 + 4.0, r.2 - r.3 - 6.0);
        if t.artist.is_empty() {
            text.draw_fit(cv, &t.title, x, middle(TEXT), TEXT, Weight::Medium, ink.text, room);
        } else {
            text.draw_fit(cv, &t.title, x, 13.3, 11.5, Weight::Medium, ink.text, room);
            text.draw_fit(cv, &t.artist, x, 24.6, 10.0, Weight::Regular, ink.dim, room);
        }
        icon::draw(cv, if t.playing { "ui/pause" } else { "ui/play" }, b.0 + b.2 / 2.0 - 1.0, H / 2.0, ICON, ink.text);
    }
    if let Some((v, muted)) = s.sound {
        round(cv, l, s, ink, Hit::Level(Level::Sound), if muted { "hud/volume-muted" } else { lite_sys::mixer::volume_icon((v * 100.0) as u32) });
    }
    round(cv, l, s, ink, Hit::Level(Level::Screen), "ui/brightness");
    if let Some(r) = l.rect(Hit::Clock) {
        let mut x = r.0;
        if let Some(b) = &s.battery {
            let color = if b.low { on_dark(c("palette.danger"), rgba(0, 0, 0, 1.0)) } else { ink.dim };
            icon::draw(cv, b.icon, x + ICON / 2.0, H / 2.0, ICON, color);
            x += ICON + 5.0;
            x = text.draw(cv, &format!("{}%", b.percent), x, middle(TEXT), TEXT, Weight::Regular, color) + 12.0;
        }
        text.draw(cv, &s.clock, x, middle(13.0), 13.0, Weight::Medium, ink.text);
    }
}

fn app(cv: &mut Canvas, text: &mut Text, a: &Slot, r: R, pressed: bool, hue: Color, ink: &Ink) {
    if a.focused || pressed {
        fill_rrect(cv, r.0 + 1.0, r.1, r.2 - 2.0, r.3, RADIUS, if a.focused { fade(hue, 0.30) } else { ink.plate });
    }
    let (cx, side) = (r.0 + r.2 / 2.0, 20.0);
    let top = if a.running { 3.6 } else { (H - side) / 2.0 };
    match &a.glyph {
        Some(g) => {
            icon::draw(cv, g, cx, top + side / 2.0, side, ink.text);
        }
        None => app_icon(cv, text, a.app.as_ref(), &a.name, cx - side / 2.0, top, side),
    }
    if a.running {
        let w = if a.focused { 10.0 } else { 3.0 };
        fill_rrect(cv, cx - w / 2.0, 25.2, w, 2.2, 1.1, if a.focused { hue } else { ink.dim });
    }
}

#[allow(clippy::too_many_arguments)]
fn control(cv: &mut Canvas, text: &mut Text, k: &Control, r: R, named: bool, pressed: bool, hue: Color, ink: &Ink) {
    let (ground, color) = if k.main {
        (hue, rgba(12, 14, 20, 1.0))
    } else if k.on {
        (fade(hue, 0.34), mix(hue, ink.text, 0.7))
    } else {
        (ink.plate, ink.text)
    };
    let color = if k.disabled { fade(color, 0.4) } else { color };
    plate(cv, r, ground, pressed && !k.disabled);
    match &k.icon {
        Some(g) if !named => {
            icon::draw(cv, g, r.0 + r.2 / 2.0, H / 2.0, ICON, color);
        }
        Some(g) => {
            icon::draw(cv, g, r.0 + 10.0 + ICON / 2.0, H / 2.0, ICON, color);
            text.draw(cv, &k.label, r.0 + 10.0 + ICON + 6.0, middle(TEXT), TEXT, Weight::Medium, color);
        }
        None => {
            text.draw_center(cv, &k.label, r.0 + r.2 / 2.0, middle(TEXT), TEXT, Weight::Medium, color);
        }
    }
}

fn cover(cv: &mut Canvas, t: &Track, r: R) {
    match &t.cover {
        Some(pm) => cv.draw_device_pixmap(r.0, r.1, pm.as_ref().as_ref(), &Default::default()),
        None => media::artwork(cv, r, None, "ui/music", media::Shape::Square),
    }
}

/// A track as high as a finger: filled up to the value, its handle a bright edge.
fn track(cv: &mut Canvas, r: R, value: f32, color: Color, ink: &Ink) {
    let (h, y) = (14.0, (H - 14.0) / 2.0);
    fill_rrect(cv, r.0, y, r.2, h, h / 2.0, ink.plate);
    let end = r.0 + h + (r.2 - h) * value.clamp(0.0, 1.0);
    fill_rrect(cv, r.0, y, end - r.0, h, h / 2.0, color);
    fill_circle(cv, end - h / 2.0, H / 2.0, 10.0, rgba(255, 255, 255, 1.0));
}

fn slide(cv: &mut Canvas, text: &mut Text, s: &State, l: &Layout, level: Level, ink: &Ink) {
    round(cv, l, s, ink, Hit::Back, "ui/close");
    let (value, off, glyph) = match level {
        Level::Sound => {
            let (v, muted) = s.sound.unwrap_or_default();
            (v, muted, if muted { "hud/volume-muted" } else { lite_sys::mixer::volume_icon((v * 100.0) as u32) })
        }
        Level::Screen => (s.screen.unwrap_or(0.0), false, "ui/brightness"),
        Level::Keyboard => (s.keyboard.unwrap_or(0.0), false, "ui/keyboard"),
    };
    if let Some(r) = l.rect(Hit::Slider) {
        icon::draw(cv, glyph, r.0 + 16.0, H / 2.0, ICON + 2.0, if off { ink.dim } else { ink.text });
        track(cv, rail(r), value, if off { ink.dim } else { ink.accent }, ink);
        text.draw_right(cv, &format!("{}%", (value * 100.0).round() as u32), r.0 + r.2 - 8.0, middle(13.0), 13.0, Weight::Medium, ink.text);
    }
    round(cv, l, s, ink, Hit::Mute, "hud/volume-muted");
}

/// The part of a slider's place that is its track.
pub fn rail(r: R) -> R {
    (r.0 + 38.0, r.1, r.2 - 38.0 - 58.0, r.3)
}

/// The part of [`Hit::Seek`] that is its track.
pub fn seek_rail(r: R) -> R {
    (r.0 + 46.0, r.1, r.2 - 92.0, r.3)
}

fn player(cv: &mut Canvas, text: &mut Text, s: &State, l: &Layout, ink: &Ink) {
    round(cv, l, s, ink, Hit::Back, "ui/close");
    round(cv, l, s, ink, Hit::Previous, "ui/skip-previous");
    round(cv, l, s, ink, Hit::Next, "ui/skip-next");
    let Some(t) = &s.track else { return };
    round(cv, l, s, ink, Hit::Toggle, if t.playing { "ui/pause" } else { "ui/play" });
    let (x, _, w, _) = l.strip;
    cover(cv, t, (x, (H - COVER) / 2.0, COVER, COVER));
    text.draw_fit(cv, &t.title, x + 36.0, 13.3, 12.0, Weight::Medium, ink.text, w - 44.0);
    text.draw_fit(cv, &t.artist, x + 36.0, 25.0, 10.5, Weight::Regular, ink.dim, w - 44.0);
    if let (Some(r), Some((at, len))) = (l.rect(Hit::Seek), t.time) {
        track(cv, seek_rail(r), at / len.max(1.0), ink.accent, ink);
        text.draw(cv, &time(at), r.0, middle(TEXT), TEXT, Weight::Regular, ink.dim);
        text.draw_right(cv, &time(len), r.0 + r.2 - 2.0, middle(TEXT), TEXT, Weight::Regular, ink.dim);
    }
}
