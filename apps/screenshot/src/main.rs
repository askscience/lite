//! lite-screenshot: capture the screen, a region or a window, annotate the
//! shot and copy or save it (LiteAura's `screenshot` plugin).
//!
//! The screen is read with wlr-screencopy straight from the compositor
//! (`shiny-wlcapture`, no grim or slurp). The window keeps the history (the
//! newest shots: thumbnail, what was captured, when, size) and the editor;
//! narrow, the two are one pane stack. The core (`lite-screenshot-core`)
//! holds LiteAura's rasteriser, history and gesture rules.
//!
//! Command line (also the messages a running copy takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `full`, `region`, `window`, `focused` (+ `delay N`) | a quick shot: saved to `~/Pictures/Screenshots`, copied, announced (Print keys, widget) |
//! | `edit <id>` | the window with that shot in the editor |
//! | `ask <mode> <delay> [window]` | the assistant's request: the window asks first |
//! | `refresh` | read the history again |
//!
//! `--mcp` serves the agent tools (`mcp.rs`), `--widgets` the desktop widget.

mod editor;
mod mcp;
mod pick;
mod widget;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_screenshot_core::grab;
use lite_screenshot_core::shapes::{self, DELAYS};
use lite_screenshot_core::store::{self, Shot};
use lite_screenshot_core::{clipboard, Rect, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::color::fade;
use lite_ui::compact::{self, Action, Align, Toolbar};
use lite_ui::dialog::Confirm;
use lite_ui::feedback::{Empty, Toast};
use lite_ui::keys::{code, Key};
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::panes::{self, Frame as PaneFrame, PaneStack};
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, icon, inside, theme, Canvas, Text, Weight, R};

use editor::{Done, Editor, Part};
use pick::{Pick, PickEvent, PickMode};

pub const APP: &str = "lite-screenshot";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
const BAR: f32 = 52.0;
const LIST_W: f32 = 300.0;
const ROW_H: f32 = 72.0;
const THUMB_W: f32 = 92.0;
/// An edit is written this long after the last change.
const SAVE_AFTER: Duration = Duration::from_millis(500);
/// Time for the compositor to take our window off the screen before a grab.
const SETTLE: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Full,
    Region,
    Window,
    Delay,
    Copy,
    Save,
    Delete,
    More,
    MoreRow(u8),
    EdMore,
    EdMoreRow(u8),
    Row(u16),
    Ed(Part),
    DlgOk,
    DlgCancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Editor,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Full,
    Region,
    Window,
    Focused,
}

impl Mode {
    fn parse(s: &str) -> Option<Mode> {
        match s {
            "full" | "screen" => Some(Mode::Full),
            "region" | "area" => Some(Mode::Region),
            "window" => Some(Mode::Window),
            "focused" => Some(Mode::Focused),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Region => "region",
            Mode::Window | Mode::Focused => "window",
        }
    }
}

/// A capture on its way: when to grab, and what then.
struct Pending {
    mode: Mode,
    due: Instant,
    /// Quick: save, copy and announce (keys, widget); else open the editor.
    quick: bool,
    by_assistant: bool,
    /// The window to capture by name (the assistant's `window`).
    window: Option<String>,
}

/// What the dialog over the window asks.
enum Ask {
    Delete(String),
    Take { mode: Mode, delay: u32, window: Option<String> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuFor {
    Delay,
    Row(usize),
}

const MENU_EDIT: u32 = 1;
const MENU_COPY: u32 = 2;
const MENU_SAVE: u32 = 3;
const MENU_DELETE: u32 = 4;
const MENU_DELAY: u32 = 100;

struct Shooter {
    win: Option<Id>,
    w: f32,
    h: f32,
    text: Text,
    home: PathBuf,
    db: Option<Db>,
    shots: Vec<Shot>,
    thumbs: HashMap<String, (String, Option<Pixmap>)>,
    ed: Editor,
    panes: PaneStack<Pane>,
    cap_bar: Toolbar<Hit>,
    ed_bar: Toolbar<Hit>,
    list: R,
    list_scroll: Scroll,
    fx: Fades<Hit>,
    fx_running: bool,
    delay: u32,
    menu: Option<(ContextMenu, MenuFor)>,
    dialog: Option<(Confirm, Ask)>,
    toast: Toast,
    empty: Empty,
    pending: Option<Pending>,
    countdown: Option<(Id, u32)>,
    pick: Option<(Id, Pick, Pending)>,
    /// The window was open when the capture started: it comes back after.
    reopen: bool,
    save_due: Option<Instant>,
    can_grab: bool,
    /// Started for one quick shot: quit once it is done.
    oneshot: bool,
}

/// The delay preference, kept apart from the history (LiteAura kept it per browser).
fn prefs_path() -> PathBuf {
    lite_core::paths::data_dir("screenshot").join("prefs")
}

fn load_delay() -> u32 {
    std::fs::read_to_string(prefs_path()).ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("delay=")?.trim().parse().ok())).filter(|d| DELAYS.contains(d)).unwrap_or(0)
}

pub fn open_db() -> Option<Db> {
    let path = lite_core::paths::data_dir("screenshot").join("screenshot.db");
    std::fs::create_dir_all(path.parent()?).ok()?;
    let db = Db::open_file(&path).ok()?;
    db.migrate(MIGRATIONS).ok()?;
    Some(db)
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// A history thumbnail as a pixmap.
pub fn load_thumb(home: &std::path::Path, id: &str) -> Option<Pixmap> {
    let p = store::thumb_path(home, USER, id).ok()?;
    editor::to_pixmap(image::open(p).ok()?.to_rgba8())
}

/// "2026-12-05 10:04", local time, from the stored UTC time.
pub fn when(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// What a shot shows: the window's title, Region or Whole screen.
pub fn describe(s: &Shot) -> String {
    if !s.source.is_empty() {
        return s.source.clone();
    }
    i18n::tn("plugin.screenshot.mode", if s.mode == "region" { "region" } else if s.mode == "window" { "window" } else { "full" }).to_string()
}

fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// A desktop notification through `notify-send`, when there is one.
fn announce(title: &str, body: &str, icon: Option<&std::path::Path>) {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("notify-send").is_file()));
    if !on_path {
        return;
    }
    let mut c = std::process::Command::new("notify-send");
    c.args(["-a", i18n::t("plugin.screenshot.meta.name")]);
    if let Some(i) = icon {
        c.arg("-i").arg(i);
    }
    // Waited for: a one-shot run quits right after.
    let _ = c.arg(title).arg(body).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
}

