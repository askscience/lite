//! lite-capture: record the screen, a window or a region, with the
//! microphone and the desktop sound if wanted (LiteAura's `capture` plugin,
//! its recording part).
//!
//! The engine (`lite-capture-core`) reads the screen with wlr-screencopy
//! (damage only: an unchanged screen costs nothing), keeps the picture in
//! NV12 and hands frames to ffmpeg, the one runtime dependency, which
//! encodes H.264 (VA-API when the GPU offers it, else libx264) into
//! `~/Videos/Screen recordings`. The window holds the source, the sound,
//! the quality and the list of recordings; while recording it steps aside
//! and a small pill (time, pause, stop) stays at the top right.
//!
//! Commands (also the messages a running copy takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `record [screen\|window\|region]` | start recording at once (widget, keys) |
//! | `toggle` | record, or stop when recording |
//! | `stop`, `pause` | stop and save, pause or resume |
//! | `marker [label]` | mark this moment |
//! | `ask <source> [mic=1] [desktop=1] [window=<name>]` | the assistant's request: the window asks first |
//! | `play <id>` | play a recording |
//! | `refresh` | read the folder again |
//!
//! `--mcp` serves the agent tools (`mcp.rs`), `--widgets` the desktop widget.

mod mcp;
mod pick;
mod widget;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use lite_capture_core::encoder::{self, Backend};
use lite_capture_core::library::{self, Recording};
use lite_capture_core::screen::Screen;
use lite_capture_core::session::{Plan, Session, SourceKind, State, Status};
use lite_capture_core::{devices, Rect};
use lite_ui::anim::Fades;
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::color::fade;
use lite_ui::compact::{self, Action, Align, Toolbar};
use lite_ui::dialog::Confirm;
use lite_ui::feedback::{Empty, Toast};
use lite_ui::keys::{code, Key};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, icon, inside, theme, Canvas, Text, Weight, R};
use serde_json::{json, Value};

use pick::{Pick, PickEvent, PickMode};

pub const APP: &str = "lite-capture";
const BAR: f32 = 52.0;
const ROW_H: f32 = 72.0;
const THUMB_W: f32 = 104.0;
/// Time for the compositor to take our window off the screen.
const SETTLE: Duration = Duration::from_millis(250);
/// How often a recorded window is looked up again (it may move).
const FOLLOW_EVERY: Duration = Duration::from_secs(1);
const HUD_W: u32 = 196;
const HUD_H: u32 = 44;
/// How long the pill shows over a full-screen recording where no bar runs to
/// show the red dot: with the bar the pill never enters the picture.
const HUD_PEEK: Duration = Duration::from_secs(3);
/// Shows the state on the bar; whether a bar is there to show it.
fn bar_dot(state: State) -> bool {
    let word = if state == State::Paused { "paused" } else { "recording" };
    lite_core::bus::send(lite_core::bus::BAR, &format!("capture {word}"))
}

/// Space between the pill and the edges or the recorded area.
const HUD_GAP: f32 = 8.0;

/// Where the pill goes so that the recording never shows it: outside the
/// recorded area `rec` (logical px, `None`: the whole screen) of a
/// `screen`-sized free area (the output less its bars; `rec` relative to
/// it). Its corners first, then beside the area.
/// `None`: no room outside it, the recording covers (almost) everything.
pub fn hud_place(rec: Option<R>, screen: (f32, f32), hud: (f32, f32)) -> Option<(f32, f32)> {
    let rec = rec?;
    let (sw, sh) = screen;
    let (hw, hh) = hud;
    let g = HUD_GAP;
    let (rx, ry, rw, rh) = rec;
    let spots = [
        (sw - hw - g, g),
        (g, g),
        (sw - hw - g, sh - hh - g),
        (g, sh - hh - g),
        (rx + rw - hw, ry + rh + g),
        (rx + rw - hw, ry - hh - g),
        (rx + rw + g, ry),
        (rx - hw - g, ry),
    ];
    // The recorded area grows to even sizes when it is aligned: a margin.
    let (ex, ey, ew, eh) = (rx - 4.0, ry - 4.0, rw + 8.0, rh + 8.0);
    spots.into_iter().find(|&(x, y)| {
        let inside_screen = x >= 0.0 && y >= 0.0 && x + hw <= sw && y + hh <= sh;
        let apart = x + hw <= ex || x >= ex + ew || y + hh <= ey || y >= ey + eh;
        inside_screen && apart
    })
}
/// Quality presets: x264 CRF or VA-API QP (LiteAura's widget values).
const QUALITIES: [(&str, u32); 3] = [("high", 18), ("balanced", 22), ("small", 27)];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Record,
    Screen,
    Window,
    Region,
    Mic,
    Desktop,
    Cursor,
    Quality,
    Folder,
    More,
    MoreRow(u8),
    Row(u16),
    DlgOk,
    DlgCancel,
    HudPause,
    HudStop,
}

/// What the dialog over the window asks.
enum Ask {
    Delete(PathBuf),
    Record(Prefs, Option<String>),
}

const MENU_PLAY: u32 = 1;
const MENU_FOLDER: u32 = 2;
const MENU_DELETE: u32 = 3;
const MENU_QUALITY: u32 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuFor {
    Row(usize),
    Quality,
}

/// The window's choices, kept in `~/.local/share/lite/capture/settings.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub source: SourceKind,
    pub mic: bool,
    pub desktop: bool,
    pub cursor: bool,
    pub quality: &'static str,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { source: SourceKind::Screen, mic: false, desktop: false, cursor: true, quality: "balanced" }
    }
}

fn prefs_path() -> PathBuf {
    lite_core::paths::data_dir("capture").join("settings.json")
}

impl Prefs {
    pub fn load() -> Prefs {
        let v: Value = std::fs::read(prefs_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let d = Prefs::default();
        let b = |k: &str, def: bool| v.get(k).and_then(Value::as_bool).unwrap_or(def);
        Prefs {
            source: v.get("source").and_then(Value::as_str).map(SourceKind::parse).unwrap_or(d.source),
            mic: b("mic", d.mic),
            desktop: b("desktop", d.desktop),
            cursor: b("cursor", d.cursor),
            quality: v.get("quality").and_then(Value::as_str).and_then(|q| QUALITIES.iter().find(|(n, _)| *n == q)).map(|(n, _)| *n).unwrap_or(d.quality),
        }
    }

    fn save(&self) {
        let p = prefs_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let v = json!({ "source": self.source.name(), "mic": self.mic, "desktop": self.desktop, "cursor": self.cursor, "quality": self.quality });
        let _ = std::fs::write(p, v.to_string());
    }

    fn qp(&self) -> u32 {
        QUALITIES.iter().find(|(n, _)| *n == self.quality).map(|(_, q)| *q).unwrap_or(22)
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn dir() -> PathBuf {
    library::capture_dir(&home())
}

/// The file the widget and the MCP tools read for the live state (JSON).
pub fn live_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("lite/capture.live"))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// ffmpeg on the PATH (looked up, not started).
pub fn has_ffmpeg() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ffmpeg").is_file()))
}

/// "1:05" or "1:02:03".
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn size_label(bytes: u64) -> String {
    lite_ui::filechooser::model::human_size(bytes)
}

/// "2026-12-05 10:04" from milliseconds since the epoch, local time.
pub fn when(ms: u64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_opt((ms / 1000) as i64, 0).single().map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// The title a recording shows: its file name without the extension.
pub fn title_of(r: &Recording) -> String {
    r.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| r.id.clone())
}

fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn quiet(c: &mut std::process::Command) {
    // Reaped on a thread of its own: no zombie, no wait here.
    if let Ok(mut child) = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// A desktop notification through `notify-send`, when there is one.
fn announce(title: &str, body: &str) {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("notify-send").is_file()));
    if on_path {
        quiet(std::process::Command::new("notify-send").args(["-a", i18n::t("plugin.capture.title"), title, body]));
    }
}

