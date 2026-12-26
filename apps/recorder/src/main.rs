//! lite-recorder: voice memos with a live waveform, a player, trimming,
//! export and searchable transcripts (LiteAura's `recorder` plugin).
//!
//! The microphone comes from lite-audio's capture (the voice bar's), the
//! audio is FLAC written while recording (`lite-recorder-core::flac`,
//! synced every second), playback is lite-audio's player engine. The
//! library (titles, tags, transcripts, peaks) is LiteAura's SQLite table.
//!
//! Commands (also the messages a running window takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `record` | the window, recording at once (the widget's button) |
//! | `stop`, `pause` | stop and save, pause or resume |
//! | `arm [title]` | the recorder ready, with the title, waiting for the user |
//! | `open <id>` | that recording in the player |
//! | `refresh` | read the library again |

mod mcp;
mod rec;
mod widget;

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_audio::player::{Engine, Event as PlayerEvent, Item as PlayItem, State as PlayState};
use lite_compat::Db;
use lite_recorder_core::store::{self, ListQuery, Recording};
use lite_recorder_core::{media, ops, transcribe, transcript, whisper, MIGRATIONS};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::button::{Button, ButtonKind, IconButton, KEY, PILL_H, ROUND};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::chrome::{self, MenuEntry, Spot, Title};
use lite_ui::color::fade;
use lite_ui::compact::Action;
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::feedback::{Empty, Toast};
use lite_ui::field::search_bar;
use lite_ui::field::TextField;
use lite_ui::head::{self, Content, Head, HeadAction, Kind};
use lite_ui::keys::{code, Key};
use lite_ui::media as cards;
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::panes::{self, Frame as PaneFrame, PaneStack};
use lite_ui::parts::{self, ROW_PAD, SIDE_PAD};
use lite_ui::scroll::Scroll;
use lite_ui::text::baseline;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{i18n, inside, theme, waveform, Canvas, Text, Weight, R};
use serde_json::Value;

use rec::Session;

pub const APP: &str = "lite-recorder";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
/// The app's own tint: the red of its button, quiet.
const OWN: Tint = Tint::new(15.0, 0.05);
const ROW_H: f32 = parts::ROW_TWO;
const SEARCH_H: f32 = 40.0;
/// From the edges of the column to the search, and the space under it.
const SEARCH_X: f32 = 16.0;
const SEARCH_GAP: f32 = 10.0;
const WAVE_H: f32 = 96.0;
/// The least height of the head, wide and in a low or narrow window.
const HEAD_H: f32 = 300.0;
const HEAD_LOW: f32 = 230.0;
/// A line of the transcript, and where its text begins after the time.
const LINE: f32 = 22.0;
const TIME_W: f32 = 56.0;
/// The live view shows the last 8 seconds.
const LIVE_SECONDS: usize = 8;
/// How often the window looks at the recording or the player.
const LIVE_EVERY: Duration = Duration::from_millis(100);
const PLAY_EVERY: Duration = Duration::from_millis(200);
/// The row is touched this often while recording, so a recovery after a
/// crash does not close a recording still running.
const TOUCH_EVERY: Duration = Duration::from_secs(5);

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn db_path() -> PathBuf {
    lite_core::paths::data_dir("recorder").join("recorder.db")
}

pub fn open_db() -> Option<Db> {
    let path = db_path();
    std::fs::create_dir_all(path.parent()?).ok()?;
    let db = Db::open_file(&path).ok()?;
    db.migrate(MIGRATIONS).ok()?;
    Some(db)
}

/// The file the widget reads for the live state: `state elapsed at_ms title`.
pub fn live_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("lite/recorder.live"))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// "2026-12-05 14:03", local.
pub fn when(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn size_label(bytes: i64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / 1048576.0)
    } else {
        format!("{} KB", (bytes + 1023) / 1024)
    }
}

/// Peaks stored as `{ rate, min, max }`.
fn parse_peaks(s: &str) -> (Vec<i8>, Vec<i8>) {
    let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
    let arr = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().map(|x| x.as_i64().unwrap_or(0).clamp(-127, 127) as i8).collect()).unwrap_or_default();
    (arr("min"), arr("max"))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    New,
    Rename,
    Tags,
    Trim,
    Transcribe,
    Export,
    Delete,
    More,
    MoreRow(u8),
    Search,
    SearchClear,
    Row(u16),
    Back,
    RecBtn,
    PauseBtn,
    DiscardBtn,
    Play,
    Back10,
    Fwd10,
    Wave,
    TrimKeep,
    TrimCancel,
    Segment(u16),
    DlgOk,
    DlgCancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Detail,
}

enum Ask {
    Delete(String),
    Discard,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptFor {
    Rename,
    Tags,
}

/// What a worker thread finished.
enum Done {
    Saved(Result<Recording, String>),
    Trimmed(Result<Recording, String>),
    Exported(Result<String, String>),
    Transcribed(Result<(), String>),
}

/// Where the parts under the head are, from the top of the page.
#[derive(Clone, Copy, Default)]
struct Lay {
    x: f32,
    w: f32,
    wave: R,
    /// The title over the transcript.
    title: f32,
    lines: f32,
    height: f32,
}

/// The player's view of the selected recording.
#[derive(Default)]
struct Shown {
    rec: Option<Recording>,
    min: Vec<i8>,
    max: Vec<i8>,
    /// Segments: start and text.
    segs: Vec<(f64, String)>,
    /// Wrapped segment lines: (segment, line text).
    lines: Vec<(usize, String)>,
}

struct Recorder {
    win: Id,
    w: f32,
    h: f32,
    text: Text,
    home: PathBuf,
    db: Db,
    rows: Vec<store::Hit>,
    shown: Shown,
    /// The detail shows the recorder (else the selected recording).
    on_recorder: bool,
    panes: PaneStack<Pane>,
    top: Top<Hit>,
    /// The top stands on a bar: the page under it is scrolled.
    barred: bool,
    head: Head,
    /// What the head's buttons do.
    head_hits: Vec<Hit>,
    /// The head was laid out with the pause button.
    head_playing: bool,
    lay: Lay,
    list: R,
    detail: R,
    list_scroll: Scroll,
    /// One of the scrolls was on its way at the last tick.
    gliding: bool,
    detail_scroll: Scroll,
    search: TextField,
    parts: Vec<(R, Hit)>,
    fx: Fades<Hit>,
    fx_running: bool,
    session: Option<(Session, Recording)>,
    live_heights: Vec<f32>,
    armed: Option<String>,
    status: String,
    player: Option<Engine>,
    play_state: PlayState,
    position: f64,
    seek_drag: bool,
    trim: Option<(f32, f32)>,
    trim_drag: Option<u8>,
    prompt: Option<(Prompt, PromptFor)>,
    dialog: Option<(Confirm, Ask)>,
    menu: Option<ContextMenu>,
    menu_for: Option<usize>,
    toast: Toast,
    empty: Empty,
    jobs: (Sender<Done>, Receiver<Done>),
    running: usize,
    last_touch: Instant,
    next_live: Instant,
}

const MENU_OPEN: u32 = 1;
const MENU_RENAME: u32 = 2;
const MENU_TRANSCRIBE: u32 = 3;
const MENU_DELETE: u32 = 4;
const MENU_EXPORT: u32 = 100;

impl Recorder {
    fn selected(&self) -> Option<&Recording> {
        if self.on_recorder {
            None
        } else {
            self.shown.rec.as_ref()
        }
    }

    fn recording(&self) -> bool {
        self.session.is_some()
    }

    fn load(&mut self) {
        let q = self.search.text().trim().to_string();
        let query = ListQuery { q: (!q.is_empty()).then_some(q), tag: None, day: None, limit: Some(500) };
        match store::list(&self.db, USER, &query) {
            Ok(rows) => self.rows = rows,
            Err(e) => eprintln!("{APP}: {e}"),
        }
        if let Some(id) = self.shown.rec.as_ref().map(|r| r.id.clone()) {
            match store::get(&self.db, USER, &id) {
                Ok(Some(r)) => self.show_rec(r),
                _ => {
                    self.shown = Shown::default();
                    self.on_recorder = true;
                }
            }
        }
    }

    fn show_rec(&mut self, r: Recording) {
        let (min, max) = parse_peaks(&r.peaks);
        let segs = transcript::segments(&r.word_list()).into_iter().map(|s| (s.start, s.text)).collect();
        self.shown = Shown { rec: Some(r), min, max, segs, lines: Vec::new() };
        self.wrap_transcript();
    }

