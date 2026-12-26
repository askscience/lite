//! The bar at work: the panel (or, with `--window`, a strip at the bottom of the screen
//! with the pointer as the finger), what it shows and what a finger does.
//!
//! Nothing is polled but the clock, once a minute: the windows come from sway's events, the
//! controls from the app in use (`app-menu watch`), what plays from the players, the volume
//! from the sound server, and the light of the screen is read when it is shown.

use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_core::ai::{self, Ai};
use lite_core::system::Backlight;
use lite_core::{apps, bus, sway, Settings};
use lite_sys::media::{self, Do};
use lite_sys::mixer::{Mixer, Target, Watch};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer};
use lite_ui::assistant::now_ms;
use lite_ui::hosted::Hosted;
use lite_ui::idle::Idle;
use lite_ui::panel::{self, Panel, Phase, Touches};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{chrome, i18n, strip, Canvas, Text, R};

use crate::controls;
use crate::keys::Fn;
use crate::view::{paint, paint_field, rail, seek_rail, Battery, Hit, Layout, Level, Mode, Slot, State, Track, COVER, H};

const NAME: &str = bus::TOUCHBAR;
/// Two device pixels each, as on the main screen.
const SCALE: f32 = 2.0;
const PANEL_W: f32 = 1004.0;
/// A finger that goes this far is not a tap.
const SLOP: f32 = 6.0;
/// An open slider closes by itself: untouched, and after a slide in one go.
const STAY: Duration = Duration::from_secs(4);
const LEAVE: Duration = Duration::from_millis(1200);
/// The volume and the light are set at most this often while a finger slides.
const PACE: Duration = Duration::from_millis(40);
/// The panel dims, then goes off, this long after the last sign of somebody.
const DIM: Duration = Duration::from_secs(60);
const OFF: Duration = Duration::from_secs(240);
const RETRY: Duration = Duration::from_secs(2);

struct Finger {
    id: usize,
    hit: Option<Hit>,
    from: f32,
    moved: bool,
    /// The row's push, or the slider's value, when it went down.
    start: f32,
    /// A slide begun on the level's own key: the value moves by as much as the finger.
    by: bool,
}

/// Where it is drawn.
enum Out {
    Window(Id),
    Panel { hosted: Hosted, panel: Option<Panel>, touches: Option<Touches>, fine: bool },
}

struct Live {
    s: State,
    l: Layout,
    text: Text,
    out: Out,
    w: f32,
    dirty: bool,
    /// Only the assistant's dots moved.
    field: bool,
    synced: bool,
    apps: Vec<Rc<apps::App>>,
    settings: Settings,
    ipc: Option<sway::Ipc>,
    windows: Vec<sway::Win>,
    /// The windows of each slot.
    owned: Vec<Vec<i64>>,
    /// The app whose menus are followed.
    watched: Option<String>,
    ai: Option<Ai>,
    lite: Option<media::Track>,
    other: Arc<Mutex<Option<media::Track>>>,
    playing: Option<media::Track>,
    /// Lite Music's time: seconds, the whole, and when that was; whether it goes on.
    time: Option<(f64, f64, Instant, bool)>,
    cover: Option<(String, Option<Rc<Pixmap>>)>,
    made: Arc<Mutex<Option<(String, Option<Pixmap>)>>>,
    mixer: Mixer,
    watch: Option<Watch>,
    screen: Option<Backlight>,
    keyboard: Option<Backlight>,
    finger: Option<Finger>,
    /// A value still to be set, and when the last one was.
    pending: Option<(Level, f32)>,
    set_at: Instant,
    home_at: Option<Instant>,
    keys: Option<Fn>,
    idle: [Option<Idle>; 2],
    /// The panel's own light: its file and the step it is on (0 off, 1 dim, 2 on).
    light: Option<PathBuf>,
    step: u8,
    /// A finger on the bar is somebody too, which the compositor does not see.
    touched: Instant,
    minute: Instant,
    retry: Option<Instant>,
}

fn now_playing(t: &media::Track) -> Track {
    Track { title: t.title.clone(), artist: t.artist.clone(), playing: t.playing, cover: None, time: None }
}

fn load_apps() -> Vec<Rc<apps::App>> {
    apps::load(i18n::language()).into_iter().map(Rc::new).collect()
}

fn own_light() -> Option<PathBuf> {
    let dir = std::fs::read_dir("/sys/class/backlight").ok()?;
    dir.flatten().find(|e| e.file_name().to_string_lossy().starts_with("appletb")).map(|e| e.path().join("brightness"))
}

