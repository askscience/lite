//! lite-capture: record the screen, a window or a region, with the
//! microphone and the desktop sound if wanted (LiteAura's `capture` plugin,
//! its recording part).
//!
//! The engine (`lite-capture-core`) reads the screen with wlr-screencopy
//! (damage only: an unchanged screen costs nothing), keeps the picture in
//! NV12 and hands frames to ffmpeg, the one runtime dependency, which
//! encodes H.264 (VA-API when the GPU offers it, else libx264) into
//! `~/Videos/Screen recordings`. The window has two views: Record, with a
//! live picture of the source beside its choices (source, webcam bubble,
//! sound with meters, quality), and the library. While recording it steps
//! aside and a small pill (time, marker, pause, stop, the window) stays where
//! the recording does not see it.
//!
//! Commands (also the messages a running copy takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `record [screen\|window\|region]` | start recording at once (widget, keys) |
//! | `live` | go live on the destinations that are turned on |
//! | `toggle` | record, or stop when recording |
//! | `stop`, `pause` | stop and save, pause or resume |
//! | `marker [label]` | mark this moment |
//! | `open` | the window, also while recording |
//! | `controls` | the pill, also over a full-screen recording |
//! | `ask <source> [mic=1] [desktop=1] [webcam=1] [window=<name>] [live=<id>,<id> record=1]` | the assistant's request: the window asks first |
//! | `play <id>` | play a recording |
//! | `refresh` | read the folder again |
//! | `edit [<project>]`, `edit file <path>` | the editor, on a project or a new one with this file |
//! | `project <id>` | the assistant changed this project |
//!
//! `--mcp` serves the agent tools (`mcp.rs`), `--widgets` the desktop widget.

mod bubble;
mod cut;
mod edit;
mod editor;
mod face;
mod job;
mod live;
mod look;
mod mcp;
mod meters;
mod pick;
mod prefs;
mod record;
mod shelf;
mod wake;
mod widget;

use std::collections::HashMap;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use lite_capture_core::encoder::{self, Backend};
use lite_capture_core::library::{self, Recording};
use lite_capture_core::screen::Screen;
use lite_capture_core::session::{Plan, Session, SourceKind, State, Status};
use lite_capture_core::destinations::Store;
use lite_capture_core::rtmp::Address;
use lite_capture_core::{devices, Rect};
use lite_ui::anim::Fades;
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::backdrop::{self, Backdrops};
use lite_ui::canvas::{fill_rrect, round_corners};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::color::fade;
use lite_ui::column::Column;
use lite_ui::compact::Action;
use lite_ui::dialog::{Confirm, Form, FormPart};
use lite_ui::dnd::Dropped;
use lite_ui::feedback::{Empty, Toast};
use lite_ui::keys::{code, Key};
use lite_ui::filechooser::FileChooser;
use lite_ui::head::Head;
use lite_ui::menu::{Click, ContextMenu, Nav};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{i18n, icon, inside, theme, Canvas, Text, Weight, R};
use serde_json::json;

use bubble::Bubble;
use editor::{Ed, EdChoose, EdForm, EdMenu, Editor};
use look::Look;
use meters::Meters;
use pick::{Pick, PickEvent, PickMode};
use prefs::{Prefs, QUALITIES, SHAPES};
use wake::Wake;

pub const APP: &str = "lite-capture";
/// What asks for attention: amber on every theme.
fn warn() -> lite_ui::tiny_skia::Color {
    lite_ui::rgba(0xe2, 0xa3, 0x36, 1.0)
}

/// The app's own tint; the library takes that of its newest recording.
const OWN: Tint = Tint::new(345.0, 0.05);
const VIEWS: [Hit; 3] = [Hit::ViewRecord, Hit::ViewLibrary, Hit::ViewEdit];
/// Time for the compositor to take our window off the screen.
const SETTLE: Duration = Duration::from_millis(250);
/// How often a recorded window is looked up again (it may move).
const FOLLOW_EVERY: Duration = Duration::from_secs(1);
const HUD_W: u32 = 264;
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
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    /// The picture on the board, and what waits on it.
    Stage,
    Fine,
    ViewRecord,
    ViewLibrary,
    Record,
    Marker,
    Pause,
    Stop,
    Screen,
    Window,
    Region,
    Choose,
    Mic,
    Desktop,
    MicDevice,
    DesktopDevice,
    MicMeter,
    DesktopMeter,
    Cursor,
    Webcam,
    CameraDevice,
    Shape(u8),
    Round,
    Size,
    Mirror,
    Border,
    Fps(u32),
    Quality(u8),
    Folder,
    GoLive,
    Dest(u8),
    DestEdit(u8),
    DestRemove(u8),
    DestAdd,
    AlsoRecord,
    Form(FormPart),
    More,
    MoreRow(u8),
    Row(u16),
    /// A video project of the library.
    Film(u16),
    /// The buttons on the library's head: play, edit, delete the newest recording.
    Head(u8),
    NewProject,
    ViewEdit,
    Ed(Ed),
    DlgOk,
    DlgCancel,
    HudMarker,
    HudPause,
    HudStop,
    HudOpen,
    /// This one of a list of devices.
    Input(MenuFor, u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Record,
    Library,
    Edit,
}

impl View {
    fn hit(self) -> Hit {
        match self {
            View::Record => Hit::ViewRecord,
            View::Library => Hit::ViewLibrary,
            View::Edit => Hit::ViewEdit,
        }
    }
}

/// The window or the region chosen to record.
#[derive(Clone, Debug)]
struct Target {
    kind: SourceKind,
    /// Layout pixels.
    rect: Rect,
    title: String,
    /// The window (sway's container).
    id: Option<i64>,
}

/// What the dialog over the window asks.
enum Ask {
    Delete(PathBuf),
    Record(Prefs, Option<String>),
    /// Stream to these destinations; whether to record too.
    Live(Prefs, Option<String>, Vec<String>, bool),
    /// Remove this destination.
    Remove(String),
    /// Delete this video project.
    Film(String),
}

/// What the form over the window is for.
enum FormFor {
    /// A destination, new when `None`.
    Dest(Option<String>),
    Edit(EdForm),
}

const MENU_PLAY: u32 = 1;
const MENU_FOLDER: u32 = 2;
const MENU_DELETE: u32 = 3;
const MENU_EDIT: u32 = 4;
/// The first choice of a list of devices.
const MENU_DEVICE: u32 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum MenuFor {
    Row(usize),
    Film(usize),
    Ed(EdMenu),
    Mic,
    Desktop,
    Camera,
}

/// What the overlay's choice is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PickFor {
    /// The source to keep.
    Choose,
    Record,
    /// Record, stream or both ([`Capturer::going`]).
    Live,
}

/// Where a stream goes, its rate (kbit/s), and whether it is recorded too.
type Going = (Vec<(String, Address)>, u32, bool);

/// The inputs to choose from, read off the loop.
#[derive(Default)]
struct Inputs {
    sounds: Vec<devices::AudioSource>,
    cameras: Vec<lite_capture_core::v4l2::Device>,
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

/// The recording's last small picture (JPEG), for the widget; there only while
/// one asks for it.
pub fn frame_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("lite/capture.jpg"))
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

