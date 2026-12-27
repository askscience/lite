//! lite-studio: a music studio (LiteAura's `studio` plugin): a step
//! sequencer, a polyphonic synth, a drum machine and modular patches,
//! arranged on a timeline or launched as loops, mixed and mastered.
//!
//! The engine is Rust from the note to the card (`lite-studio-core`): an
//! audio thread plays the same instruments, effects and mixer an export is
//! rendered with. This program is the window over it:
//!
//! - `ui`: views as lists of items, painted and hit-tested from one list;
//! - `params`: every knob and list, where it lives and what it changes;
//! - `views`, `paint`: what each part of the window holds and looks like;
//! - `input`: pointer and keys; `actions`: what they do to the project;
//! - `work`: files, measures and exports on a thread of their own;
//! - `song`: the AI song page; `jobs`: the processes that write the songs;
//! - `widget`, `mcp`: the desktop widget and the tools for AI clients.
//!
//! Commands (also the messages a running window takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `open <id>` | that project |
//! | `play`, `stop` | the project from its start, silence |
//! | `track <id>` | a saved pattern on a new track (the assistant made it) |
//! | `changed <id>` | that project was changed by the assistant |
//! | `refresh` | read the lists again |
//! | `song <id>` | an AI song moved on |
//! | `provider` | who writes AI songs changed in Settings |

mod actions;
mod history;
mod input;
mod jobs;
mod mcp;
mod notes_fx;
mod paint;
mod params;
mod piano;
mod picks;
mod record;
mod song;
mod ui;
mod views;
mod widget;
mod work;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_studio_core::dj;
use lite_studio_core::edit::{self, Durations, Launcher, Sketch};
use lite_studio_core::engine::{Arrangement, ArrangementClip, EffectConfig, MidiFxConfig, TrackConfig, VoiceConfig};
use lite_studio_core::files::{AudioInfo, Entry as AudioFile};
use lite_studio_core::grid::{GridCable, GridModule, GridPatch};
use lite_studio_core::rt::{Player, Tuning};
use lite_studio_core::share;
use lite_studio_core::store;
use lite_studio_core::MIGRATIONS;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::compact;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::fader::Meter;
use lite_ui::feedback::Toast;
use lite_ui::field::TextField;
use lite_ui::keys::Key;
use lite_ui::menu::{ContextMenu, Menu};
use lite_ui::panes::PaneStack;
use lite_ui::timeline::Scale;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Top};
use lite_ui::{i18n, Canvas, Text, R};

use ui::{Hit, Owner, View, Zone, F, M, S};
use work::{Measure, Worker};

pub const APP: &str = "lite-studio";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
pub const BAR: f32 = top::H;
/// The player at the foot.
pub const FOOTER: f32 = 52.0;
/// The app's own tint.
const OWN: Tint = Tint::new(310.0, 0.04);
/// A project that has a name saves itself this long after the last edit.
const AUTOSAVE: Duration = Duration::from_secs(3);

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn data_dir() -> PathBuf {
    lite_core::paths::data_dir("studio")
}

/// What can be made again: the clips rendered ahead.
fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache")).join("lite/studio")
}

pub fn open_db() -> Option<Db> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let db = Db::open_file(&dir.join("studio.db")).ok()?;
    db.migrate(MIGRATIONS).ok()?;
    Some(db)
}

/// What the engine needs to know of this machine: where SoundFonts are, how
/// much memory a render may take. For the window and the MCP server alike.
pub fn setup_core() {
    lite_studio_core::dsp::sampler::set_dir(data_dir().join("soundfonts"));
    lite_studio_core::mix::use_recordings(cache_dir().join("stems"));
    lite_studio_core::plug::use_cache(cache_dir().join("plugins"));
    let free = lite_hw::mem_available(std::path::Path::new("/"));
    if free > 0 {
        lite_studio_core::mix::set_memory(free * 2 / 5);
    }
}

/// Where playback starts from, before it has measured this machine.
pub fn tuning() -> Tuning {
    if lite_hw::machine().is_minimal() {
        Tuning::slow()
    } else {
        Tuning::fast()
    }
}