/// Windows on screen (sway, layout pixels), the topmost first: rectangle,
/// title, focused.
fn sway_windows() -> Vec<(R, String, bool)> {
    let Some(mut ipc) = lite_core::sway::Ipc::connect_to("[]") else { return Vec::new() };
    let mut v: Vec<(R, String, bool)> = ipc
        .windows()
        .into_iter()
        .filter(|w| w.visible && w.rect.2 > 0 && w.rect.3 > 0)
        .map(|w| ((w.rect.0 as f32, w.rect.1 as f32, w.rect.2 as f32, w.rect.3 as f32), if w.title.is_empty() { w.app_id } else { w.title }, w.focused))
        .collect();
    // Floating windows come last in sway's tree and are drawn on top.
    v.reverse();
    v
}

/// The layout's width in logical pixels (for the screen's scale).
fn layout_width() -> Option<u32> {
    let mut ipc = lite_core::sway::Ipc::connect_to("[]")?;
    let outs = ipc.outputs();
    let x0 = outs.iter().map(|o| o.1 .0).min()?;
    let x1 = outs.iter().map(|o| o.1 .0 + o.1 .2).max()?;
    Some((x1 - x0).max(1) as u32)
}

impl Shooter {
    fn db(&mut self) -> Option<&Db> {
        if self.db.is_none() {
            self.db = open_db();
        }
        self.db.as_ref()
    }

    fn compact(&self) -> bool {
        compact::is_compact(self.w)
    }

    fn load(&mut self) {
        let shots = self.db().and_then(|db| store::list(db, USER, store::HISTORY_CAP).ok()).unwrap_or_default();
        self.thumbs.retain(|id, _| shots.iter().any(|s| &s.id == id));
        self.shots = shots;
        if let Some(id) = self.ed.id().map(str::to_string) {
            let shown = self.ed.shot.as_ref().map(|e| e.updated_at.clone()).unwrap_or_default();
            match self.shots.iter().find(|s| s.id == id) {
                Some(s) if s.updated_at != shown && !self.ed.dirty => {
                    let s = s.clone();
                    self.ed.reload(s);
                }
                Some(_) => {}
                None => {
                    self.ed.close();
                    self.panes.close(Pane::Editor);
                    self.panes.settle();
                }
            }
        }
    }

    fn thumb(&mut self, i: usize) -> Option<&Pixmap> {
        let s = self.shots.get(i)?;
        let fresh = self.thumbs.get(&s.id).is_some_and(|(v, _)| *v == s.updated_at);
        if !fresh {
            let pm = load_thumb(&self.home, &s.id);
            self.thumbs.insert(s.id.clone(), (s.updated_at.clone(), pm));
        }
        self.thumbs.get(&self.shots[i].id).and_then(|(_, p)| p.as_ref())
    }

    // ---------- window ----------