    fn wrap_transcript(&mut self) {
        let w = (self.detail.2 - 2.0 * parts::page_pad(self.detail.2) - TIME_W).clamp(80.0, 720.0);
        let mut out = Vec::new();
        let mut spans = Vec::new();
        for (i, (_, t)) in self.shown.segs.iter().enumerate() {
            self.text.wrap(t, 14.0, Weight::Regular, w, &mut spans);
            for &(a, b) in &spans {
                out.push((i, t.get(a..b).unwrap_or("").to_string()));
            }
        }
        self.shown.lines = out;
    }

    // ---------- layout ----------

    /// What the open recording can do. The first ones are in its head too.
    fn actions(&self) -> Vec<Action<'static, Hit>> {
        let act = |h, icon, name| Action::named(h, icon, i18n::t(name));
        let mut v = vec![act(Hit::New, "ui/mic", "plugin.recorder.action.new")];
        if let Some(r) = self.selected() {
            let ready = r.state == "ready";
            v.extend([
                act(Hit::Trim, "ui/scissors", "plugin.recorder.action.trim").disabled(!ready).active(self.trim.is_some()),
                act(Hit::Transcribe, "ui/subtitles", "plugin.recorder.action.transcribe").disabled(!ready || r.transcript_state == "running"),
                act(Hit::Export, "ui/download", "plugin.recorder.action.export").disabled(!ready),
                act(Hit::Rename, "ui/pencil", "plugin.recorder.action.rename"),
                act(Hit::Tags, "ui/flag", "plugin.recorder.action.tags").disabled(!ready),
                act(Hit::Delete, "ui/trash", "plugin.recorder.action.delete").kind(ButtonKind::Danger),
            ]);
        }
        v
    }