/// What is being edited.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sel {
    None,
    /// A clip of the arrangement.
    Arr(usize),
    /// A clip of the launcher: track, scene.
    Lch(usize, usize),
    /// A bus: a track with no clips.
    Bus(usize),
}

/// What the body of the window shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Body {
    Arranger,
    Launcher,
    Split,
    SynthMe,
    WaveMe,
}

pub const BODIES: [Body; 5] = [Body::Arranger, Body::Launcher, Body::Split, Body::SynthMe, Body::WaveMe];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Editor,
    Devices,
    Mixer,
    /// The launcher's live effects.
    Dj,
}

pub const PAGES: [Page; 4] = [Page::Editor, Page::Devices, Page::Mixer, Page::Dj];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Body,
    Detail,
    Browser,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Projects,
    Audio,
    Patterns,
    Instruments,
    Effects,
    Presets,
    Song,
}

pub const TABS: [Tab; 7] = [Tab::Projects, Tab::Audio, Tab::Patterns, Tab::Instruments, Tab::Effects, Tab::Presets, Tab::Song];

/// What choosing an instrument in the browser is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Browse {
    Plain,
    AddTrack,
    AddVoice,
    /// The file of the selected voice.
    Sample,
    /// The recorded space of a reverb.
    Space(ui::Slot),
    /// An effect for a track, or for the master.
    Insert(ui::Owner),
}

impl Browse {
    /// The browser chooses a sound for a device, and stays for the next try.
    pub fn picks(self) -> bool {
        matches!(self, Browse::Sample | Browse::Space(_))
    }
}

/// The views of the window, in painting order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum V {
    Arr,
    Lch,
    /// The builder's page: SynthMe, WaveMe.
    Build,
    /// The strip over the detail panel.
    Strip,
    Detail,
    /// The open insert's knobs, beside the mixer.
    Insert,
    /// The keys to play, over the foot.
    Piano,
    Browser,
}

pub const VIEWS: [V; 8] = [V::Arr, V::Lch, V::Build, V::Strip, V::Detail, V::Insert, V::Piano, V::Browser];

/// SynthMe's instrument.
#[derive(Clone, Debug)]
pub struct MySynth {
    pub name: String,
    pub synth: HashMap<String, f64>,
    pub midi: Vec<MidiFxConfig>,
    pub fx: Vec<EffectConfig>,
}

impl Default for MySynth {
    fn default() -> MySynth {
        let synth = [("o1w", 2.0), ("o2w", 3.0), ("detune", 0.1), ("mix", 0.5), ("noise", 0.0), ("ftype", 0.0), ("cutoff", 2000.0), ("res", 1.0), ("drive", 2.0), ("attack", 0.005), ("decay", 0.2), ("sustain", 0.6), ("release", 0.3)];
        MySynth { name: "My Synth".into(), synth: synth.map(|(k, v)| (k.to_string(), v)).into(), midi: Vec::new(), fx: Vec::new() }
    }
}

impl MySynth {
    /// The page's knobs as the engine's parameters: its mix is the two
    /// oscillators' levels, its detune the second one's pitch.
    pub fn params(&self) -> HashMap<String, f64> {
        let mut m = self.synth.clone();
        if let Some(x) = m.remove("mix") {
            m.insert("a_level".into(), 1.0 - x);
            m.insert("b_level".into(), x);
        }
        if let Some(d) = m.remove("detune") {
            m.insert("b_semi".into(), d);
        }
        m
    }
}

/// A module of the patch being built, with its place on the canvas.
#[derive(Clone, Debug)]
pub struct Module {
    pub id: String,
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub params: HashMap<String, f64>,
}

/// WaveMe's patch.
#[derive(Clone, Debug)]
pub struct Patch {
    pub name: String,
    pub modules: Vec<Module>,
    pub cables: Vec<GridCable>,
}