    fn open_window(&mut self, cx: &mut Cx<Self>) {
        if self.win.is_some_and(|id| cx.exists(id)) {
            return;
        }
        let (w, h) = if self.w > 0.0 { (self.w as u32, self.h as u32) } else { (860, 560) };
        let id = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("plugin.screenshot.meta.name").to_string(), size: (w, h), min_size: (340, 360) });
        cx.set_window_controls(id, Some(BAR / 2.0));
        self.win = Some(id);
        self.oneshot = false;
    }

    fn cap_actions(&self) -> Vec<Action<'static, Hit>> {
        let off = !self.can_grab;
        vec![
            Action::icon(Hit::Full, icons::monitor, i18n::t("plugin.screenshot.capture.full")).keep().disabled(off),
            Action::icon(Hit::Region, icons::marquee, i18n::t("plugin.screenshot.capture.region")).keep().disabled(off),
            Action::icon(Hit::Window, icons::window, i18n::t("plugin.screenshot.capture.window")).keep().disabled(off),
            Action::icon(Hit::Delay, icons::history, i18n::t("plugin.screenshot.delay.label")).active(self.delay > 0).keep(),
        ]
    }

    fn ed_actions(&self) -> Vec<Action<'static, Hit>> {
        if !self.ed.is_open() || !self.shows(Pane::Editor) {
            return Vec::new();
        }
        vec![
            Action::icon(Hit::Copy, icons::copy, i18n::t("plugin.screenshot.action.copy")),
            Action::icon(Hit::Save, icons::save, i18n::t("plugin.screenshot.action.save")),
            Action::icon(Hit::Delete, icons::trash, i18n::t("plugin.screenshot.action.delete")),
        ]
    }

    fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        let compact = self.compact();
        let by = ((BAR - 32.0) / 2.0).round();
        (self.cap_bar.gap, self.cap_bar.icon_w, self.cap_bar.icon_size) = (2.0, 34.0, 18.0);
        (self.ed_bar.gap, self.ed_bar.icon_w, self.ed_bar.icon_size) = (2.0, 34.0, 18.0);
        self.panes.resize(self.w);
        let caps = self.cap_actions();
        let cap_w = caps.len() as f32 * 36.0;
        self.cap_bar.layout(&self.text, &caps, (chrome::INSET, by, cap_w, 32.0), compact);
        let left = chrome::INSET + cap_w + 12.0;
        let eds = self.ed_actions();
        self.ed_bar.layout(&self.text, &eds, (left, by, (self.w - 12.0 - left).max(0.0), 32.0), compact);
        let body = (0.0, BAR, self.w, (self.h - BAR).max(0.0));
        let stacked = self.panes.is_stacked();
        let lw = LIST_W.min(self.w * 0.45).round();
        let (list, ed) = if stacked { (body, body) } else { ((0.0, BAR, lw, body.3), (lw + 1.0, BAR, self.w - lw - 1.0, body.3)) };
        self.list = list;
        self.list_scroll.layout(self.shots.len() as f32 * ROW_H + 8.0, list.3);
        self.ed.layout(&self.text, ed, stacked);
        self.empty.layout(&self.text, i18n::t("plugin.screenshot.empty.body"), (list.2 - 40.0).max(120.0));
        if let Some((d, _)) = &mut self.dialog {
            d.layout(&self.text, self.w, self.h);
        }
    }

    fn row_rect(&self, i: usize) -> R {
        let l = self.list;
        (l.0 + 8.0, l.1 + 4.0 + i as f32 * ROW_H - self.list_scroll.offset(), l.2 - 16.0, ROW_H - 4.0)
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !inside(self.list, x, y) {
            return None;
        }
        let i = ((y - self.list.1 - 4.0 + self.list_scroll.offset()) / ROW_H).floor();
        (i >= 0.0 && (i as usize) < self.shots.len()).then_some(i as usize).filter(|&i| inside(self.row_rect(i), x, y))
    }

    fn shows(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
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
        for (r, k) in self.cap_bar.hits() {
            if inside(r, x, y) {
                return Some(k.unwrap_or(Hit::More));
            }
        }
        for (r, k) in self.ed_bar.hits() {
            if inside(r, x, y) {
                return Some(k.unwrap_or(Hit::EdMore));
            }
        }
        if self.shows(Pane::List) {
            if let Some(i) = self.row_at(x, y) {
                return Some(Hit::Row(i as u16));
            }
        }
        if self.shows(Pane::Editor) && self.ed.is_open() {
            return self.ed.part_at(x, y).map(Hit::Ed);
        }
        None
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Row(i) => Some(self.row_rect(i as usize)),
            Hit::Ed(Part::Canvas) => None,
            Hit::Ed(p) => self.ed.rect_of(p),
            Hit::DlgOk => self.dialog.as_ref().map(|d| d.0.ok_r),
            Hit::DlgCancel => self.dialog.as_ref().map(|d| d.0.cancel_r),
            Hit::More => self.cap_bar.area(),
            Hit::EdMore => self.ed_bar.area(),
            Hit::MoreRow(i) => self.cap_bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            Hit::EdMoreRow(i) => self.ed_bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            k => self.cap_bar.rect_of(k).or_else(|| self.ed_bar.rect_of(k)),
        }
    }

    fn mark(&self, cx: &mut Cx<Self>, r: R) {
        if let Some(id) = self.win {
            cx.mark_area(id, lite_ui::geom::inflate(r, 3.0));
        }
    }

    fn mark_all(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.win {
            cx.mark(id);
        }
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.mark_all(cx);
    }

    fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        self.toast.show(msg, error);
        self.mark_all(cx);
    }

    // ---------- shots ----------

    fn select(&mut self, cx: &mut Cx<Self>, id: &str) {
        self.flush_edit(cx);
        let Some(shot) = self.shots.iter().find(|s| s.id == id).cloned() else { return };
        self.ed.open(&self.home, USER, shot);
        self.panes.show(Pane::Editor);
        self.relayout(cx);
    }

    /// Writes the editor's changes now (before copy, save, switching shots).
    fn flush_edit(&mut self, cx: &mut Cx<Self>) {
        self.save_due = None;
        if !self.ed.dirty {
            return;
        }
        let Some(id) = self.ed.id().map(str::to_string) else { return };
        let (items, crop, home) = (self.ed.items.clone(), self.ed.crop, self.home.clone());
        let r = self.db().map(|db| store::set_edit(db, USER, &home, &id, &items, crop));
        match r {
            Some(Ok(s)) => {
                self.ed.dirty = false;
                self.ed.shot = Some(s.clone());
                self.thumbs.remove(&s.id);
                if let Some(x) = self.shots.iter_mut().find(|x| x.id == s.id) {
                    *x = s;
                }
                notify_widgets();
            }
            _ => self.toast(cx, i18n::t("plugin.screenshot.error.saveEdit").to_string(), true),
        }
        self.mark(cx, self.list);
    }

    fn copy_current(&mut self, cx: &mut Cx<Self>) {
        self.flush_edit(cx);
        let Some(shot) = self.ed.shot.clone() else { return };
        let r = store::render_png(&self.home, USER, &shot).map_err(|e| e.to_string()).and_then(|png| clipboard::copy_png(&png));
        match r {
            Ok(()) => self.toast(cx, i18n::t("plugin.screenshot.toast.copied").to_string(), false),
            Err(e) => {
                eprintln!("{APP}: {e}");
                self.toast(cx, i18n::t("plugin.screenshot.error.copy").to_string(), true)
            }
        }
    }

    fn save_current(&mut self, cx: &mut Cx<Self>) {
        self.flush_edit(cx);
        let Some(id) = self.ed.id().map(str::to_string) else { return };
        let home = self.home.clone();
        match self.db().map(|db| store::save(db, USER, &home, &id, None, None)) {
            Some(Ok((s, path, _))) => {
                let shown = store::home_relative(&home, &path).map(|p| format!("~/{p}")).unwrap_or_else(|| path.display().to_string());
                self.ed.shot = Some(s);
                self.load();
                self.toast(cx, i18n::tf("plugin.screenshot.toast.saved", &[("path", &shown)]), false);
                notify_widgets();
            }
            _ => self.toast(cx, i18n::t("plugin.screenshot.error.save").to_string(), true),
        }
    }

    fn ask_delete(&mut self, cx: &mut Cx<Self>, id: String) {
        let saved = self.shots.iter().any(|s| s.id == id && !s.saved_path.is_empty());
        let msg = i18n::t(if saved { "plugin.screenshot.confirm.deleteSaved" } else { "plugin.screenshot.confirm.delete" }).to_string();
        let mut d = Confirm::new(msg, i18n::t("plugin.screenshot.action.delete"), i18n::t("plugin.screenshot.action.cancel"), true);
        d.layout(&self.text, self.w, self.h);
        self.dialog = Some((d, Ask::Delete(id)));
        self.mark_all(cx);
    }

    fn delete(&mut self, cx: &mut Cx<Self>, id: &str) {
        let home = self.home.clone();
        match self.db().map(|db| store::delete(db, USER, &home, id, false)) {
            Some(Ok(_)) => {
                if self.ed.id() == Some(id) {
                    self.ed.close();
                    self.panes.close(Pane::Editor);
                    self.panes.settle();
                }
                self.load();
                notify_widgets();
            }
            _ => self.toast(cx, i18n::t("plugin.screenshot.error.delete").to_string(), true),
        }
        self.relayout(cx);
    }

    // ---------- capturing ----------

    /// Ends the run.
    fn quit(&mut self, cx: &mut Cx<Self>) {
        cx.quit();
    }

    /// Starts a capture: hides the window, counts the delay down, then grabs.
    fn start(&mut self, cx: &mut Cx<Self>, mode: Mode, delay: u32, quick: bool, by_assistant: bool, window: Option<String>) {
        if self.pending.is_some() || self.pick.is_some() {
            return;
        }
        if !grab::available() {
            self.can_grab = false;
            self.after_failure(cx, i18n::t("plugin.screenshot.error.unsupported"));
            return;
        }
        self.flush_edit(cx);
        self.menu = None;
        let mut settle = Duration::ZERO;
        if let Some(id) = self.win.take() {
            if cx.exists(id) {
                cx.destroy(id);
                self.reopen = true;
                settle = SETTLE;
            }
        }
        let wait = Duration::from_secs(delay as u64).max(settle);
        self.pending = Some(Pending { mode, due: Instant::now() + wait, quick, by_assistant, window });
        if delay > 0 {
            let spec = LayerSpec {
                layer: lite_ui::app::Layer::Overlay,
                namespace: "lite-screenshot-countdown",
                anchor: lite_ui::app::Anchor::Top,
                size: (120, 120),
                exclusive: -1,
                margin: (60, 0, 0, 0),
                keyboard: lite_ui::app::KeyboardInteractivity::Exclusive,
            };
            let id = cx.create(spec);
            self.countdown = Some((id, delay));
        }
    }

    fn cancel(&mut self, cx: &mut Cx<Self>) {
        self.pending = None;
        if let Some((id, _)) = self.countdown.take() {
            cx.destroy(id);
        }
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
        } else if self.win.is_none() && self.oneshot {
            self.quit(cx);
        }
    }

    fn after_failure(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let had_window = self.reopen || self.win.is_some();
        self.come_back(cx);
        if had_window {
            self.toast(cx, msg.to_string(), true);
        } else {
            announce(i18n::t("plugin.screenshot.error.capture"), msg, None);
        }
    }

    /// The delay is over: grab, then cut or pick.
    fn grab_now(&mut self, cx: &mut Cx<Self>) {
        let Some(p) = self.pending.take() else { return };
        let frame = match grab::grab(true, layout_width()) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("{APP}: {e}");
                self.after_failure(cx, i18n::t("plugin.screenshot.error.capture"));
                return;
            }
        };
        let named = p.mode == Mode::Focused || (p.mode == Mode::Window && p.window.is_some());
        match p.mode {
            Mode::Full => {
                let img = frame.rgba(None);
                self.finish(cx, img, &p, String::new());
            }
            _ if named => {
                let wins = sway_windows();
                let want = p.window.as_deref().map(str::to_lowercase);
                let found = match &want {
                    Some(n) => wins.iter().find(|w| w.1.to_lowercase().contains(n.as_str())),
                    None => wins.iter().find(|w| w.2),
                };
                match found {
                    Some((r, title, _)) => {
                        let img = frame.rgba(Some(frame.to_buffer(Rect::new(r.0 as i32, r.1 as i32, r.2 as u32, r.3 as u32))));
                        let title = title.clone();
                        self.finish(cx, img, &p, title);
                    }
                    None => {
                        let msg = match &p.window {
                            Some(n) => i18n::tf("plugin.screenshot.error.noWindow", &[("name", n)]),
                            None => i18n::t("plugin.screenshot.error.capture").to_string(),
                        };
                        self.after_failure(cx, &msg);
                    }
                }
            }
            _ => {
                let mode = if p.mode == Mode::Region { PickMode::Region } else { PickMode::Window };
                let wins = if mode == PickMode::Window { sway_windows().into_iter().map(|(r, t, _)| (r, t)).collect() } else { Vec::new() };
                let id = cx.create(LayerSpec::overlay("lite-screenshot-pick", 0));
                let output = lite_core::sway::Ipc::connect_to("[]").and_then(|mut i| i.focused_output()).map(|o| (o.0 as f32, o.1 as f32, o.2 as f32, o.3 as f32));
                self.pick = Some((id, Pick::new(mode, frame, wins, output), p));
            }
        }
    }

    fn picked(&mut self, cx: &mut Cx<Self>, r: Rect, title: String) {
        let Some((id, pick, p)) = self.pick.take() else { return };
        cx.destroy(id);
        let img = pick.frame.rgba(Some(pick.frame.to_buffer(r)));
        self.finish(cx, img, &p, title);
    }

    /// A picture was taken: into the history, then saved and copied (quick)
    /// or opened in the editor.
    fn finish(&mut self, cx: &mut Cx<Self>, img: Result<image::RgbaImage, String>, p: &Pending, source: String) {
        let img = match img {
            Ok(i) => i,
            Err(e) => {
                eprintln!("{APP}: {e}");
                return self.after_failure(cx, i18n::t("plugin.screenshot.error.capture"));
            }
        };
        let home = self.home.clone();
        let created = self.db().map(|db| store::create(db, USER, &home, &img, p.mode.key(), &source, p.by_assistant));
        let shot = match created {
            Some(Ok(s)) => s,
            _ => return self.after_failure(cx, i18n::t("plugin.screenshot.error.capture")),
        };
        if p.quick {
            let saved = self.db().and_then(|db| store::save(db, USER, &home, &shot.id, None, None).ok());
            let copied = store::encode_png(&img).ok().is_some_and(|png| clipboard::copy_png(&png).is_ok());
            let thumb = store::thumb_path(&home, USER, &shot.id).ok();
            let body = match &saved {
                Some((_, path, _)) => store::home_relative(&home, path).map(|r| format!("~/{r}")).unwrap_or_else(|| path.display().to_string()),
                None => i18n::t("plugin.screenshot.error.save").to_string(),
            };
            let title = if copied { format!("{} \u{00b7} {}", i18n::t("plugin.screenshot.toast.taken"), i18n::t("plugin.screenshot.toast.copied")) } else { i18n::t("plugin.screenshot.toast.taken").to_string() };
            self.load();
            notify_widgets();
            if self.reopen {
                self.come_back(cx);
                self.select(cx, &shot.id);
                self.toast(cx, title, false);
            } else {
                if self.win.is_none() {
                    announce(&title, &body, thumb.as_deref());
                }
                if self.oneshot && self.win.is_none() {
                    self.quit(cx);
                } else {
                    self.relayout(cx);
                }
            }
            return;
        }
        self.load();
        notify_widgets();
        self.reopen = false;
        self.open_window(cx);
        self.select(cx, &shot.id);
    }

    // ---------- commands ----------

    fn command(&mut self, cx: &mut Cx<Self>, line: &str) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let delay_arg = words.windows(2).find(|p| p[0] == "delay").and_then(|p| p[1].parse::<u32>().ok());
        match words.first().copied() {
            None | Some("show") | Some("open") => {
                self.open_window(cx);
                self.relayout(cx);
            }
            Some("refresh") => {
                self.load();
                self.relayout(cx);
            }
            Some("edit") => {
                self.load();
                self.open_window(cx);
                if let Some(id) = words.get(1) {
                    self.select(cx, id);
                }
                self.relayout(cx);
            }
            Some("ask") => {
                let mode = words.get(1).and_then(|m| Mode::parse(m)).unwrap_or(Mode::Full);
                let delay = words.get(2).and_then(|d| d.parse().ok()).filter(|d| DELAYS.contains(d)).unwrap_or(0);
                let window = (words.len() > 3).then(|| words[3..].join(" "));
                let mode = if mode == Mode::Window && window.is_none() { Mode::Focused } else { mode };
                self.open_window(cx);
                let (msg, ok) = match (&mode, &window) {
                    (Mode::Region, _) => (i18n::t("plugin.screenshot.confirm.region").to_string(), i18n::t("plugin.screenshot.capture.region")),
                    (Mode::Window, Some(n)) => (i18n::tf("plugin.screenshot.confirm.window", &[("name", n)]), i18n::t("plugin.screenshot.capture.window")),
                    (Mode::Focused, _) | (Mode::Window, None) => (i18n::t("plugin.screenshot.confirm.focused").to_string(), i18n::t("plugin.screenshot.capture.window")),
                    (Mode::Full, _) => (i18n::t("plugin.screenshot.confirm.full").to_string(), i18n::t("plugin.screenshot.capture.full")),
                };
                let d = Confirm::new(msg, ok, i18n::t("plugin.screenshot.action.cancel"), false);
                self.dialog = Some((d, Ask::Take { mode, delay, window }));
                self.relayout(cx);
            }
            Some(m) => {
                if let Some(mode) = Mode::parse(m) {
                    self.start(cx, mode, delay_arg.unwrap_or(0), true, false, None);
                }
            }
        }
    }

    // ---------- input ----------

    fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        app::trace_input(format_args!("acted {h:?}"));
        match h {
            Hit::Full => self.start(cx, Mode::Full, self.delay, false, false, None),
            Hit::Region => self.start(cx, Mode::Region, self.delay, false, false, None),
            Hit::Window => self.start(cx, Mode::Window, self.delay, false, false, None),
            Hit::Delay => {
                let anchor = self.rect_of(Hit::Delay).unwrap_or((x, y, 1.0, 1.0));
                let entries = DELAYS
                    .iter()
                    .map(|&d| {
                        let label = if d == 0 { i18n::t("plugin.screenshot.delay.off").to_string() } else { i18n::tf("plugin.screenshot.delay.seconds", &[("count", &d.to_string())]) };
                        Entry::Item(Item { checked: d == self.delay, icon: None, ..Item::new(MENU_DELAY + d, label, "ui/history") })
                    })
                    .collect();
                self.menu = Some((ContextMenu::open(&self.text, entries, anchor, (self.w, self.h)), MenuFor::Delay));
                self.mark_all(cx);
            }
            Hit::Copy => self.copy_current(cx),
            Hit::Save => self.save_current(cx),
            Hit::Delete => {
                if let Some(id) = self.ed.id().map(str::to_string) {
                    self.ask_delete(cx, id);
                }
            }
            Hit::More => {
                let acts = self.cap_actions();
                self.cap_bar.toggle_menu(&self.text, &acts, (self.w, self.h));
                self.mark_all(cx);
            }
            Hit::EdMore => {
                let acts = self.ed_actions();
                self.ed_bar.toggle_menu(&self.text, &acts, (self.w, self.h));
                self.mark_all(cx);
            }
            Hit::Row(i) => {
                if let Some(id) = self.shots.get(i as usize).map(|s| s.id.clone()) {
                    self.select(cx, &id);
                }
            }
            Hit::Ed(p) => self.editor_press(cx, p, x, y),
            Hit::DlgOk => {
                if let Some((_, ask)) = self.dialog.take() {
                    self.mark_all(cx);
                    match ask {
                        Ask::Delete(id) => self.delete(cx, &id),
                        Ask::Take { mode, delay, window } => self.start(cx, mode, delay, false, true, window),
                    }
                }
            }
            Hit::DlgCancel => {
                self.dialog = None;
                self.mark_all(cx);
            }
            Hit::MoreRow(_) | Hit::EdMoreRow(_) => {}
        }
    }

    fn editor_press(&mut self, cx: &mut Cx<Self>, p: Part, x: f32, y: f32) {
        let tools = self.ed.tools_area();
        match p {
            Part::Back => {
                self.flush_edit(cx);
                self.panes.back();
                self.relayout(cx);
            }
            Part::Tool(i) => {
                if let Some(d) = self.ed.finish_typing() {
                    self.done(cx, d);
                }
                self.ed.tool = shapes::TOOLS[i as usize];
                self.mark(cx, tools);
            }
            Part::Color(i) => {
                self.ed.color = i as usize;
                self.mark(cx, tools);
            }
            Part::Size(i) => {
                self.ed.size = i as usize;
                self.mark(cx, tools);
            }
            Part::Undo => {
                if self.ed.undo() {
                    self.edited(cx);
                }
            }
            Part::Redo => {
                if self.ed.redo() {
                    self.edited(cx);
                }
            }
            Part::Canvas => {
                let d = self.ed.press(x, y);
                self.done(cx, d);
            }
        }
    }

    fn done(&mut self, cx: &mut Cx<Self>, d: Done) {
        match d {
            Done::Nothing => {}
            Done::Area(r) => self.mark(cx, r),
            Done::Changed => self.edited(cx),
        }
    }

    fn edited(&mut self, cx: &mut Cx<Self>) {
        self.save_due = Some(Instant::now() + SAVE_AFTER);
        self.mark(cx, self.ed.area);
    }

    fn menu_click(&mut self, cx: &mut Cx<Self>, id: u32, for_: MenuFor) {
        match (for_, id) {
            (MenuFor::Delay, d) if d >= MENU_DELAY => {
                self.delay = d - MENU_DELAY;
                let _ = lite_core::paths::write_atomic(&prefs_path(), format!("delay={}\n", self.delay).as_bytes());
                self.relayout(cx);
            }
            (MenuFor::Row(i), MENU_EDIT | MENU_COPY | MENU_SAVE) => {
                if let Some(sid) = self.shots.get(i).map(|s| s.id.clone()) {
                    if self.ed.id() != Some(sid.as_str()) {
                        self.select(cx, &sid);
                    }
                    match id {
                        MENU_COPY => self.copy_current(cx),
                        MENU_SAVE => self.save_current(cx),
                        _ => {}
                    }
                }
            }
            (MenuFor::Row(i), MENU_DELETE) => {
                if let Some(sid) = self.shots.get(i).map(|s| s.id.clone()) {
                    self.ask_delete(cx, sid);
                }
            }
            _ => {}
        }
    }

    // ---------- painting ----------

    fn paint_window(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let caps = self.cap_actions();
        let fx = &self.fx;
        self.cap_bar.paint(cv, &mut self.text, &caps, |k| fx.get(k), fx.get(Hit::More));
        let eds = self.ed_actions();
        self.ed_bar.paint(cv, &mut self.text, &eds, |k| fx.get(k), fx.get(Hit::EdMore));
        fill_rect(cv, 0.0, BAR - 1.0, self.w, 1.0, th.color("control.separator"));
        let stacked = self.panes.is_stacked();
        let body = (0.0, BAR, self.w, (self.h - BAR).max(0.0));
        if stacked {
            match self.panes.frame(self.w) {
                PaneFrame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under);
                    panes::edge(cv, body, dx);
                    cv.shifted(dx, 0.0, |cv| self.paint_pane(cv, over));
                }
                PaneFrame::Still(p) => self.paint_pane(cv, p),
            }
        } else {
            self.paint_pane(cv, Pane::List);
            fill_rect(cv, self.list.0 + self.list.2, BAR, 1.0, body.3, th.color("control.separator"));
            self.paint_pane(cv, Pane::Editor);
        }
        if self.cap_bar.menu_open() {
            let fx = &self.fx;
            self.cap_bar.paint_menu(cv, &mut self.text, &caps, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        if self.ed_bar.menu_open() {
            let fx = &self.fx;
            self.ed_bar.paint_menu(cv, &mut self.text, &eds, |i| fx.get(Hit::EdMoreRow(i as u8)));
        }
        if let Some((m, _)) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        if let Some((d, _)) = &self.dialog {
            d.paint(cv, &mut self.text, (0.0, 0.0, self.w, self.h), [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)]);
        }
        let tr = self.toast.place(&self.text, self.w, self.h);
        if cv.visible(tr.0, tr.1, tr.2, tr.3) {
            self.toast.paint(cv, &mut self.text);
        }
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane) {
        match p {
            Pane::List => self.paint_list(cv),
            Pane::Editor => self.paint_editor(cv),
        }
    }

    fn paint_list(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let l = self.list;
        if self.shots.is_empty() {
            let body = if self.can_grab { i18n::t("plugin.screenshot.empty.body") } else { i18n::t("plugin.screenshot.empty.unsupported") };
            self.empty.paint(cv, &mut self.text, l, icons::crop, i18n::t("plugin.screenshot.empty.title"), body);
            return;
        }
        let sel = self.ed.id().map(str::to_string);
        let scroll = self.list_scroll.offset();
        let first = ((scroll - 4.0) / ROW_H).floor().max(0.0) as usize;
        let last = (((scroll + l.3) / ROW_H).ceil() as usize + 1).min(self.shots.len());
        let rows: Vec<(usize, R)> = (first..last).map(|i| (i, self.row_rect(i))).collect();
        let thumbs: Vec<Option<Pixmap>> = rows.iter().map(|(i, r)| if cv.visible(r.0, r.1, r.2, r.3) { self.thumb(*i).cloned() } else { None }).collect();
        let text = &mut self.text;
        let shots = &self.shots;
        let fx = &self.fx;
        clipped(cv, l, |cv| {
            for ((i, r), pm) in rows.iter().zip(thumbs) {
                let (i, r) = (*i, *r);
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let s = &shots[i];
                if sel.as_deref() == Some(s.id.as_str()) {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, th.color("control.row_selected"));
                } else {
                    lite_ui::widgets::highlight(cv, r, 10.0, 0.06, fx.get(Hit::Row(i as u16)));
                }
                let tr = (r.0 + 6.0, r.1 + 6.0, THUMB_W, r.3 - 12.0);
                fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, 6.0, th.color("control.button_secondary"));
                if let Some(pm) = pm {
                    let k = (tr.2 / pm.width() as f32).min(tr.3 / pm.height() as f32);
                    let (dw, dh) = ((pm.width() as f32 * k).round(), (pm.height() as f32 * k).round());
                    let dest = ((tr.0 + (tr.2 - dw) / 2.0).round(), (tr.1 + (tr.3 - dh) / 2.0).round(), dw, dh);
                    lite_ui::imageview::paint_scaled(cv, pm.as_ref(), dest, dest, lite_ui::imageview::Quality::Best);
                }
                let tx = tr.0 + tr.2 + 12.0;
                let tw = r.0 + r.2 - tx - 8.0;
                text.draw_fit(cv, &describe(s), tx, r.1 + 24.0, 13.5, Weight::Medium, fg, tw);
                text.draw_fit(cv, &when(&s.created_at), tx, r.1 + 42.0, 11.5, Weight::Regular, muted, tw);
                let (ow, oh) = s.output_size();
                let size = format!("{ow} \u{00d7} {oh}");
                if s.saved_path.is_empty() {
                    text.draw_fit(cv, &size, tx, r.1 + 59.0, 11.5, Weight::Regular, muted, tw);
                } else {
                    icon::draw(cv, "ui/check", tx + 6.0, r.1 + 55.0, 12.0, accent);
                    let label = format!("{} \u{00b7} {size}", i18n::t("plugin.screenshot.list.saved"));
                    text.draw_fit(cv, &label, tx + 16.0, r.1 + 59.0, 11.5, Weight::Regular, muted, tw - 16.0);
                }
            }
        });
        self.list_scroll.paint_bar(cv, l);
    }

    fn paint_editor(&mut self, cv: &mut Canvas) {
        let a = self.ed.area;
        if !self.ed.is_open() {
            let th = theme::current();
            if !self.panes.is_stacked() {
                icon::draw(cv, "ui/image", a.0 + a.2 / 2.0, a.1 + a.3 / 2.0 - 18.0, 40.0, fade(th.color("palette.muted"), 0.6));
                self.text.draw_center(cv, i18n::t("plugin.screenshot.editor.empty"), a.0 + a.2 / 2.0, a.1 + a.3 / 2.0 + 24.0, 13.5, Weight::Regular, th.color("palette.muted"));
            }
            return;
        }
        let fx = &self.fx;
        self.ed.paint(cv, &mut self.text, &|p| fx.get(Hit::Ed(p)));
    }

    fn paint_countdown(&mut self, cv: &mut Canvas, n: u32) {
        let th = theme::current();
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        lite_ui::canvas::fill_circle(cv, 60.0, 60.0, 52.0, fade(th.color("palette.panel"), 0.94));
        self.text.draw_center(cv, &n.to_string(), 60.0, 74.0, 42.0, Weight::Medium, th.color("palette.text"));
        let hint = i18n::t("plugin.screenshot.delay.cancel");
        self.text.draw_fit(cv, hint, 60.0 - (self.text.width(hint, 9.5, Weight::Regular).min(86.0)) / 2.0, 96.0, 9.5, Weight::Regular, th.color("palette.muted"), 86.0);
    }
}