impl Live {
    fn new(out: Out) -> Live {
        let screen = Backlight::find();
        let keyboard = Backlight::keyboard();
        let mixer = Mixer::open();
        let on_panel = matches!(out, Out::Panel { .. });
        let mut live = Live {
            s: State::default(),
            l: Layout::default(),
            text: Text::new(),
            out,
            w: PANEL_W,
            dirty: true,
            field: false,
            synced: false,
            apps: load_apps(),
            settings: Settings::load(),
            ipc: sway::Ipc::connect(),
            windows: Vec::new(),
            owned: Vec::new(),
            watched: None,
            ai: ai::chat_installed().then(Ai::new),
            lite: None,
            other: Arc::default(),
            playing: None,
            time: None,
            cover: None,
            made: Arc::default(),
            watch: mixer.watch(),
            mixer,
            screen,
            keyboard,
            finger: None,
            pending: None,
            set_at: Instant::now(),
            home_at: None,
            keys: None,
            idle: if on_panel { [Idle::alone(DIM), Idle::alone(OFF)] } else { [None, None] },
            light: on_panel.then(own_light).flatten(),
            step: 0,
            touched: Instant::now(),
            minute: Instant::now(),
            retry: on_panel.then(Instant::now),
        };
        live.s.no_assistant = live.ai.is_none();
        live.refresh_status();
        live.refresh_sound();
        live
    }

    /// Opens what is not there yet: the panel (another program may still hold it, or its
    /// driver come late), its touches, the service of the keys.
    fn open(&mut self) {
        let Out::Panel { panel, touches, fine, hosted } = &mut self.out else { return };
        if self.keys.is_none() {
            self.keys = Fn::connect();
        }
        if panel.is_none() {
            *panel = panel::find(&["appletbdrm", "adp"]).and_then(|p| Panel::open(&p).ok());
            if let Some(p) = panel {
                let (w, h) = p.size();
                self.w = w as f32 / SCALE;
                hosted.resize((w as f32 / SCALE) as u32, (h as f32 / SCALE).max(H) as u32, SCALE);
            }
        }
        if let Some(p) = panel.as_mut().filter(|p| !p.lit()) {
            if p.light().is_ok() {
                self.dirty = true;
            } else if let Some(k) = self.keys.as_mut() {
                k.take_panel();
            }
        }
        if touches.is_none() {
            *touches = panel::devices(|n| n.contains("Touch Bar")).iter().find_map(|p| Touches::open(p).ok());
        }
        *fine = panel.as_ref().is_some_and(Panel::lit) && touches.is_some() && self.keys.is_some();
        self.light = self.light.take().or_else(own_light);
        self.retry = (!*fine).then(|| Instant::now() + RETRY);
        self.set_light();
    }

    /// The panel's light for how long nobody was there.
    fn set_light(&mut self) {
        let Out::Panel { panel, .. } = &self.out else { return };
        if !panel.as_ref().is_some_and(Panel::lit) {
            return;
        }
        let touched = self.touched.elapsed();
        let away = |i: &Option<Idle>| i.as_ref().is_some_and(Idle::is);
        let step = if away(&self.idle[1]) && touched > OFF {
            0
        } else if away(&self.idle[0]) && touched > DIM {
            1
        } else {
            2
        };
        if step != self.step {
            if let Some(f) = &self.light {
                let _ = std::fs::write(f, step.to_string());
            }
            self.dirty |= self.step == 0;
            self.step = step;
        }
    }

    // ---------- what it shows ----------

    fn refresh_windows(&mut self) {
        let Some(ipc) = self.ipc.as_mut() else { return };
        self.windows = ipc.windows();
        self.rebuild();
        self.follow_app();
    }

    /// The dock's apps in the dock's order.
    fn rebuild(&mut self) {
        let mut slots: Vec<(Option<usize>, String, Vec<i64>, bool)> = Vec::new();
        for id in &self.settings.pinned {
            if let Some(a) = self.apps.iter().position(|a| &a.id == id) {
                slots.push((Some(a), id.clone(), Vec::new(), false));
            }
        }
        for w in &self.windows {
            let i = slots.iter().position(|s| s.0.map_or(s.1 == w.app_id, |a| self.apps[a].owns(&w.app_id))).unwrap_or_else(|| {
                slots.push((self.apps.iter().position(|a| a.owns(&w.app_id)), w.app_id.clone(), Vec::new(), false));
                slots.len() - 1
            });
            slots[i].2.push(w.id);
            slots[i].3 |= w.focused;
        }
        let new: Vec<Slot> = slots
            .iter()
            .map(|(a, id, windows, focused)| {
                let app = a.map(|a| self.apps[a].clone());
                Slot { name: app.as_ref().map_or_else(|| id.clone(), |a| a.name.clone()), glyph: None, app, running: !windows.is_empty(), focused: *focused }
            })
            .collect();
        let same = |a: &Slot, b: &Slot| (&a.name, a.running, a.focused) == (&b.name, b.running, b.focused);
        self.dirty |= new.len() != self.s.apps.len() || !new.iter().zip(&self.s.apps).all(|(a, b)| same(a, b));
        self.s.apps = new;
        self.owned = slots.into_iter().map(|s| s.2).collect();
    }