impl Default for Patch {
    fn default() -> Patch {
        let m = |id: &str, kind: &str, i: f32| Module { id: id.into(), kind: kind.into(), x: 16.0 + i * 200.0, y: 24.0, params: HashMap::new() };
        let c = |a: &str, b: &str| GridCable { from: (a.into(), "out".into()), to: (b.into(), "in".into()), amount: None };
        Patch { name: "My Grid".into(), modules: vec![m("m1", "osc", 0.0), m("m2", "filter", 1.0), m("m3", "env", 2.0), m("m4", "out", 3.0)], cables: vec![c("m1", "m2"), c("m2", "m3"), c("m3", "m4")] }
    }
}

impl Patch {
    pub fn patch(&self) -> GridPatch {
        GridPatch { modules: self.modules.iter().map(|m| GridModule { id: m.id.clone(), kind: m.kind.clone(), params: m.params.clone() }).collect(), cables: self.cables.clone() }
    }
}

/// What the pointer is dragging.
#[derive(Clone, Debug)]
pub enum Drag {
    /// A knob, by height; `moved`: it turned.
    Knob { hit: Hit, dial: lite_ui::dial::Dial, log: bool },
    /// A fader: its place, where a fine drag began.
    Fader { p: ui::P, at: R, from: (f32, f32) },
    /// Clips: the pointer at the start, the clip as it was, whether it moves
    /// yet, copies, or cuts when it did not move.
    Clip { i: usize, start: (f32, f32), before: Box<ArrangementClip>, moved: bool, copy: bool },
    ClipStart { i: usize, x: f32, before: Box<ArrangementClip>, moved: bool },
    ClipEnd { i: usize, x: f32, beats: f64, moved: bool },
    End { x: f32, length: f64 },
    Point { track: usize, lane: usize, point: usize },
    /// Several clips together: `uid` is the one pressed, `track` where the pointer was.
    Clips { uid: u32, start: (f32, f32), track: Option<usize>, before: Vec<lite_studio_core::pick::Was>, moved: bool, copy: bool },
    /// Notes, `i` the one pressed, with what they were; `new`: just written.
    Notes { i: usize, start: (f32, f32), before: Vec<(usize, lite_studio_core::engine::NoteOverride)>, stretch: bool, copy: bool, moved: bool, new: bool },
    /// The rectangle that selects.
    Marquee(Box<picks::Drawn>),
    /// Painting steps on or off across the grid.
    Steps { on: bool, last: (usize, usize) },
    Module { i: usize, start: (f32, f32), at: (f32, f32) },
    /// A cable from a port: module, port, whether it is an input.
    Cable { module: usize, port: usize, input: bool, to: (f32, f32) },
    /// Selecting text.
    Write(ui::Area),
    /// A held pad of the launcher's effects.
    Hold { track: u8, key: dj::Key },
    /// The pad that moves two effects at once.
    Xy { at: R },
    /// The steps of a modulator: track, which.
    Bars { t: u8, m: u8, at: R },
    Row { on: notes_fx::NoteFx, how: notes_fx::RowDrag, at: R },
    /// A cut of a sample: which.
    Slice { n: usize, at: R },
    /// A band of an equalizer: which.
    Curve { slot: ui::Slot, band: usize, at: R },
    /// The piano: each key it slides over sounds.
    Play,
    /// Empty ground: the view follows the pointer.
    Pan { v: V, at: (f32, f32) },
}

/// A question the window asks.
pub enum Ask {
    OpenProject(String),
    NewProject,
    /// The assistant changed the open project: load it over the edits?
    Reload(String),
    DeleteProject(String),
    DeletePattern(String),
    /// A song that costs money.
    Song(Box<jobs::Job>),
}

/// A line of the browser.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Header,
    NewProject,
    /// The way to the AI song page.
    Song,
    Project(usize),
    Audio(usize),
    Pattern(usize),
    Kind(usize),
    /// A saved SynthMe instrument or WaveMe patch.
    Mine(usize),
    Effect(usize),
    /// A plug-in, by its kind.
    Plugin(&'static str),
    Factory(usize),
    Preset(usize),
}

pub struct Studio {
    pub win: Id,
    pub w: f32,
    pub h: f32,
    pub text: RefCell<Text>,
    pub db: Db,
    pub minimal: bool,