/// The icons the window's bar uses, from the catalog.
mod icons {
    use lite_ui::icon;
    use lite_ui::tiny_skia::Color;
    use lite_ui::Canvas;

    macro_rules! named {
        ($($f:ident = $n:literal),* $(,)?) => {
            $(pub fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) { icon::draw(cv, $n, x, y, s, c); })*
        };
    }
    named!(monitor = "ui/monitor", marquee = "ui/marquee-rect", window = "ui/window", history = "ui/history", copy = "ui/copy", save = "ui/save", trash = "ui/trash", crop = "ui/crop");
}

impl App for Shooter {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if Some(id) == self.win {
            return self.paint_window(cv);
        }
        if let Some((cid, n)) = self.countdown {
            if cid == id {
                return self.paint_countdown(cv, n);
            }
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
            cx.mark(id);
        } else if let Some((pid, pick, _)) = &mut self.pick {
            if *pid == id {
                pick.w = w as f32;
                pick.h = h as f32;
                cx.mark(id);
            }
        }
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        if Some(id) == self.win {
            self.flush_edit(cx);
            cx.quit();
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if self.countdown.is_some_and(|(cid, _)| cid == id) {
            if let Pointer::Release { .. } = ev {
                self.cancel(cx);
            }
            return;
        }
        if let Some((pid, pick, _)) = &mut self.pick {
            if *pid == id {
                let pid = *pid;
                let e = match ev {
                    Pointer::Enter { x, y } | Pointer::Motion { x, y } => pick.motion(x, y),
                    Pointer::Press { button: BTN_LEFT, x, y } => pick.press(x, y),
                    Pointer::Release { button: BTN_LEFT, x, y } => pick.release(x, y),
                    Pointer::Release { button: BTN_RIGHT, .. } => PickEvent::Cancel,
                    _ => PickEvent::None,
                };
                match e {
                    PickEvent::Repaint(r) => cx.mark_area(pid, r),
                    PickEvent::Take(r, t) => self.picked(cx, r, t),
                    PickEvent::Cancel => self.cancel(cx),
                    PickEvent::None => {}
                }
                return;
            }
        }
        if Some(id) != self.win {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.ed.dragging() {
                    let d = self.ed.motion(x, y);
                    return self.done(cx, d);
                }
                if let Some((m, _)) = &mut self.menu {
                    if m.pointer(&self.text, x, y) {
                        let a = m.area();
                        self.mark(cx, a);
                    }
                    return;
                }
                let h = if self.cap_bar.menu_open() {
                    self.cap_bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8))
                } else if self.ed_bar.menu_open() {
                    self.ed_bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::EdMoreRow(i as u8))
                } else {
                    self.hit_at(x, y)
                };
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
                let over_list = cx.pointer().is_some_and(|(_, x, y)| inside(self.list, x, y));
                if self.shows(Pane::List) && over_list && self.list_scroll.by(dy) {
                    self.mark(cx, self.list);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some((m, f)) = &mut self.menu {
                    let f = *f;
                    match m.click(&self.text, x, y) {
                        Click::Item(id) => {
                            self.menu = None;
                            self.mark_all(cx);
                            self.menu_click(cx, id, f);
                        }
                        Click::Inside => {}
                        Click::Outside => {
                            self.menu = None;
                            self.mark_all(cx);
                        }
                    }
                    return;
                }
                for bar in 0..2 {
                    let open = if bar == 0 { self.cap_bar.menu_open() } else { self.ed_bar.menu_open() };
                    if !open {
                        continue;
                    }
                    let acts = if bar == 0 { self.cap_actions() } else { self.ed_actions() };
                    let tb = if bar == 0 { &mut self.cap_bar } else { &mut self.ed_bar };
                    let pick = tb.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| tb.menu_action(&acts, i));
                    tb.close_menu();
                    self.mark_all(cx);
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
            Pointer::Release { button: BTN_LEFT, .. } => {
                if self.ed.dragging() {
                    let d = self.ed.release();
                    self.done(cx, d);
                }
            }
            Pointer::Release { button: BTN_RIGHT, x, y } => {
                if let Some(Hit::Row(i)) = self.hit_at(x, y) {
                    let entries = vec![
                        Entry::Item(Item::new(MENU_EDIT, i18n::t("plugin.screenshot.action.edit"), "ui/pencil")),
                        Entry::Item(Item::new(MENU_COPY, i18n::t("plugin.screenshot.action.copy"), "ui/copy")),
                        Entry::Item(Item::new(MENU_SAVE, i18n::t("plugin.screenshot.action.save"), "ui/save")),
                        Entry::Separator,
                        Entry::Item(Item { danger: true, ..Item::new(MENU_DELETE, i18n::t("plugin.screenshot.action.delete"), "ui/trash") }),
                    ];
                    self.menu = Some((ContextMenu::at(&self.text, entries, x, y, (self.w, self.h)), MenuFor::Row(i as usize)));
                    self.mark_all(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        // The overlay and the countdown take the keyboard while they show.
        if self.pick.is_some() {
            match key.code {
                code::ESC => self.cancel(cx),
                code::ENTER => {
                    let take = self.pick.as_ref().map(|(_, p, _)| p.take());
                    if let Some(PickEvent::Take(r, t)) = take {
                        self.picked(cx, r, t);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.countdown.is_some() {
            if key.code == code::ESC {
                self.cancel(cx);
            }
            return;
        }
        if self.dialog.is_some() {
            match key.code {
                code::ESC => self.press(cx, Hit::DlgCancel, 0.0, 0.0),
                code::ENTER => self.press(cx, Hit::DlgOk, 0.0, 0.0),
                _ => {}
            }
            return;
        }
        if let Some((_, f)) = &mut self.ed.typing {
            match key.code {
                code::ESC => {
                    self.ed.cancel_typing();
                    self.mark(cx, self.ed.canvas);
                }
                code::ENTER => {
                    if let Some(d) = self.ed.finish_typing() {
                        self.done(cx, d);
                    }
                }
                _ => {
                    f.key(key);
                    self.mark(cx, self.ed.canvas);
                }
            }
            return;
        }
        if key.code == code::ESC {
            if self.menu.take().is_some() || self.cap_bar.close_menu().is_some() || self.ed_bar.close_menu().is_some() {
                self.mark_all(cx);
            } else if self.panes.is_stacked() && self.panes.top() == Pane::Editor {
                self.editor_press(cx, Part::Back, 0.0, 0.0);
            }
            return;
        }
        if key.ctrl {
            match (key.letter, key.shift) {
                (Some('z'), false) => self.editor_press(cx, Part::Undo, 0.0, 0.0),
                (Some('z'), true) | (Some('y'), _) => self.editor_press(cx, Part::Redo, 0.0, 0.0),
                (Some('c'), _) => self.copy_current(cx),
                (Some('s'), _) => self.save_current(cx),
                _ => {}
            }
            return;
        }
        if key.code == code::DELETE {
            if let Some(id) = self.ed.id().map(str::to_string) {
                self.ask_delete(cx, id);
            }
        }
    }

    fn key_repeat(&self) -> bool {
        self.ed.typing.is_some()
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
        if self.panes.running() {
            self.panes.tick();
            self.mark_all(cx);
        }
        if self.toast.expire(now) {
            self.mark_all(cx);
        }
        if self.save_due.is_some_and(|t| now >= t) {
            self.flush_edit(cx);
        }
        let Some(due) = self.pending.as_ref().map(|p| p.due) else { return };
        let left = due.saturating_duration_since(now);
        match self.countdown {
            Some((id, _)) if left.is_zero() => {
                // Off the screen first, then the grab once the compositor redrew.
                self.countdown = None;
                cx.destroy(id);
                if let Some(p) = &mut self.pending {
                    p.due = now + Duration::from_millis(120);
                }
            }
            Some((id, n)) => {
                let secs = left.as_secs_f32().ceil() as u32;
                if secs != n {
                    self.countdown = Some((id, secs));
                    cx.mark(id);
                }
            }
            None if left.is_zero() => self.grab_now(cx),
            None => {}
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.panes.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Duration> = None;
        let mut take = |d: Duration| {
            let d = d + Duration::from_millis(2);
            next = Some(next.map_or(d, |n| n.min(d)));
        };
        if let Some(p) = &self.pending {
            // Every second for the countdown, or the grab itself.
            let left = p.due.saturating_duration_since(now);
            let frac = Duration::from_nanos((left.as_nanos() % 1_000_000_000) as u64);
            take(if self.countdown.is_some() && !frac.is_zero() { frac } else { left });
        }
        if let Some(t) = self.save_due {
            take(t.saturating_duration_since(now));
        }
        if let Some(t) = self.toast.deadline() {
            take(t.saturating_duration_since(now));
        }
        next
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        let mut acts = self.cap_actions();
        acts.extend(self.ed_actions());
        chrome::numbered(chrome::from_actions(&acts))
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        let mut acts = self.cap_actions();
        acts.extend(self.ed_actions());
        if let Some(h) = chrome::pick(chrome::from_actions(&acts), n) {
            self.press(cx, h, 0.0, 0.0);
        }
    }
}

fn main() {
    let first = std::env::args().nth(1);
    // `lite-screenshot --mcp`: the MCP server on stdin/stdout, no window.
    if first.as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if first.as_deref() == Some("--widgets") {
        return widget::run();
    }
    // Everything after the program name is one command (`full delay 3`),
    // handed to a running copy when there is one.
    let line = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let msg = if line.is_empty() { "show".to_string() } else { line };
    if app::send(APP, &msg) {
        return;
    }
    let oneshot = msg.split_whitespace().next().and_then(Mode::parse).is_some();
    app::run(APP, move |cx: &mut Cx<Shooter>| {
        let mut s = Shooter {
            win: None,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            home: home(),
            db: None,
            shots: Vec::new(),
            thumbs: HashMap::new(),
            ed: Editor::default(),
            panes: PaneStack::new(&[Pane::List, Pane::Editor]),
            cap_bar: Toolbar::new(Align::Start),
            ed_bar: Toolbar::new(Align::End),
            list: (0.0, 0.0, 0.0, 0.0),
            list_scroll: Scroll::default(),
            fx: Fades::default(),
            fx_running: false,
            delay: load_delay(),
            menu: None,
            dialog: None,
            toast: Toast::default(),
            empty: Empty::default(),
            pending: None,
            countdown: None,
            pick: None,
            reopen: false,
            save_due: None,
            can_grab: grab::available(),
            oneshot,
        };
        s.load();
        s.command(cx, &msg);
        s
    });
}