    /// What the top has: a new recording, and under More what the open one can do.
    fn fill(&self) -> Fill<'static, Hit> {
        let covers = self.panes.is_stacked() && self.panes.top() == Pane::Detail;
        let actions = if self.shows(Pane::Detail) { self.actions().into_iter().skip(1).map(Action::in_menu).collect() } else { Vec::new() };
        // The recorder's page has the button itself.
        let new = (!self.on_recorder || !self.shows(Pane::Detail)).then(|| (Hit::New, "ui/mic", i18n::t("plugin.recorder.action.new")));
        Fill { back: covers.then(|| (Hit::Back, i18n::t("recorder.back"))), actions, new, ..Fill::default() }
    }

    fn shows(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        self.panes.resize(self.w);
        let fill = self.fill();
        self.top.layout(&self.text, self.w, &fill);
        let all = (0.0, 0.0, self.w, self.h);
        let side = parts::SIDE_W;
        (self.list, self.detail) = if self.panes.is_stacked() { (all, all) } else { ((0.0, 0.0, side, self.h), (side, 0.0, self.w - side, self.h)) };
        self.list_scroll.layout(self.rows.len() as f32 * ROW_H + 12.0, self.rows_r().3);
        self.wrap_transcript();
        self.lay_detail();
        self.detail_scroll.layout(self.lay.height, self.detail.3);
        self.parts = self.detail_parts();
        self.barred = self.is_barred();
        if let Some((d, _)) = &mut self.dialog {
            d.layout(&self.text, self.w, self.h);
        }
        if let Some((p, _)) = &mut self.prompt {
            p.layout(&self.text, self.w, self.h);
        }
    }

    /// The head of the page and, under it, the waveform and the transcript.
    fn lay_detail(&mut self) {
        let d = self.detail;
        let least = if self.h < 620.0 || d.2 <= chrome::NARROW { HEAD_LOW } else { HEAD_H };
        let mut head = std::mem::take(&mut self.head);
        head.x = d.0;
        self.head_playing = self.playing();
        if self.on_recorder {
            let clock = self.clock();
            let status = self.status_line();
            let sub = match &self.session {
                Some((_, r)) => r.title.clone(),
                None if self.rows.is_empty() && self.search.is_empty() => i18n::t("plugin.recorder.empty.noneBody").to_string(),
                None => String::new(),
            };
            self.head_hits.clear();
            head.layout(&self.text, d.2, &Content { kind: Kind::Plain, eyebrow: &status, figure: (&clock, ""), sub: &sub, extra: 20.0 + KEY, min_height: least, ..Content::default() });
        } else if let Some(r) = &self.shown.rec {
            let mut sub = format!("{} · {}", transcript::clock(r.duration), size_label(r.size));
            if !r.tags.is_empty() {
                sub = format!("{sub} · {}", r.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
            }
            let t = |k| i18n::t(k).to_string();
            let play = if self.head_playing { ("ui/pause", "plugin.recorder.action.pausePlay") } else { ("ui/play", "plugin.recorder.action.play") };
            let mut actions = vec![
                HeadAction::Key(play.0, t(play.1)),
                HeadAction::Round("ui/rotate-left", t("plugin.recorder.action.back"), false),
                HeadAction::Round("ui/rotate-right", t("plugin.recorder.action.forward"), false),
            ];
            self.head_hits = vec![Hit::Play, Hit::Back10, Hit::Fwd10];
            if r.state == "ready" {
                actions.push(HeadAction::Round("ui/scissors", t("plugin.recorder.action.trim"), self.trim.is_some()));
                actions.push(HeadAction::Round("ui/subtitles", t("plugin.recorder.action.transcribe"), r.transcript_state == "running"));
                actions.push(HeadAction::Round("ui/download", t("plugin.recorder.action.export"), false));
                self.head_hits.extend([Hit::Trim, Hit::Transcribe, Hit::Export]);
            }
            head.layout(&self.text, d.2, &Content { kind: Kind::Plain, eyebrow: &when(&r.created_at), title: &r.title, sub: &sub, actions, min_height: least, ..Content::default() });
        }
        let pad = parts::page_pad(d.2);
        let (x, w) = (d.0 + pad, (d.2 - 2.0 * pad).max(1.0));
        let wave = (x, head.h + 10.0, w, WAVE_H);
        // Under the waveform the time, or what is kept and its buttons.
        let title = wave.1 + WAVE_H + if self.trim.is_some() { 34.0 + PILL_H + 40.0 } else { 62.0 };
        let lines = title + 14.0;
        let n = self.shown.lines.len() as f32;
        let height = if self.on_recorder { wave.1 + WAVE_H + 50.0 } else { lines + n * theme::line(LINE) + self.shown.segs.len() as f32 * 6.0 + 30.0 };
        self.lay = Lay { x, w, wave, title, lines, height };
        self.head = head;
    }

    fn playing(&self) -> bool {
        matches!(self.play_state, PlayState::Playing | PlayState::Loading)
    }

    /// The recorder's clock: "0:12.3".
    fn clock(&self) -> String {
        let elapsed = self.session.as_ref().map(|(s, _)| s.snapshot().elapsed).unwrap_or(0.0);
        format!("{}.{}", transcript::clock(elapsed), ((elapsed * 10.0).floor() as u64) % 10)
    }

    /// What the recorder does now, over its clock.
    fn status_line(&self) -> String {
        match (&self.armed, &self.session) {
            _ if !self.status.is_empty() => self.status.clone(),
            (_, Some((s, _))) if s.paused() => i18n::t("plugin.recorder.widget.paused").to_string(),
            (_, Some(_)) => i18n::t("plugin.recorder.state.recording").to_string(),
            (Some(t), None) => i18n::tf("plugin.recorder.status.armed", &[("title", t)]),
            _ => i18n::t("plugin.recorder.action.new").to_string(),
        }
    }

    /// Whether the page that shows is scrolled under the top.
    fn is_barred(&self) -> bool {
        self.shows(Pane::Detail) && top::scrolled(self.detail_scroll.offset())
    }

    /// Paints the page again after a scroll, and the top when its bar comes or goes.
    fn mark_detail(&mut self, cx: &mut Cx<Self>) {
        self.mark(cx, self.detail);
        let bar = self.is_barred();
        if std::mem::replace(&mut self.barred, bar) != bar {
            self.mark(cx, (0.0, 0.0, self.w, top::H));
        }
    }

    /// The page that shows went up or down: moves its pixels, and the places of what is on it.
    fn detail_moved(&mut self, cx: &mut Cx<Self>) {
        self.parts = self.detail_parts();
        if self.is_barred() != self.barred {
            self.mark_detail(cx);
        } else {
            cx.mark_scroll(self.win, self.detail, &self.detail_scroll);
        }
    }

    fn search_r(&self) -> R {
        (self.list.0 + SEARCH_X, self.list.1 + parts::SIDE_TOP, self.list.2 - 2.0 * SEARCH_X, SEARCH_H)
    }

    fn rows_r(&self) -> R {
        let top = self.list.1 + parts::SIDE_TOP + SEARCH_H + SEARCH_GAP;
        (self.list.0, top, self.list.2, (self.list.1 + self.list.3 - top).max(0.0))
    }

    fn row_rect(&self, i: usize) -> R {
        let l = self.rows_r();
        (l.0 + SIDE_PAD, l.1 + i as f32 * ROW_H - self.list_scroll.offset(), l.2 - 2.0 * SIDE_PAD, ROW_H)
    }

    /// The page's buttons, waveform and transcript lines, where they are now.
    fn detail_parts(&self) -> Vec<(R, Hit)> {
        let off = self.detail_scroll.offset();
        let l = &self.lay;
        let mut v = Vec::new();
        if self.on_recorder {
            let (x, y) = (self.head.extra.0, self.head.extra.1 + 20.0 - off);
            v.push(((x, y, KEY, KEY), Hit::RecBtn));
            if self.recording() {
                let ry = y + (KEY - ROUND) / 2.0;
                v.push(((x + KEY + 8.0, ry, ROUND, ROUND), Hit::PauseBtn));
                v.push(((x + KEY + 8.0 + ROUND + 8.0, ry, ROUND, ROUND), Hit::DiscardBtn));
            }
            return v;
        }
        v.extend(self.head.actions.iter().zip(&self.head_hits).map(|(r, h)| ((r.0, r.1 - off, r.2, r.3), *h)));
        let wave = (l.wave.0, l.wave.1 - off, l.wave.2, l.wave.3);
        v.push((wave, Hit::Wave));
        if self.trim.is_some() {
            let by = wave.1 + WAVE_H + 34.0;
            let kw = Button::new(i18n::t("plugin.recorder.action.applyTrim"), ButtonKind::Primary).width(&self.text);
            let cw = Button::new(i18n::t("plugin.recorder.action.cancel"), ButtonKind::Secondary).width(&self.text);
            v.push(((l.x, by, kw, PILL_H), Hit::TrimKeep));
            v.push(((l.x + kw + 8.0, by, cw, PILL_H), Hit::TrimCancel));
        }
        let mut y = l.lines - off;
        let mut last = usize::MAX;
        for (seg, _) in &self.shown.lines {
            if *seg != last {
                y += 6.0;
                last = *seg;
                v.push(((l.x - ROW_PAD, y, l.w + 2.0 * ROW_PAD, theme::line(LINE)), Hit::Segment(*seg as u16)));
            }
            y += theme::line(LINE);
        }
        v
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let modal = self.dialog.as_ref().map(|d| (d.0.ok_r, d.0.cancel_r)).or_else(|| self.prompt.as_ref().map(|p| (p.0.ok_r, p.0.cancel_r)));
        if let Some((ok, cancel)) = modal {
            return if inside(ok, x, y) {
                Some(Hit::DlgOk)
            } else if inside(cancel, x, y) {
                Some(Hit::DlgCancel)
            } else {
                None
            };
        }
        if self.top.bar.menu_open() {
            return None;
        }
        for (r, k) in self.top.hits() {
            if inside(r, x, y) {
                return Some(k.unwrap_or(Hit::More));
            }
        }
        if self.shows(Pane::List) && inside(self.list, x, y) {
            let sr = self.search_r();
            if inside(sr, x, y) {
                let parts = lite_ui::field::search_parts(sr, !self.search.is_empty());
                if parts.clear.is_some_and(|c| inside(c, x, y)) {
                    return Some(Hit::SearchClear);
                }
                return Some(Hit::Search);
            }
            let rr = self.rows_r();
            if inside(rr, x, y) {
                let i = ((y - rr.1 + self.list_scroll.offset()) / ROW_H).floor();
                if i >= 0.0 && (i as usize) < self.rows.len() && inside(self.row_rect(i as usize), x, y) {
                    return Some(Hit::Row(i as u16));
                }
            }
            return None;
        }
        if self.shows(Pane::Detail) && inside(self.detail, x, y) && !(self.barred && y < top::H) {
            return self.parts.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h);
        }
        None
    }

    fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Row(i) => Some(self.row_rect(i as usize)),
            Hit::Search | Hit::SearchClear => Some(self.search_r()),
            Hit::DlgOk => self.dialog.as_ref().map(|d| d.0.ok_r).or_else(|| self.prompt.as_ref().map(|p| p.0.ok_r)),
            Hit::DlgCancel => self.dialog.as_ref().map(|d| d.0.cancel_r).or_else(|| self.prompt.as_ref().map(|p| p.0.cancel_r)),
            Hit::More => self.top.bar.area(),
            Hit::MoreRow(i) => self.top.bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            Hit::Wave => None,
            k => self.parts.iter().find(|(_, x)| *x == k).map(|(r, _)| *r).or_else(|| self.top.rect_of(k)),
        }
    }

    fn mark(&self, cx: &mut Cx<Self>, r: R) {
        cx.mark_area(self.win, lite_ui::geom::inflate(r, 4.0));
    }

    fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        cx.mark(self.win);
    }

    fn toast(&mut self, cx: &mut Cx<Self>, msg: String, error: bool) {
        self.toast.show(msg, error);
        cx.mark(self.win);
    }

    /// The area the live view and the player repaint, under the head.
    fn live_area(&self) -> R {
        let (d, w) = (self.detail, self.lay.wave);
        (d.0, w.1 - self.detail_scroll.offset() - 16.0, d.2, WAVE_H + 60.0)
    }

    /// Play and pause in the head follow the player.
    fn sync_head(&mut self, cx: &mut Cx<Self>) {
        if !self.on_recorder && self.playing() != self.head_playing {
            self.lay_detail();
            let r = self.head.rect(-self.detail_scroll.offset());
            self.mark(cx, r);
        }
    }

    // ---------- recording ----------

    fn write_live(&self) {
        let Some(p) = live_path() else { return };
        match &self.session {
            Some((s, r)) => {
                let l = s.snapshot();
                let state = if s.paused() { "paused" } else { "recording" };
                let _ = lite_core::paths::write_atomic(&p, format!("{state} {:.2} {} {}\n", l.elapsed, now_ms(), r.title).as_bytes());
            }
            None => {
                let _ = std::fs::remove_file(&p);
            }
        }
        notify_widgets();
    }

    fn start_recording(&mut self, cx: &mut Cx<Self>) {
        if self.recording() {
            return;
        }
        self.stop_player();
        let title = self.armed.take().unwrap_or_else(|| i18n::tf("plugin.recorder.defaultTitle", &[("date", &chrono::Local::now().format("%Y-%m-%d %H:%M").to_string())]));
        match ops::start(&self.db, &self.home, USER, Some(&title), "audio/flac") {
            Ok(r) => {
                let s = Session::start(PathBuf::from(&r.path));
                self.session = Some((s, r));
                self.status = i18n::t("plugin.recorder.status.starting").to_string();
                self.live_heights.clear();
                self.last_touch = Instant::now();
                self.next_live = Instant::now();
                self.on_recorder = true;
                self.panes.show(Pane::Detail);
                self.load();
                self.write_live();
            }
            Err(e) => {
                eprintln!("{APP}: {e}");
                self.toast(cx, i18n::t("plugin.recorder.status.micFailed").to_string(), true);
            }
        }
        self.relayout(cx);
    }

    fn toggle_pause(&mut self, cx: &mut Cx<Self>) {
        if let Some((s, _)) = &self.session {
            s.set_paused(!s.paused());
            self.write_live();
            self.relayout(cx);
        }
    }

    /// Stops; the thread finishes the file, then a worker stores it.
    fn stop_recording(&mut self, cx: &mut Cx<Self>) {
        let Some((s, _)) = &self.session else { return };
        s.stop();
        self.status = i18n::t("plugin.recorder.status.saving").to_string();
        self.relayout(cx);
    }

    fn discard(&mut self, cx: &mut Cx<Self>) {
        if let Some((mut s, r)) = self.session.take() {
            s.stop();
            s.join();
            let _ = std::fs::remove_file(&r.path);
            let _ = store::delete(&self.db, USER, &r.id);
            self.status.clear();
            self.write_live();
            self.load();
            self.relayout(cx);
        }
    }

    fn drop_row(&self, r: &Recording) {
        let _ = std::fs::remove_file(&r.path);
        let _ = store::delete(&self.db, USER, &r.id);
    }

    /// The recording thread finished: store the length and peaks on a worker.
    fn recording_ended(&mut self, cx: &mut Cx<Self>) {
        let Some((mut s, r)) = self.session.take() else { return };
        s.join();
        let live = s.snapshot();
        self.status.clear();
        self.write_live();
        let peaks = serde_json::json!({ "rate": lite_recorder_core::pcm::PEAK_RATE, "min": live.min, "max": live.max });
        match live.done {
            Some(Ok(secs)) if secs > 0.05 => {
                let tx = self.jobs.0.clone();
                let id = r.id.clone();
                self.running += 1;
                std::thread::spawn(move || {
                    let res = open_db().ok_or_else(|| "no database".to_string()).and_then(|db| ops::finish(&db, USER, &id, secs, Some(&peaks)).map_err(|e| e.to_string()));
                    let _ = tx.send(Done::Saved(res));
                });
            }
            Some(Err(e)) => {
                eprintln!("{APP}: microphone: {e}");
                self.drop_row(&r);
                self.toast(cx, i18n::t("plugin.recorder.status.micFailed").to_string(), true);
            }
            _ => self.drop_row(&r),
        }
        self.load();
        self.relayout(cx);
    }

    fn poll_live(&mut self, cx: &mut Cx<Self>) {
        let Some((s, r)) = &self.session else { return };
        let l = s.snapshot();
        if l.done.is_some() {
            return self.recording_ended(cx);
        }
        let started = l.started && self.status == i18n::t("plugin.recorder.status.starting");
        if self.last_touch.elapsed() >= TOUCH_EVERY {
            self.last_touch = Instant::now();
            let size = std::fs::metadata(&r.path).map(|m| m.len() as i64).unwrap_or(0);
            let _ = store::record_chunk(&self.db, USER, &r.id, (l.elapsed as i64).max(1), size, l.elapsed);
        }
        // The last seconds, one column per peak bucket at most.
        let cols = waveform::columns_for(self.lay.wave.2);
        let n = l.max.len();
        let a = n.saturating_sub(LIVE_SECONDS * lite_recorder_core::pcm::PEAK_RATE);
        waveform::columns(&l.min, &l.max, a..n, cols.min(n - a), &mut self.live_heights);
        let area = self.live_area();
        self.mark(cx, area);
        if started {
            self.status.clear();
            return self.relayout(cx);
        }
        let clock = self.clock();
        if let Some(r) = self.head.set_figure(&self.text, -self.detail_scroll.offset(), &clock) {
            self.mark(cx, r);
        }
    }

    // ---------- playing ----------

    fn engine(&mut self) -> &Engine {
        self.player.get_or_insert_with(|| Engine::start(lite_audio::sink::Spec::from_env()))
    }

    fn stop_player(&mut self) {
        if let Some(e) = &self.player {
            e.stop();
        }
        self.play_state = PlayState::Idle;
    }

    fn play_pause(&mut self, cx: &mut Cx<Self>) {
        let Some(r) = self.selected().cloned() else { return };
        let st = self.player.as_ref().map(|e| e.status());
        let same = st.as_ref().is_some_and(|s| s.key.as_deref() == Some(r.id.as_str()));
        match st.map(|s| s.state) {
            Some(PlayState::Playing) if same => self.engine().pause(),
            Some(PlayState::Paused) if same => self.engine().resume(),
            _ => {
                let at = if self.position > 0.0 && self.position < r.duration - 0.2 { self.position } else { 0.0 };
                self.engine().play(PlayItem::file(r.id.clone(), r.path.clone()), at, false);
                self.play_state = PlayState::Loading;
                self.next_live = Instant::now() + PLAY_EVERY;
            }
        }
        let a = self.live_area();
        self.mark(cx, a);
    }

    fn seek(&mut self, cx: &mut Cx<Self>, secs: f64) {
        let Some(r) = self.selected() else { return };
        let secs = secs.clamp(0.0, r.duration.max(0.0));
        let id = r.id.clone();
        self.position = secs;
        let playing = self.player.as_ref().map(|e| e.status()).is_some_and(|s| s.key.as_deref() == Some(id.as_str()) && s.state != PlayState::Idle);
        if playing {
            self.engine().seek(secs);
        }
        let a = self.live_area();
        self.mark(cx, a);
    }

    /// The player's events: read on every wake, as its pipe stays readable
    /// (and the loop would spin) until drained.
    fn player_events(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &self.player else { return };
        let events = e.events();
        if events.is_empty() {
            return;
        }
        for ev in events {
            match ev {
                PlayerEvent::Ended { .. } => {
                    self.play_state = PlayState::Idle;
                    self.position = 0.0;
                }
                PlayerEvent::Error { message, .. } => {
                    eprintln!("{APP}: play: {message}");
                    self.play_state = PlayState::Idle;
                    self.toast(cx, i18n::t("plugin.recorder.toast.playFailed").to_string(), true);
                }
                _ => {}
            }
        }
        let a = self.live_area();
        self.mark(cx, a);
    }

    fn poll_player(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &self.player else { return };
        let st = e.status();
        let mine = self.selected().is_some_and(|r| st.key.as_deref() == Some(r.id.as_str()));
        if mine && st.state != PlayState::Idle && self.play_state != PlayState::Idle {
            self.play_state = st.state;
            if !self.seek_drag {
                self.position = st.position;
            }
        } else if !mine && self.play_state != PlayState::Loading {
            // Loading: the engine has not taken the file yet; its Ended or
            // Error event ends that state.
            self.play_state = PlayState::Idle;
        }
        let a = self.live_area();
        self.mark(cx, a);
    }

    fn wave_fraction(&self, x: f32) -> f32 {
        let w = self.parts.iter().find(|(_, h)| *h == Hit::Wave).map(|(r, _)| *r).unwrap_or(self.detail);
        ((x - w.0) / w.2.max(1.0)).clamp(0.0, 1.0)
    }

    // ---------- library actions ----------

    fn select(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(hit) = self.rows.get(i) else { return };
        let (r, at) = (hit.rec.clone(), hit.match_at);
        if self.shown.rec.as_ref().is_none_or(|s| s.id != r.id) {
            self.stop_player();
        }
        self.trim = None;
        self.on_recorder = false;
        self.position = at.unwrap_or(0.0);
        self.detail_scroll = Scroll::default();
        self.show_rec(r);
        self.panes.show(Pane::Detail);
        self.relayout(cx);
    }

    fn open_id(&mut self, cx: &mut Cx<Self>, id: &str) {
        self.search.set("");
        self.load();
        if let Some(i) = self.rows.iter().position(|h| h.rec.id == id) {
            self.select(cx, i);
        }
    }

    fn start_transcribe(&mut self, cx: &mut Cx<Self>, r: Recording) {
        if transcribe::progress(&r.id).is_some() || r.state != "ready" {
            return;
        }
        if !whisper::available() {
            self.toast(cx, i18n::t("plugin.recorder.whisperOff").to_string(), true);
            return;
        }
        let tx = self.jobs.0.clone();
        self.running += 1;
        let lang = transcribe::lang_code(Some(&i18n::language()));
        std::thread::spawn(move || {
            let res = open_db().ok_or_else(|| "no database".to_string()).and_then(|db| transcribe::run(&db, USER, &r, lang, |_| {}).map_err(|e| e.to_string()));
            let _ = tx.send(Done::Transcribed(res));
        });
        self.load();
        self.relayout(cx);
    }

    fn start_trim(&mut self, cx: &mut Cx<Self>) {
        let Some((a, b)) = self.trim else { return };
        let Some(r) = self.selected().cloned() else { return };
        self.stop_player();
        let (start, end) = (a as f64 * r.duration, b as f64 * r.duration);
        let tx = self.jobs.0.clone();
        let home = self.home.clone();
        self.running += 1;
        self.trim = None;
        std::thread::spawn(move || {
            let res = open_db().ok_or_else(|| "no database".to_string()).and_then(|db| ops::trim(&db, &home, USER, &r.id, start, end).map_err(|e| e.to_string()));
            let _ = tx.send(Done::Trimmed(res));
        });
        self.relayout(cx);
    }

    fn export(&mut self, cx: &mut Cx<Self>, fmt: &'static str) {
        let Some(r) = self.selected().cloned() else { return };
        let tx = self.jobs.0.clone();
        let home = self.home.clone();
        self.running += 1;
        std::thread::spawn(move || {
            let res = open_db()
                .ok_or_else(|| "no database".to_string())
                .and_then(|db| ops::export(&db, &home, USER, &r.id, Some(fmt), None).map_err(|e| e.to_string()))
                .map(|v| v["path"].as_str().unwrap_or("").to_string());
            let _ = tx.send(Done::Exported(res));
        });
        self.toast(cx, i18n::t("plugin.recorder.toast.exporting").to_string(), false);
    }

    /// What the export menu offers: everything with ffmpeg, else what needs none.
    fn export_formats() -> Vec<&'static str> {
        if media::has_ffmpeg() {
            media::FORMATS.to_vec()
        } else {
            vec!["flac", "wav"]
        }
    }

    fn open_export_menu(&mut self, cx: &mut Cx<Self>, anchor: R) {
        let entries = Self::export_formats()
            .iter()
            .enumerate()
            .map(|(i, f)| Entry::Item(Item::new(MENU_EXPORT + i as u32, i18n::tf("plugin.recorder.export.as", &[("format", &f.to_uppercase())]), "ui/download")))
            .collect();
        self.menu = Some(ContextMenu::open(&self.text, entries, anchor, (self.w, self.h)));
        self.menu_for = None;
        cx.mark(self.win);
    }

    fn job_done(&mut self, cx: &mut Cx<Self>, d: Done) {
        self.running = self.running.saturating_sub(1);
        match d {
            Done::Saved(Ok(r)) => {
                self.toast(cx, i18n::tf("plugin.recorder.toast.saved", &[("title", &r.title)]), false);
                let auto = store::settings(&self.db, USER).map(|s| s.auto_transcribe).unwrap_or(false);
                self.load();
                if let Some(i) = self.rows.iter().position(|h| h.rec.id == r.id) {
                    self.select(cx, i);
                }
                if auto && whisper::available() {
                    self.start_transcribe(cx, r);
                }
            }
            Done::Saved(Err(e)) => {
                eprintln!("{APP}: save: {e}");
                self.toast(cx, i18n::t("plugin.recorder.toast.saveFailed").to_string(), true);
            }
            Done::Trimmed(Ok(_)) => {
                self.load();
                self.toast(cx, i18n::t("plugin.recorder.toast.trimmed").to_string(), false);
            }
            Done::Trimmed(Err(e)) => {
                eprintln!("{APP}: trim: {e}");
                self.toast(cx, i18n::t("plugin.recorder.toast.trimFailed").to_string(), true);
            }
            Done::Exported(Ok(path)) => self.toast(cx, i18n::tf("plugin.recorder.toast.exported", &[("path", &format!("~/{path}"))]), false),
            Done::Exported(Err(e)) => {
                eprintln!("{APP}: export: {e}");
                self.toast(cx, i18n::t("plugin.recorder.toast.exportFailed").to_string(), true);
            }
            Done::Transcribed(res) => {
                if let Err(e) = res {
                    eprintln!("{APP}: transcribe: {e}");
                    self.toast(cx, i18n::t("plugin.recorder.transcriptFailed").to_string(), true);
                }
                self.load();
            }
        }
        notify_widgets();
        self.relayout(cx);
    }

    fn ask_delete(&mut self, cx: &mut Cx<Self>, r: &Recording) {
        let msg = i18n::tf("plugin.recorder.confirm.delete", &[("title", &r.title)]);
        let mut d = Confirm::new(msg, i18n::t("plugin.recorder.action.delete"), i18n::t("plugin.recorder.action.cancel"), true);
        d.layout(&self.text, self.w, self.h);
        self.dialog = Some((d, Ask::Delete(r.id.clone())));
        cx.mark(self.win);
    }

    fn open_prompt(&mut self, cx: &mut Cx<Self>, what: PromptFor) {
        let Some(r) = self.selected() else { return };
        let (msg, value, ok) = match what {
            PromptFor::Rename => (i18n::t("plugin.recorder.prompt.rename"), r.title.clone(), i18n::t("plugin.recorder.action.rename")),
            PromptFor::Tags => (i18n::t("plugin.recorder.prompt.tags"), r.tags.join(", "), i18n::t("plugin.recorder.action.tags")),
        };
        let mut p = Prompt::new(msg.to_string(), &value, ok, i18n::t("plugin.recorder.action.cancel"));
        p.layout(&self.text, self.w, self.h);
        self.prompt = Some((p, what));
        cx.mark(self.win);
    }

    fn submit_prompt(&mut self, cx: &mut Cx<Self>) {
        let Some((p, what)) = self.prompt.take() else { return };
        let Some(id) = self.selected().map(|r| r.id.clone()) else { return };
        let ok = match what {
            PromptFor::Rename => ops::rename(&self.db, USER, &id, p.value()).is_ok(),
            PromptFor::Tags => store::set_tags(&self.db, USER, &id, &transcript::tags_from_value(Some(&Value::String(p.value().to_string())))).is_ok(),
        };
        if !ok {
            self.toast(cx, i18n::t("plugin.recorder.toast.renameFailed").to_string(), true);
        }
        self.load();
        notify_widgets();
        self.relayout(cx);
    }

    fn press(&mut self, cx: &mut Cx<Self>, h: Hit, x: f32, y: f32) {
        app::trace_input(format_args!("acted {h:?}"));
        match h {
            Hit::New => {
                self.on_recorder = true;
                self.trim = None;
                self.stop_player();
                self.panes.show(Pane::Detail);
                self.relayout(cx);
            }
            Hit::Rename => self.open_prompt(cx, PromptFor::Rename),
            Hit::Tags => self.open_prompt(cx, PromptFor::Tags),
            Hit::Trim => {
                self.trim = if self.trim.is_some() { None } else { Some((0.0, 1.0)) };
                self.relayout(cx);
            }
            Hit::Transcribe => {
                if let Some(r) = self.selected().cloned() {
                    self.start_transcribe(cx, r);
                }
            }
            Hit::Export => {
                let anchor = self.rect_of(Hit::Export).unwrap_or((x, y, 1.0, 1.0));
                self.open_export_menu(cx, anchor);
            }
            Hit::Delete => {
                if let Some(r) = self.selected().cloned() {
                    self.ask_delete(cx, &r);
                }
            }
            Hit::More => {
                let fill = self.fill();
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                cx.mark(self.win);
            }
            Hit::MoreRow(_) => {}
            Hit::Search => {
                self.search.focused = true;
                let parts = lite_ui::field::search_parts(self.search_r(), !self.search.is_empty());
                self.search.click(&self.text, parts.field, x, 13.5);
                self.mark(cx, self.search_r());
            }
            Hit::SearchClear => {
                self.search.set("");
                self.load();
                self.relayout(cx);
            }
            Hit::Row(i) => self.select(cx, i as usize),
            Hit::Back => {
                self.trim = None;
                self.panes.back();
                self.relayout(cx);
            }
            Hit::RecBtn => {
                if self.recording() {
                    self.stop_recording(cx);
                } else {
                    self.start_recording(cx);
                }
            }
            Hit::PauseBtn => self.toggle_pause(cx),
            Hit::DiscardBtn => {
                let mut d = Confirm::new(i18n::t("plugin.recorder.confirm.discard").to_string(), i18n::t("plugin.recorder.action.discard"), i18n::t("plugin.recorder.action.cancel"), true);
                d.layout(&self.text, self.w, self.h);
                self.dialog = Some((d, Ask::Discard));
                cx.mark(self.win);
            }
            Hit::Play => self.play_pause(cx),
            Hit::Back10 => self.seek(cx, self.position - 10.0),
            Hit::Fwd10 => self.seek(cx, self.position + 10.0),
            Hit::Wave => {
                let f = self.wave_fraction(x);
                if let Some((a, b)) = self.trim {
                    // The nearer handle follows the pointer.
                    self.trim_drag = Some(if (f - a).abs() <= (f - b).abs() { 0 } else { 1 });
                    self.drag_trim(cx, f);
                } else if let Some(d) = self.selected().map(|r| r.duration) {
                    self.seek_drag = true;
                    self.position = f as f64 * d;
                    let a = self.live_area();
                    self.mark(cx, a);
                }
            }
            Hit::TrimKeep => self.start_trim(cx),
            Hit::TrimCancel => {
                self.trim = None;
                self.relayout(cx);
            }
            Hit::Segment(i) => {
                if let Some(&(at, _)) = self.shown.segs.get(i as usize) {
                    self.seek(cx, at);
                    if self.play_state != PlayState::Playing {
                        self.play_pause(cx);
                    }
                }
            }
            Hit::DlgOk => {
                if self.prompt.is_some() {
                    return self.submit_prompt(cx);
                }
                if let Some((_, ask)) = self.dialog.take() {
                    match ask {
                        Ask::Discard => self.discard(cx),
                        Ask::Delete(id) => {
                            self.stop_player();
                            match ops::delete(&self.db, &self.home, USER, &id) {
                                Ok(_) => {
                                    self.shown = Shown::default();
                                    self.on_recorder = true;
                                    self.panes.back();
                                    self.toast(cx, i18n::t("plugin.recorder.toast.deleted").to_string(), false);
                                }
                                Err(_) => self.toast(cx, i18n::t("plugin.recorder.toast.deleteFailed").to_string(), true),
                            }
                            self.load();
                            notify_widgets();
                        }
                    }
                }
                self.relayout(cx);
            }
            Hit::DlgCancel => {
                self.dialog = None;
                self.prompt = None;
                cx.mark(self.win);
            }
        }
    }

    fn drag_trim(&mut self, cx: &mut Cx<Self>, f: f32) {
        let (Some((a, b)), Some(which)) = (self.trim, self.trim_drag) else { return };
        let min = self.selected().map(|r| (0.25 / r.duration.max(0.25)) as f32).unwrap_or(0.01);
        self.trim = Some(if which == 0 { (f.min(b - min).max(0.0), b) } else { (a, f.max(a + min).min(1.0)) });
        let area = self.live_area();
        self.mark(cx, area);
    }

    fn menu_click(&mut self, cx: &mut Cx<Self>, id: u32) {
        if id >= MENU_EXPORT {
            if let Some(f) = Self::export_formats().get((id - MENU_EXPORT) as usize) {
                self.export(cx, f);
            }
            return;
        }
        let Some(i) = self.menu_for else { return };
        self.select(cx, i);
        match id {
            MENU_RENAME => self.open_prompt(cx, PromptFor::Rename),
            MENU_TRANSCRIBE => {
                if let Some(r) = self.selected().cloned() {
                    self.start_transcribe(cx, r);
                }
            }
            MENU_DELETE => {
                if let Some(r) = self.selected().cloned() {
                    self.ask_delete(cx, &r);
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, cx: &mut Cx<Self>, line: &str) {
        let line = line.trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "open" if !rest.trim().is_empty() => self.open_id(cx, rest.trim()),
            "refresh" => {
                self.load();
                self.relayout(cx);
            }
            "record" => {
                self.on_recorder = true;
                self.start_recording(cx);
            }
            "stop" => self.stop_recording(cx),
            "pause" => self.toggle_pause(cx),
            "arm" => {
                if !self.recording() {
                    self.armed = Some(rest.trim().to_string()).filter(|t| !t.is_empty()).or_else(|| Some(i18n::t("plugin.recorder.widget.untitled").to_string()));
                    self.on_recorder = true;
                    self.panes.show(Pane::Detail);
                    self.relayout(cx);
                }
            }
            _ => cx.mark(self.win),
        }
    }

    // ---------- painting ----------

    fn paint_all(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let bg = th.color("palette.panel");
        lite_ui::glass::fill_window(cv, bg);
        let all = (0.0, 0.0, self.w, self.h);
        if self.panes.is_stacked() {
            match self.panes.frame(self.w) {
                PaneFrame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under);
                    panes::edge(cv, all, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, 0.0, 0.0, self.w, self.h, bg);
                        self.paint_pane(cv, over);
                    });
                }
                PaneFrame::Still(p) => self.paint_pane(cv, p),
            }
        } else {
            self.paint_pane(cv, Pane::Detail);
            self.paint_pane(cv, Pane::List);
        }
        let fill = self.fill();
        let title = self.selected().filter(|_| self.barred).map(|r| r.title.clone()).unwrap_or_default();
        let mini = (!title.is_empty()).then_some(Mini { picture: None, title: &title });
        let fx = &self.fx;
        self.top.paint(cv, &mut self.text, &fill, mini, self.barred, |k| fx.get(k), fx.get(Hit::More));
        if self.top.bar.menu_open() {
            self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        if let Some(m) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        let win = (0.0, 0.0, self.w, self.h);
        let hover = [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)];
        if let Some((d, _)) = &self.dialog {
            d.paint(cv, &mut self.text, win, hover);
        }
        if let Some((p, _)) = &self.prompt {
            p.paint(cv, &mut self.text, win, hover);
        }
        let tr = self.toast.place(&self.text, self.w, self.h);
        if cv.visible(tr.0, tr.1, tr.2, tr.3) {
            self.toast.paint(cv, &mut self.text);
        }
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane) {
        match p {
            Pane::List => self.paint_list(cv),
            Pane::Detail => {
                let d = self.detail;
                clipped(cv, d, |cv| if self.on_recorder { self.paint_recorder(cv) } else { self.paint_player(cv) });
                self.detail_scroll.pane(cv, d);
                if self.detail_scroll.scrolls() {
                    self.detail_scroll.paint_bar(cv, d);
                }
            }
        }
    }

    fn paint_list(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let danger = th.color("palette.danger");
        if self.panes.is_stacked() {
            head::tone_down(cv, (self.list.0, self.list.1, self.list.2, 190.0));
        } else {
            parts::side_ground(cv, self.list);
        }
        let sr = self.search_r();
        search_bar(cv, &mut self.text, sr, &self.search, i18n::t("plugin.recorder.search"), self.fx.get(Hit::Search), self.fx.get(Hit::SearchClear));
        let rr = self.rows_r();
        if self.rows.is_empty() {
            let (title, body) = if self.search.is_empty() {
                (i18n::t("plugin.recorder.empty.none"), i18n::t("plugin.recorder.empty.noneBody"))
            } else {
                (i18n::t("plugin.recorder.empty.noMatch"), i18n::t("plugin.recorder.empty.noMatchBody"))
            };
            self.empty.paint_in(cv, &mut self.text, rr, if self.search.is_empty() { "ui/mic" } else { "ui/search" }, title, body);
            return;
        }
        let sel = self.selected().map(|r| r.id.clone());
        let off = self.list_scroll.offset();
        let first = (off / ROW_H).floor().max(0.0) as usize;
        let last = (((off + rr.3) / ROW_H).ceil() as usize + 1).min(self.rows.len());
        let rows: Vec<R> = (first..last).map(|i| self.row_rect(i)).collect();
        let text = &mut self.text;
        let fx = &self.fx;
        let hits = &self.rows;
        clipped(cv, rr, |cv| {
            for (k, r) in rows.iter().enumerate() {
                let i = first + k;
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let h = &hits[i];
                let on = sel.as_deref() == Some(h.rec.id.as_str());
                lite_ui::data::row_ground(cv, *r, on, fx.get(Hit::Row(i as u16)));
                let mut x = r.0 + ROW_PAD;
                if h.rec.state == "recording" {
                    fill_circle(cv, x + 4.0, r.1 + r.3 / 2.0, 4.0, danger);
                    x += 18.0;
                }
                let left = parts::row_note(cv, text, *r, r.0 + r.2 - ROW_PAD, &transcript::clock(h.rec.duration));
                let mut sub = match &h.match_text {
                    Some(m) => format!("{} {m}", transcript::clock(h.match_at.unwrap_or(0.0))),
                    None => when(&h.rec.created_at),
                };
                if !h.rec.tags.is_empty() {
                    sub = format!("{sub} \u{00b7} {}", h.rec.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
                }
                if h.rec.transcript_state == "running" {
                    sub = format!("{} \u{00b7} {sub}", i18n::t("plugin.recorder.transcribing"));
                }
                parts::row_text(cv, text, *r, x, left - x - 10.0, &h.rec.title, &sub, on);
            }
        });
        self.list_scroll.pane(cv, rr);
        self.list_scroll.paint_bar(cv, rr);
    }

    /// Paints `b` where the layout put `h`.
    fn paint_button(&self, cv: &mut Canvas, h: Hit, b: IconButton) {
        if let Some((r, _)) = self.parts.iter().find(|(_, x)| *x == h) {
            b.paint(cv, *r, self.fx.get(h));
        }
    }

    fn paint_recorder(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (muted, danger) = (th.color("palette.muted"), th.color("palette.danger"));
        let off = self.detail_scroll.offset();
        self.head.paint(cv, &mut self.text, -off, None, |_| 0.0);
        let live = self.session.as_ref().map(|(s, _)| (s.snapshot().level, s.paused()));
        let l = self.lay.wave;
        let wave = (l.0, l.1 - off, l.2, l.3);
        if cv.visible(wave.0, wave.1 - 16.0, wave.2, WAVE_H + 60.0) {
            if live.is_some() && !self.live_heights.is_empty() {
                waveform::paint_columns(cv, wave, &self.live_heights, None, None, danger, fade(muted, 0.5));
            } else {
                let still = vec![0.0; waveform::columns_for(wave.2)];
                waveform::paint_columns(cv, wave, &still, Some(0.0), None, danger, fade(muted, 0.5));
            }
            if let Some((level, _)) = live {
                waveform::meter(cv, (wave.0, wave.1 + WAVE_H + 18.0, wave.2.min(240.0), 6.0), level);
            }
        }
        let recording = live.is_some();
        self.paint_button(cv, Hit::RecBtn, IconButton::new(if recording { "ui/stop" } else { "ui/record" }).fill(danger).color(th.color("palette.on_accent")));
        if let Some((_, paused)) = live {
            self.paint_button(cv, Hit::DiscardBtn, IconButton::new("ui/trash").soft());
            let pause = if paused { IconButton::new("ui/record").color(danger) } else { IconButton::new("ui/pause") };
            self.paint_button(cv, Hit::PauseBtn, pause.soft());
        }
    }

    fn paint_player(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.accent_ink());
        let Some(r) = self.shown.rec.clone() else { return };
        let d = self.detail;
        let off = self.detail_scroll.offset();
        let (fx, head_hits) = (&self.fx, &self.head_hits);
        self.head.paint(cv, &mut self.text, -off, None, |i| head_hits.get(i).map_or(0.0, |h| fx.get(*h)));
        let l = self.lay;
        let wave = (l.wave.0, l.wave.1 - off, l.wave.2, l.wave.3);
        let progress = (self.position / r.duration.max(0.001)) as f32;
        if cv.visible(d.0, wave.1 - 16.0, d.2, l.title - l.wave.1) {
            if self.shown.max.is_empty() {
                fill_rect(cv, wave.0, wave.1 + wave.3 / 2.0, wave.2, 1.0, fade(muted, 0.4));
            } else {
                let n = self.shown.max.len();
                waveform::paint(cv, wave, &self.shown.min, &self.shown.max, 0..n, Some(progress), self.trim);
            }
            match self.trim {
                Some((a, b)) => {
                    for f in [a, b] {
                        let x = wave.0 + f * wave.2;
                        fill_rect(cv, x - 1.0, wave.1 - 4.0, 2.0, wave.3 + 8.0, accent);
                        fill_rrect(cv, x - 4.0, wave.1 + wave.3 / 2.0 - 14.0, 8.0, 28.0, 4.0, accent);
                    }
                    let (s, e) = (a as f64 * r.duration, b as f64 * r.duration);
                    let range = i18n::tf("plugin.recorder.trimRange", &[("start", &transcript::clock(s)), ("end", &transcript::clock(e)), ("length", &transcript::clock(e - s))]);
                    self.text.draw_fit(cv, &range, wave.0, wave.1 + wave.3 + 22.0, parts::SMALL, Weight::Regular, muted, wave.2);
                    for (h, label, kind) in [(Hit::TrimCancel, i18n::t("plugin.recorder.action.cancel"), ButtonKind::Secondary), (Hit::TrimKeep, i18n::t("plugin.recorder.action.applyTrim"), ButtonKind::Primary)] {
                        if let Some(br) = self.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r) {
                            Button::new(label, kind).paint(cv, &mut self.text, br, self.fx.get(h));
                        }
                    }
                }
                None => {
                    let x = wave.0 + progress.clamp(0.0, 1.0) * wave.2;
                    fill_rrect(cv, x - 1.0, wave.1, 2.0, wave.3, 1.0, fg);
                    let y = wave.1 + wave.3 + 22.0;
                    self.text.draw(cv, &transcript::clock(self.position), wave.0, y, parts::SMALL, Weight::Regular, muted);
                    self.text.draw_right(cv, &transcript::clock(r.duration), wave.0 + wave.2, y, parts::SMALL, Weight::Regular, muted);
                }
            }
        }
        // The transcript: one line per segment, its time on the left.
        let name = match r.transcript_state.as_str() {
            "running" => format!("{} {}%", i18n::t("plugin.recorder.transcribing"), (transcribe::progress(&r.id).unwrap_or(0.0) * 100.0).round()),
            "failed" => i18n::t("plugin.recorder.transcriptFailed").to_string(),
            _ if self.shown.segs.is_empty() && r.transcript_state == "done" => i18n::t("plugin.recorder.transcriptEmpty").to_string(),
            _ if self.shown.segs.is_empty() => i18n::t("plugin.recorder.noTranscript").to_string(),
            _ => i18n::t("plugin.recorder.transcript").to_string(),
        };
        if self.shown.segs.is_empty() {
            self.text.draw_fit(cv, &name, l.x, l.title - off, 14.0, Weight::Regular, muted, l.w);
        } else {
            cards::heading(cv, &mut self.text, l.x, l.title - off, &name, l.w);
        }
        let line = theme::line(LINE);
        let mut y = l.lines - off;
        let mut last = usize::MAX;
        let current = self.shown.segs.iter().rposition(|(s, _)| *s <= self.position);
        let playing = self.play_state == PlayState::Playing;
        for (seg, words) in &self.shown.lines {
            let first = *seg != last;
            if first {
                y += 6.0;
                last = *seg;
            }
            if cv.visible(d.0, y, d.2, line) {
                let base = baseline(y, line, 14.0);
                if first {
                    let c = if self.fx.get(Hit::Segment(*seg as u16)) > 0.5 { fg } else { accent };
                    self.text.draw(cv, &transcript::clock(self.shown.segs[*seg].0), l.x, base, parts::SMALL, Weight::Regular, c);
                }
                let c = if playing && current == Some(*seg) { accent } else { fg };
                self.text.draw(cv, words, l.x + TIME_W, base, 14.0, Weight::Regular, c);
            }
            y += line;
        }
    }

    /// Closing while recording stops and saves the recording.
    fn save_on_close(&mut self) {
        let Some((mut s, r)) = self.session.take() else { return };
        s.stop();
        s.join();
        let l = s.snapshot();
        let peaks = serde_json::json!({ "rate": lite_recorder_core::pcm::PEAK_RATE, "min": l.min, "max": l.max });
        match l.done {
            Some(Ok(secs)) if secs > 0.05 => {
                let _ = ops::finish(&self.db, USER, &r.id, secs, Some(&peaks));
            }
            _ => self.drop_row(&r),
        }
        self.write_live();
    }
}