    pub arr: Arrangement,
    pub arr_id: Option<String>,
    next_uid: u32,
    pub lch: Launcher,
    /// The scene each launcher track should play.
    pub scenes: Vec<Option<u16>>,
    pub history: history::History,
    /// The track whose line is waiting for a knob.
    pub connect: Option<usize>,
    /// The modulator that waits in its place, of that track.
    pub link: Option<u8>,
    /// What the modulators move: track, path, by what.
    pub moving: Vec<(usize, String, Vec<lite_studio_core::mods::LaneMod>)>,
    /// The cut tool is on.
    pub cutting: bool,
    /// Where a cut would fall: the clip and the beat.
    pub cut_at: Option<(usize, f64)>,
    /// The launcher's live knobs, and what they follow.
    pub dj: dj::Vals,
    /// The track the two-way pad moves.
    pub dj_track: u8,
    /// Launch quantization and the riser's length, as places in their lists.
    pub quant: usize,
    pub riser_bars: usize,
    pub sel: Sel,
    /// The last press was in the editor: Del is about its notes, not the clip.
    pub in_editor: bool,
    /// The note of the selected voice that Del removes.
    pub note: Option<usize>,
    /// What is selected with them.
    pub picks: picks::Picks,
    /// The lane the rows of the note effects show.
    pub row_lane: u8,
    pub voice: usize,
    pub pad: usize,
    pub dirty: bool,
    save_at: Option<Instant>,
    pub arrs: Vec<store::ArrRow>,
    pub patterns: Vec<store::Row>,
    pub presets: Vec<store::PresetRow>,
    pub files: Option<Vec<AudioFile>>,
    pub infos: HashMap<String, Result<AudioInfo, String>>,
    pub lens: Durations,
    /// The factory's presets by instrument.
    pub factory: serde_json::Value,

    pub player: Player,
    pub rec: record::Recorder,
    pub piano: piano::Piano,
    pub start_beat: f64,
    pub looped: bool,
    pub metronome: bool,
    /// What the preview plays: the editor's pattern, a builder's, a file.
    pub previewing: Preview,
    pub preview_started: bool,
    next_frame: Instant,
    /// Playback asked for and not heard yet.
    pub waiting: Option<Instant>,

    pub worker: Worker,
    pub measure: Option<Measure>,
    /// The project's version, and the one last sent to be measured.
    pub version: u64,
    measured: u64,
    measure_at: Option<Instant>,
    pub busy_export: bool,
    /// What the last export was written as.
    pub format: lite_studio_core::sound::Format,
    /// When the load was last written.
    load_at: Instant,

    pub body: Body,
    pub page: Page,
    pub detail_open: bool,
    pub panes: PaneStack<Pane>,
    pub browser_open: bool,
    pub tab: Tab,
    pub browse: Browse,
    pub search: TextField,
    pub entries: Vec<Entry>,
    pub songs: song::Songs,
    pub views: [View; VIEWS.len()],
    /// Something changed since the views were laid out.
    pub stale: bool,
    pub top: Top<Hit>,
    /// The project's title in the top, and the player at the foot.
    pub bar_items: Vec<ui::Item>,
    pub scale: Scale,
    pub auto_open: HashSet<String>,
    pub sketches: RefCell<HashMap<u32, (u64, Rc<Sketch>)>>,
    pub fill: (u32, u32),
    pub insert: Option<(Owner, u8)>,
    /// Which of its controls a plug-in shows, by the page.
    pub plug_page: HashMap<ui::Slot, usize>,
    pub my: MySynth,
    pub patch: Patch,