    /// Follows the menus of the app in use, and lets go of the last one's.
    fn follow_app(&mut self) {
        let app = self.windows.iter().find(|w| w.focused).map(|w| w.app_id.clone()).filter(|a| a.starts_with("lite-"));
        if app == self.watched {
            return;
        }
        if let Some(old) = self.watched.take() {
            app::send(&old, &format!("{} unwatch {NAME}", chrome::MSG));
        }
        if !self.s.controls.is_empty() {
            self.s.controls.clear();
            self.dirty = true;
        }
        self.s.scroll = 0.0;
        self.watched = app.filter(|a| app::send(a, &format!("{} watch {NAME}", chrome::MSG)));
    }

    fn refresh_status(&mut self) {
        self.s.clock = chrono::Local::now().format("%H:%M").to_string();
        self.s.battery = lite_sys::power::battery().map(|b| Battery { percent: b.percent, icon: b.icon(), low: b.low() });
        self.refresh_light();
        self.dirty = true;
    }

    fn refresh_light(&mut self) {
        if self.pending.is_none() && self.finger.is_none() {
            self.s.screen = self.screen.as_ref().map(Backlight::get);
            self.s.keyboard = self.keyboard.as_ref().map(Backlight::get);
        }
    }

    fn refresh_sound(&mut self) {
        // The finger knows better than the echo of what it did.
        if self.pending.is_some() || self.finger.as_ref().is_some_and(|f| f.hit == Some(Hit::Slider)) {
            return;
        }
        let now = self.mixer.status().current(Target::Sink).map(|n| (n.volume as f32 / 100.0, n.muted));
        self.dirty |= now != self.s.sound;
        self.s.sound = now;
    }

    fn refresh_track(&mut self) {
        let other = self.other.lock().ok().and_then(|o| o.clone());
        self.playing = media::pick(self.lite.as_ref(), other.as_ref());
        let source = self.playing.as_ref().map(|t| t.cover.clone()).filter(|c| !c.is_empty());
        if let Some(source) = source.filter(|s| self.cover.as_ref().is_none_or(|c| &c.0 != s)) {
            self.cover = Some((source.clone(), None));
            let (made, side) = (self.made.clone(), (COVER * SCALE) as u32);
            std::thread::spawn(move || {
                let pm = media::cover_file(&source).and_then(|f| lite_ui::image::cover_file(&f, side, side, 0.5)).map(|mut p| {
                    lite_ui::canvas::round_corners(&mut p, 5.0 * SCALE);
                    p
                });
                if let Ok(mut m) = made.lock() {
                    *m = Some((source, pm));
                }
                bus::send(NAME, "cover");
            });
        }
        self.s.track = self.playing.as_ref().map(|t| {
            let cover = self.cover.as_ref().filter(|c| c.0 == t.cover).and_then(|c| c.1.clone());
            Track { cover, time: self.track_time(), ..now_playing(t) }
        });
        if self.s.track.is_none() && self.s.mode == Mode::Player {
            self.s.mode = Mode::Home;
        }
        self.dirty = true;
    }

    fn track_time(&self) -> Option<(f32, f32)> {
        let lite = self.playing.as_ref().is_some_and(|t| t.source == media::Source::Lite);
        let (at, len, when, on) = self.time.filter(|t| lite && t.1 > 0.0)?;
        let at = at + if on { when.elapsed().as_secs_f64() } else { 0.0 };
        Some((at.min(len) as f32, len as f32))
    }

    // ---------- fingers ----------

    fn show(&mut self, mode: Mode, stay: Option<Duration>) {
        self.s.mode = mode;
        self.home_at = stay.map(|d| Instant::now() + d);
        self.dirty = true;
    }

    fn level(&self, l: Level) -> f32 {
        match l {
            Level::Sound => self.s.sound.map(|s| s.0),
            Level::Screen => self.s.screen,
            Level::Keyboard => self.s.keyboard,
        }
        .unwrap_or(0.0)
    }

