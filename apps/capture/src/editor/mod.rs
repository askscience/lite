//! The Edit view: the project on a timeline, its preview, and the panels
//! beside it (media, clip, text, AI).
//!
//! The project is a file the window and the assistant share. Every change is
//! an operation on it ([`ops::change`]), the same ones the assistant uses, so
//! both edit the same document; the assistant's server tells the window when it
//! changed something. The editor draws and hears the pointer inside the area
//! the window gives it; what only the window can do (a menu, a dialog, a
//! repaint) it leaves in [`Editor::out`].

mod board;
mod input;
mod load;
pub mod player;
mod side;
mod track;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use lite_capture_core::editor::export::{self, Export, Preset};
use lite_capture_core::editor::project::{self, Clip, Media, Project, Track};
use lite_capture_core::editor::speech::{Service, Settings};
use lite_capture_core::editor::summary::{self, Said};
use lite_capture_core::editor::{ops, transcribe};
use lite_ui::column::Column;
use lite_ui::compact::Action;
use lite_ui::keys::{code, Key};
use lite_ui::menu::Entry;
use lite_ui::scroll::Scroll;
use lite_ui::timeline::{timecode, Seconds};
use lite_ui::{i18n, Text, R};
use serde_json::{json, Value};

use crate::wake::Waker;
use load::Loader;
use board::Board;
use player::Player;
use side::Fields;
pub use side::{Fld, Sec, Side, N};
use track::{Drag, Item, Lay};

/// The tools of the timeline, in the order of the bar.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Tool {
    Select,
    Razor,
    Ripple,
    Roll,
    Slip,
    Slide,
}

pub const TOOLS: [(Tool, char, &str); 6] = [
    (Tool::Select, 'v', "plugin.capture.tool.select"),
    (Tool::Razor, 'c', "plugin.capture.tool.razor"),
    (Tool::Ripple, 'b', "plugin.capture.tool.ripple"),
    (Tool::Roll, 'n', "plugin.capture.tool.roll"),
    (Tool::Slip, 'y', "plugin.capture.tool.slip"),
    (Tool::Slide, 'u', "plugin.capture.tool.slide"),
];

/// What the pointer can be on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ed {
    Title,
    Undo,
    Import,
    Caption,
    Tool(Tool),
    Snap,
    Ai,
    Export,
    Prev,
    Play,
    Next,
    MarkIn,
    MarkOut,
    ClearRange,
    Fit,
    /// The timeline, in a narrow window.
    Timeline,
    Side(Side),
    // The clip panel.
    Section(Sec),
    Num(N),
    Key(N),
    Speed(u8),
    Reverse,
    Place(u8),
    FlipH,
    FlipV,
    ResetColor,
    Lut,
    LutOff,
    Chroma,
    KeyDot(u8),
    Stabilize,
    Source,
    Normalize,
    Trans(u8),
    TransDel(u8),
    TransStart,
    TransEnd,
    Split,
    Unlink,
    Freeze,
    Duplicate,
    Delete,
    ApplyHtml,
    Write(Fld),
    // Media.
    Media(u16),
    Insert,
    Overwrite,
    // Text.
    Transcribe,
    Listener,
    Line(u16),
    LineTime(u16),
    CutLines,
    // AI.
    Accept(u8),
    Reject(u8),
    Ask,
    Goal(u8),
    EditAll,
    KeepStyle,
    NewStyle,
    Speaker,
    // The timeline.
    Ruler,
    Lanes,
    Clip(u16),
    Head(u8),
    Target(u8),
    Mute(u8),
    Solo(u8),
    Hide(u8),
    Lock(u8),
    // On a board.
    /// The speed, along its way.
    SpeedAt,
    /// Export like this one.
    Preset(u8),
}

/// The editor's menus.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum EdMenu {
    Clip,
    Track(u8),
    Media(u16),
    Export,
    Source,
    Trans(u8),
}

/// What a dialog of the editor asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EdForm {
    Title,
    /// The name of this track.
    Track(String),
    /// Who transcribes (true) or speaks.
    Service(bool),
}

/// What a chosen file is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdChoose {
    Import,
    Lut,
}

/// Where a menu opens.
#[derive(Clone, Copy, Debug)]
pub enum At {
    Point(f32, f32),
    Under(Ed),
}