    pub fx: Fades<Hit>,
    fx_running: bool,
    pub hover_cell: Option<(usize, usize)>,
    /// The editor's grid: one of [`params::GRIDS`].
    pub grid_at: usize,
    pub drag: Option<Drag>,
    pub key_down: Option<i32>,
    /// The last press, to tell a double click.
    last_press: Option<(Instant, Hit)>,
    pub editing: Option<(F, TextField)>,
    pub select: Option<(S, Menu)>,
    pub menu: Option<ContextMenu>,
    pub menu_at: (f64, usize),
    pub ask: Option<(Confirm, Ask)>,
    pub prompt: Option<Prompt>,
    /// What the prompt's answer is for.
    pub prompt_for: F,
    pub toast: Toast,
    pub readout: String,
    pub meters: HashMap<M, Meter>,
    /// Those that moved since the last look.
    pub moved: Vec<M>,
    /// The frequencies behind the curve on screen, and when they were read.
    pub spectrum: lite_studio_core::scope::Spectrum,
    pub spectrum_at: Instant,
    /// What moves with playback as last painted.
    pub shown: Shown,
}

/// What a preview is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    None,
    Pattern,
    Builder,
    File(String),
}

/// The moving parts as last painted: only what differs is painted again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// The playhead's place in the arranger's content.
    pub head: Option<f32>,
    pub step: Option<usize>,
    /// Bars, beats, sixteenths and the clock; the sixteenth and the tenth of
    /// a second they say.
    pub time: String,
    pub at: (u64, u64),
    pub beat: Option<bool>,
    /// Percent.
    pub load: u32,
    pub launch: Vec<lite_studio_core::rt::LaunchState>,
}

impl Studio {
    pub fn compact(&self) -> bool {
        compact::is_compact(self.w)
    }

    pub fn view(&self, v: V) -> &View {
        &self.views[v as usize]
    }

    /// The pattern being edited.
    pub fn pattern(&self) -> Option<&TrackConfig> {
        match self.sel {
            Sel::None | Sel::Bus(_) => None,
            Sel::Arr(i) => self.arr.clips.get(i).filter(|c| c.audio.is_none()).map(|c| &c.pattern),
            Sel::Lch(t, s) => self.lch.clip(t, s),
        }
    }

    pub fn pattern_mut(&mut self) -> Option<&mut TrackConfig> {
        match self.sel {
            Sel::None | Sel::Bus(_) => None,
            Sel::Arr(i) => self.arr.clips.get_mut(i).filter(|c| c.audio.is_none()).map(|c| &mut c.pattern),
            Sel::Lch(t, s) => self.lch.clip_mut(t, s),
        }
    }

    pub fn voice(&self) -> Option<&VoiceConfig> {
        self.pattern()?.voices.get(self.voice)
    }

    pub fn effect(&self, s: ui::Slot) -> Option<&EffectConfig> {
        match s {
            ui::Slot::Voice(i) => self.voice()?.fx.get(i as usize),
            ui::Slot::Pad(i) => self.voice()?.pads.get(self.pad)?.fx.get(i as usize),
            ui::Slot::Track(t, i) => self.arr.tracks.get(t as usize)?.fx.get(i as usize),
            ui::Slot::Master(i) => self.arr.master_fx.get(i as usize),
            ui::Slot::Mine(i) => self.my.fx.get(i as usize),
        }
    }

    pub fn with_effect(&mut self, s: ui::Slot, f: impl FnOnce(&mut EffectConfig)) {
        let e = match s {
            ui::Slot::Voice(i) => {
                return self.with_voice(|v| {
                    if let Some(e) = v.fx.get_mut(i as usize) {
                        f(e)
                    }
                })
            }
            ui::Slot::Pad(i) => {
                return self.with_pad(|p| {
                    if let Some(e) = p.fx.get_mut(i as usize) {
                        f(e)
                    }
                })
            }
            ui::Slot::Track(t, i) => self.arr.tracks.get_mut(t as usize).and_then(|t| t.fx.get_mut(i as usize)),
            ui::Slot::Master(i) => self.arr.master_fx.get_mut(i as usize),
            ui::Slot::Mine(i) => self.my.fx.get_mut(i as usize),
        };
        if let Some(e) = e {
            f(e)
        }
    }

    /// The pad in hand of a drum kit.
    pub fn with_pad(&mut self, f: impl FnOnce(&mut lite_studio_core::engine::PadConfig)) {
        let i = self.pad;
        self.with_voice(|v| {
            if let Some(p) = v.pads.get_mut(i) {
                f(p)
            }
        });
    }