/// Opens a file or folder with the desktop's handler.
pub fn open_path(p: &Path) {
    quiet(std::process::Command::new("xdg-open").arg(p));
}

/// The screen's scale (layout pixels per logical pixel; the first output's).
fn screen_scale() -> f32 {
    lite_core::sway::Ipc::connect_to("[]").and_then(|mut i| i.outputs().first().map(|o| o.2 as f32)).filter(|s| *s > 0.0).unwrap_or(1.0)
}

/// Windows on screen (logical rectangles, topmost first): rect, title, id.
fn sway_windows() -> Vec<(R, String, i64)> {
    let Some(mut ipc) = lite_core::sway::Ipc::connect_to("[]") else { return Vec::new() };
    let mut v: Vec<(R, String, i64)> = ipc
        .windows()
        .into_iter()
        .filter(|w| w.visible && w.rect.2 > 0 && w.rect.3 > 0)
        .map(|w| ((w.rect.0 as f32, w.rect.1 as f32, w.rect.2 as f32, w.rect.3 as f32), if w.title.is_empty() { w.app_id } else { w.title }, w.id))
        .collect();
    // Floating windows come last in sway's tree and are drawn on top.
    v.reverse();
    v
}

/// A window by its app id (`record window lite-happywalk`), else by title (the
/// assistant's `window`).
fn window_named(name: &str) -> Option<(R, String, i64)> {
    let want = name.to_lowercase();
    let wins = sway_windows();
    let app = lite_core::sway::Ipc::connect_to("[]").and_then(|mut ipc| ipc.windows().into_iter().find(|w| w.app_id == name).map(|w| w.id));
    let i = wins.iter().position(|w| Some(w.2) == app).or_else(|| wins.iter().position(|(_, t, _)| t.to_lowercase().contains(&want)))?;
    wins.into_iter().nth(i)
}

fn to_layout(r: R, scale: f32) -> Rect {
    Rect::new((r.0 * scale).round() as i32, (r.1 * scale).round() as i32, (r.2 * scale).round() as u32, (r.3 * scale).round() as u32)
}

pub fn load_thumb(video: &Path) -> Option<Pixmap> {
    let img = image::open(library::thumb(video)).ok()?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    Pixmap::from_vec(img.into_raw(), lite_ui::tiny_skia::IntSize::from_wh(w, h)?)
}

/// A recording on its way: when to start, and what.
struct Pending {
    due: Instant,
    plan: Plan,
    follow: Option<i64>,
}

struct Capturer {
    win: Option<Id>,
    w: f32,
    h: f32,
    text: Text,
    prefs: Prefs,
    recs: Vec<Recording>,
    thumbs: HashMap<String, (u64, Option<Pixmap>)>,
    bar: Toolbar<Hit>,
    list: R,
    note: Vec<(usize, usize)>,
    note_r: R,
    scroll: Scroll,
    fx: Fades<Hit>,
    fx_running: bool,
    menu: Option<(ContextMenu, MenuFor)>,
    dialog: Option<(Confirm, Ask)>,
    toast: Toast,
    empty: Empty,
    session: Option<Session>,
    status: Status,
    hud: Option<Id>,
    /// Where the pill is (logical px from the free area's corner); `None`: the
    /// top right corner of a full-screen recording.
    hud_spot: Option<(f32, f32)>,
    /// The pill hides then (a full-screen recording, see [`HUD_PEEK`]).
    hud_until: Option<Instant>,
    /// The recorded area (logical px); `None`: the whole screen.
    rec_area: Option<R>,
    hud_hover: Option<Hit>,
    pick: Option<(Id, Pick, Prefs)>,
    pending: Option<Pending>,
    follow: Option<(i64, Instant)>,
    backend: Option<Backend>,
    slow: bool,
    can_screen: bool,
    can_ffmpeg: bool,
    sound_server: bool,
    /// The window was open when recording started: it comes back after.
    reopen: bool,
    /// Started for one recording (widget, keys): quit once it is saved.
    oneshot: bool,
    next_poll: Instant,
}

/// The icons the window uses, from the catalog.
mod icons {
    use lite_ui::icon;
    use lite_ui::tiny_skia::Color;
    use lite_ui::Canvas;

    macro_rules! named {
        ($($f:ident = $n:literal),* $(,)?) => {
            $(pub fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) { icon::draw(cv, $n, x, y, s, c); })*
        };
    }
    named!(record = "ui/record", monitor = "ui/monitor", window = "ui/window", marquee = "ui/marquee-rect", mic = "ui/mic", volume = "ui/volume", cursor = "ui/cursor", settings = "ui/settings", folder = "ui/folder-open", video = "ui/video");
}

impl Capturer {
    fn compact(&self) -> bool {
        compact::is_compact(self.w)
    }

    fn busy(&self) -> bool {
        self.session.is_some() || self.pending.is_some() || self.pick.is_some()
    }

    fn can_record(&self) -> bool {
        self.can_screen && self.can_ffmpeg
    }

    /// 15 fps where the CPU is slow (an Atom netbook), 30 elsewhere.
    fn fps(&self) -> u32 {
        if self.slow {
            15
        } else {
            30
        }
    }

    fn load(&mut self) {
        let recs = library::list(&dir());
        self.thumbs.retain(|id, _| recs.iter().any(|r| &r.id == id));
        self.recs = recs;
    }

    fn thumb(&mut self, i: usize) -> Option<&Pixmap> {
        let r = self.recs.get(i)?;
        let fresh = self.thumbs.get(&r.id).is_some_and(|(m, _)| *m == r.modified);
        if !fresh {
            let pm = load_thumb(&r.path);
            self.thumbs.insert(r.id.clone(), (r.modified, pm));
        }
        self.thumbs.get(&self.recs[i].id).and_then(|(_, p)| p.as_ref())
    }