    fn slide(&mut self, l: Level, v: f32) {
        let v = v.clamp(0.0, 1.0);
        match l {
            Level::Sound => self.s.sound = Some((v, false)),
            Level::Screen => self.s.screen = Some(v),
            Level::Keyboard => self.s.keyboard = Some(v),
        }
        self.pending = Some((l, v));
        self.dirty = true;
    }

    /// Sets the value a finger chose, at the pace the machine follows.
    fn apply(&mut self) {
        if self.set_at.elapsed() < PACE {
            return;
        }
        let Some((level, v)) = self.pending.take() else { return };
        self.set_at = Instant::now();
        match level {
            Level::Sound => {
                if let Some(n) = self.mixer.status().current(Target::Sink) {
                    if n.muted {
                        let _ = self.mixer.set_mute(Target::Sink, n, false);
                    }
                    let _ = self.mixer.set_volume(Target::Sink, n, (v * 100.0).round() as u32);
                }
            }
            Level::Screen => self.screen.iter().for_each(|b| b.set(v)),
            Level::Keyboard => self.keyboard.iter().for_each(|b| b.set(v)),
        }
        if self.finger.is_none() {
            bus::send(bus::BAR, "status");
        }
    }

    fn down(&mut self, id: usize, x: f32) {
        self.touched = Instant::now();
        // A dark bar only wakes up: nobody saw what was under the finger.
        if self.step == 0 && matches!(self.out, Out::Panel { .. }) {
            self.set_light();
            return;
        }
        if self.finger.is_some() {
            return;
        }
        let hit = self.l.at(x);
        let mut f = Finger { id, hit, from: x, moved: false, start: self.s.scroll, by: false };
        match hit {
            Some(Hit::Assistant) => {
                if let Some(ai) = self.ai.as_mut() {
                    ai.face.gestures.press(now_ms());
                }
            }
            Some(Hit::Level(l)) => f.start = self.level(l),
            Some(Hit::Slider | Hit::Seek) => self.along(hit, x),
            _ => {}
        }
        self.s.pressed = hit;
        self.finger = Some(f);
        self.home_at = None;
        self.dirty = true;
    }