/// The same for a file made: a click shows its folder.
fn announce_file(title: &str, body: &str, file: &Path) {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("notify-send").is_file()));
    let Some(dir) = file.parent().map(Path::to_path_buf).filter(|_| on_path) else { return };
    let mut c = std::process::Command::new("notify-send");
    c.args(["-a", i18n::t("plugin.capture.title"), "-A", &format!("default={}", i18n::t("plugin.capture.library.recordings")), title, body]);
    // It answers when the notification is pressed or gone.
    std::thread::spawn(move || {
        if c.stdin(std::process::Stdio::null()).output().is_ok_and(|o| o.stdout.starts_with(b"default")) {
            open_path(&dir);
        }
    });
}

/// Opens a file or folder with its app (Settings > Default apps).
pub fn open_path(p: &Path) {
    lite_core::open::later(p.to_string_lossy());
}

/// The screen's scale (layout pixels per logical pixel; the first output's).
fn screen_scale() -> f32 {
    lite_core::sway::Ipc::connect_to("[]").and_then(|mut i| i.outputs().first().map(|o| o.2 as f32)).filter(|s| *s > 0.0).unwrap_or(1.0)
}

/// Windows on screen (logical rectangles, topmost first): rect, title, id.
fn sway_windows() -> Vec<(R, String, i64)> {
    let Some(mut ipc) = lite_core::sway::Ipc::connect_to("[]") else { return Vec::new() };
    let mut v: Vec<(R, String, i64)> = ipc.windows().into_iter().filter(|w| w.visible && w.rect.2 > 0 && w.rect.3 > 0).map(|w| (area_of(&w), title_or_app(w.title, w.app_id), w.id)).collect();
    // Floating windows come last in sway's tree and are drawn on top.
    v.reverse();
    v
}

fn area_of(w: &lite_core::sway::Win) -> R {
    (w.rect.0 as f32, w.rect.1 as f32, w.rect.2 as f32, w.rect.3 as f32)
}

fn title_or_app(title: String, app: String) -> String {
    if title.is_empty() {
        app
    } else {
        title
    }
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
    view: View,
    recs: Vec<Recording>,
    films: Vec<shelf::Film>,
    /// The library's rows and where they begin.
    rows: Vec<(R, shelf::Row)>,
    /// The newest recording, over the library.
    head: Head,
    backs: Option<Backdrops>,
    editor: Option<Editor>,
    title_r: R,
    chooser: Option<(FileChooser, EdChoose)>,
    /// Where the pointer was last.
    at: (f32, f32),
    /// The pictures of the recordings, as wide as they are shown.
    thumbs: HashMap<String, (u64, u32, Option<Rc<Pixmap>>)>,
    top: Top<Hit>,
    /// Where the time of a recording is written.
    time_r: R,
    list: R,
    note: Vec<(usize, usize)>,
    note_r: R,
    scroll: Scroll,
    /// The top of the library was a bar when the window was laid out or scrolled.
    barred: bool,
    side: Column<Hit>,
    /// The picture of the source; under it the buttons, and the texts beside them.
    stage: R,
    stats_r: R,
    keys: Vec<(R, Hit)>,
    look: Option<Look>,
    /// The screen cannot be read: no use asking again.
    blind: bool,
    pic: Option<Pixmap>,
    meters: Meters,
    meters_due: Instant,
    /// New peaks wait for [`Capturer::meters_due`].
    meters_ring: bool,
    /// When a silent meter makes sure the window still shows.
    beat: Instant,
    /// The window's last picture was not shown since then: it is hidden.
    unseen: Option<Instant>,
    inputs: Inputs,
    fresh_inputs: Arc<Mutex<Option<Inputs>>>,
    target: Option<Target>,
    target_due: Instant,
    bubble: Option<Bubble>,
    /// The slider being dragged.
    drag: Option<Hit>,
    wake: Wake,
    fx: Fades<Hit>,
    fx_running: bool,
    /// What glided at the last frame: the side panel, the library, a form, the
    /// editor's panel, its tracks.
    gliding: [bool; 5],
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
    pick: Option<(Id, Pick, Prefs, PickFor)>,
    pending: Option<Pending>,
    /// The stream about to start, until its session has it.
    going: Option<Going>,
    dests: Store,
    form: Option<(Form, FormFor)>,
    /// The recorded window, and when to look at the windows again.
    follow: Option<i64>,
    follow_due: Instant,
    /// The window in front, for the recording's events.
    front: Option<i64>,
    /// A widget shows the recording until then.
    widget_until: Option<Instant>,
    backend: Option<Backend>,
    slow: bool,
    can_screen: bool,
    can_ffmpeg: bool,
    sound_server: bool,
    /// The window was open when recording started: it comes back after.
    reopen: bool,
    next_poll: Instant,
    /// The other face, of the experimental session.
    face: Option<face::Face>,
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
    named!(
        record = "ui/record",
        library = "ui/video",
        monitor = "ui/monitor",
        window = "ui/window",
        marquee = "ui/marquee-rect",
        square = "ui/shape",
        circle = "ui/marquee-ellipse",
        mic = "ui/mic",
        volume = "ui/volume",
        cursor = "ui/cursor",
        webcam = "ui/webcam",
        crop = "ui/crop",
        plus = "ui/plus",
        text = "ui/type",
        scissors = "ui/scissors",
        wand = "ui/magic-wand",
        close = "ui/close",
        properties = "ui/properties",
        pencil = "ui/pencil",
    );
}

fn folder() -> Action<'static, Hit> {
    Action::named(Hit::Folder, "ui/folder-open", i18n::t("plugin.capture.library.recordings"))
}

impl Capturer {
    fn busy(&self) -> bool {
        self.session.is_some() || self.pending.is_some() || self.pick.is_some()
    }

    fn can_record(&self) -> bool {
        self.can_screen && self.can_ffmpeg
    }

    /// Frames a second: the choice, else 15 where the CPU is slow (an Atom
    /// netbook) and 30 elsewhere.
    fn fps(&self) -> u32 {
        match self.prefs.fps {
            0 if self.slow => 15,
            0 => 30,
            n => n,
        }
    }

    fn load(&mut self) {
        let recs = library::list(&dir());
        self.thumbs.retain(|id, _| recs.iter().any(|r| &r.id == id));
        self.recs = recs;
        self.films = shelf::films();
    }

    /// The picture of recording `i` for a card, `w` by `h` device pixels.
    fn thumb(&mut self, i: usize, w: u32, h: u32, round: f32) -> Option<Rc<Pixmap>> {
        let r = self.recs.get(i)?;
        if let Some((_, _, p)) = self.thumbs.get(&r.id).filter(|(m, k, _)| (*m, *k) == (r.modified, w)) {
            return p.clone();
        }
        let made = load_thumb(&r.path).and_then(|p| backdrop::cover(&p, w, h)).map(|mut p| {
            round_corners(&mut p, round);
            Rc::new(p)
        });
        self.thumbs.insert(r.id.clone(), (r.modified, w, made.clone()));
        made
    }

    // ---------- window ----------