/// What the window has to do for the editor.
pub enum Out {
    Area(R),
    /// Lay the panel out again.
    Panel,
    /// Lay everything out again.
    All,
    Say(String, bool),
    Menu(Vec<Entry>, At, EdMenu),
    Form(EdForm),
    Choose(EdChoose),
    /// A question for the assistant.
    Chat(String),
    /// An export is done: this file.
    Exported(PathBuf),
}

/// What a thread did for the editor.
enum Done {
    Changed(Result<(Project, Vec<String>), String>, After),
}

/// What follows a change made off the loop.
#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    Nothing,
    /// The files imported wait in the Media panel.
    ShowMedia,
    /// The file imported lands on this track (`None`: new ones) at this time;
    /// true pushes the rest away.
    Land(Option<u8>, f64, bool),
}

/// The pointer's modifiers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

pub struct Editor {
    home: PathBuf,
    pub p: Arc<Project>,
    waker: Waker,
    pub player: Player,
    loader: Loader,
    done: Arc<Mutex<Vec<Done>>>,
    /// Changes under way off the loop.
    pub working: usize,
    pub out: Vec<Out>,

    lay: Lay,
    items: Vec<Item>,
    scale: Seconds,
    /// The next layout shows the whole timeline.
    fit: bool,
    sx: f32,
    sy: Scroll,
    tool: Tool,
    snap: bool,
    mods: Mods,
    /// Selected items; the last is the one the panel shows.
    sel: Vec<String>,
    copied: Vec<String>,
    range: (Option<f64>, Option<f64>),
    target_v: Option<String>,
    target_a: Option<String>,
    drag: Option<Drag>,
    /// Where files held over the timeline would land.
    over: Option<(Option<u8>, f64)>,
    /// A transcription was asked for here.
    listening: bool,
    /// Playing backwards since: when, and from where.
    back: Option<(Instant, f64)>,
    pressed: Option<(Ed, Instant)>,

    side: Side,
    /// A narrow window shows the panel instead of the timeline.
    pub panel: bool,
    col: Column<Ed>,
    open: Vec<Sec>,
    fields: Fields,
    /// A slider being dragged, and the value under the pointer.
    held: Option<(N, f64)>,
    media_sel: Option<String>,
    said: Vec<Said>,
    chosen: Vec<String>,
    goal: u8,
    pub services: Settings,
    export: Option<Export>,
    export_told: i32,
    preview_error: String,
    /// On a board ([`board`]): its steps.
    pub board: Option<Board>,
    /// Only these groups of the clip panel show.
    only: Option<&'static [Sec]>,
}

/// Where the choice of services is kept, for the window and the tools.
pub fn services_file() -> PathBuf {
    lite_core::paths::data_dir("capture").join("speech.json")
}

fn t(k: &str) -> &str {
    i18n::t(k)
}

fn visual(m: &Media) -> bool {
    m.info.has_video || m.info.kind == "image"
}

/// Whether `m` may land on `tr`: a picture on a video track, a sound on an
/// audio one.
fn fits(m: &Media, tr: &Track) -> bool {
    !tr.locked
        && match tr.kind.as_str() {
            "video" => visual(m),
            "audio" => m.info.audio_tracks > 0,
            _ => false,
        }
}

fn linked(p: &Project, c: &Clip) -> bool {
    !c.link.is_empty() && p.clips.iter().any(|x| x.link == c.link && x.id != c.id)
}

impl Editor {
    /// Opens the project `id`.
    pub fn open(home: &Path, id: &str, waker: Waker) -> Result<Editor, String> {
        let p = Arc::new(ops::load(home, id)?);
        let mut e = Editor {
            home: home.to_path_buf(),
            p,
            player: Player::new(waker.clone()),
            loader: Loader::new(waker.clone()),
            waker,
            done: Arc::default(),
            working: 0,
            out: Vec::new(),
            lay: Lay::default(),
            items: Vec::new(),
            scale: Seconds::new(40.0),
            fit: true,
            sx: 0.0,
            sy: Scroll::default(),
            tool: Tool::Select,
            snap: true,
            mods: Mods::default(),
            sel: Vec::new(),
            copied: Vec::new(),
            range: (None, None),
            target_v: None,
            target_a: None,
            drag: None,
            over: None,
            listening: false,
            back: None,
            pressed: None,
            side: Side::Clip,
            panel: false,
            col: Column::default(),
            open: vec![Sec::Clip, Sec::Motion, Sec::Audio],
            fields: Fields::default(),
            held: None,
            media_sel: None,
            said: Vec::new(),
            chosen: Vec::new(),
            goal: 0,
            services: Settings::load(&services_file()),
            export: None,
            export_told: -1,
            preview_error: String::new(),
            board: None,
            only: None,
        };
        e.adopt(None);
        Ok(e)
    }