    /// A finger on a slider's rail, or on the time of what plays.
    fn along(&mut self, hit: Option<Hit>, x: f32) {
        let Some(r) = hit.and_then(|h| self.l.rect(h)) else { return };
        match (hit, self.s.mode) {
            (Some(Hit::Slider), Mode::Slide(l)) => self.slide(l, strip::along(rail(r), x)),
            (Some(Hit::Seek), _) => {
                if let Some(t) = self.s.track.as_mut().and_then(|t| t.time.as_mut()) {
                    t.0 = strip::along(seek_rail(r), x) * t.1;
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    fn moved(&mut self, id: usize, x: f32) {
        let Some(f) = self.finger.as_mut().filter(|f| f.id == id) else { return };
        let far = (x - f.from).abs() > SLOP;
        let (hit, start, from) = (f.hit, f.start, f.from);
        match hit {
            Some(Hit::Slider | Hit::Seek) if !f.by => self.along(hit, x),
            Some(Hit::Level(l)) if far && !f.by => {
                // Pressed and slid in one go: the slider opens under the finger.
                (f.by, f.moved, f.from) = (true, true, x);
                self.show(Mode::Slide(l), None);
                self.s.pressed = None;
            }
            Some(Hit::Level(l)) if f.by => {
                let room = self.w * 0.5;
                self.slide(l, start + (x - from) / room);
            }
            Some(Hit::App(_) | Hit::Control(_)) if far || f.moved => {
                f.moved = true;
                self.s.pressed = None;
                self.s.scroll = (start - (x - from)).clamp(0.0, self.l.overflow());
                self.dirty = true;
            }
            _ => {
                let on = self.l.at(x) == hit;
                let pressed = hit.filter(|_| on);
                self.dirty |= pressed != self.s.pressed;
                self.s.pressed = pressed;
            }
        }
    }

    fn up(&mut self, id: usize, x: f32) {
        self.touched = Instant::now();
        let Some(f) = self.finger.take_if(|f| f.id == id) else { return };
        self.s.pressed = None;
        self.dirty = true;
        if f.hit == Some(Hit::Assistant) {
            let now = now_ms();
            if let Some(ai) = self.ai.as_mut() {
                if let Some(g) = ai.face.gestures.release(now) {
                    ai.gesture(g, now);
                }
            }
            return;
        }
        match (f.hit, self.s.mode) {
            (Some(Hit::Level(_)), Mode::Slide(_)) if f.by => return self.home_at = Some(Instant::now() + LEAVE),
            (Some(Hit::Slider), _) => return self.home_at = Some(Instant::now() + STAY),
            (Some(Hit::Seek), _) => {
                if let (Some(to), Some(t)) = (self.s.track.as_ref().and_then(|t| t.time), self.time.as_mut()) {
                    bus::send(media::PLAYER, &format!("seek {:.1}", to.0));
                    (t.0, t.2) = (f64::from(to.0), Instant::now());
                }
                return;
            }
            _ => {}
        }
        if let Some(hit) = f.hit.filter(|h| !f.moved && self.l.at(x) == Some(*h)) {
            self.tap(hit);
        }
    }

    fn tap(&mut self, hit: Hit) {
        if matches!(self.s.mode, Mode::Slide(_)) {
            self.home_at = Some(Instant::now() + STAY);
        }
        match hit {
            Hit::App(i) => self.open_app(i),
            Hit::Control(i) => {
                if let (Some(c), Some(app)) = (self.s.controls.get(i).filter(|c| !c.disabled), &self.watched) {
                    app::send(app, &format!("{} run {}", chrome::MSG, c.id));
                }
            }
            Hit::Track => self.show(Mode::Player, None),
            Hit::Previous => self.play(Do::Previous),
            Hit::Toggle => self.play(Do::Toggle),
            Hit::Next => self.play(Do::Next),
            Hit::Level(l) => {
                self.refresh_light();
                self.show(Mode::Slide(l), Some(STAY));
            }
            Hit::Mute => {
                if let Some(n) = self.mixer.status().current(Target::Sink) {
                    let _ = self.mixer.set_mute(Target::Sink, n, !n.muted);
                }
                self.refresh_sound();
                bus::send(bus::BAR, "status");
            }
            Hit::Clock if !self.s.locked => bus::send_or_start(bus::QUICK, "toggle calendar"),
            Hit::Back => self.show(Mode::Home, None),
            Hit::F(n) => {
                if let Some(k) = self.keys.as_mut() {
                    k.press(n);
                }
            }
            Hit::Assistant | Hit::Seek | Hit::Slider | Hit::Clock => {}
        }
    }

    fn play(&mut self, what: Do) {
        if let Some(t) = &self.playing {
            media::act(&t.source, what, bus::send);
        }
    }

    /// As the dock: starts it, comes back to it, or goes on to its next window.
    fn open_app(&mut self, i: usize) {
        let Some(windows) = self.owned.get(i) else { return };
        if windows.is_empty() {
            if let Some(a) = &self.s.apps[i].app {
                apps::launch(a);
            }
            return;
        }
        let here = self.windows.iter().find(|w| w.focused).and_then(|w| windows.iter().position(|id| *id == w.id));
        let to = windows[here.map_or(0, |k| (k + 1) % windows.len())];
        if let Some(ipc) = self.ipc.as_mut() {
            ipc.command(&format!("[con_id={to}] focus"));
        }
    }

    // ---------- drawing ----------

    fn draw(&mut self, cx: &mut Cx<Self>) {
        if !self.dirty && !self.field {
            return;
        }
        let whole = std::mem::take(&mut self.dirty);
        self.field = false;
        if let Some(ai) = &self.ai {
            self.s.assistant = ai.face.clone();
        }
        if !whole {
            let Some(r) = self.l.rect(Hit::Assistant) else { return };
            match &mut self.out {
                Out::Window(id) => cx.mark_area(*id, r),
                Out::Panel { .. } => self.to_panel(r, false),
            }
            return;
        }
        self.l = Layout::of(&self.s, &self.text, self.w);
        // What was pushed away may be all there is now.
        let most = self.l.overflow();
        if self.s.scroll > most {
            self.s.scroll = most;
            self.l = Layout::of(&self.s, &self.text, self.w);
        }
        match &mut self.out {
            Out::Window(id) => cx.mark(*id),
            Out::Panel { .. } => self.to_panel((0.0, 0.0, self.w, H), true),
        }
    }

    fn to_panel(&mut self, r: R, whole: bool) {
        let Out::Panel { hosted, panel, touches, .. } = &mut self.out else { return };
        let Some(p) = panel.as_mut().filter(|p| p.lit() && self.step > 0) else { return };
        let (s, l, text) = (&self.s, &self.l, &mut self.text);
        let changed = hosted.paint(r, |cv| if whole { paint(cv, text, s, l) } else { paint_field(cv, s, l) });
        if changed.is_some_and(|area| p.show(hosted.data(), hosted.stride(), area).is_err()) {
            // Gone with a sleep, or taken by another program: look for it again.
            (*panel, *touches) = (None, None);
            self.retry = Some(Instant::now() + RETRY);
        }
    }
}

impl App for Live {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        paint(cv, &mut self.text, &self.s, &self.l);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, _h: u32) {
        self.w = w as f32;
        self.dirty = true;
    }

    fn pointer(&mut self, _cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        match ev {
            Pointer::Press { button: 0x110, x, .. } => self.down(0, x),
            Pointer::Motion { x, .. } => self.moved(0, x),
            Pointer::Release { button: 0x110, x, .. } => self.up(0, x),
            _ => {}
        }
    }

    fn theme_changed(&mut self, _cx: &mut Cx<Self>) {
        if let Some(ai) = self.ai.as_mut() {
            ai.face.sync_theme();
        }
        self.dirty = true;
    }

    fn message(&mut self, _cx: &mut Cx<Self>, msg: &str) {
        if let Some((from, entries)) = chrome::items(msg) {
            if self.watched.as_deref() == Some(from) {
                let new = controls::of(&entries);
                self.dirty |= new != self.s.controls;
                self.s.controls = new;
            }
            return;
        }
        if let Some(rest) = msg.strip_prefix("ai ") {
            if let Some(ai) = self.ai.as_mut() {
                ai.message(rest, now_ms());
                self.dirty = true;
            }
            return;
        }
        if let Some(json) = msg.strip_prefix("player ") {
            self.lite = media::lite(json);
            self.time = serde_json::from_str::<serde_json::Value>(json).ok().map(|v| {
                let n = |k: &str| v[k].as_f64().unwrap_or(0.0);
                (n("position"), n("duration"), Instant::now(), v["state"] == "playing")
            });
            self.refresh_track();
            return;
        }
        match msg {
            "locked" | "unlocked" => {
                self.s.locked = msg == "locked";
                self.show(Mode::Home, None);
            }
            "media" => self.refresh_track(),
            "cover" => {
                let made = self.made.lock().ok().and_then(|mut m| m.take());
                if let Some((source, pm)) = made.filter(|m| self.cover.as_ref().is_some_and(|c| c.0 == m.0)) {
                    self.cover = Some((source, pm.map(Rc::new)));
                    self.refresh_track();
                }
            }
            "status" => {
                self.refresh_status();
                self.refresh_sound();
            }
            "reload" => {
                self.settings = Settings::load();
                self.apps = load_apps();
                if ai::chat_installed() != self.ai.is_some() {
                    self.ai = ai::chat_installed().then(Ai::new);
                    self.s.no_assistant = self.ai.is_none();
                    self.synced = false;
                }
                self.rebuild();
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if !self.synced {
            // Once this end listens for the answers.
            self.synced = true;
            // Until the lock says otherwise: an app's names never show over a locked session.
            self.s.locked = bus::send(bus::LOCK, "touchbar");
            self.refresh_windows();
            if self.ai.is_some() {
                bus::send(bus::CHAT, "ai sync");
            }
            bus::send(media::PLAYER, "state");
            media::follow(self.other.clone(), || {
                bus::send(NAME, "media");
            });
        }
        if self.retry.is_some_and(|t| now >= t) {
            self.open();
        }
        if now >= self.minute {
            use chrono::Timelike;
            let s = chrono::Local::now().second().min(59);
            self.minute = now + Duration::from_secs(u64::from(60 - s));
            self.refresh_status();
        }
        if self.home_at.is_some_and(|t| now >= t) {
            self.show(Mode::Home, None);
        }
        self.apply();
        if self.s.mode == Mode::Player && !self.finger.as_ref().is_some_and(|f| f.hit == Some(Hit::Seek)) {
            let time = self.track_time();
            if let Some(t) = self.s.track.as_mut().filter(|t| t.time.map(|t| t.0 as u32) != time.map(|t| t.0 as u32)) {
                t.time = time;
                self.dirty = true;
            }
        }
        let ms = now_ms();
        if let Some(ai) = self.ai.as_mut() {
            if let Some(g) = ai.face.gestures.poll(ms) {
                ai.gesture(g, ms);
            }
            // In the dark, and where it does not show, its dots stand still.
            let seen = self.step > 0 || matches!(self.out, Out::Window(_));
            if seen && self.s.mode == Mode::Home && !self.s.locked {
                self.field |= ai.face.tick(ms);
            } else {
                ai.face.expire(ms);
            }
        }
        self.draw(cx);
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let at = |t: Instant| t.saturating_duration_since(now);
        let ms = now_ms();
        let face = self.ai.as_ref().and_then(|a| {
            let seen = (self.step > 0 || matches!(self.out, Out::Window(_))) && self.s.mode == Mode::Home && !self.s.locked;
            if seen { a.face.deadline() } else { a.face.hidden_deadline() }
        });
        let second = (self.s.mode == Mode::Player && self.time.is_some_and(|t| t.3)).then(|| {
            let part = self.track_time().map_or(0.0, |t| t.0.fract());
            Duration::from_secs_f32(1.01 - part)
        });
        [
            Some(at(self.minute)),
            self.retry.map(at),
            self.home_at.map(at),
            self.pending.map(|_| at(self.set_at + PACE)),
            face.map(|t| Duration::from_micros(((t - ms).max(0.0) * 1000.0) as u64 + 500)),
            second,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.sources().into_iter().map(|s| s.1).collect()
    }

    fn fd_ready(&mut self, _cx: &mut Cx<Self>, index: usize) {
        let Some(from) = self.sources().get(index).map(|s| s.0) else { return };
        match from {
            From::Sway => {
                let (any, alive) = self.ipc.as_mut().map_or((false, false), |i| i.drain_events());
                if !alive {
                    self.ipc = None;
                }
                if any {
                    self.refresh_windows();
                }
            }
            From::Sound => match self.watch.as_mut().and_then(Watch::drain) {
                Some(true) => self.refresh_sound(),
                Some(false) => {}
                None => self.watch = self.mixer.watch(),
            },
            From::Keys => match self.keys.as_mut().map(Fn::read) {
                Some(Ok(Some(held))) => {
                    self.finger = None;
                    self.s.pressed = None;
                    self.show(if held { Mode::Keys } else { Mode::Home }, None);
                }
                Some(Ok(None)) => {}
                _ => {
                    self.keys = None;
                    self.retry = Some(Instant::now() + RETRY);
                }
            },
            From::Touch => {
                let Out::Panel { touches, .. } = &mut self.out else { return };
                match touches.as_mut().map(Touches::read) {
                    Some(Ok(list)) => {
                        for t in list {
                            let x = t.x * self.w;
                            match t.phase {
                                Phase::Down => self.down(t.finger, x),
                                Phase::Move => self.moved(t.finger, x),
                                Phase::Up => self.up(t.finger, x),
                            }
                        }
                    }
                    _ => {
                        *touches = None;
                        self.finger = None;
                        self.retry = Some(Instant::now() + RETRY);
                    }
                }
            }
            From::Idle(i) => {
                if self.idle[i].as_mut().and_then(Idle::read).is_none() {
                    self.idle[i] = None;
                }
                self.set_light();
            }
        }
    }
}

#[derive(Clone, Copy)]
enum From {
    Sway,
    Sound,
    Keys,
    Touch,
    Idle(usize),
}

impl Live {
    /// What wakes the loop: the same list, in the same order, for both ends of it.
    fn sources(&self) -> Vec<(From, BorrowedFd<'_>)> {
        let mut v: Vec<(From, BorrowedFd)> = Vec::new();
        v.extend(self.ipc.iter().map(|i| (From::Sway, i.events.as_fd())));
        v.extend(self.watch.iter().map(|w| (From::Sound, w.as_fd())));
        v.extend(self.keys.iter().map(|k| (From::Keys, k.fd())));
        if let Out::Panel { touches: Some(t), .. } = &self.out {
            v.push((From::Touch, t.fd()));
        }
        v.extend(self.idle.iter().enumerate().filter_map(|(i, w)| Some((From::Idle(i), w.as_ref()?.fd()))));
        v
    }
}

/// Whether this computer has a Touch Bar: the T2's is a USB device whose display may come up
/// later than the session, the M1's a panel of the chip's.
pub fn there() -> bool {
    let read = |p: &std::path::Path, f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default();
    let usb = std::fs::read_dir("/sys/bus/usb/devices").into_iter().flatten().flatten().any(|e| read(&e.path(), "idVendor").trim() == "05ac" && read(&e.path(), "idProduct").trim() == "8302");
    usb || panel::find(&["appletbdrm", "adp"]).is_some()
}

/// `window`: a strip on the screen instead of the panel, to try it on any computer.
pub fn run(window: bool) {
    app::run(NAME, |cx: &mut Cx<Live>| {
        let out = if window {
            Out::Window(cx.create(LayerSpec {
                layer: Layer::Overlay,
                namespace: "lite-touchbar",
                anchor: Anchor::Bottom,
                size: (PANEL_W as u32, H as u32),
                exclusive: -1,
                margin: (0, 0, 0, 0),
                keyboard: KeyboardInteractivity::None,
            }))
        } else {
            Out::Panel { hosted: Hosted::new(), panel: None, touches: None, fine: false }
        };
        Live::new(out)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Live {
        // Nobody to talk to: every message goes nowhere.
        std::env::set_var("XDG_RUNTIME_DIR", std::env::temp_dir().join("lite-touchbar-test-none"));
        std::env::remove_var("SWAYSOCK");
        lite_core::theme::init();
        let mut l = Live::new(Out::Window(0));
        (l.ai, l.s.no_assistant, l.s.battery) = (None, true, None);
        (l.screen, l.keyboard, l.watch) = (None, None, None);
        (l.s.sound, l.s.screen, l.s.keyboard) = (Some((0.5, false)), Some(0.5), None);
        l.s.clock = "10:00".into();
        l.lay();
        l
    }

    impl Live {
        fn lay(&mut self) {
            self.l = Layout::of(&self.s, &self.text, self.w);
        }

        fn middle(&self, h: Hit) -> f32 {
            let r = self.l.rect(h).expect("there");
            r.0 + r.2 / 2.0
        }
    }

    #[test]
    fn a_tap_opens_the_slider_and_a_finger_on_it_sets_the_value() {
        let mut l = live();
        let x = l.middle(Hit::Level(Level::Screen));
        l.down(0, x);
        l.up(0, x);
        // The light is read again when its slider opens.
        assert_eq!(l.s.mode, Mode::Slide(Level::Screen));
        assert!(l.home_at.is_some(), "it closes by itself");
        l.lay();
        let r = rail(l.l.rect(Hit::Slider).unwrap());
        l.down(0, r.0 + r.2 * 0.8);
        assert!(l.home_at.is_none(), "not under a finger");
        assert!(matches!(l.pending, Some((Level::Screen, v)) if (v - 0.8).abs() < 0.02));
        l.moved(0, -50.0);
        assert_eq!(l.s.screen, Some(0.0));
        // A second finger changes nothing.
        l.down(1, r.0 + r.2);
        assert_eq!(l.s.screen, Some(0.0));
        l.up(0, 0.0);
        assert!(l.home_at.is_some());
    }

    #[test]
    fn a_slide_in_one_go() {
        let mut l = live();
        let x = l.middle(Hit::Level(Level::Sound));
        l.down(0, x);
        l.moved(0, x - 3.0);
        assert_eq!(l.s.mode, Mode::Home, "a finger is never still");
        l.moved(0, x - 10.0);
        assert_eq!((l.s.mode, l.s.sound), (Mode::Slide(Level::Sound), Some((0.5, false))));
        l.lay();
        l.moved(0, x - 10.0 - l.w * 0.1);
        assert!((l.s.sound.unwrap().0 - 0.3).abs() < 0.01);
        l.up(0, x);
        assert!(l.home_at.is_some_and(|t| t <= Instant::now() + LEAVE));
    }

    #[test]
    fn a_locked_session_shows_no_names() {
        let mut l = live();
        l.s.apps = vec![Slot { name: "Notes".into(), glyph: None, app: None, running: true, focused: true }];
        l.s.track = Some(Track { title: "Song".into(), artist: String::new(), playing: true, cover: None, time: None });
        l.lay();
        assert!(l.l.rect(Hit::App(0)).is_some() && l.l.rect(Hit::Track).is_some());
        l.s.locked = true;
        l.lay();
        let hits: Vec<Hit> = l.l.zones.iter().map(|z| z.0).collect();
        assert_eq!(hits, [Hit::Clock, Hit::Level(Level::Sound), Hit::Level(Level::Screen)]);
    }

    #[test]
    fn a_long_row_is_pushed_not_tapped() {
        let mut l = live();
        l.s.apps = (0..40).map(|i| Slot { name: format!("a{i}"), glyph: None, app: None, running: false, focused: false }).collect();
        l.lay();
        l.down(0, 300.0);
        l.moved(0, 200.0);
        assert_eq!(l.s.scroll, 100.0);
        l.moved(0, 900.0);
        assert_eq!(l.s.scroll, 0.0, "not beyond its start");
        assert!(l.finger.as_ref().unwrap().moved && l.s.pressed.is_none());
    }
}