    // ---------- window ----------

    fn open_window(&mut self, cx: &mut Cx<Self>) {
        if self.win.is_some_and(|id| cx.exists(id)) {
            return;
        }
        let (w, h) = if self.w > 0.0 { (self.w as u32, self.h as u32) } else { (560, 520) };
        let id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("plugin.capture.title").to_string(), size: (w, h), min_size: (320, 360) });
        cx.set_window_controls(id, Some(BAR / 2.0));
        self.win = Some(id);
        self.oneshot = false;
    }

    fn actions(&self) -> Vec<Action<'static, Hit>> {
        let p = &self.prefs;
        let off = !self.can_record() || self.busy();
        vec![
            Action::icon(Hit::Record, icons::record, i18n::t("plugin.capture.action.record")).keep().disabled(off),
            Action::icon(Hit::Screen, icons::monitor, i18n::t("plugin.capture.source.screen")).keep().active(p.source == SourceKind::Screen),
            Action::icon(Hit::Window, icons::window, i18n::t("plugin.capture.source.window")).keep().active(p.source == SourceKind::Window),
            Action::icon(Hit::Region, icons::marquee, i18n::t("plugin.capture.source.region")).keep().active(p.source == SourceKind::Region),
            Action::icon(Hit::Mic, icons::mic, i18n::t("plugin.capture.audio.mic")).active(p.mic),
            Action::icon(Hit::Desktop, icons::volume, i18n::t("plugin.capture.audio.desktop")).active(p.desktop && self.sound_server).disabled(!self.sound_server),
            Action::icon(Hit::Cursor, icons::cursor, i18n::t("plugin.capture.source.cursor")).active(p.cursor),
            Action::icon(Hit::Quality, icons::settings, i18n::t("plugin.capture.quality.label")),
            Action::icon(Hit::Folder, icons::folder, i18n::t("plugin.capture.library.recordings")),
        ]
    }

    /// The line over the list: why recording cannot work, or that it is heavy here.
    fn note(&self) -> Option<String> {
        if !self.can_screen {
            Some(i18n::t("plugin.capture.warn.noScreen").to_string())
        } else if !self.can_ffmpeg {
            Some(i18n::t("plugin.capture.warn.noFfmpeg").to_string())
        } else if self.slow {
            Some(i18n::tf("plugin.capture.warn.slow", &[("fps", &self.fps().to_string())]))
        } else {
            None
        }
    }

    fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        let compact = self.compact();
        (self.bar.gap, self.bar.icon_w, self.bar.icon_size) = (2.0, 34.0, 18.0);
        let acts = self.actions();
        let by = ((BAR - 32.0) / 2.0).round();
        self.bar.layout(&self.text, &acts, (chrome::INSET, by, (self.w - chrome::INSET - 12.0).max(0.0), 32.0), compact);
        let mut top = BAR;
        self.note.clear();
        self.note_r = (0.0, 0.0, 0.0, 0.0);
        if let Some(n) = self.note() {
            let w = self.w - 24.0 - 44.0;
            self.text.wrap(&n, 12.5, Weight::Regular, w, &mut self.note);
            let h = self.note.len() as f32 * 17.0 + 14.0;
            self.note_r = (12.0, BAR + 10.0, self.w - 24.0, h);
            top = BAR + h + 14.0;
        }
        self.list = (0.0, top, self.w, (self.h - top).max(0.0));
        self.scroll.layout(self.recs.len() as f32 * ROW_H + 8.0, self.list.3);
        self.empty.layout(&self.text, i18n::t("plugin.capture.library.emptyHint"), (self.w - 40.0).max(120.0));
        if let Some((d, _)) = &mut self.dialog {
            d.layout(&self.text, self.w, self.h);
        }
    }

    fn row_rect(&self, i: usize) -> R {
        let l = self.list;
        (l.0 + 8.0, l.1 + 4.0 + i as f32 * ROW_H - self.scroll.offset(), l.2 - 16.0, ROW_H - 4.0)
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !inside(self.list, x, y) {
            return None;
        }
        let i = ((y - self.list.1 - 4.0 + self.scroll.offset()) / ROW_H).floor();
        (i >= 0.0 && (i as usize) < self.recs.len()).then_some(i as usize).filter(|&i| inside(self.row_rect(i), x, y))
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some((d, _)) = &self.dialog {
            if inside(d.ok_r, x, y) {
                return Some(Hit::DlgOk);
            }
            if inside(d.cancel_r, x, y) {
                return Some(Hit::DlgCancel);
            }
            return None;
        }
        for (r, k) in self.bar.hits() {
            if inside(r, x, y) {
                return Some(k.unwrap_or(Hit::More));
            }
        }
        self.row_at(x, y).map(|i| Hit::Row(i as u16))
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Row(i) => Some(self.row_rect(i as usize)),
            Hit::DlgOk => self.dialog.as_ref().map(|d| d.0.ok_r),
            Hit::DlgCancel => self.dialog.as_ref().map(|d| d.0.cancel_r),
            Hit::More => self.bar.area(),
            Hit::MoreRow(i) => self.bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            k => self.bar.rect_of(k),
        }
    }

    fn mark(&self, cx: &mut Cx<Self>, r: R) {
        if let Some(id) = self.win {
            cx.mark_area(id, lite_ui::geom::inflate(r, 3.0));
        }
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        if let Some(id) = self.win {
            cx.mark(id);
        }
    }

    fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        self.toast.show(msg, error);
        if let Some(id) = self.win {
            cx.mark(id);
        }
    }

    fn set_prefs(&mut self, cx: &mut Cx<Self>, f: impl FnOnce(&mut Prefs)) {
        f(&mut self.prefs);
        self.prefs.save();
        self.relayout(cx);
        notify_widgets();
    }

    /// Ends the run.
    fn quit(&mut self, cx: &mut Cx<Self>) {
        cx.quit();
    }

    // ---------- the live state for the widget and the tools ----------

    fn write_live(&self) {
        let Some(p) = live_path() else { return };
        if self.session.is_some() && self.status.state.running() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let st = &self.status;
            let v = json!({
                "state": st.state,
                "elapsed_us": st.elapsed_us,
                "at_ms": now_ms(),
                "width": st.width,
                "height": st.height,
                "fps": st.fps,
                "encoder": st.encoder,
                "started_at": st.started_at,
                "markers": st.markers,
                "pid": std::process::id(),
            });
            let _ = std::fs::write(&p, v.to_string());
        } else {
            let _ = std::fs::remove_file(&p);
        }
        // The bar's red dot.
        let state = match self.status.state {
            State::Paused if self.session.is_some() => "paused",
            st if self.session.is_some() && st.running() => "recording",
            _ => "off",
        };
        lite_core::bus::send(lite_core::bus::BAR, &format!("capture {state}"));
        notify_widgets();
    }

    // ---------- recording ----------

    /// Start: the window steps aside, then the area is picked (window,
    /// region) or the recording starts.
    fn start(&mut self, cx: &mut Cx<Self>, prefs: Prefs, window: Option<String>) {
        if self.busy() {
            return;
        }
        if !self.can_record() {
            let msg = self.note().unwrap_or_default();
            self.fail(cx, &msg);
            return;
        }
        self.menu = None;
        self.dialog = None;
        let mut settle = Duration::from_millis(30);
        if let Some(id) = self.win.take() {
            if cx.exists(id) {
                cx.destroy(id);
                self.reopen = true;
                settle = SETTLE;
            }
        }
        let scale = screen_scale();
        let named = if prefs.source == SourceKind::Window { window.as_deref().and_then(window_named) } else { None };
        let (rect, title, follow) = match (prefs.source, named) {
            (SourceKind::Screen, _) => (None, None, None),
            (_, Some((r, t, id))) => (Some(to_layout(r, scale)), Some(t), Some(id)),
            (kind, None) => {
                let mode = if kind == SourceKind::Window { PickMode::Window } else { PickMode::Region };
                let wins = if mode == PickMode::Window { sway_windows() } else { Vec::new() };
                let spec = LayerSpec { layer: Layer::Overlay, namespace: "lite-capture-pick", anchor: Anchor::all(), size: (0, 0), exclusive: -1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::Exclusive };
                let id = cx.create(spec);
                let origin = lite_core::sway::Ipc::connect_to("[]").and_then(|mut i| i.focused_output()).map(|o| (o.0 as f32, o.1 as f32)).unwrap_or((0.0, 0.0));
                self.pick = Some((id, Pick::new(mode, scale, wins, origin), prefs));
                return;
            }
        };
        let plan = self.plan(&prefs, rect, title);
        self.pending = Some(Pending { due: Instant::now() + settle, plan, follow });
    }

    fn plan(&mut self, prefs: &Prefs, rect: Option<Rect>, title: Option<String>) -> Plan {
        let preset = if self.slow { "ultrafast" } else { "superfast" };
        // Probed once (each VA-API probe starts ffmpeg).
        let backend = self.backend.get_or_insert_with(|| match std::env::var("LITE_CAPTURE_ENCODER").ok().as_deref() {
            Some("x264") => Backend::X264 { preset: preset.into() },
            _ => encoder::choose_cached(Path::new("ffmpeg"), preset, &lite_core::paths::data_dir("capture").join("encoder.cache")),
        });
        let mut audio = Vec::new();
        let mut names = Vec::new();
        if prefs.mic {
            audio.push(devices::microphone());
            names.push("mic");
        }
        if prefs.desktop {
            if let Some(d) = devices::desktop() {
                audio.push(d);
                names.push("desktop");
            }
        }
        Plan {
            source: prefs.source,
            rect,
            window_title: title,
            fps: if self.slow { 15 } else { 30 },
            half: None,
            cursor: prefs.cursor,
            audio,
            audio_names: names,
            record_dir: dir(),
            quality: prefs.qp(),
            backend: backend.clone(),
            ffmpeg: PathBuf::from("ffmpeg"),
        }
    }

    fn begin(&mut self, cx: &mut Cx<Self>, p: Pending) {
        let rect = p.plan.rect;
        let r = Session::start(p.plan, |_| {
            // Wake the loop: this copy hears its own message.
            lite_core::bus::send(APP, "done");
        });
        match r {
            Ok(s) => {
                self.session = Some(s);
                self.status = Status { state: State::Starting, ..Status::default() };
                self.follow = p.follow.map(|id| (id, Instant::now() + FOLLOW_EVERY));
                self.rec_area = rect.map(|r| {
                    let s = screen_scale();
                    (r.x as f32 / s, r.y as f32 / s, r.w as f32 / s, r.h as f32 / s)
                });
                self.place_hud(cx, !bar_dot(State::Starting));
                self.next_poll = Instant::now() + Duration::from_millis(300);
                self.write_live();
            }
            Err(e) => {
                let msg = i18n::tf("plugin.capture.toast.failed", &[("error", &e.to_string())]);
                self.fail(cx, &msg);
            }
        }
    }

    /// Shows the pill where the recording does not see it (see [`hud_place`]).
    /// Over a full-screen recording it shows only while paused, or for
    /// [`HUD_PEEK`] (`peek`) where no bar runs: the bar's red dot, Ctrl+Print, launching
    /// lite-capture again or the widget stop it.
    fn place_hud(&mut self, cx: &mut Cx<Self>, peek: bool) {
        // The pill goes on the focused output, in the room the bars leave
        // (it keeps out of the bar, which shows the red dot meanwhile).
        let (ox, oy, sw, sh) = lite_core::sway::Ipc::connect_to("[]")
            .and_then(|mut i| i.free_areas().into_iter().next())
            .map(|(_, (x, y, w, h))| (x as f32, y as f32, w as f32, h as f32))
            .unwrap_or((0.0, 0.0, 1024.0, 600.0));
        let rec = self.rec_area.map(|(x, y, w, h)| (x - ox, y - oy, w, h));
        let spot = hud_place(rec, (sw, sh), (HUD_W as f32, HUD_H as f32));
        let paused = self.status.state == State::Paused;
        let show = spot.is_some() || paused || peek || self.hud_until.is_some();
        if self.hud.is_some() && (!show || spot != self.hud_spot) {
            if let Some(h) = self.hud.take() {
                cx.destroy(h);
            }
        }
        self.hud_until = if spot.is_none() && !paused && show { Some(self.hud_until.unwrap_or_else(|| Instant::now() + HUD_PEEK)) } else { None };
        if show && self.hud.is_none() {
            let (anchor, margin) = match spot {
                Some((x, y)) => (Anchor::Top | Anchor::Left, (y.round() as i32, 0, 0, x.round() as i32)),
                None => (Anchor::Top | Anchor::Right, (HUD_GAP as i32, HUD_GAP as i32, 0, 0)),
            };
            let spec = LayerSpec { layer: Layer::Overlay, namespace: "lite-capture-hud", anchor, size: (HUD_W, HUD_H), exclusive: 0, margin, keyboard: KeyboardInteractivity::None };
            self.hud = Some(cx.create(spec));
            self.hud_hover = None;
        }
        self.hud_spot = spot;
    }

    fn cancel(&mut self, cx: &mut Cx<Self>) {
        self.pending = None;
        if let Some((id, _, _)) = self.pick.take() {
            cx.destroy(id);
        }
        self.come_back(cx);
    }

    /// Back to where the user was: the window again, or the end of a one-shot run.
    fn come_back(&mut self, cx: &mut Cx<Self>) {
        if self.reopen {
            self.reopen = false;
            self.open_window(cx);
            self.relayout(cx);
        } else if self.win.is_none() && self.oneshot {
            self.quit(cx);
        }
    }

    fn fail(&mut self, cx: &mut Cx<Self>, msg: &str) {
        eprintln!("{APP}: {msg}");
        let had_window = self.reopen || self.win.is_some();
        self.come_back(cx);
        if had_window {
            self.toast(cx, msg.to_string(), true);
        } else {
            announce(i18n::t("plugin.capture.title"), msg);
        }
    }

    fn stop(&mut self) {
        if let Some(s) = &self.session {
            s.stop();
        }
    }

    fn toggle_pause(&mut self, cx: &mut Cx<Self>) {
        if let Some(s) = &self.session {
            s.set_paused(self.status.state != State::Paused);
            // The state flips on the session's next tick.
            self.next_poll = Instant::now() + Duration::from_millis(120);
            if let Some(h) = self.hud {
                cx.mark(h);
            }
        }
    }

    /// The session ended (its thread said "done").
    fn finished(&mut self, cx: &mut Cx<Self>) {
        let Some(mut s) = self.session.take() else { return };
        s.join();
        let st = s.status();
        self.status = st.clone();
        if let Some(h) = self.hud.take() {
            cx.destroy(h);
        }
        (self.hud_until, self.hud_spot, self.rec_area) = (None, None, None);
        self.follow = None;
        self.write_live();
        self.load();
        match (st.state, &st.output) {
            (State::Done, Some(out)) => {
                let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let had_window = self.reopen || self.win.is_some();
                self.come_back(cx);
                if had_window {
                    self.toast(cx, format!("{} \u{00b7} {name}", i18n::t("plugin.capture.notify.saved")), false);
                } else {
                    announce(i18n::t("plugin.capture.notify.saved"), &name);
                }
            }
            _ => {
                let err = st.error.unwrap_or_default();
                let msg = i18n::tf("plugin.capture.toast.failed", &[("error", &err)]);
                self.fail(cx, &msg);
            }
        }
        notify_widgets();
    }

    fn poll_status(&mut self, cx: &mut Cx<Self>) {
        let Some(s) = &self.session else { return };
        let st = s.status();
        let changed = st.state != self.status.state;
        let second = st.elapsed_us / 1_000_000 != self.status.elapsed_us / 1_000_000;
        self.status = st;
        if changed {
            self.write_live();
            // Paused: the pill comes back (nothing is recorded); resumed: it goes.
            if self.rec_area.is_none() && self.status.state.running() {
                self.hud_until = None;
                self.place_hud(cx, !bar_dot(self.status.state));
            }
        }
        if changed || second {
            if let Some(h) = self.hud {
                cx.mark(h);
            }
        }
        // A recorded window that moves or resizes is followed.
        if let Some((id, due)) = self.follow {
            if Instant::now() >= due {
                self.follow = Some((id, Instant::now() + FOLLOW_EVERY));
                let scale = screen_scale();
                if let (Some((r, _, _)), Some(s)) = (sway_windows().into_iter().find(|w| w.2 == id), &self.session) {
                    s.set_rect(to_layout(r, scale));
                    if self.rec_area != Some(r) {
                        self.rec_area = Some(r);
                        self.place_hud(cx, false);
                    }
                }
            }
        }
    }

    // ---------- library ----------

    fn play(&mut self, i: usize) {
        if let Some(r) = self.recs.get(i) {
            open_path(&r.path);
        }
    }

    fn ask_delete(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(r) = self.recs.get(i) else { return };
        let msg = i18n::tf("plugin.capture.library.deleteAsk", &[("name", &title_of(r))]);
        let mut d = Confirm::new(msg, i18n::t("plugin.capture.library.delete"), i18n::t("plugin.capture.cancel"), true);
        d.layout(&self.text, self.w, self.h);
        self.dialog = Some((d, Ask::Delete(r.path.clone())));
        self.relayout(cx);
    }

    fn ask_record(&mut self, cx: &mut Cx<Self>, prefs: Prefs, window: Option<String>) {
        self.open_window(cx);
        let mut d = Confirm::new(i18n::t("plugin.capture.confirm.record").to_string(), i18n::t("plugin.capture.action.record"), i18n::t("plugin.capture.cancel"), false);
        d.layout(&self.text, self.w, self.h);
        self.dialog = Some((d, Ask::Record(prefs, window)));
        self.relayout(cx);
    }

    fn dialog_ok(&mut self, cx: &mut Cx<Self>) {
        let Some((_, ask)) = self.dialog.take() else { return };
        match ask {
            Ask::Delete(p) => {
                if let Err(e) = library::delete(&p) {
                    eprintln!("{APP}: {e}");
                }
                self.load();
                notify_widgets();
                self.relayout(cx);
            }
            Ask::Record(prefs, window) => self.start(cx, prefs, window),
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        app::trace_input(format_args!("acted {h:?}"));
        match h {
            Hit::Record => {
                let p = self.prefs.clone();
                self.start(cx, p, None);
            }
            Hit::Screen => self.set_prefs(cx, |p| p.source = SourceKind::Screen),
            Hit::Window => self.set_prefs(cx, |p| p.source = SourceKind::Window),
            Hit::Region => self.set_prefs(cx, |p| p.source = SourceKind::Region),
            Hit::Mic => self.set_prefs(cx, |p| p.mic = !p.mic),
            Hit::Desktop => self.set_prefs(cx, |p| p.desktop = !p.desktop),
            Hit::Cursor => self.set_prefs(cx, |p| p.cursor = !p.cursor),
            Hit::Quality => {
                let (ax, ay) = self.bar.rect_of(Hit::Quality).map(|r| (r.0, r.1 + r.3 + 4.0)).unwrap_or((x, y));
                let entries = QUALITIES
                    .iter()
                    .enumerate()
                    .map(|(i, (n, _))| Entry::Item(Item::new(MENU_QUALITY + i as u32, i18n::tn("plugin.capture.quality", n), if *n == self.prefs.quality { "ui/check" } else { "" })))
                    .collect();
                self.menu = Some((ContextMenu::at(&self.text, entries, ax, ay, (self.w, self.h)), MenuFor::Quality));
                self.relayout(cx);
            }
            Hit::Folder => {
                let d = dir();
                let _ = std::fs::create_dir_all(&d);
                open_path(&d);
            }
            Hit::More => {
                let acts = self.actions();
                self.bar.toggle_menu(&self.text, &acts, (self.w, self.h));
                self.relayout(cx);
            }
            Hit::Row(i) => self.play(i as usize),
            Hit::DlgOk => self.dialog_ok(cx),
            Hit::DlgCancel => {
                self.dialog = None;
                self.relayout(cx);
            }
            Hit::MoreRow(_) | Hit::HudPause | Hit::HudStop => {}
        }
    }

    fn menu_click(&mut self, cx: &mut Cx<Self>, id: u32, of: MenuFor) {
        match (of, id) {
            (MenuFor::Row(i), MENU_PLAY) => self.play(i),
            (MenuFor::Row(_), MENU_FOLDER) => open_path(&dir()),
            (MenuFor::Row(i), MENU_DELETE) => self.ask_delete(cx, i),
            (MenuFor::Quality, n) if n >= MENU_QUALITY => {
                if let Some((q, _)) = QUALITIES.get((n - MENU_QUALITY) as usize) {
                    self.set_prefs(cx, |p| p.quality = q);
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, cx: &mut Cx<Self>, line: &str) {
        let (cmd, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        match cmd {
            "" | "show" => {
                // Launched again while recording: that is the way to stop it.
                if self.session.is_some() {
                    self.stop();
                } else if !self.busy() {
                    self.open_window(cx);
                    self.relayout(cx);
                }
            }
            "record" => {
                let mut p = self.prefs.clone();
                // `window NAME` records that window, without choosing it.
                let (kind, window) = rest.split_once(' ').unwrap_or((rest, ""));
                if !kind.is_empty() {
                    p.source = SourceKind::parse(kind);
                }
                self.start(cx, p, (!window.is_empty()).then(|| window.trim().to_string()));
            }
            "toggle" => {
                if self.session.is_some() {
                    self.stop();
                } else {
                    let p = self.prefs.clone();
                    self.start(cx, p, None);
                }
            }
            "stop" => {
                if self.session.is_some() {
                    self.stop();
                } else if self.pending.is_some() || self.pick.is_some() {
                    self.cancel(cx);
                }
            }
            "pause" => self.toggle_pause(cx),
            "marker" => {
                if let Some(s) = &self.session {
                    s.marker(rest.to_string());
                }
            }
            "ask" => {
                if self.busy() {
                    return;
                }
                let mut p = self.prefs.clone();
                let mut window = None;
                for (i, a) in rest.split_whitespace().enumerate() {
                    match a.split_once('=') {
                        Some(("mic", v)) => p.mic = v == "1",
                        Some(("desktop", v)) => p.desktop = v == "1",
                        // Spaces in the name travel as U+001F.
                        Some(("window", v)) => window = Some(v.replace('\u{1f}', " ")),
                        None if i == 0 => p.source = SourceKind::parse(a),
                        _ => {}
                    }
                }
                self.ask_record(cx, p, window);
            }
            "play" => {
                if let Some(p) = library::resolve(&dir(), rest) {
                    open_path(&p);
                }
                if self.win.is_none() && !self.busy() && self.oneshot {
                    self.quit(cx);
                }
            }
            "refresh" => {
                self.load();
                self.relayout(cx);
            }
            "done" => self.finished(cx),
            _ => {}
        }
    }

    fn pick_event(&mut self, cx: &mut Cx<Self>, e: PickEvent) {
        match e {
            PickEvent::None => {}
            PickEvent::Repaint(r) => {
                if let Some((id, _, _)) = &self.pick {
                    cx.mark_area(*id, r);
                }
            }
            PickEvent::Cancel => self.cancel(cx),
            PickEvent::Take(rect, title, follow) => {
                let Some((id, _, prefs)) = self.pick.take() else { return };
                cx.destroy(id);
                let title = (!title.is_empty()).then_some(title);
                let plan = self.plan(&prefs, Some(rect), title);
                // The overlay leaves the screen first.
                self.pending = Some(Pending { due: Instant::now() + Duration::from_millis(150), plan, follow });
            }
        }
    }

    // ---------- painting ----------

    fn paint_window(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let acts = self.actions();
        let fx = &self.fx;
        self.bar.paint(cv, &mut self.text, &acts, |k| fx.get(k), fx.get(Hit::More));
        fill_rect(cv, 0.0, BAR - 1.0, self.w, 1.0, th.color("control.separator"));
        let n = self.note_r;
        if n.2 > 0.0 && cv.visible(n.0, n.1, n.2, n.3) {
            let warn = th.color("palette.warning");
            fill_rrect(cv, n.0, n.1, n.2, n.3, 10.0, fade(warn, 0.14));
            icon::draw(cv, "ui/warning", n.0 + 18.0, n.1 + 15.0, 16.0, warn);
            if let Some(msg) = self.note() {
                for (k, (a, b)) in self.note.iter().enumerate() {
                    self.text.draw(cv, &msg[*a..*b], n.0 + 36.0, n.1 + 20.0 + k as f32 * 17.0, 12.5, Weight::Regular, th.color("palette.text"));
                }
            }
        }
        self.paint_list(cv);
        if self.bar.menu_open() {
            let fx = &self.fx;
            self.bar.paint_menu(cv, &mut self.text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        if let Some((m, _)) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        let win = (0.0, 0.0, self.w, self.h);
        if let Some((d, _)) = &self.dialog {
            d.paint(cv, &mut self.text, win, [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)]);
        }
        let tr = self.toast.place(&self.text, self.w, self.h);
        if cv.visible(tr.0, tr.1, tr.2, tr.3) {
            self.toast.paint(cv, &mut self.text);
        }
    }

    fn paint_list(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let l = self.list;
        if self.recs.is_empty() {
            self.empty.paint(cv, &mut self.text, l, icons::video, i18n::t("plugin.capture.library.empty"), i18n::t("plugin.capture.library.emptyHint"));
            return;
        }
        let off = self.scroll.offset();
        let first = ((off - 4.0) / ROW_H).floor().max(0.0) as usize;
        let last = (((off + l.3) / ROW_H).ceil() as usize + 1).min(self.recs.len());
        let rows: Vec<(usize, R)> = (first..last).map(|i| (i, self.row_rect(i))).collect();
        let thumbs: Vec<Option<Pixmap>> = rows.iter().map(|(i, r)| if cv.visible(r.0, r.1, r.2, r.3) { self.thumb(*i).cloned() } else { None }).collect();
        let text = &mut self.text;
        let recs = &self.recs;
        let fx = &self.fx;
        clipped(cv, l, |cv| {
            for ((i, r), pm) in rows.iter().zip(thumbs) {
                let (i, r) = (*i, *r);
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let rec = &recs[i];
                lite_ui::widgets::highlight(cv, r, 10.0, 0.06, fx.get(Hit::Row(i as u16)));
                let tr = (r.0 + 6.0, r.1 + 6.0, THUMB_W, r.3 - 12.0);
                fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, 6.0, th.color("control.button_secondary"));
                match pm {
                    Some(pm) => {
                        let k = (tr.2 / pm.width() as f32).min(tr.3 / pm.height() as f32);
                        let (dw, dh) = ((pm.width() as f32 * k).round(), (pm.height() as f32 * k).round());
                        let dest = ((tr.0 + (tr.2 - dw) / 2.0).round(), (tr.1 + (tr.3 - dh) / 2.0).round(), dw, dh);
                        lite_ui::imageview::paint_scaled(cv, pm.as_ref(), dest, dest, lite_ui::imageview::Quality::Best);
                    }
                    None => {
                        icon::draw(cv, "ui/video", tr.0 + tr.2 / 2.0, tr.1 + tr.3 / 2.0, 20.0, muted);
                    }
                }
                let tx = tr.0 + tr.2 + 12.0;
                let tw = r.0 + r.2 - tx - 8.0;
                text.draw_fit(cv, &title_of(rec), tx, r.1 + 24.0, 13.5, Weight::Medium, fg, tw);
                let mut sub = Vec::new();
                if let Some(d) = library::duration_s(rec) {
                    sub.push(clock(d));
                }
                sub.push(size_label(rec.bytes));
                if let Some(w) = rec.meta.get("window").and_then(Value::as_str) {
                    sub.push(w.to_string());
                }
                text.draw_fit(cv, &sub.join(" \u{00b7} "), tx, r.1 + 42.0, 11.5, Weight::Regular, muted, tw);
                text.draw_fit(cv, &when(rec.modified), tx, r.1 + 59.0, 11.5, Weight::Regular, muted, tw);
            }
        });
        self.scroll.paint_bar(cv, l);
    }

    fn hud_parts() -> [(R, Hit); 2] {
        let (w, h) = (HUD_W as f32, HUD_H as f32);
        [((w - 78.0, 6.0, 32.0, h - 12.0), Hit::HudPause), ((w - 42.0, 6.0, 32.0, h - 12.0), Hit::HudStop)]
    }

    fn hud_hit(x: f32, y: f32) -> Option<Hit> {
        Self::hud_parts().into_iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| h)
    }

    fn paint_hud(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (w, h) = (HUD_W as f32, HUD_H as f32);
        cv.fill(Color::TRANSPARENT);
        fill_rrect(cv, 0.0, 0.0, w, h, h / 2.0, fade(th.color("palette.panel"), 0.94));
        let st = &self.status;
        let paused = st.state == State::Paused;
        let dot = if paused { th.color("palette.muted") } else { th.color("palette.danger") };
        fill_circle(cv, 22.0, h / 2.0, 6.0, dot);
        let label = match st.state {
            State::Starting => i18n::t("plugin.capture.hud.recTitle").to_string(),
            State::Finishing => "\u{2026}".to_string(),
            _ => clock(st.elapsed_us as f64 / 1e6),
        };
        self.text.draw_fit(cv, &label, 36.0, h / 2.0 + 6.0, 16.0, Weight::Medium, th.color("palette.text"), w - 36.0 - 84.0);
        for (r, hit) in Self::hud_parts() {
            let name = match hit {
                Hit::HudPause if paused => "ui/play",
                Hit::HudPause => "ui/pause",
                _ => "ui/stop",
            };
            let c = if hit == Hit::HudStop { th.color("palette.danger") } else { th.color("palette.text") };
            IconButton::new(name).corner(8.0).size(18.0).color(c).paint(cv, r, if self.hud_hover == Some(hit) { 1.0 } else { 0.0 });
        }
    }
}

impl App for Capturer {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if Some(id) == self.win {
            return self.paint_window(cv);
        }
        if Some(id) == self.hud {
            return self.paint_hud(cv);
        }
        if let Some((pid, pick, _)) = &self.pick {
            if *pid == id {
                pick.paint(cv, &mut self.text);
            }
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if Some(id) == self.win {
            if (self.w, self.h) != (w as f32, h as f32) {
                self.w = w as f32;
                self.h = h as f32;
                self.layout();
            }
        } else if let Some((pid, pick, _)) = &mut self.pick {
            if *pid == id {
                pick.w = w as f32;
                pick.h = h as f32;
            }
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if Some(id) == self.win {
            self.win = None;
            cx.destroy(id);
            if !self.busy() {
                self.quit(cx);
            }
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some((pid, pick, _)) = &mut self.pick {
            if *pid == id {
                let e = match ev {
                    Pointer::Enter { x, y } | Pointer::Motion { x, y } => pick.motion(x, y),
                    Pointer::Press { button: BTN_LEFT, x, y } => pick.press(x, y),
                    Pointer::Release { button: BTN_LEFT, x, y } => pick.release(x, y),
                    Pointer::Release { button: BTN_RIGHT, .. } => PickEvent::Cancel,
                    _ => PickEvent::None,
                };
                return self.pick_event(cx, e);
            }
        }
        if Some(id) == self.hud {
            match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    let h = Self::hud_hit(x, y);
                    if h != self.hud_hover {
                        self.hud_hover = h;
                        cx.mark(id);
                    }
                }
                Pointer::Leave => {
                    self.hud_hover = None;
                    cx.mark(id);
                }
                Pointer::Release { button: BTN_LEFT, x, y } => match Self::hud_hit(x, y) {
                    Some(Hit::HudPause) => self.toggle_pause(cx),
                    Some(Hit::HudStop) => self.stop(),
                    _ => {}
                },
                _ => {}
            }
            return;
        }
        if Some(id) != self.win {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some((m, _)) = &mut self.menu {
                    if m.pointer(&self.text, x, y) {
                        let a = m.area();
                        self.mark(cx, a);
                    }
                    return;
                }
                let h = if self.bar.menu_open() { self.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8)) } else { self.hit_at(x, y) };
                for k in self.fx.hover(h) {
                    if let Some(r) = self.rect_of(k) {
                        self.mark(cx, r);
                    }
                }
                self.fx_running = true;
            }
            Pointer::Leave => {
                for k in self.fx.hover(None) {
                    if let Some(r) = self.rect_of(k) {
                        self.mark(cx, r);
                    }
                }
                self.fx_running = true;
            }
            Pointer::Scroll { dy } => {
                if self.scroll.by(dy) {
                    self.mark(cx, self.list);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some((m, of)) = &mut self.menu {
                    let of = *of;
                    match m.click(&self.text, x, y) {
                        Click::Item(i) => {
                            self.menu = None;
                            self.relayout(cx);
                            self.menu_click(cx, i, of);
                        }
                        Click::Inside => {}
                        Click::Outside => {
                            self.menu = None;
                            self.relayout(cx);
                        }
                    }
                    return;
                }
                if self.bar.menu_open() {
                    let acts = self.actions();
                    let pick = self.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.bar.menu_action(&acts, i));
                    self.bar.close_menu();
                    self.relayout(cx);
                    if let Some(k) = pick {
                        self.press(cx, k, x, y);
                    }
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y),
                    None if y < BAR && self.dialog.is_none() => cx.begin_move(id),
                    None => {}
                }
            }
            Pointer::Release { button: BTN_RIGHT, x, y } => {
                if let Some(Hit::Row(i)) = self.hit_at(x, y) {
                    let entries = vec![
                        Entry::Item(Item::new(MENU_PLAY, i18n::t("plugin.capture.library.play"), "ui/play")),
                        Entry::Item(Item::new(MENU_FOLDER, i18n::t("plugin.capture.library.recordings"), "ui/folder-open")),
                        Entry::Separator,
                        Entry::Item(Item { danger: true, ..Item::new(MENU_DELETE, i18n::t("plugin.capture.library.delete"), "ui/trash") }),
                    ];
                    self.menu = Some((ContextMenu::at(&self.text, entries, x, y, (self.w, self.h)), MenuFor::Row(i as usize)));
                    self.relayout(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if let Some((_, pick, _)) = &self.pick {
            match key.code {
                code::ESC => self.pick_event(cx, PickEvent::Cancel),
                code::ENTER => {
                    let e = pick.take();
                    self.pick_event(cx, e);
                }
                _ => {}
            }
            return;
        }
        if key.code == code::ESC {
            if self.menu.take().is_some() || self.dialog.take().is_some() || self.bar.close_menu().is_some() {
                self.relayout(cx);
            }
        } else if key.code == code::ENTER && self.dialog.is_some() {
            self.dialog_ok(cx);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        // The click tests (scripts/click-test.py) ask where the targets are.
        if msg == "debug hits" {
            lite_ui::hitmap::print(APP, self.w, self.h, |x, y| self.hit_at(x, y));
            return;
        }
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if self.fx_running {
            let running = self.fx.running();
            self.fx_running = !running.is_empty();
            for k in running {
                if let Some(r) = self.rect_of(k) {
                    self.mark(cx, r);
                }
            }
        }
        if self.toast.expire(now) {
            if let Some(id) = self.win {
                cx.mark(id);
            }
        }
        if self.pending.as_ref().is_some_and(|p| now >= p.due) {
            if let Some(p) = self.pending.take() {
                self.begin(cx, p);
            }
        }
        if self.hud_until.is_some_and(|t| now >= t) && self.status.state != State::Paused {
            self.hud_until = None;
            self.place_hud(cx, false);
        }
        if self.session.is_some() && now >= self.next_poll {
            self.next_poll = now + Duration::from_millis(250);
            self.poll_status(cx);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Duration> = self.toast.deadline().map(|t| t.saturating_duration_since(now));
        let mut take = |d: Duration| next = Some(next.map_or(d, |n| n.min(d)));
        if let Some(p) = &self.pending {
            take(p.due.saturating_duration_since(now));
        }
        if let Some(t) = self.hud_until {
            take(t.saturating_duration_since(now) + Duration::from_millis(1));
        }
        if self.session.is_some() {
            take(self.next_poll.saturating_duration_since(now) + Duration::from_millis(1));
        }
        next
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(chrome::arrange(chrome::from_actions(&self.actions()), |h| match h {
            Hit::Quality => Spot::new(Title::App),
            Hit::Screen | Hit::Window | Hit::Region => Spot::new(Title::View),
            Hit::Mic | Hit::Desktop | Hit::Cursor => Spot::new(Title::Tools),
            _ => Spot::new(Title::File),
        }))
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(h) = chrome::pick(chrome::from_actions(&self.actions()), n) {
            self.press(cx, h, 0.0, 0.0);
        }
    }
}

fn main() {
    let first = std::env::args().nth(1);
    // `lite-capture --mcp`: the MCP server on stdin/stdout, no window.
    if first.as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if first.as_deref() == Some("--widgets") {
        return widget::run();
    }
    let line = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let msg = if line.is_empty() { "show".to_string() } else { line };
    if app::send(APP, &msg) {
        return;
    }
    // No copy runs: a live file left by a crash is stale.
    if let Some(p) = live_path() {
        let _ = std::fs::remove_file(p);
    }
    app::run(APP, move |cx: &mut Cx<Capturer>| {
        let mut c = Capturer {
            win: None,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            prefs: Prefs::load(),
            recs: Vec::new(),
            thumbs: HashMap::new(),
            bar: Toolbar::new(Align::Start),
            list: (0.0, 0.0, 0.0, 0.0),
            note: Vec::new(),
            note_r: (0.0, 0.0, 0.0, 0.0),
            scroll: Scroll::default(),
            fx: Fades::default(),
            fx_running: false,
            menu: None,
            dialog: None,
            toast: Toast::default(),
            empty: Empty::default(),
            session: None,
            status: Status::default(),
            hud: None,
            hud_spot: None,
            hud_until: None,
            rec_area: None,
            hud_hover: None,
            pick: None,
            pending: None,
            follow: None,
            backend: None,
            slow: lite_ui::machine::is_slow(),
            can_screen: Screen::available(),
            can_ffmpeg: has_ffmpeg(),
            sound_server: devices::has_sound_server(),
            reopen: false,
            oneshot: true,
            next_poll: Instant::now(),
        };
        c.load();
        c.command(cx, &msg);
        // Nothing to do (a stop or a marker with nothing recording): done.
        if c.win.is_none() && !c.busy() {
            c.quit(cx);
        }
        c
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUD: (f32, f32) = (HUD_W as f32, HUD_H as f32);

    fn apart(a: R, b: R) -> bool {
        a.0 + a.2 <= b.0 || a.0 >= b.0 + b.2 || a.1 + a.3 <= b.1 || a.1 >= b.1 + b.3
    }

    #[test]
    fn pill_stays_out_of_the_recording() {
        let screen = (1024.0, 600.0);
        // Full screen: nowhere outside, the pill peeks and steps aside.
        assert_eq!(hud_place(None, screen, HUD), None);
        assert_eq!(hud_place(Some((0.0, 0.0, 1024.0, 600.0)), screen, HUD), None);
        // Areas in each corner, in the middle, and a wide band: always outside.
        for rec in [
            (100.0, 100.0, 400.0, 300.0),
            (600.0, 0.0, 424.0, 300.0),
            (0.0, 0.0, 500.0, 300.0),
            (0.0, 300.0, 1024.0, 300.0),
            (0.0, 0.0, 1024.0, 540.0),
            (200.0, 100.0, 624.0, 400.0),
        ] {
            let (x, y) = hud_place(Some(rec), screen, HUD).unwrap_or_else(|| panic!("{rec:?}"));
            let pill = (x, y, HUD.0, HUD.1);
            assert!(apart(pill, (rec.0 - 4.0, rec.1 - 4.0, rec.2 + 8.0, rec.3 + 8.0)), "{rec:?} {pill:?}");
            assert!(x >= 0.0 && y >= 0.0 && x + HUD.0 <= screen.0 && y + HUD.1 <= screen.1, "{pill:?}");
        }
        // Almost all the screen: no room left.
        assert_eq!(hud_place(Some((20.0, 20.0, 984.0, 560.0)), screen, HUD), None);
    }
}