    pub fn with_voice(&mut self, f: impl FnOnce(&mut VoiceConfig)) {
        let i = self.voice;
        let Some(p) = self.pattern_mut() else { return };
        let kinds: Vec<String> = p.voices.iter().map(|v| v.kind.clone()).collect();
        let Some(v) = p.voices.get_mut(i) else { return };
        let before = share::sound_of(v);
        f(v);
        // The other clips of the track follow, not what is written in them.
        if !p.own_sound {
            let after = share::sound_of(&p.voices[i]);
            self.each_follower(|to| share::spread(&kinds, i, &before, &after, to));
        }
    }

    /// The patterns that share the selected one's track.
    pub fn each_follower(&mut self, f: impl FnOnce(&mut dyn Iterator<Item = &mut TrackConfig>)) {
        match self.sel {
            Sel::None | Sel::Bus(_) => {}
            Sel::Arr(i) => f(&mut share::others(&mut self.arr, i)),
            Sel::Lch(t, s) => f(&mut self.lch.others(t, s)),
        }
    }

    pub fn with_pattern(&mut self, f: impl FnOnce(&mut TrackConfig)) {
        let Some(p) = self.pattern_mut() else { return };
        let before = p.fx.clone();
        f(p);
        if !p.own_sound && p.fx != before {
            let after = p.fx.clone();
            self.each_follower(|to| share::spread_bus(&before, &after, to));
        }
    }

    pub fn arr_clip(&self) -> Option<&ArrangementClip> {
        match self.sel {
            Sel::Arr(i) => self.arr.clips.get(i),
            _ => None,
        }
    }

    pub fn audio_clip(&self) -> Option<&ArrangementClip> {
        self.arr_clip().filter(|c| c.audio.is_some())
    }

    pub fn clip_audio_len(&self) -> f64 {
        self.audio_clip().and_then(|c| c.audio.as_ref()).and_then(|a| self.lens.get(&a.src)).copied().unwrap_or(0.0)
    }

    pub fn clip_beats(&self, c: &ArrangementClip) -> f64 {
        edit::clip_beats(c, self.arr.bpm, &self.lens)
    }

    pub fn shows_arranger(&self) -> bool {
        matches!(self.body, Body::Arranger | Body::Split)
    }

    pub fn shows_launcher(&self) -> bool {
        matches!(self.body, Body::Launcher | Body::Split)
    }

    pub fn mark(&self, cx: &mut Cx<Self>, r: R) {
        cx.mark_area(self.win, lite_ui::geom::inflate(r, 4.0));
    }

    /// View `v` scrolled, or is on its way. The browser is a list: its pixels move.
    pub fn mark_view(&self, cx: &mut Cx<Self>, v: V) {
        let view = self.view(v);
        if v == V::Browser && !view.sx.running() {
            if view.is_shown() {
                cx.mark_scroll(self.win, view.zone_rect(Zone::Main), &view.sy);
            }
        } else {
            self.mark(cx, view.area);
        }
    }

    pub fn say(&mut self, cx: &mut Cx<Self>, msg: impl Into<String>, error: bool) {
        self.toast.show(msg.into(), error);
        self.place_toast();
        cx.mark(self.win);
    }

    /// Over the player at the foot; before the window has a size, it waits.
    fn place_toast(&mut self) {
        if self.w > 0.0 && self.toast.shown() {
            self.toast.place_in(&self.text.borrow(), (0.0, 0.0, self.w, self.h - FOOTER));
        }
    }

    /// Lays the window out again at the next frame, however many edits come
    /// before it.
    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.stale = true;
        cx.mark(self.win);
    }

    pub fn start_fades(&mut self) {
        self.fx_running = true;
    }

    /// Shows a piano key pressed for a moment.
    pub fn hold_key(&mut self) {
        self.next_frame = Instant::now() + Duration::from_millis(160);
    }

    /// Time between two looks at playback.
    fn frame(&self) -> Duration {
        Duration::from_millis(if self.minimal { 80 } else { 33 })
    }

    fn alive(&self) -> bool {
        !self.player.shared.asleep.load(std::sync::atomic::Ordering::Relaxed) || self.player.is_playing() || self.watches_record()
    }
}