    pub fn id(&self) -> &str {
        &self.p.id
    }

    // ---------- the document ----------

    /// Takes `p` (`None`: the one it has) as the project to show.
    fn adopt(&mut self, p: Option<Project>) {
        if let Some(p) = p {
            self.fit |= self.p.clips.is_empty() && !p.clips.is_empty();
            let new = p.revision != self.p.revision;
            self.p = Arc::new(p);
            if new {
                self.stepped();
            }
        }
        self.items = track::items(&self.p);
        let there = |id: &String| self.items.iter().any(|i| i.id == *id);
        self.sel.retain(there);
        self.copied.retain(there);
        if self.media_sel.as_ref().is_some_and(|m| self.p.media(m).is_none()) {
            self.media_sel = None;
        }
        if !self.drag.as_ref().is_some_and(Drag::keeps) {
            self.drag = None;
        }
        for i in 0..self.p.clips.len() {
            self.ask_pictures(i);
        }
        for m in self.p.media.iter().filter(|m| visual(m)) {
            self.loader.ask(load::Want::Strip(m.path.clone()));
        }
        self.said = summary::spoken(&self.p);
        self.chosen.retain(|c| self.said.iter().any(|s| s.id == *c));
        self.player.show(self.p.clone());
        self.out.push(Out::All);
    }

    fn ask_pictures(&mut self, i: usize) {
        let c = &self.p.clips[i];
        let (Some(m), Some(tr)) = (self.p.media(&c.media), self.p.track(&c.track)) else { return };
        if tr.kind == "audio" && m.info.audio_tracks > 0 {
            self.loader.ask(load::Want::Peaks(m.path.clone(), c.audio_track));
        }
    }

    /// The assistant changed the project, or a transcript is there.
    pub fn refresh(&mut self) {
        match ops::load(&self.home, &self.p.id) {
            Ok(p) if p.revision != self.p.revision => {
                self.named("plugin.capture.editor.ai", lite_ui::loom::VIOLET);
                self.adopt(Some(p));
                self.say(t("plugin.capture.editor.reloaded"), false);
            }
            Ok(_) => {
                self.said = summary::spoken(&self.p);
                self.out.push(Out::All);
            }
            Err(e) => self.say(&e, true),
        }
    }

    fn say(&mut self, msg: &str, error: bool) {
        self.out.push(Out::Say(msg.to_string(), error));
    }

    /// Does `list` to the project. What has to measure sound first goes on
    /// off the loop.
    fn ops(&mut self, list: Vec<Value>) -> Vec<String> {
        if list.is_empty() {
            return Vec::new();
        }
        self.doing(&list);
        if list.iter().any(|o| matches!(o["op"].as_str(), Some("normalize" | "duck"))) {
            self.off_loop(After::Nothing, move |p| project::apply_all(p, &list));
            return Vec::new();
        }
        self.change(|p| project::apply_all(p, &list))
    }

    fn op(&mut self, o: Value) -> Vec<String> {
        self.ops(vec![o])
    }

    fn change(&mut self, f: impl FnOnce(&mut Project) -> Result<Vec<String>, String>) -> Vec<String> {
        match ops::change(&self.home, &self.p.id, f) {
            Ok((p, ids)) => {
                self.adopt(Some(p));
                ids
            }
            Err(e) => {
                self.say(&e, true);
                self.adopt(None);
                Vec::new()
            }
        }
    }

    fn off_loop(&mut self, after: After, f: impl FnOnce(&mut Project) -> Result<Vec<String>, String> + Send + 'static) {
        let (home, id, done, waker) = (self.home.clone(), self.p.id.clone(), self.done.clone(), self.waker.clone());
        self.working += 1;
        std::thread::spawn(move || {
            let r = ops::change(&home, &id, f);
            done.lock().unwrap_or_else(PoisonError::into_inner).push(Done::Changed(r, after));
            waker.wake();
        });
    }