impl App for Recorder {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if (self.w, self.h) != (w as f32, h as f32) {
            self.w = w as f32;
            self.h = h as f32;
            self.layout();
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.save_on_close();
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.trim_drag.is_some() {
                    let f = self.wave_fraction(x);
                    return self.drag_trim(cx, f);
                }
                if self.seek_drag {
                    let f = self.wave_fraction(x);
                    if let Some(d) = self.selected().map(|r| r.duration) {
                        self.position = f as f64 * d;
                        let a = self.live_area();
                        self.mark(cx, a);
                    }
                    return;
                }
                if let Some(m) = &mut self.menu {
                    if m.pointer(&self.text, x, y) {
                        let a = m.area();
                        self.mark(cx, a);
                    }
                    return;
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
            Pointer::Scroll { dy } => {
                let Some((_, x, y)) = cx.pointer() else { return };
                if self.shows(Pane::List) && inside(self.list, x, y) {
                    if self.list_scroll.by(dy) {
                        cx.mark_scroll(self.win, self.rows_r(), &self.list_scroll);
                    }
                } else if inside(self.detail, x, y) && self.detail_scroll.by(dy) {
                    self.detail_moved(cx);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some(m) = &mut self.menu {
                    match m.click(&self.text, x, y) {
                        Click::Item(i) => {
                            self.menu = None;
                            cx.mark(self.win);
                            self.menu_click(cx, i);
                        }
                        Click::Inside => {}
                        Click::Outside => {
                            self.menu = None;
                            cx.mark(self.win);
                        }
                    }
                    return;
                }
                if self.top.bar.menu_open() {
                    let fill = self.fill();
                    let pick = self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).and_then(|(_, i)| self.top.menu_action(&fill, i));
                    self.top.bar.close_menu();
                    cx.mark(self.win);
                    if let Some(k) = pick {
                        self.press(cx, k, x, y);
                    }
                    return;
                }
                if let Some((p, _)) = &mut self.prompt {
                    match p.press(&self.text, x, y) {
                        DialogEvent::Submit => self.submit_prompt(cx),
                        DialogEvent::Cancel => self.prompt = None,
                        _ => {}
                    }
                    cx.mark(self.win);
                    return;
                }
                let h = self.hit_at(x, y);
                if h != Some(Hit::Search) && self.search.focused {
                    self.search.focused = false;
                    self.mark(cx, self.search_r());
                }
                match h {
                    Some(h) => self.press(cx, h, x, y),
                    None if y < top::H && self.dialog.is_none() => cx.begin_move(id),
                    None => {}
                }
            }
            Pointer::Release { button: BTN_LEFT, x, .. } => {
                if self.trim_drag.take().is_some() {
                    return;
                }
                if self.seek_drag {
                    self.seek_drag = false;
                    let f = self.wave_fraction(x);
                    if let Some(d) = self.selected().map(|r| r.duration) {
                        self.seek(cx, f as f64 * d);
                    }
                }
            }
            Pointer::Release { button: BTN_RIGHT, x, y } => {
                if let Some(Hit::Row(i)) = self.hit_at(x, y) {
                    let entries = vec![
                        Entry::Item(Item::new(MENU_OPEN, i18n::t("plugin.recorder.action.open"), "ui/play")),
                        Entry::Item(Item::new(MENU_RENAME, i18n::t("plugin.recorder.action.rename"), "ui/pencil")),
                        Entry::Item(Item::new(MENU_TRANSCRIBE, i18n::t("plugin.recorder.action.transcribe"), "ui/subtitles")),
                        Entry::Separator,
                        Entry::Item(Item { danger: true, ..Item::new(MENU_DELETE, i18n::t("plugin.recorder.action.delete"), "ui/trash") }),
                    ];
                    self.menu = Some(ContextMenu::at(&self.text, entries, x, y, (self.w, self.h)));
                    self.menu_for = Some(i as usize);
                    cx.mark(self.win);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if let Some((p, _)) = &mut self.prompt {
            match p.key(key) {
                DialogEvent::Submit => self.submit_prompt(cx),
                DialogEvent::Cancel => self.prompt = None,
                _ => {}
            }
            cx.mark(self.win);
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
        if self.search.focused {
            if key.code == code::ESC {
                self.search.focused = false;
            } else if self.search.key(key) == lite_ui::field::FieldEvent::Changed {
                self.load();
                if self.panes.is_stacked() {
                    self.panes.show(Pane::List);
                }
                self.layout();
            }
            cx.mark(self.win);
            return;
        }
        if key.ctrl && key.letter == Some('f') {
            self.search.focused = true;
            self.panes.show(Pane::List);
            return self.relayout(cx);
        }
        match key.code {
            code::ESC => {
                if self.menu.take().is_some() || self.top.bar.close_menu().is_some() {
                    cx.mark(self.win);
                } else if self.trim.take().is_some() {
                    self.relayout(cx);
                } else if self.panes.is_stacked() && self.panes.top() == Pane::Detail {
                    self.press(cx, Hit::Back, 0.0, 0.0);
                }
            }
            code::DELETE => {
                if let Some(r) = self.selected().cloned() {
                    self.ask_delete(cx, &r);
                }
            }
            _ if key.ch == Some(' ') => {
                if self.on_recorder {
                    self.press(cx, Hit::RecBtn, 0.0, 0.0);
                } else {
                    self.play_pause(cx);
                }
            }
            _ => {}
        }
    }

    fn key_repeat(&self) -> bool {
        self.search.focused || self.prompt.is_some()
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
            cx.mark(self.win);
        }
        let going = self.list_scroll.running() || self.detail_scroll.running();
        if std::mem::replace(&mut self.gliding, going) || going {
            if self.shows(Pane::List) {
                cx.mark_scroll(self.win, self.rows_r(), &self.list_scroll);
            }
            if self.shows(Pane::Detail) {
                self.detail_moved(cx);
            }
        }
        if self.toast.expire(now) {
            cx.mark(self.win);
        }
        while let Ok(d) = self.jobs.1.try_recv() {
            self.job_done(cx, d);
        }
        self.player_events(cx);
        self.sync_head(cx);
        if now >= self.next_live {
            if self.session.is_some() {
                self.next_live = now + LIVE_EVERY;
                self.poll_live(cx);
            } else if self.play_state != PlayState::Idle {
                self.next_live = now + PLAY_EVERY;
                self.poll_player(cx);
            }
        }
        if self.running > 0 && !self.on_recorder {
            // A transcription's progress.
            self.mark(cx, self.detail);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.panes.running() || self.gliding || self.list_scroll.running() || self.detail_scroll.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Duration> = self.toast.deadline().map(|t| t.saturating_duration_since(now));
        let mut take = |d: Duration| next = Some(next.map_or(d, |n| n.min(d)));
        if self.session.is_some() || self.play_state != PlayState::Idle {
            take(self.next_live.saturating_duration_since(now) + Duration::from_millis(1));
        }
        if self.running > 0 {
            take(Duration::from_millis(500));
        }
        next
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        self.player.as_ref().map(|e| vec![e.fd()]).unwrap_or_default()
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(chrome::arrange(chrome::from_actions(&self.actions()), |h| match h {
            Hit::New | Hit::Export => Spot::new(Title::File),
            Hit::Delete => Spot::new(Title::Edit).line(),
            Hit::Transcribe => Spot::new(Title::Tools),
            _ => Spot::new(Title::Edit),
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
    // `lite-recorder --mcp`: the MCP server on stdin/stdout, no window.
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
    let Some(db) = open_db() else {
        eprintln!("{APP}: cannot open {}", db_path().display());
        std::process::exit(1);
    };
    // No window runs: recordings a crash left open are closed with what
    // reached the disk, and transcriptions it cut off are marked failed.
    let _ = ops::recover_stale(&db, 0);
    let _ = store::fail_interrupted_transcripts(&db);
    if let Some(p) = live_path() {
        let _ = std::fs::remove_file(p);
    }
    app::run(APP, move |cx: &mut Cx<Recorder>| {
        let win = cx.open_window(WindowSpec { app_id: APP, title: i18n::t("plugin.recorder.recorder").to_string(), size: (860, 560), min_size: (320, 420) });
        cx.set_tint(win, Some(OWN));
        cx.set_window_controls(win, Some(top::CY));
        let mut r = Recorder {
            win,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            home: home(),
            db,
            rows: Vec::new(),
            shown: Shown::default(),
            on_recorder: true,
            panes: PaneStack::new(&[Pane::List, Pane::Detail]),
            top: Top::default(),
            barred: false,
            head: Head::default(),
            head_hits: Vec::new(),
            head_playing: false,
            lay: Lay::default(),
            list: (0.0, 0.0, 0.0, 0.0),
            detail: (0.0, 0.0, 0.0, 0.0),
            list_scroll: Scroll::default(),
            gliding: false,
            detail_scroll: Scroll::default(),
            search: TextField::new(""),
            parts: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            session: None,
            live_heights: Vec::new(),
            armed: None,
            status: String::new(),
            player: None,
            play_state: PlayState::Idle,
            position: 0.0,
            seek_drag: false,
            trim: None,
            trim_drag: None,
            prompt: None,
            dialog: None,
            menu: None,
            menu_for: None,
            toast: Toast::default(),
            empty: Empty::default(),
            jobs: channel(),
            running: 0,
            last_touch: Instant::now(),
            next_live: Instant::now(),
        };
        r.load();
        r.command(cx, &msg);
        r
    });
}