impl App for Studio {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if (self.w, self.h) != (w as f32, h as f32) {
            let first = self.w == 0.0;
            self.w = w as f32;
            self.h = h as f32;
            self.layout();
            if first {
                self.fit();
                self.layout();
            }
            self.place_toast();
        }
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.close(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        self.on_pointer(cx, id, ev);
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        self.on_key(cx, key);
    }

    fn key_place(&mut self, cx: &mut Cx<Self>, place: u32, down: bool) -> bool {
        self.on_place(cx, place, down)
    }

    fn key_repeat(&self) -> bool {
        self.editing.is_some() || self.prompt.is_some() || self.search.focused || self.songs.focus.is_some()
    }

    fn takes_drops(&self) -> bool {
        true
    }

    fn drag_over(&mut self, _cx: &mut Cx<Self>, _id: Id, at: Option<(f32, f32)>, picture: bool) -> bool {
        at.is_some() && !picture && self.prompt.is_none()
    }

    fn dropped(&mut self, _cx: &mut Cx<Self>, _id: Id, at: (f32, f32), what: lite_ui::dnd::Dropped) {
        if let lite_ui::dnd::Dropped::Files(f) = what {
            self.take_files(f, at);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        cx.mark(self.win);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if self.fx_running {
            let running = self.fx.running();
            self.fx_running = !running.is_empty();
            for k in running {
                self.mark_hit(cx, k);
            }
        }
        if self.panes.running() {
            self.panes.tick();
            cx.mark(self.win);
        }
        for v in VIEWS {
            if self.view(v).running() || v == V::Browser {
                self.mark_view(cx, v);
            }
        }
        self.marquee_tick(cx);
        if self.toast.expire(now) {
            cx.mark(self.win);
        }
        self.finished(cx);
        self.player_events(cx);
        self.show_keys(cx);
        if self.save_at.is_some_and(|t| now >= t) {
            self.save_at = None;
            self.autosave(cx);
        }
        if self.measure_at.is_some_and(|t| now >= t) {
            self.measure_at = None;
            self.start_measure();
        }
        if self.key_down.is_some() && now >= self.next_frame {
            self.key_down = None;
            self.mark(cx, self.view(V::Detail).area);
        }
        self.song_paste(cx);
        self.fresh();
        self.song_tick(cx, now);
        if self.alive() && now >= self.next_frame {
            self.next_frame = now + self.frame();
            self.follow(cx);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.panes.running() || self.marquee_runs() || VIEWS.iter().any(|v| self.view(*v).running())
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Duration> = self.toast.deadline().map(|t| t.saturating_duration_since(now));
        let mut take = |t: Instant| {
            let d = t.saturating_duration_since(now) + Duration::from_millis(1);
            next = Some(next.map_or(d, |n| n.min(d)));
        };
        if self.alive() || self.key_down.is_some() {
            take(self.next_frame);
        }
        if let Some(t) = self.save_at {
            take(t);
        }
        if let Some(t) = self.measure_at {
            take(t);
        }
        if let Some(t) = self.songs.next {
            take(t);
        }
        next
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = vec![self.player.fd(), self.worker.fd()];
        v.extend(self.songs.fd());
        v.extend(self.piano_fd());
        v
    }

    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
        if let Some(h) = chrome::pick(self.menu_list(), n) {
            self.press(cx, h, 0.0, 0.0);
        }
    }
}

fn main() {
    let first = std::env::args().nth(1);
    // `lite-studio --mcp`: the MCP server on stdin/stdout, no window.
    if first.as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    if first.as_deref() == Some("--widgets") {
        return widget::run();
    }
    if first.as_deref() == Some(jobs::FLAG) {
        std::process::exit(jobs::run(&std::env::args().nth(2).unwrap_or_default()));
    }
    lite_ai::http::enable_https();
    let line = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let msg = if line.is_empty() { "show".to_string() } else { line };
    if app::send(APP, &msg) {
        return;
    }
    setup_core();
    let Some(db) = open_db() else {
        eprintln!("{APP}: cannot open {}", data_dir().join("studio.db").display());
        std::process::exit(1);
    };
    // The audio thread first: it keeps the priority this window gives up.
    let player = Player::new(home(), cache_dir().join("stems"), lite_audio::Spec::from_env(), tuning());
    lite_studio_core::rt::give_way(2);
    app::run(APP, move |cx: &mut Cx<Studio>| {
        let win = cx.open_window(WindowSpec { app_id: APP, title: "Studio".into(), size: (1120, 720), min_size: (320, 420) });
        cx.set_window_controls(win, Some(top::CY));
        cx.set_tint(win, Some(OWN));
        let mut s = Studio {
            win,
            w: 0.0,
            h: 0.0,
            text: RefCell::new(Text::new()),
            db,
            minimal: lite_hw::machine().is_minimal(),
            arr: edit::blank(i18n::t("plugin.studio.project.untitled")),
            arr_id: None,
            next_uid: 0,
            lch: actions::load_launcher(),
            scenes: Vec::new(),
            history: history::History::default(),
            connect: None,
            link: None,
            moving: Vec::new(),
            cutting: false,
            cut_at: None,
            dj: dj::Vals::default(),
            dj_track: 0,
            quant: 2,
            riser_bars: 1,
            sel: Sel::None,
            in_editor: false,
            note: None,
            picks: picks::Picks::default(),
            row_lane: 0,
            voice: 0,
            pad: 0,
            dirty: false,
            save_at: None,
            arrs: Vec::new(),
            patterns: Vec::new(),
            presets: Vec::new(),
            files: None,
            infos: HashMap::new(),
            lens: Durations::new(),
            factory: lite_studio_core::catalog::factory_presets(),
            player,
            rec: Default::default(),
            piano: Default::default(),
            start_beat: 0.0,
            looped: false,
            metronome: false,
            previewing: Preview::None,
            preview_started: false,
            next_frame: Instant::now(),
            waiting: None,
            worker: Worker::new(home()),
            measure: None,
            version: 0,
            measured: 0,
            measure_at: None,
            busy_export: false,
            format: Default::default(),
            load_at: Instant::now(),
            body: Body::Arranger,
            page: Page::Editor,
            detail_open: true,
            panes: PaneStack::new(&[Pane::Body, Pane::Detail, Pane::Browser]),
            browser_open: false,
            tab: Tab::Projects,
            browse: Browse::Plain,
            search: TextField::new(""),
            entries: Vec::new(),
            songs: song::Songs::new(),
            views: Default::default(),
            stale: false,
            top: Top::default(),
            bar_items: Vec::new(),
            scale: Scale::new(28.0),
            auto_open: HashSet::new(),
            sketches: RefCell::new(HashMap::new()),
            fill: (4, 0),
            insert: None,
            plug_page: HashMap::new(),
            my: MySynth::default(),
            patch: Patch::default(),
            fx: Fades::default(),
            fx_running: false,
            hover_cell: None,
            grid_at: params::GRID,
            drag: None,
            key_down: None,
            last_press: None,
            editing: None,
            select: None,
            menu: None,
            menu_at: (0.0, 0),
            ask: None,
            prompt: None,
            prompt_for: F::Bpm,
            toast: Toast::default(),
            readout: String::new(),
            meters: HashMap::new(),
            moved: Vec::new(),
            spectrum: Default::default(),
            spectrum_at: Instant::now(),
            shown: Shown::default(),
        };
        s.arr.bpm = s.lch.bpm;
        s.history.reset(&s.arr, &s.lch);
        s.read_lists();
        s.command(cx, &msg);
        s
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builders_make_what_the_engine_plays() {
        let my = MySynth::default();
        let p = my.params();
        assert_eq!((p["a_level"], p["b_level"], p["b_semi"], p.get("mix")), (0.5, 0.5, 0.1, None));
        let patch = Patch::default().patch();
        assert!(lite_studio_core::grid::GridEngine::compile(&patch, 1, 44_100.0).is_ok());
    }
}