    pub fn undo(&mut self) {
        if self.step_back() {
            return;
        }
        match ops::undo(&self.home, &self.p.id, None) {
            Ok((p, _)) => self.adopt(Some(p)),
            Err(e) => self.say(&e, true),
        }
    }

    /// Adds files: to an empty project in a row on the timeline, else to the
    /// Media panel.
    pub fn import(&mut self, files: Vec<PathBuf>) {
        let place = self.p.clips.is_empty();
        let after = if place { After::Nothing } else { After::ShowMedia };
        self.bring(files, place, after);
    }

    fn bring(&mut self, files: Vec<PathBuf>, place: bool, after: After) {
        let files: Vec<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
        if files.is_empty() {
            return;
        }
        self.named("plugin.capture.editor.import", lite_ui::loom::BLUE);
        let home = self.home.clone();
        self.off_loop(after, move |p| ops::import(&home, p, &files, place));
        self.out.push(Out::All);
    }

    // ---------- what comes from the threads ----------

    /// The loop was woken: takes what the threads made.
    pub fn woken(&mut self) {
        let done = std::mem::take(&mut *self.done.lock().unwrap_or_else(PoisonError::into_inner));
        for Done::Changed(r, after) in done {
            self.working = self.working.saturating_sub(1);
            match r {
                Ok((p, ids)) => {
                    self.adopt(Some(p));
                    self.imported(ids, after);
                }
                Err(e) => {
                    self.say(&e, true);
                    self.out.push(Out::All);
                }
            }
        }
        if self.loader.take() {
            self.out.push(Out::Area(self.lay.lanes));
            if self.side == Side::Media {
                self.out.push(Out::Area(self.lay.side));
            }
        }
        if self.listening {
            self.listening = matches!(self.hearing(), Some(Ok(_)));
            self.said = summary::spoken(&self.p);
            self.out.push(Out::Panel);
        }
        self.hear_player();
        self.hear_export();
    }

    fn imported(&mut self, ids: Vec<String>, after: After) {
        let Some(id) = ids.last().cloned() else { return };
        match after {
            After::Nothing => {}
            After::ShowMedia => {
                self.media_sel = Some(id);
                self.show_side(Side::Media);
            }
            After::Land(track, at, push) => self.land(&id, track, at, push),
        }
    }

    fn hear_player(&mut self) {
        let before = self.player.time();
        let n = self.player.news();
        if n.picture {
            self.out.push(Out::Area(self.lay.stage));
        }
        if n.moved {
            self.playhead_moved(before);
        }
        if n.state {
            self.out.push(Out::Area(self.lay.stage_box));
            self.out.push(Out::Area(self.lay.transport));
        }
        if n.plan {
            self.out.push(Out::Area(self.lay.ruler));
        }
        if let Some(e) = n.error.filter(|e| *e != self.preview_error) {
            self.say(&i18n::tf("plugin.capture.preview.failed", &[("error", &e)]), true);
            self.preview_error = e;
        }
    }

    // ---------- export ----------

    pub fn exporting(&self) -> bool {
        self.export.as_ref().is_some_and(|e| matches!(e.job().state, "rendering" | "encoding"))
    }

    fn start_export(&mut self, preset: &str) {
        if self.exporting() || self.p.duration() <= 0.0 {
            return;
        }
        let mut pr = Preset::named(preset);
        (pr.from, pr.to) = self.range;
        let waker = self.waker.clone();
        self.export = Some(export::start(self.home.clone(), Project::clone(&self.p), pr, move || waker.wake()));
        self.export_told = -1;
        self.say(t("plugin.capture.export.started"), false);
    }

    fn hear_export(&mut self) {
        let Some(job) = self.export.as_ref().map(Export::job) else { return };
        let percent = (job.progress * 100.0) as i32;
        if percent != self.export_told {
            self.export_told = percent;
            self.out.push(Out::All);
        }
        match job.state {
            "done" => {
                self.export = None;
                if !job.warnings.is_empty() {
                    self.say(&job.warnings.join(" \u{00b7} "), true);
                }
                if let Some(f) = job.output {
                    self.out.push(Out::Exported(f));
                }
            }
            "failed" => {
                self.export = None;
                let e = job.error.unwrap_or_default();
                if e != export::CANCELLED {
                    self.say(&i18n::tf("plugin.capture.export.failed", &[("error", &e)]), true);
                }
            }
            _ => return,
        }
        self.out.push(Out::All);
    }