    fn open_window(&mut self, cx: &mut Cx<Self>) {
        if self.win.is_some_and(|id| cx.exists(id)) {
            return;
        }
        let (w, h) = if self.w > 0.0 { (self.w as u32, self.h as u32) } else { (920, 600) };
        let id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("plugin.capture.title").to_string(), size: (w, h), min_size: (320, 360) });
        if self.face.is_none() {
            cx.set_window_controls(id, Some(top::CY));
            cx.set_tint(id, Some(self.tint()));
        }
        self.win = Some(id);
        (self.reopen, self.unseen) = (false, None);
        self.show_bubble(cx);
        self.read_inputs();
    }

    /// What the window can do now: what starts a recording, or what rules the one that
    /// runs, and what the open view has.
    fn actions(&self) -> Vec<Action<'static, Hit>> {
        let off = !self.can_record() || self.busy();
        let mut v = Vec::new();
        if self.session.is_some() {
            v.extend(self.running());
            v.push(Action::named(Hit::Stop, "ui/stop", i18n::t("plugin.capture.action.stop")));
        } else if self.view == View::Record {
            v.push(Action::named(Hit::Record, "ui/record", i18n::t("plugin.capture.action.record")).disabled(off));
            v.push(Action::named(Hit::GoLive, "ui/broadcast", i18n::t("plugin.capture.action.live")).disabled(off));
        }
        match self.view {
            View::Edit => v.extend(self.editor_actions(true).into_iter().flatten()),
            View::Library => {
                v.push(Action::named(Hit::NewProject, "ui/plus", i18n::t("plugin.capture.library.newProject")));
                v.push(folder());
            }
            View::Record => v.push(folder()),
        }
        v
    }

    /// Marker and pause, while a recording runs. A stream has no pause.
    fn running(&self) -> Vec<Action<'static, Hit>> {
        let (icon, name) = if self.status.state == State::Paused { ("ui/play", "plugin.capture.action.resume") } else { ("ui/pause", "plugin.capture.action.pause") };
        let mut v = vec![Action::named(Hit::Marker, "ui/pin", i18n::t("plugin.capture.action.marker"))];
        if !self.on_air() {
            v.push(Action::named(Hit::Pause, icon, i18n::t(name)));
        }
        v
    }

    fn pages(&self) -> [(Hit, &'static str, &'static str); 3] {
        let t = i18n::t;
        [
            (Hit::ViewRecord, t("plugin.capture.view.record"), "ui/record"),
            (Hit::ViewLibrary, t("plugin.capture.view.library"), "ui/video"),
            (Hit::ViewEdit, t("plugin.capture.library.edit"), "ui/scissors"),
        ]
    }

    /// What the top has. The Record page has its buttons under the picture; on the other
    /// pages a recording that runs is ruled from the top.
    fn fill<'a>(&self, pages: &'a [(Hit, &'a str, &'a str)]) -> Fill<'a, Hit> {
        let t = i18n::t;
        let page = VIEWS.iter().position(|h| *h == self.view.hit()).unwrap_or(0);
        let mut fill = Fill { pages, page, ..Fill::default() };
        match self.view {
            View::Record => return fill,
            View::Library => {
                fill.actions.push(folder());
                fill.new = Some((Hit::NewProject, "ui/plus", t("plugin.capture.library.newProject")));
            }
            View::Edit => {
                fill.actions.extend(self.editor_actions(false).into_iter().flatten());
                fill.new = self.editor.as_ref().and_then(Editor::export_key).map(|(icon, name)| (Hit::Ed(Ed::Export), icon, name));
                if self.editor.is_none() {
                    fill.new = Some((Hit::NewProject, "ui/plus", t("plugin.capture.library.newProject")));
                }
            }
        }
        if self.session.is_some() {
            fill.actions.splice(0..0, self.running());
            fill.new = Some((Hit::Stop, "ui/stop", t("plugin.capture.action.stop")));
        }
        fill
    }

    /// The tint of what the window shows.
    fn tint(&self) -> Tint {
        if self.view != View::Library || self.recs.is_empty() {
            return OWN;
        }
        self.backs.as_ref().and_then(|b| b.tint(0)).unwrap_or(OWN)
    }

    /// A live stream runs.
    fn on_air(&self) -> bool {
        self.session.is_some() && !self.status.live.is_empty()
    }

    /// The window's menu: the bar's buttons and the side's main choices.
    fn menu_actions(&self) -> Vec<Action<'static, Hit>> {
        let p = &self.prefs;
        let mut v = self.actions();
        v.push(Action::icon(Hit::ViewRecord, icons::record, i18n::t("plugin.capture.view.record")).active(self.view == View::Record));
        v.push(Action::icon(Hit::ViewLibrary, icons::library, i18n::t("plugin.capture.view.library")).active(self.view == View::Library));
        v.push(Action::icon(Hit::ViewEdit, icons::scissors, i18n::t("plugin.capture.library.edit")).active(self.view == View::Edit));
        if self.view == View::Edit && self.editor.is_some() {
            v.push(Action::icon(Hit::Ed(Ed::Title), icons::pencil, i18n::t("plugin.capture.editor.title")));
            return v;
        }
        if self.session.is_none() {
            v.push(Action::icon(Hit::Screen, icons::monitor, i18n::t("plugin.capture.source.screen")).active(p.source == SourceKind::Screen));
            v.push(Action::icon(Hit::Window, icons::window, i18n::t("plugin.capture.source.window")).active(p.source == SourceKind::Window));
            v.push(Action::icon(Hit::Region, icons::marquee, i18n::t("plugin.capture.source.region")).active(p.source == SourceKind::Region));
            v.push(Action::icon(Hit::Mic, icons::mic, i18n::t("plugin.capture.audio.mic")).active(p.mic));
            v.push(Action::icon(Hit::Desktop, icons::volume, i18n::t("plugin.capture.audio.desktop")).active(p.desktop && self.sound_server).disabled(!self.sound_server));
            v.push(Action::icon(Hit::Cursor, icons::cursor, i18n::t("plugin.capture.source.cursor")).active(p.cursor));
        }
        v.push(Action::icon(Hit::Webcam, icons::webcam, i18n::t("plugin.capture.camera.enable")).active(p.camera));
        v
    }

    /// The line on the Record page: why recording cannot work, or that it is heavy here.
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
        if self.faced() {
            self.lay_out_face();
            return self.lay_out_over();
        }
        let pages = self.pages();
        let fill = self.fill(&pages);
        self.top.layout(&self.text, self.w, &fill);
        // The free part of the top: the time of a recording, or the project's title.
        let (mut from, mut to) = (0.0f32, self.w - 14.0);
        for (r, k) in self.top.hits() {
            if k.is_some_and(|k| VIEWS.contains(&k)) {
                from = from.max(r.0 + r.2 + 14.0);
            } else {
                to = to.min(r.0 - 8.0);
            }
        }
        let by = top::CY - 16.0;
        let free = to - from;
        self.time_r = R::default();
        if self.session.is_some() && self.view != View::Record && free >= 92.0 {
            self.time_r = (from, by, 92.0, 32.0);
        }
        self.title_r = match self.editor.as_ref().filter(|_| self.view == View::Edit && self.session.is_none() && free >= 80.0) {
            Some(e) => (from, by, (self.text.width(&e.title(), 14.0, Weight::Bold) + 18.0).min(free), 32.0),
            None => R::default(),
        };
        self.note.clear();
        self.note_r = R::default();
        let body = (0.0, 0.0, self.w, self.h);
        self.list = body;
        self.lay_out_shelf();
        self.lay_out_record();
        if let (View::Edit, Some(e)) = (self.view, &mut self.editor) {
            e.layout(&self.text, (0.0, top::H, self.w, (self.h - top::H).max(0.0)));
        }
        self.lay_out_over();
    }

    /// What stands over the page.
    fn lay_out_over(&mut self) {
        if let Some((fc, _)) = &mut self.chooser {
            fc.layout(&self.text, self.w, self.h);
        }
        if let Some((d, _)) = &mut self.dialog {
            d.layout(&self.text, self.w, self.h);
        }
        if let Some((f, _)) = &mut self.form {
            f.layout(&self.text, self.w, self.h);
        }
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
        if self.form.is_some() {
            return self.form_hit(x, y).map(Hit::Form);
        }
        if self.faced() {
            return self.editor.as_ref().filter(|_| self.on_live(x, y)).and_then(|e| e.hit(x, y)).map(Hit::Ed);
        }
        for (r, k) in self.top.hits() {
            if inside(r, x, y) {
                return Some(k.unwrap_or(Hit::More));
            }
        }
        match (self.view, &self.editor) {
            (View::Record, _) => self.keys.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, k)| *k).filter(|k| !matches!(k, Hit::Record | Hit::GoLive) || (self.can_record() && !self.busy())).or_else(|| self.side.hit(x, y)),
            (View::Library, _) => self.shelf_at(x, y),
            (View::Edit, Some(_)) if inside(self.title_r, x, y) => Some(Hit::Ed(Ed::Title)),
            (View::Edit, Some(e)) => e.hit(x, y).map(Hit::Ed),
            (View::Edit, None) => None,
        }
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Row(_) | Hit::Film(_) | Hit::Head(_) => self.shelf_rect_of(h),
            Hit::Ed(Ed::Title) => Some(self.title_r),
            Hit::Ed(k) => self.top.rect_of(h).or_else(|| self.editor.as_ref().filter(|_| self.view == View::Edit)?.rect_of(k)),
            Hit::DlgOk => self.dialog.as_ref().map(|d| d.0.ok_r),
            Hit::DlgCancel => self.dialog.as_ref().map(|d| d.0.cancel_r),
            Hit::Form(p) => self.form.as_ref().and_then(|(f, _)| f.parts().into_iter().find(|(_, q)| *q == p)).map(|(r, _)| r),
            Hit::More => self.top.bar.area(),
            Hit::MoreRow(i) => self.top.bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            k => self.keys.iter().find(|(_, h)| *h == k).map(|(r, _)| *r).or_else(|| self.top.rect_of(k)).or_else(|| self.side.rect_of(k)),
        }
    }

    fn mark(&self, cx: &mut Cx<Self>, r: R) {
        if let Some(id) = self.win {
            cx.mark_area(id, lite_ui::geom::inflate(r, 3.0));
        }
    }

    /// The library scrolled, or is on its way: its pixels move.
    fn mark_shelf(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.win else { return };
        let bar = self.is_barred();
        if std::mem::replace(&mut self.barred, bar) == bar {
            cx.mark_scroll(id, self.list, &self.scroll);
        } else {
            cx.mark(id);
        }
    }

    /// Which parts glide now, as in `gliding`.
    fn glides(&self) -> [bool; 5] {
        let (panel, tracks) = self.editor.as_ref().filter(|_| self.view == View::Edit).map_or((false, false), Editor::gliding);
        [self.view == View::Record && self.side.scroll.running(), self.view == View::Library && self.scroll.running(), self.form.as_ref().is_some_and(|(f, _)| f.scroll.running()), panel, tracks]
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.barred = self.is_barred();
        if let Some(id) = self.win {
            if self.face.is_none() {
                cx.set_tint(id, Some(self.tint()));
            }
            cx.mark(id);
        }
    }

    /// The library is scrolled under the top.
    fn is_barred(&self) -> bool {
        self.view == View::Library && top::scrolled(self.scroll.offset())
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
                "live": st.live,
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
        // The experimental session has no bar: the thread shows it.
        lite_core::bus::send("lite-thread", &format!("capture {state}"));
        // Notifications wait while the screen is recorded.
        let hold = if state == "off" { "hold off".to_string() } else { format!("hold {}", std::process::id()) };
        lite_core::bus::send(lite_core::bus::NOTIFICATIONS, &hold);
        notify_widgets();
    }

    // ---------- recording ----------

    /// Start: the window steps aside, then the area is picked (window,
    /// region) or the recording starts.
    fn start(&mut self, cx: &mut Cx<Self>, prefs: Prefs, window: Option<String>, choose: PickFor) {
        if self.busy() {
            return;
        }
        if choose != PickFor::Live {
            self.going = None;
        }
        if choose != PickFor::Choose && !self.can_record() {
            let msg = self.note().unwrap_or_default();
            self.fail(cx, &msg);
            return;
        }
        self.menu = None;
        self.dialog = None;
        if let Some(f) = &mut self.face {
            f.loom.untouched();
        }
        let mut settle = Duration::from_millis(30);
        if let Some(id) = self.win.take() {
            if cx.exists(id) {
                cx.destroy(id);
                self.reopen = true;
                settle = SETTLE;
            }
        }
        (self.look, self.pic, self.unseen) = (None, None, None);
        self.meters.stop();
        self.leave_editor();
        if choose != PickFor::Choose && prefs.camera && self.bubble.is_none() {
            self.open_bubble(cx, &prefs);
        }
        let scale = screen_scale();
        let named = if prefs.source == SourceKind::Window { window.as_deref().and_then(window_named) } else { None };
        let (rect, title, follow) = match (prefs.source, named) {
            (SourceKind::Screen, _) => (None, None, None),
            (_, Some((r, t, id))) => (Some(to_layout(r, scale)), Some(t), Some(id)),
            // What the window shows on its stage.
            (kind, None) if choose != PickFor::Choose && window.is_none() && self.target_now(kind).is_some() => {
                let t = self.target.clone().expect("just looked at");
                (Some(t.rect), (!t.title.is_empty()).then_some(t.title), t.id)
            }
            (kind, None) => {
                let mode = if kind == SourceKind::Window { PickMode::Window } else { PickMode::Region };
                let wins = if mode == PickMode::Window { sway_windows() } else { Vec::new() };
                let spec = LayerSpec { layer: Layer::Overlay, namespace: "lite-capture-pick", anchor: Anchor::all(), size: (0, 0), exclusive: -1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::Exclusive };
                let id = cx.create(spec);
                let origin = lite_core::sway::Ipc::connect_to("[]").and_then(|mut i| i.focused_output()).map(|o| (o.0 as f32, o.1 as f32)).unwrap_or((0.0, 0.0));
                self.pick = Some((id, Pick::new(mode, scale, wins, origin), prefs, choose));
                return;
            }
        };
        let plan = self.plan(&prefs, rect, title);
        self.pending = Some(Pending { due: Instant::now() + settle, plan, follow });
    }

    fn plan(&mut self, prefs: &Prefs, rect: Option<Rect>, title: Option<String>) -> Plan {
        let preset = if self.slow { "ultrafast" } else { "superfast" };
        let going = self.going.take();
        let fps = self.fps();
        // Probed once (each VA-API probe starts ffmpeg).
        let backend = self.backend.get_or_insert_with(|| match std::env::var("LITE_CAPTURE_ENCODER").ok().as_deref() {
            Some("x264") => Backend::X264 { preset: preset.into() },
            _ => encoder::choose_cached(Path::new("ffmpeg"), preset, &lite_core::paths::data_dir("capture").join("encoder.cache")),
        });
        let mut backend = backend.clone();
        if going.is_some() {
            backend = encoder::for_live(Path::new("ffmpeg"), &backend, preset, &lite_core::paths::data_dir("capture").join("live-encoder.cache"));
        }
        let mut audio = Vec::new();
        let mut names = Vec::new();
        if prefs.mic {
            if let Some(d) = devices::chosen(&prefs.mic_device, false) {
                audio.push(d);
                names.push("mic");
            }
        }
        if prefs.desktop {
            if let Some(d) = devices::chosen(&prefs.desktop_device, true) {
                audio.push(d);
                names.push("desktop");
            }
        }
        Plan {
            source: prefs.source,
            rect,
            window_title: title,
            fps,
            half: None,
            cursor: prefs.cursor,
            audio,
            audio_names: names,
            camera: self.bubble.as_ref().filter(|_| prefs.camera).map(|b| b.plan(prefs)),
            record_dir: going.as_ref().is_none_or(|g| g.2).then(dir),
            live_kbps: going.as_ref().map_or(0, |g| g.1),
            live: going.map(|g| g.0).unwrap_or_default(),
            quality: prefs.qp(),
            backend,
            ffmpeg: PathBuf::from("ffmpeg"),
        }
    }

    fn begin(&mut self, cx: &mut Cx<Self>, p: Pending) {
        let rect = p.plan.rect;
        let waker = self.wake.waker();
        let r = Session::start(
            p.plan,
            move || waker.wake(),
            |_| {
                // Wake the loop: this copy hears its own message.
                lite_core::bus::send(APP, "done");
            },
        );
        match r {
            Ok(s) => {
                self.session = Some(s);
                self.status = Status { state: State::Starting, ..Status::default() };
                (self.follow, self.front, self.follow_due) = (p.follow, p.follow, Instant::now() + FOLLOW_EVERY);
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
        (self.pending, self.going) = (None, None);
        if let Some((id, ..)) = self.pick.take() {
            cx.destroy(id);
        }
        self.come_back(cx);
    }

    /// Back to where the user was: the window again, or the end of a one-shot run.
    fn come_back(&mut self, cx: &mut Cx<Self>) {
        if self.reopen {
            self.open_window(cx);
            self.relayout(cx);
        } else if self.win.is_none() && self.idle() {
            self.quit(cx);
        }
    }

    fn fail(&mut self, cx: &mut Cx<Self>, msg: &str) {
        eprintln!("{APP}: {msg}");
        let had_window = self.reopen || self.win.is_some();
        self.come_back(cx);
        self.relayout(cx);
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
        if self.on_air() {
            return;
        }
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
        (self.follow, self.pic, self.widget_until) = (None, None, None);
        if let Some(p) = frame_path() {
            let _ = std::fs::remove_file(p);
        }
        self.write_live();
        self.load();
        match (st.state, &st.output) {
            (State::Done, Some(out)) => {
                let name = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let had_window = self.reopen || self.win.is_some();
                self.view = View::Library;
                self.come_back(cx);
                self.relayout(cx);
                if had_window {
                    self.toast(cx, format!("{} \u{00b7} {name}", i18n::t("plugin.capture.notify.saved")), false);
                } else {
                    announce(i18n::t("plugin.capture.notify.saved"), &name);
                }
            }
            // A stream that was not kept.
            (State::Done, None) => {
                self.come_back(cx);
                self.relayout(cx);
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
        // Written again when a destination connects, fails or comes back.
        let links = st.live.len() != self.status.live.len() || st.live.iter().zip(&self.status.live).any(|(a, b)| a.state != b.state);
        self.status = st;
        if links && !changed {
            self.write_live();
        }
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
            if let Some(w) = self.win {
                if changed || self.on_air() {
                    self.relayout(cx);
                } else {
                    cx.mark_area(w, self.time_r);
                    cx.mark_area(w, self.stats_r);
                }
            }
        }
        self.follow_windows(cx);
    }

    /// Once a second: a recorded window that moves or resizes is followed, and
    /// the recording's events hear of another window in front.
    fn follow_windows(&mut self, cx: &mut Cx<Self>) {
        if Instant::now() < self.follow_due {
            return;
        }
        self.follow_due = Instant::now() + FOLLOW_EVERY;
        let Some(wins) = lite_core::sway::Ipc::connect_to("[]").map(|mut i| i.windows()) else { return };
        let Some(s) = &self.session else { return };
        if let Some(w) = wins.iter().find(|w| w.focused && Some(w.id) != self.front && w.app_id != APP) {
            self.front = Some(w.id);
            s.event("window", title_or_app(w.title.clone(), w.app_id.clone()));
        }
        let Some(w) = wins.iter().find(|w| Some(w.id) == self.follow && w.visible) else { return };
        let r = area_of(w);
        if self.rec_area != Some(r) {
            s.set_rect(to_layout(r, screen_scale()));
            self.rec_area = Some(r);
            self.place_hud(cx, false);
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

    fn ask_record(&mut self, cx: &mut Cx<Self>, prefs: Prefs, window: Option<String>, live: Vec<String>, keep: bool) {
        self.open_window(cx);
        let names: Vec<&str> = self.dests.list.iter().filter(|d| live.contains(&d.id)).map(|d| d.name.as_str()).collect();
        let (msg, ok) = if live.is_empty() {
            (i18n::t("plugin.capture.confirm.record").to_string(), "plugin.capture.action.record")
        } else {
            (i18n::tf("plugin.capture.confirm.live", &[("names", &names.join(", "))]), "plugin.capture.action.live")
        };
        let mut d = Confirm::new(msg, i18n::t(ok), i18n::t("plugin.capture.cancel"), false);
        d.layout(&self.text, self.w, self.h);
        let ask = if live.is_empty() { Ask::Record(prefs, window) } else { Ask::Live(prefs, window, live, keep) };
        self.dialog = Some((d, ask));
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
            Ask::Record(prefs, window) => self.start(cx, prefs, window, PickFor::Record),
            Ask::Live(prefs, window, ids, keep) => self.start_live(cx, prefs, window, ids, keep),
            Ask::Film(id) => {
                if self.editor.as_ref().is_some_and(|e| e.id() == id) {
                    self.editor = None;
                }
                if let Err(e) = lite_capture_core::editor::ops::delete(&home(), &id) {
                    self.toast(cx, e, true);
                }
                self.load();
                self.relayout(cx);
            }
            Ask::Remove(id) => {
                if let Err(e) = self.dests.remove(&id) {
                    self.toast(cx, e.to_string(), true);
                }
                self.relayout(cx);
            }
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        app::trace_input(format_args!("acted {h:?}"));
        match h {
            Hit::Stage | Hit::Fine => {}
            Hit::Record => {
                let p = self.prefs.clone();
                self.start(cx, p, None, PickFor::Record);
            }
            Hit::ViewRecord => self.show(cx, View::Record),
            // On the board the library is a widget, no page.
            Hit::ViewLibrary if self.faced() => {
                self.show(cx, View::Record);
                self.load();
                self.relayout(cx);
                if let Some(f) = &mut self.face {
                    f.loom.grow(Some("shelf"));
                }
                self.relayout(cx);
                if let Some(id) = self.win {
                    cx.mark(id);
                }
            }
            Hit::ViewLibrary => self.show(cx, View::Library),
            Hit::ViewEdit => self.show(cx, View::Edit),
            Hit::Ed(k) => self.press_editor(cx, k, x, y),
            Hit::NewProject => self.new_project(cx, None, Vec::new()),
            Hit::Film(i) => {
                if let Some(id) = self.films.get(i as usize).map(|f| f.id.clone()) {
                    self.open_project(cx, &id);
                }
            }
            Hit::Marker => self.mark_moment(cx),
            Hit::Pause => self.toggle_pause(cx),
            Hit::Stop => self.stop(),
            Hit::Screen => self.set_source(cx, SourceKind::Screen),
            Hit::Window => self.set_source(cx, SourceKind::Window),
            Hit::Region => self.set_source(cx, SourceKind::Region),
            Hit::Choose => {
                let p = self.prefs.clone();
                self.start(cx, p, None, PickFor::Choose);
            }
            Hit::Mic => self.set_prefs(cx, |p| p.mic = !p.mic),
            Hit::Desktop => self.set_prefs(cx, |p| p.desktop = !p.desktop),
            Hit::Cursor => self.set_prefs(cx, |p| p.cursor = !p.cursor),
            Hit::MicDevice => self.open_devices(cx, h, MenuFor::Mic),
            Hit::DesktopDevice => self.open_devices(cx, h, MenuFor::Desktop),
            Hit::CameraDevice => self.open_devices(cx, h, MenuFor::Camera),
            Hit::MicMeter | Hit::DesktopMeter => {
                // A press puts the clip light out.
                self.meters.levels[if h == Hit::MicMeter { meters::MIC } else { meters::DESKTOP }].clip = false;
                self.relayout(cx);
            }
            Hit::Webcam => {
                self.set_prefs(cx, |p| p.camera = !p.camera);
                if self.prefs.camera {
                    self.show_bubble(cx);
                    self.read_inputs();
                } else {
                    self.close_bubble(cx);
                }
            }
            Hit::Shape(i) => self.set_look(cx, |p| p.roundness = SHAPES[(i as usize).min(2)]),
            Hit::Mirror => self.set_look(cx, |p| p.mirror = !p.mirror),
            Hit::Border => self.set_look(cx, |p| p.border = !p.border),
            Hit::Round | Hit::Size => {
                self.drag = Some(h);
                self.slide(cx, h, x);
            }
            Hit::GoLive => self.go_live(cx),
            Hit::Dest(i) => self.turn_destination(cx, i as usize),
            Hit::DestEdit(i) => self.edit_destination(cx, Some(i as usize)),
            Hit::DestRemove(i) => self.ask_remove(cx, i as usize),
            Hit::DestAdd => self.edit_destination(cx, None),
            Hit::AlsoRecord => self.set_prefs(cx, |p| p.also_record = !p.also_record),
            Hit::Fps(n) => self.set_prefs(cx, |p| p.fps = n),
            Hit::Quality(i) => self.set_prefs(cx, |p| p.quality = QUALITIES[(i as usize).min(2)].0),
            Hit::Folder => {
                let d = dir();
                let _ = std::fs::create_dir_all(&d);
                open_path(&d);
            }
            Hit::More => {
                let pages = self.pages();
                let fill = self.fill(&pages);
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                self.relayout(cx);
            }
            Hit::Row(i) => self.play(i as usize),
            Hit::Head(i) => self.menu_click(cx, [MENU_PLAY, MENU_EDIT, MENU_DELETE][(i as usize).min(2)], MenuFor::Row(0)),
            Hit::DlgOk => self.dialog_ok(cx),
            Hit::DlgCancel => {
                self.dialog = None;
                self.relayout(cx);
            }
            Hit::Form(_) | Hit::MoreRow(_) | Hit::HudMarker | Hit::HudPause | Hit::HudStop | Hit::HudOpen => {}
            Hit::Input(of, i) => self.choose_device(cx, of, i as usize),
        }
    }

    fn menu_click(&mut self, cx: &mut Cx<Self>, id: u32, of: MenuFor) {
        match (of, id) {
            (MenuFor::Row(i), MENU_PLAY) => self.play(i),
            (MenuFor::Row(_), MENU_FOLDER) => open_path(&dir()),
            (MenuFor::Row(i), MENU_DELETE) => self.ask_delete(cx, i),
            (MenuFor::Row(i), MENU_EDIT) => {
                if let Some((title, path)) = self.recs.get(i).map(|r| (title_of(r), r.path.clone())) {
                    self.new_project(cx, Some(&title), vec![path]);
                }
            }
            (MenuFor::Film(i), MENU_EDIT) => self.press(cx, Hit::Film(i as u16), 0.0, 0.0),
            (MenuFor::Film(i), MENU_DELETE) => self.ask_delete_film(cx, i),
            (MenuFor::Ed(of), n) => {
                if let Some(e) = &mut self.editor {
                    e.menu(of, n);
                }
                self.edited(cx);
            }
            (_, n) if n >= MENU_DEVICE => self.choose_device(cx, of, (n - MENU_DEVICE) as usize),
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
            "open" => {
                if self.pick.is_none() && self.pending.is_none() {
                    if self.win.is_none() {
                        self.view = View::Record;
                    }
                    self.open_window(cx);
                    self.relayout(cx);
                }
            }
            "controls" => {
                if self.session.is_some() {
                    self.place_hud(cx, true);
                }
            }
            // A widget shows the recording.
            "watch" => self.widget_until = Some(Instant::now() + Duration::from_secs(5)),
            "record" => {
                let mut p = self.prefs.clone();
                // `window NAME` records that window, without choosing it.
                let (kind, window) = rest.split_once(' ').unwrap_or((rest, ""));
                if !kind.is_empty() {
                    p.source = SourceKind::parse(kind);
                }
                self.start(cx, p, (!window.is_empty()).then(|| window.trim().to_string()), PickFor::Record);
            }
            "live" => {
                if self.win.is_none() && !self.busy() {
                    // A missing key or destination is told in the window.
                    self.open_window(cx);
                }
                self.go_live(cx);
            }
            "toggle" => {
                if self.session.is_some() {
                    self.stop();
                } else {
                    let p = self.prefs.clone();
                    self.start(cx, p, None, PickFor::Record);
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
                let (mut window, mut live, mut keep) = (None, Vec::new(), false);
                for (i, a) in rest.split_whitespace().enumerate() {
                    match a.split_once('=') {
                        Some(("mic", v)) => p.mic = v == "1",
                        Some(("desktop", v)) => p.desktop = v == "1",
                        Some(("webcam", v)) => p.camera = v == "1",
                        Some(("live", v)) => live = v.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect(),
                        Some(("record", v)) => keep = v == "1",
                        // Spaces in the name travel as U+001F.
                        Some(("window", v)) => window = Some(v.replace('\u{1f}', " ")),
                        None if i == 0 => p.source = SourceKind::parse(a),
                        _ => {}
                    }
                }
                self.ask_record(cx, p, window, live, keep);
            }
            "play" => {
                if let Some(p) = library::resolve(&dir(), rest) {
                    open_path(&p);
                }
                if self.win.is_none() && !self.busy() {
                    self.quit(cx);
                }
            }
            "edit" => {
                if self.pick.is_some() || self.pending.is_some() {
                    return;
                }
                self.open_window(cx);
                match rest.split_once(' ') {
                    Some(("file", f)) => {
                        let f = PathBuf::from(f);
                        let title = f.file_stem().map(|s| s.to_string_lossy().into_owned());
                        self.new_project(cx, title.as_deref(), vec![f]);
                    }
                    _ if rest.is_empty() => self.show(cx, View::Edit),
                    _ => self.open_project(cx, rest),
                }
                self.relayout(cx);
            }
            "project" => {
                self.project_changed(cx, rest);
                if self.win.is_none() && self.idle() {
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
                if let Some((id, ..)) = &self.pick {
                    cx.mark_area(*id, r);
                }
            }
            PickEvent::Cancel => self.cancel(cx),
            PickEvent::Take(rect, title, follow) => {
                let Some((id, _, prefs, choose)) = self.pick.take() else { return };
                cx.destroy(id);
                self.target = Some(Target { kind: prefs.source, rect, title: title.clone(), id: follow });
                if choose == PickFor::Choose {
                    return self.come_back(cx);
                }
                let title = (!title.is_empty()).then_some(title);
                let plan = self.plan(&prefs, Some(rect), title);
                // The overlay leaves the screen first.
                self.pending = Some(Pending { due: Instant::now() + Duration::from_millis(150), plan, follow });
            }
        }
    }

    // ---------- painting ----------

    /// Why recording cannot work, or that it is heavy here, over the picture.
    fn paint_note(&mut self, cv: &mut Canvas) {
        let n = self.note_r;
        if n.2 <= 0.0 || !cv.visible(n.0, n.1, n.2, n.3) {
            return;
        }
        let th = theme::current();
        let warn = crate::warn();
        fill_rrect(cv, n.0, n.1, n.2, n.3, 12.0, fade(warn, 0.14));
        icon::draw(cv, "ui/warning", n.0 + 18.0, n.1 + 15.0, 16.0, warn);
        let Some(msg) = self.note() else { return };
        for (k, (a, b)) in self.note.iter().enumerate() {
            self.text.draw(cv, &msg[*a..*b], n.0 + 36.0, n.1 + 20.0 + k as f32 * lite_ui::theme::line(17.0), 12.5, Weight::Regular, th.color("palette.text"));
        }
    }

    fn paint_pages(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        match self.view {
            View::Record => self.paint_record(cv),
            View::Library => self.paint_shelf(cv),
            View::Edit => self.paint_editor(cv),
        }
        let pages = self.pages();
        let fill = self.fill(&pages);
        let barred = self.is_barred();
        let fx = &self.fx;
        // While a recording runs its time stands where the small title would.
        let mini = self.recs.first().filter(|_| barred && self.session.is_none()).map(title_of);
        self.top.paint(cv, &mut self.text, &fill, mini.as_deref().map(|title| Mini { picture: None, title }), barred, |k| fx.get(k), fx.get(Hit::More));
        if self.time_r.2 > 0.0 {
            self.paint_time(cv);
        }
        let r = self.title_r;
        if r.2 > 0.0 && cv.visible(r.0, r.1, r.2, r.3) {
            if let Some(e) = &self.editor {
                lite_ui::widgets::highlight(cv, r, 10.0, 0.08, self.fx.get(Hit::Ed(Ed::Title)));
                self.text.draw_fit(cv, &e.title(), r.0 + 8.0, r.1 + 21.0, 14.0, Weight::Bold, th.color("palette.text"), r.2 - 14.0);
            }
        }
        if self.top.bar.menu_open() {
            let fx = &self.fx;
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
    }

    fn paint_window(&mut self, cv: &mut Canvas) {
        if self.faced() {
            self.paint_face(cv);
        } else {
            self.paint_pages(cv);
        }
        if let Some((m, _)) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        let win = (0.0, 0.0, self.w, self.h);
        if let Some((d, _)) = &self.dialog {
            d.paint(cv, &mut self.text, win, [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)]);
        }
        if let Some((f, _)) = &self.form {
            let fx = &self.fx;
            f.paint(cv, &mut self.text, win, |p| fx.get(Hit::Form(p)));
        }
        if let Some((fc, _)) = &mut self.chooser {
            fc.paint(cv, &mut self.text);
        }
        let tr = self.toast.place(&self.text, self.w, self.h);
        if cv.visible(tr.0, tr.1, tr.2, tr.3) {
            self.toast.paint(cv, &mut self.text);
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
        if let Some(b) = self.bubble.as_ref().filter(|b| b.id == id) {
            return b.paint(cv);
        }
        if let Some((pid, pick, ..)) = &self.pick {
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
        } else if let Some((pid, pick, ..)) = &mut self.pick {
            if *pid == id {
                pick.resize(&self.text, w as f32, h as f32);
            }
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if Some(id) == self.win {
            self.win = None;
            cx.destroy(id);
            (self.look, self.pic) = (None, None);
            self.meters.stop();
            self.form = None;
            self.leave_editor();
            if self.idle() {
                self.quit(cx);
            }
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some((pid, pick, ..)) = &mut self.pick {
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
                    let h = self.hud_hit(x, y);
                    if h != self.hud_hover {
                        self.hud_hover = h;
                        cx.mark(id);
                    }
                }
                Pointer::Leave => {
                    self.hud_hover = None;
                    cx.mark(id);
                }
                Pointer::Release { button: BTN_LEFT, x, y } => match self.hud_hit(x, y) {
                    Some(Hit::HudMarker) => self.mark_moment(cx),
                    Some(Hit::HudPause) => self.toggle_pause(cx),
                    Some(Hit::HudOpen) => self.command(cx, "open"),
                    Some(Hit::HudStop) => self.stop(),
                    _ => {}
                },
                _ => {}
            }
            return;
        }
        if self.bubble.as_ref().is_some_and(|b| b.id == id) {
            return self.bubble_pointer(cx, ev);
        }
        if Some(id) != self.win {
            return;
        }
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } = ev {
            self.at = (x, y);
        }
        if let Some((fc, _)) = &mut self.chooser {
            let e = fc.pointer(&self.text, ev, cx.modifiers());
            return self.chooser_event(cx, e);
        }
        let held = self.face.as_ref().is_some_and(|f| f.loom.holding());
        if !held && self.editor_drag(cx, &ev) {
            if let Pointer::Release { x, y, .. } = ev {
                self.touched_clip(cx, (x, y));
            }
            return;
        }
        if self.face_pointer(cx, &ev) {
            return;
        }
        if let Some(h) = self.drag {
            match ev {
                Pointer::Motion { x, .. } => return self.slide(cx, h, x),
                Pointer::Release { button: BTN_LEFT, .. } => {
                    self.drag = None;
                    self.prefs.save();
                    return;
                }
                _ => {}
            }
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
                if let Some((f, _)) = &mut self.form {
                    if f.hover_at(x, y) {
                        cx.mark(id);
                    }
                }
                let h = if self.top.bar.menu_open() { self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8)) } else { self.hit_at(x, y) };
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
            Pointer::Scroll { dy } if self.form.is_some() => {
                if self.form.as_mut().is_some_and(|(f, _)| f.scroll.by(dy)) {
                    cx.mark(id);
                }
            }
            Pointer::Scroll { dy } => {
                match self.view {
                    View::Record => {
                        if self.side.scroll.by(dy) {
                            self.mark(cx, self.side.view());
                        }
                    }
                    View::Edit => self.editor_wheel(cx, dy),
                    View::Library => {
                        if self.scroll.by(dy) {
                            self.mark_shelf(cx);
                        }
                    }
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
                if let Some((f, _)) = &mut self.form {
                    let e = f.press(&self.text, x, y);
                    app::trace_input(format_args!("acted {e:?}"));
                    return self.form_event(cx, e);
                }
                if self.top.bar.menu_open() {
                    let pages = self.pages();
                    let fill = self.fill(&pages);
                    let pick = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.top.menu_action(&fill, i));
                    self.top.bar.close_menu();
                    self.relayout(cx);
                    if let Some(k) = pick {
                        self.press(cx, k, x, y);
                    }
                    return;
                }
                match self.hit_at(x, y) {
                    Some(h) => self.press(cx, h, x, y),
                    None if y < top::H && self.dialog.is_none() => cx.begin_move(id),
                    None => {}
                }
            }
            Pointer::Release { button: BTN_RIGHT, x, y } => {
                if self.menu.is_some() || self.form.is_some() {
                    return;
                }
                match self.hit_at(x, y) {
                    Some(Hit::Ed(k)) => self.editor_context(cx, k, x, y),
                    Some(h) => self.shelf_menu(cx, h, x, y),
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if let Some((_, pick, ..)) = &self.pick {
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
        if let Some((fc, _)) = &mut self.chooser {
            let e = fc.key(key);
            return self.chooser_event(cx, e);
        }
        if let Some((f, _)) = &mut self.form {
            let e = f.key(key);
            return self.form_event(cx, e);
        }
        if let Some((m, of)) = &mut self.menu {
            let of = *of;
            match m.key(&self.text, &key) {
                Nav::Item(i) => {
                    self.menu = None;
                    self.relayout(cx);
                    self.menu_click(cx, i, of);
                }
                Nav::Close => {
                    self.menu = None;
                    self.relayout(cx);
                }
                Nav::Moved => self.relayout(cx),
                Nav::Before | Nav::After | Nav::None => {}
            }
            return;
        }
        if self.face_key(cx, &key) {
            return;
        }
        if self.dialog.is_none() && !self.top.bar.menu_open() {
            if let Some(e) = self.editor.as_mut().filter(|_| self.view == View::Edit) {
                if e.key(key, &self.text) {
                    return self.edited(cx);
                }
            }
        }
        if key.code == code::ESC {
            if self.dialog.take().is_some() || self.top.bar.close_menu().is_some() {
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
        if msg == "debug editor" {
            return self.debug_editor();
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
        // A wheel's glide is drawn frame by frame, and once more where it ends.
        let glides = self.glides();
        for (i, was) in std::mem::replace(&mut self.gliding, glides).into_iter().enumerate() {
            if i == 1 {
                if self.view == View::Library {
                    self.mark_shelf(cx);
                }
            } else if was || glides[i] {
                let r = match i {
                    0 => self.side.view(),
                    2 => (0.0, 0.0, self.w, self.h),
                    3 => self.editor.as_ref().map_or(self.list, Editor::side),
                    _ => self.editor.as_ref().map_or(self.list, Editor::timeline),
                };
                self.mark(cx, r);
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
        self.tick_record(cx, now);
        self.face_tick(cx);
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.wake.fd()];
        v.extend(self.backs.as_ref().map(Backdrops::fd));
        v.extend(self.editor.as_ref().and_then(|e| e.paste_fd()));
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        if index == 1 && self.backs.is_some() {
            if self.backs.as_mut().is_some_and(Backdrops::take) {
                if let Some(id) = self.win {
                    cx.set_tint(id, Some(self.tint()));
                    self.mark(cx, self.list);
                }
            }
            return;
        }
        if index > 0 {
            if let Some(e) = &mut self.editor {
                e.paste(&self.text);
            }
            return self.edited(cx);
        }
        self.wake.clear();
        self.woken(cx);
    }

    fn animating(&self, _id: Id) -> bool {
        self.face.as_ref().is_some_and(|f| f.loom.moving()) || self.fx_running || self.gliding.contains(&true) || self.glides().contains(&true) || self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating())
    }

    fn repeats(&self, k: &Key) -> bool {
        self.form.is_some() || self.chooser.is_some() || self.editor.as_ref().is_some_and(|e| self.view == View::Edit && e.repeats(k))
    }

    fn takes_drops(&self) -> bool {
        true
    }

    fn drag_over(&mut self, cx: &mut Cx<Self>, id: Id, at: Option<(f32, f32)>, picture: bool) -> bool {
        if Some(id) != self.win || picture || self.view == View::Record {
            return false;
        }
        let takes = match self.editing() {
            Some(e) => e.files_over(at),
            None => true,
        };
        self.edited(cx);
        takes
    }

    fn dropped(&mut self, cx: &mut Cx<Self>, id: Id, at: (f32, f32), what: Dropped) {
        let Dropped::Files(files) = what else { return };
        if Some(id) != self.win || self.view == View::Record {
            return;
        }
        match self.editor.as_mut().filter(|_| self.view == View::Edit) {
            Some(e) => {
                e.files_dropped(files, at.0, at.1);
                self.edited(cx);
            }
            None => self.new_project(cx, None, files),
        }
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
        if let Some(d) = self.record_wait(now) {
            take(d);
        }
        if let Some(d) = self.editor.as_ref().and_then(Editor::wait) {
            take(d);
        }
        if let Some(f) = &self.face {
            take(f.loom.wake_in());
        }
        if self.chooser.as_ref().is_some_and(|(fc, _)| fc.animating()) {
            take(Duration::from_millis(16));
        }
        next
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(chrome::arrange(chrome::from_actions(&self.menu_actions()), |h| match h {
            Hit::ViewRecord | Hit::ViewLibrary | Hit::ViewEdit | Hit::Screen | Hit::Window | Hit::Region => Spot::new(Title::View),
            Hit::Mic | Hit::Desktop | Hit::Cursor | Hit::Webcam => Spot::new(Title::Tools),
            Hit::Ed(Ed::Undo | Ed::Caption) => Spot::new(Title::Edit),
            Hit::Ed(Ed::Tool(_) | Ed::Snap | Ed::Ai) => Spot::new(Title::Tools),
            _ => Spot::new(Title::File),
        }))
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(h) = chrome::pick(chrome::from_actions(&self.menu_actions()), n) {
            self.press(cx, h, 0.0, 0.0);
        }
    }
}

fn main() {
    let first = std::env::args().nth(1);
    // `lite-capture --mcp`: the MCP server on stdin/stdout, no window.
    if first.as_deref() == Some(lite_mcp::FLAG) {
        lite_ai::http::enable_https();
        std::process::exit(mcp::run());
    }
    // `lite-capture --job …`: long work of the MCP tools, no window.
    if first.as_deref() == Some(job::FLAG) {
        lite_ai::http::enable_https();
        std::process::exit(job::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if first.as_deref() == Some("--widgets") {
        return widget::run();
    }
    lite_ai::http::enable_https();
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
            view: View::Record,
            recs: Vec::new(),
            films: Vec::new(),
            rows: Vec::new(),
            editor: None,
            title_r: (0.0, 0.0, 0.0, 0.0),
            chooser: None,
            at: (0.0, 0.0),
            thumbs: HashMap::new(),
            top: Top::default(),
            head: Head::default(),
            backs: Backdrops::new().ok(),
            keys: Vec::new(),
            time_r: (0.0, 0.0, 0.0, 0.0),
            list: (0.0, 0.0, 0.0, 0.0),
            note: Vec::new(),
            note_r: (0.0, 0.0, 0.0, 0.0),
            scroll: Scroll::default(),
            barred: false,
            side: Column::default(),
            stage: (0.0, 0.0, 0.0, 0.0),
            stats_r: (0.0, 0.0, 0.0, 0.0),
            look: None,
            blind: false,
            pic: None,
            meters: Meters::default(),
            meters_due: Instant::now(),
            meters_ring: false,
            beat: Instant::now(),
            unseen: None,
            inputs: Inputs::default(),
            fresh_inputs: Arc::default(),
            target: None,
            target_due: Instant::now(),
            bubble: None,
            drag: None,
            wake: Wake::new().expect("a socket pair"),
            fx: Fades::default(),
            fx_running: false,
            gliding: [false; 5],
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
            going: None,
            dests: live::store(),
            form: None,
            follow: None,
            follow_due: Instant::now(),
            front: None,
            widget_until: None,
            backend: None,
            slow: lite_ui::machine::is_slow(),
            can_screen: Screen::available(),
            can_ffmpeg: has_ffmpeg(),
            sound_server: devices::has_sound_server(),
            reopen: false,
            next_poll: Instant::now(),
            face: face::Face::wanted(),
        };
        c.load();
        c.command(cx, &msg);
        // Nothing to do (a stop or a marker with nothing recording): done.
        if c.win.is_none() && c.idle() {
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