    // ---------- the bar ----------

    /// Undo, import, a caption and the assistant; the tools too when they have no room
    /// beside the transport, or with `all`, which adds the export.
    pub fn actions(&self, all: bool) -> Vec<Action<'static, Ed>> {
        let tr = i18n::t;
        let mut v = vec![
            Action::named(Ed::Undo, "ui/undo", tr("plugin.capture.editor.undo")),
            Action::named(Ed::Import, "ui/plus", tr("plugin.capture.editor.import")).disabled(self.working > 0),
            Action::named(Ed::Caption, "ui/type", tr("plugin.capture.editor.addCaption")),
            Action::named(Ed::Ai, "ui/magic-wand", tr("plugin.capture.editor.ai")).active(self.side == Side::Ai),
        ];
        if all || !self.lay.tools {
            for (k, icon, name, on) in self.tools() {
                v.push(Action::named(k, icon, name).active(on).in_menu());
            }
        }
        if let Some((icon, name)) = self.export_key().filter(|_| all) {
            v.push(Action::named(Ed::Export, icon, name));
        }
        v
    }

    /// The tools of the timeline and the snap: key, icon, name, whether it is on.
    pub fn tools(&self) -> Vec<(Ed, &'static str, &'static str, bool)> {
        const ICONS: [&str; 6] = ["ui/cursor", "ui/scissors", "ui/ripple", "ui/roll", "ui/slip", "ui/slide"];
        let mut v: Vec<_> = TOOLS.into_iter().zip(ICONS).map(|((tool, _, name), icon)| (Ed::Tool(tool), icon, i18n::t(name), self.tool == tool)).collect();
        v.push((Ed::Snap, "ui/magnet", i18n::t("plugin.capture.tool.snap"), self.snap));
        v
    }

    /// The key button of the top: the export, or what stops it.
    pub fn export_key(&self) -> Option<(&'static str, &'static str)> {
        if self.exporting() {
            Some(("ui/close", i18n::t("plugin.capture.cancel")))
        } else {
            (self.p.duration() > 0.0).then(|| ("ui/download", i18n::t("plugin.capture.export.label")))
        }
    }

    /// The title, with how far an export is.
    pub fn title(&self) -> String {
        match self.export.as_ref().filter(|_| self.exporting()) {
            Some(e) => format!("{} \u{00b7} {}%", self.p.title, (e.job().progress * 100.0) as i32),
            None => self.p.title.clone(),
        }
    }

    // ---------- editing ----------

    fn clip(&self, id: &str) -> Option<&Clip> {
        self.p.clips.iter().find(|c| c.id == id)
    }

    /// The selected clips.
    fn clips(&self) -> Vec<String> {
        self.sel.iter().filter(|s| self.clip(s).is_some()).cloned().collect()
    }

    pub fn seek(&mut self, at: f64) {
        let before = self.player.time();
        self.player.seek(at);
        self.playhead_moved(before);
        if self.side == Side::Clip && !self.player.playing() {
            // Animated values follow the playhead.
            self.out.push(Out::Panel);
        }
    }

    /// Where clips start and end, in order.
    fn edits(&self) -> Vec<f64> {
        let mut v: Vec<f64> = self.p.clips.iter().flat_map(|c| [c.at, c.end()]).chain([0.0, self.p.duration()]).collect();
        v.sort_by(f64::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        v
    }

    fn step_edit(&mut self, forward: bool) {
        let now = self.player.time();
        let to = if forward { self.edits().into_iter().find(|x| *x > now + 1e-3) } else { self.edits().into_iter().rfind(|x| *x < now - 1e-3) };
        if let Some(x) = to {
            self.seek(x);
        }
    }

    fn mark(&mut self, out: bool) {
        let now = self.player.time();
        let (a, b) = &mut self.range;
        if out {
            *b = Some(now);
            *a = a.filter(|a| *a < now);
        } else {
            *a = Some(now);
            *b = b.filter(|b| *b > now);
        }
        self.out.push(Out::All);
    }

    fn split(&mut self, only: Option<String>) {
        let now = self.player.time();
        let inside = |c: &&Clip| now > c.at + 0.05 && now < c.end() - 0.05;
        let mut seen: Vec<&str> = Vec::new();
        let mut list = Vec::new();
        for c in self.p.clips.iter().filter(|c| only.as_ref().is_none_or(|o| *o == c.id)).filter(inside) {
            // Linked clips split together: once each.
            let key = if c.link.is_empty() { c.id.as_str() } else { c.link.as_str() };
            if !seen.contains(&key) {
                seen.push(key);
                list.push(json!({"op": "split_clip", "clip": c.id, "t": now}));
            }
        }
        self.ops(list);
    }

    fn delete(&mut self, ripple: bool) {
        let clips = self.clips();
        let mut list = Vec::new();
        if !clips.is_empty() {
            list.push(json!({"op": if ripple { "ripple_delete" } else { "delete_clip" }, "clips": clips}));
        }
        if !ripple {
            for s in &self.sel {
                if self.p.overlays.iter().any(|o| o.id == *s) {
                    list.push(json!({"op": "delete_overlay", "id": s}));
                } else if self.p.captions.iter().any(|c| c.id == *s) {
                    list.push(json!({"op": "delete_caption", "id": s}));
                }
            }
        }
        if !list.is_empty() {
            self.sel.clear();
            self.ops(list);
        }
    }

    /// A dissolve on the cut nearest the playhead: of `id`, else of the topmost
    /// clip there.
    fn dissolve(&mut self, id: Option<String>) {
        let now = self.player.time();
        let near = |c: &&Clip| !c.ghost && now >= c.at - 0.5 && now <= c.end() + 0.5;
        let c = match id.and_then(|i| self.clip(&i).cloned()) {
            Some(c) => Some(c),
            None => self.p.tracks.iter().rev().filter(|t| t.kind == "video" && !t.locked).find_map(|t| self.p.clips.iter().filter(|c| c.track == t.id).find(near)).cloned(),
        };
        let Some(c) = c else { return };
        let beside = |x: f64, end: bool| self.p.clips.iter().any(|o| o.track == c.track && o.id != c.id && !o.ghost && (x - if end { o.at } else { o.end() }).abs() < 0.02);
        let edge = [("in", c.at, beside(c.at, false)), ("out", c.end(), beside(c.end(), true))].into_iter().filter(|e| e.2).min_by(|a, b| (a.1 - now).abs().total_cmp(&(b.1 - now).abs()));
        match edge {
            Some((edge, ..)) => {
                self.op(json!({"op": "add_transition", "clip": c.id, "edge": edge, "kind": "dissolve", "dur": 1.0}));
            }
            None => self.say(t("plugin.capture.editor.noCut"), false),
        }
    }

    /// Puts the selected media at the playhead: pushing what follows away, or
    /// over what is there.
    fn place(&mut self, push: bool) {
        let Some(m) = self.media_sel.as_ref().and_then(|m| self.p.media(m)) else { return self.say(t("plugin.capture.media.pickFirst"), false) };
        let want = if visual(m) { &self.target_v } else { &self.target_a };
        let mut op = json!({"op": "insert_media", "media": m.id, "at": self.player.time(), "mode": if push { "insert" } else { "overwrite" }});
        if let Some(tr) = want.as_ref().and_then(|w| self.p.track(w)).filter(|tr| fits(m, tr)) {
            op["track"] = json!(tr.id);
        }
        self.op(op);
    }

    /// A media dropped on the timeline.
    fn land(&mut self, media: &str, track: Option<u8>, at: f64, push: bool) {
        let Some(m) = self.p.media(media) else { return };
        let tr = track.and_then(|i| self.p.tracks.get(i as usize));
        if tr.is_some_and(|tr| !fits(m, tr)) {
            return self.say(t("plugin.capture.media.wrongTrack"), false);
        }
        let op = json!({"op": "insert_media", "media": m.id, "at": at, "mode": if push { "insert" } else { "overwrite" }, "track": tr.map_or("new", |tr| tr.id.as_str())});
        self.media_sel = Some(media.to_string());
        self.op(op);
    }

    // ---------- the assistant and the services ----------

    fn chat(&mut self, msg: String) {
        self.out.push(Out::Chat(msg));
    }

    /// Transcribes the voice with the service the user chose, or asks which.
    pub fn transcribe(&mut self) {
        if !self.services.transcribe.chosen() {
            return self.out.push(Out::Form(EdForm::Service(true)));
        }
        let waker = self.waker.clone();
        self.listening = ops::listen(&self.p, &self.services.transcribe, None, move || waker.wake()) > 0;
        self.out.push(Out::All);
    }

    pub fn set_service(&mut self, listen: bool, s: Service) {
        if listen {
            self.services.transcribe = s;
        } else {
            self.services.speak = s;
        }
        if let Err(e) = self.services.save(&services_file()) {
            self.say(&e.to_string(), true);
        }
        self.out.push(Out::All);
    }

    /// How a transcription goes: running (0 to 1), or why it failed.
    fn hearing(&self) -> Option<Result<f32, String>> {
        let states: Vec<_> = self.p.media.iter().filter(|m| m.info.audio_tracks > 0).filter_map(|m| transcribe::state(&m.path)).collect();
        if let Some(s) = states.iter().find(|s| s.state == "running") {
            return Some(Ok(s.progress));
        }
        states.into_iter().find(|s| s.state == "failed").map(|s| Err(s.error.unwrap_or_default()))
    }

    // ---------- time ----------

    /// Playing backwards goes on; when the next step is due.
    pub fn tick(&mut self, now: Instant) {
        if let Some((since, from)) = self.back {
            let at = from - now.saturating_duration_since(since).as_secs_f64();
            if at <= 0.0 {
                self.back = None;
            }
            self.seek(at.max(0.0));
        }
    }

    pub fn wait(&self) -> Option<std::time::Duration> {
        self.back.map(|_| std::time::Duration::from_millis(100))
    }

    /// The scale of the screen: the picture is made for the stage's own pixels.
    pub fn show_at(&mut self, scale: f32) {
        let s = self.lay.stage;
        self.player.set_stage((s.2 * scale).round() as u32, (s.3 * scale).round() as u32);
    }

    pub fn side(&self) -> R {
        self.lay.side
    }

    pub fn timeline(&self) -> R {
        self.lay.tl
    }

    /// Whether the panel and the tracks glide after a turn of the wheel.
    pub fn gliding(&self) -> (bool, bool) {
        (self.col.scroll.running() || self.fields.scrolling(), self.sy.running())
    }

    /// Whether holding `k` down goes on: in a text, through the frames, back
    /// through the changes.
    pub fn repeats(&self, k: &Key) -> bool {
        self.writing() || matches!(k.code, code::LEFT | code::RIGHT | code::UP | code::DOWN) || (k.ctrl && k.letter == Some('z'))
    }

    /// The window is hidden or shows another view: nothing plays there.
    pub fn rest(&mut self) {
        self.back = None;
        self.player.pause();
    }

    /// For the tests (`debug editor`): what the editor is doing.
    pub fn debug(&self) -> Value {
        json!({
            "project": self.p.id,
            "revision": self.p.revision,
            "t": self.player.time(),
            "duration": self.p.duration(),
            "playing": self.player.playing(),
            "waiting": self.player.waiting(),
            "picture": self.player.pic.as_ref().map(|p| [p.width(), p.height()]),
            "clips": self.p.clips.len(),
            "media": self.p.media.len(),
            "selected": self.sel,
            "range": [self.range.0, self.range.1],
            "exporting": self.exporting(),
            "working": self.working,
            "said": self.said.len(),
            "ready": self.player.plan.as_ref().map(|p| p.video.iter().filter(|v| v.state == lite_capture_core::editor::preview::Ready::Ready).count()),
            "pieces": self.player.plan.as_ref().map(|p| p.video.len()),
            "size": self.player.plan.as_ref().map(|p| [p.width, p.height, p.fps]),
            "error": self.preview_error,
            "lanes": self.lay.lanes,
            "stage": self.lay.stage,
            "pps": self.scale.pps,
            "scroll": self.sx,
            "tracks": self.p.tracks.iter().enumerate().map(|(i, t)| json!([t.id, self.lay.tops.get(i)])).collect::<Vec<_>>(),
            "items": self.items.iter().map(|i| json!([i.id, i.track, i.a, i.b])).collect::<Vec<_>>(),
        })
    }

    pub fn range_label(&self) -> Option<String> {
        let (a, b) = self.range;
        (a.is_some() || b.is_some()).then(|| format!("{} \u{2013} {}", timecode(a.unwrap_or(0.0), 1), timecode(b.unwrap_or(self.p.duration()), 1)))
    }

    /// Text and sizes of what is laid out, after the window or the project changed.
    pub fn layout(&mut self, text: &Text, body: R) {
        self.place_all(text, body);
        self.lay_out_side(text);
    }
}
