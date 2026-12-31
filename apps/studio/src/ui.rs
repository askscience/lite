//! The window's building blocks: a view is a list of items (buttons, knobs,
//! clips...) at places in its content, scrolled two ways under a head row and
//! a head column. The same list is painted and hit-tested, and it is built
//! from the layout, never while painting, so a partial repaint cannot lose a
//! click (docs/lite-ui.md, "Hit lists and partial paints").

use lite_studio_core::strip::Key;
use crate::maker::{Source, G};
use crate::notes_fx::NoteFx;
use lite_ui::button::ButtonKind;
use lite_ui::canvas::fill_rrect;
use lite_ui::geom::{inside, overlaps, R};
use lite_ui::scroll::Scroll;
use lite_ui::{theme, Canvas, Weight};

/// A number to turn: where it lives in the project.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum P {
    /// The selected voice.
    Synth(Key),
    VLevel,
    VPan,
    VAccent,
    VOctave,
    VDegree,
    VFx(u8, Key),
    /// The selected pad of a drum kit: its sound, its level and place, its effects.
    Pad(Key),
    PadLevel,
    PadPan,
    PadFx(u8, Key),
    /// A note effect of the voice.
    VMidi(u8, Key),
    /// The selected pattern's bus.
    Bus(Key),
    Macro(u8),
    MacroAmount(u8, u8),
    /// The selected audio clip.
    ClipGain,
    ClipOffset,
    /// The tempo of its file, and how much higher it is played.
    ClipTempo,
    ClipPitch,
    FadeIn,
    FadeOut,
    /// Mixer strips.
    Level(u8),
    Pan(u8),
    SendReverb(u8),
    SendDelay(u8),
    /// A send of a track to a bus: which of its own.
    To(u8, u8),
    /// A modulator's: track, which, parameter.
    Mod(u8, u8, Key),
    /// How far a modulator moves a knob: track, which, which of its knobs.
    ModTo(u8, u8, u8),
    TrackFx(u8, u8, Key),
    ReverbLevel,
    DelayLevel,
    Reverb(Key),
    Delay(Key),
    Master,
    MasterFx(u8, Key),
    /// The arrangement's `fx`.
    Main(Key),
    LaunchLevel(u8),
    LaunchPan(u8),
    /// A module of the instrument's patch: which, parameter.
    Patch(u8, Key),
    /// A live knob of the launcher: track, which.
    Dj(u8, lite_studio_core::dj::Key),
    /// How hard the computer's keys strike.
    KeysForce,
}

/// A choice from a list.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum S {
    Steps,
    /// The parts of a beat notes are written on.
    Grid,
    Tuning,
    Swing,
    Hits,
    Rotation,
    Kind,
    /// A parameter whose values have names.
    Named(P),
    AddFx,
    AddMidi,
    AddPadFx,
    PadKind,
    MacroPath(u8, u8),
    Lane(u8, u8),
    /// The parameter a new line moves, by name.
    Connect(u8),
    GateRate(u8),
    Quant,
    RiserBars,
    AddTrackFx(u8),
    AddMasterFx,
    /// Where a track goes: the mix, or a bus.
    Out(u8),
    AddSend(u8),
    /// The track an effect listens to: track, effect.
    Side(u8, u8),
    AddMod(u8),
    /// The track a follower listens to: track, modulator.
    ModSide(u8, u8),
    ModCount(u8, u8),
    DelaySync,
    Loudness,
    /// The instrument SynthMe or WaveMe is open on, and its sound.
    Maker,
    Sounds,
    /// What the instrument's own LFO, envelope or keys move next.
    AddRoute,
    /// An effect, on the sound or on the notes.
    AddAny,
    AddModule,
    /// The notes a patch plays together.
    PatchNotes,
    /// The knobs of a macro: choosing one puts it in, or takes it out.
    MacroKnobs(u8),
    SongLength,
    /// What an export is written as; choosing exports.
    Export,
    /// What a track is recorded from.
    Arm(u8),
}

/// A line of text that can be edited in place.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum F {
    Title,
    Bpm,
    Clip,
    Pad,
    Track(u8),
    LaunchTrack(u8),
    Project(u16),
    /// The name a sound is saved under.
    Sound,
    Search,
    SongTitle,
}

/// A text of several lines.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Area {
    Style,
    Lyrics,
}

/// The AI song page. A number: which of the songs under way.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SongHit {
    /// The page itself, from the bar.
    Open,
    /// Settings, to choose who writes.
    Choose,
    Instrumental,
    Tempo,
    Generate,
    Stop(u8),
    Put(u8),
    Dismiss(u8),
}

/// A chain of inserts.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Owner {
    Track(u8),
    Master,
}

/// An effect, wherever it stands: on the selected voice, on a track, on the
/// master.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slot {
    Voice(u8),
    /// Of the selected pad.
    Pad(u8),
    Track(u8, u8),
    Master(u8),
}

/// A voice's instrument, where a plug-in's pages are remembered.
pub const INSTRUMENT: Slot = Slot::Voice(u8::MAX);

impl Slot {
    pub fn knob(self, k: Key) -> P {
        match self {
            Slot::Voice(i) => P::VFx(i, k),
            Slot::Pad(i) => P::PadFx(i, k),
            Slot::Track(t, i) => P::TrackFx(t, i, k),
            Slot::Master(i) => P::MasterFx(i, k),
        }
    }

    /// The effect a knob belongs to.
    pub fn of(p: P) -> Option<(Slot, Key)> {
        Some(match p {
            P::VFx(i, k) => (Slot::Voice(i), k),
            P::PadFx(i, k) => (Slot::Pad(i), k),
            P::TrackFx(t, i, k) => (Slot::Track(t, i), k),
            P::MasterFx(i, k) => (Slot::Master(i), k),
            _ => return None,
        })
    }
}

/// What a press does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    /// The ending that is proposed: listened to, kept, another one, taken back.
    Ending(u8),
    Knob(P),
    Fader(P),
    Select(S),
    Field(F),
    ClearSearch,
    // The bar.
    Browser,
    View(u8),
    Stop,
    Play,
    Loop,
    Metronome,
    Record,
    CountIn,
    /// The played notes of the clip go on the grid.
    Snap,
    /// A track's R: what it is recorded from.
    Arm(u8),
    Detail,
    Mixer,
    /// Opens the keys to play, and closes them.
    PianoOpen,
    /// The keys themselves.
    Piano,
    KeysOctave(i8),
    Sustain,
    Export,
    New,
    Open,
    Save,
    SaveAs,
    /// The project's title, where the top has no room for it.
    Rename,
    Tempo,
    /// The audio load: only says what it is.
    Load,
    More,
    MoreRow(u8),
    // The arranger.
    ZoomOut,
    ZoomFit,
    ZoomIn,
    Ruler,
    EndGrip,
    Lane(u8),
    Head(u8),
    Mute(u8),
    Solo(u8),
    AutoOpen(u8),
    Connect(u8),
    ConnectStop,
    Cut,
    Undo,
    Redo,
    /// A held pad: track, effect, value in thousandths.
    DjHold(u8, lite_studio_core::dj::Key, u16),
    /// A switch: track, effect, the value it turns to.
    DjSwitch(u8, lite_studio_core::dj::Key, u16),
    DjTarget(u8),
    DjXy,
    DjDrop,
    RemoveTrack(u8),
    AddTrack,
    Clip(u16),
    ClipStart(u16),
    ClipEnd(u16),
    AutoLane(u8, u8),
    AutoAdd(u8),
    AutoClear(u8, u8),
    /// One line out of sight; the track's eye brings it back.
    AutoHide(u8, u8),
    /// The clip takes the sound of its track again.
    Rejoin,
    AutoRemove(u8, u8),
    // The launcher.
    Scene(u16),
    AddScene,
    LaunchHead(u8),
    LaunchMute(u8),
    LaunchSolo(u8),
    LaunchStop(u8),
    LaunchRemove(u8),
    Cell(u8, u16),
    CellPlay(u8, u16),
    // The detail panel.
    Page(u8),
    Collapse,
    Back,
    Voice(u8),
    RemoveVoice(u8),
    AddVoice,
    PadHead(u8),
    Steps,
    Keys,
    Roll,
    ClipLoop,
    Fill,
    Clear,
    Preview,
    SavePattern,
    MatchTempo,
    /// An audio clip goes at the project's tempo, or at its own.
    Follow,
    WholeFile,
    Presets,
    SavePreset,
    FxPower(u8),
    FxRemove(u8),
    MidiRemove(u8),
    PadFxPower(u8),
    PadFxRemove(u8),
    /// What the bars of the note effects' rows show.
    RowLane(u8),
    /// The row of an arpeggiator or of a chord, to draw.
    NoteRow(NoteFx),
    Pad(u8),
    MacroAdd(u8),
    MacroRemove(u8, u8),
    Insert(Owner, u8),
    InsertPower(Owner, u8),
    InsertRemove(Owner, u8),
    InsertClose,
    ModPower(u8, u8),
    ModRemove(u8, u8),
    /// The knobs pressed next are the ones it moves.
    ModLink(u8, u8),
    /// The steps of a modulator, to draw.
    Bars(u8, u8),
    /// The sound of a sampler, with its cuts, and the way to another.
    Sound,
    PickSound,
    /// The curve of an equalizer, its bands to drag.
    Curve(Slot),
    /// The recorded space of a reverb.
    PickSpace(Slot),
    /// The next controls of a plug-in, or the ones before.
    MoreKnobs(Slot, bool),
    ClipLight(M),
    // SynthMe and WaveMe.
    MakerSounds,
    NewMaker,
    /// The sound before, or the next.
    StepSound(bool),
    SaveSound,
    Vary,
    /// The second of the two versions, or the first.
    Compare(bool),
    /// The list: its kinds; a sound, to take, hear, prefer, delete.
    Shelf(u8),
    Sounds(u16, u8),
    OscPower(u8),
    /// A named value: the next, or the one before.
    Turn(P, bool),
    Pick(P, u8),
    Graph(G),
    Slide(P),
    /// The filter's envelope, not the volume's.
    EnvOf(bool),
    LfoOf(u8),
    AddLfo,
    /// What is dragged onto a knob to move it.
    Source(Source),
    RouteOff(Key),
    ModOff(u8, u8, u8),
    /// Its devices, whole.
    MakerDevices,
    AddModule,
    Module(u8),
    ModulePower(u8),
    ModuleRemove(u8),
    /// Closer, farther, 0: whole.
    PatchZoom(i8),
    Tidy,
    Map,
    MacroMenu(u8),
    Port(u8, u8, bool),
    Canvas,
    // The browser.
    Tab(u8),
    BrowserClose,
    Row(u16),
    RowAction(u16, u8),
    Write(Area),
    Song(SongHit),
    // Dialogs.
    Yes,
    /// "Save" beside the question about unsaved work.
    SaveFirst,
    No,
}

/// A level meter.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum M {
    Track(u8),
    Launch(u8),
    Reverb,
    Delay,
    Master,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Fg,
    Muted,
    Accent,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum At {
    Left,
    Center,
    Right,
}

/// What an item looks like.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A clip of the ending that is proposed.
    Ghost(u16),
    /// The keys to play.
    Piano,
    Text { s: String, size: f32, weight: Weight, tone: Tone, at: At },
    Button { label: String, icon: Option<&'static str>, kind: ButtonKind, on: bool },
    /// A round icon; `on`: the accent disc.
    Icon { name: &'static str, on: bool, size: f32 },
    /// A small square letter (M, S, A).
    Letter { s: &'static str, on: bool, warn: bool },
    Select(String),
    Knob { p: P, small: bool },
    Fader { p: P, meter: M },
    Meter(M),
    Field { f: F, value: String, hint: String, size: f32 },
    Card { dot: Option<u32>, faded: bool },
    /// A chip that can be on.
    Chip { label: String, on: bool, dot: Option<u32> },
    Line,
    Row { label: String, sub: String, icon: Option<&'static str>, dot: Option<u32>, on: bool },
    Eyebrow(String),
    // Canvases drawn from the project.
    Head { track: u8, on: bool },
    LaunchHead { track: u8 },
    Ruler,
    LaneBack { track: u8 },
    Clip(u16),
    Auto { track: u8, lane: u8 },
    Cell(u8, u16),
    StepNumbers,
    Steps,
    Keys,
    Roll,
    Cables,
    /// A held pad or a switch of the live effects.
    Pad { label: String, on: bool },
    /// The two-way pad.
    Xy,
    /// The steps of a modulator.
    Bars(u8, u8),
    /// The row of a note effect.
    NoteRow(NoteFx),
    /// The sound of the selected sampler.
    Sound,
    /// An equalizer's curve over the spectrum of what it plays into.
    Curve(Slot),
    Dot(u32),
    Module(u8),
    /// A curve of SynthMe or WaveMe.
    Graph(G),
    Slide { p: P, up: bool },
    /// The sound as it is heard.
    Scope,
    /// The whole patch, small.
    Map,
    /// An empty place for a knob.
    Hollow,
    Waveform,
    LoadBar,
    /// The key button of the player.
    Play,
    /// Lines of text, from the left.
    Note { s: String, tone: Tone },
    Area(Area),
    /// How far a song under way is.
    Song(u8),
}

/// Which part of a scrolled view an item belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    Main,
    /// The head row: moves sideways only.
    Top,
    /// The head column: moves up and down only.
    Left,
    Corner,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub r: R,
    pub zone: Zone,
    pub hit: Option<Hit>,
    pub kind: Kind,
}

/// A scrolled area and what is in it.
#[derive(Default)]
pub struct View {
    pub area: R,
    /// The head column's width and the head row's height.
    pub head: (f32, f32),
    pub sx: Scroll,
    pub sy: Scroll,
    pub items: Vec<Item>,
}

const ZONES: [Zone; 4] = [Zone::Main, Zone::Top, Zone::Left, Zone::Corner];

impl View {
    /// A new list of items in `area`, scrolled as before.
    pub fn set(&mut self, area: R, head: (f32, f32), content: (f32, f32), items: Vec<Item>) {
        self.area = area;
        self.head = head;
        self.sx.layout(content.0, (area.2 - head.0).max(0.0));
        self.sy.layout(content.1, (area.3 - head.1).max(0.0));
        self.items = items;
    }

    pub fn clear(&mut self) {
        self.area = (0.0, 0.0, 0.0, 0.0);
        self.items.clear();
    }

    pub fn is_shown(&self) -> bool {
        self.area.2 > 0.0 && self.area.3 > 0.0
    }

    pub fn zone_rect(&self, z: Zone) -> R {
        let (x, y, w, h) = self.area;
        let (hw, hh) = (self.head.0.min(w), self.head.1.min(h));
        match z {
            Zone::Main => (x + hw, y + hh, w - hw, h - hh),
            Zone::Top => (x + hw, y, w - hw, hh),
            Zone::Left => (x, y + hh, hw, h - hh),
            Zone::Corner => (x, y, hw, hh),
        }
    }

    /// Where the zone's content (0, 0) is on the window.
    pub fn origin(&self, z: Zone) -> (f32, f32) {
        let r = self.zone_rect(z);
        let dx = if matches!(z, Zone::Main | Zone::Top) { self.sx.offset() } else { 0.0 };
        let dy = if matches!(z, Zone::Main | Zone::Left) { self.sy.offset() } else { 0.0 };
        (r.0 - dx, r.1 - dy)
    }

    fn zone_at(&self, x: f32, y: f32) -> Option<Zone> {
        ZONES.into_iter().find(|z| inside(self.zone_rect(*z), x, y))
    }

    /// A window point in the content of a zone.
    pub fn local(&self, z: Zone, x: f32, y: f32) -> (f32, f32) {
        let o = self.origin(z);
        (x - o.0, y - o.1)
    }

    /// The item under a point that does something, the last one on top.
    pub fn at(&self, x: f32, y: f32) -> Option<&Item> {
        let z = self.zone_at(x, y)?;
        let (lx, ly) = self.local(z, x, y);
        self.items.iter().rev().find(|i| i.zone == z && i.hit.is_some() && inside(i.r, lx, ly))
    }

    /// An item's place on the window, cut to its zone.
    pub fn on_screen(&self, i: &Item) -> Option<R> {
        let (ox, oy) = self.origin(i.zone);
        cut((i.r.0 + ox, i.r.1 + oy, i.r.2, i.r.3), self.zone_rect(i.zone))
    }

    /// The same, whole (what a drag measures against).
    pub fn placed(&self, i: &Item) -> R {
        let (ox, oy) = self.origin(i.zone);
        (i.r.0 + ox, i.r.1 + oy, i.r.2, i.r.3)
    }

    pub fn find(&self, h: Hit) -> Option<&Item> {
        self.items.iter().find(|i| i.hit == Some(h))
    }

    /// Paints every zone: `draw` gets the item in content coordinates.
    pub fn paint(&self, cv: &mut Canvas, mut draw: impl FnMut(&mut Canvas, &Item)) {
        for z in ZONES {
            let r = self.zone_rect(z);
            if r.2 <= 0.0 || r.3 <= 0.0 || !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let (ox, oy) = self.origin(z);
            lite_ui::canvas::clipped(cv, r, |cv| {
                cv.shifted(ox, oy, |cv| {
                    for i in self.items.iter().filter(|i| i.zone == z) {
                        // A little more than the item: discs and rings reach out.
                        if cv.visible(i.r.0 - 4.0, i.r.1 - 4.0, i.r.2 + 8.0, i.r.3 + 8.0) {
                            draw(cv, i);
                        }
                    }
                });
            });
        }
        let m = self.zone_rect(Zone::Main);
        if self.sy.scrolls() {
            self.sy.paint_bar(cv, m);
        }
        if self.sx.scrolls() {
            hbar(cv, m, self.sx.offset(), self.max_x() + m.2, m.2);
        }
    }

    fn max_x(&self) -> f32 {
        self.items.iter().filter(|i| matches!(i.zone, Zone::Main | Zone::Top)).fold(0.0f32, |w, i| w.max(i.r.0 + i.r.2)) - self.zone_rect(Zone::Main).2
    }

    pub fn running(&self) -> bool {
        self.sx.running() || self.sy.running()
    }
}

fn hbar(cv: &mut Canvas, r: R, off: f32, content: f32, view: f32) {
    if content <= view {
        return;
    }
    let w = (r.2 * view / content).max(24.0);
    let x = r.0 + (r.2 - w) * (off / (content - view)).clamp(0.0, 1.0);
    lite_ui::slide::fixed(cv, (r.0, r.1 + r.3 - 5.0, r.2, 3.0), false);
    fill_rrect(cv, x, r.1 + r.3 - 5.0, w, 3.0, 1.5, theme::current().color("control.scrollbar"));
}

pub fn cut(a: R, b: R) -> Option<R> {
    overlaps(a, b).then(|| {
        let (x, y) = (a.0.max(b.0), a.1.max(b.1));
        (x, y, (a.0 + a.2).min(b.0 + b.2) - x, (a.1 + a.3).min(b.1 + b.3) - y)
    })
}

/// Collects a view's items.
#[derive(Default)]
pub struct Build {
    pub items: Vec<Item>,
    zone: Option<Zone>,
}

impl Build {
    pub fn zone(&mut self, z: Zone) -> &mut Build {
        self.zone = Some(z);
        self
    }

    pub fn add(&mut self, r: R, hit: Option<Hit>, kind: Kind) {
        self.items.push(Item { r, zone: self.zone.unwrap_or(Zone::Main), hit, kind });
    }

    pub fn text(&mut self, r: R, s: impl Into<String>, size: f32, tone: Tone, at: At) {
        self.add(r, None, Kind::Text { s: s.into(), size, weight: if tone == Tone::Fg { Weight::Medium } else { Weight::Regular }, tone, at });
    }

    pub fn icon(&mut self, r: R, hit: Hit, name: &'static str, on: bool) {
        self.add(r, Some(hit), Kind::Icon { name, on, size: (r.3 * 0.56).min(18.0).round() });
    }

    pub fn button(&mut self, r: R, hit: Hit, label: impl Into<String>, icon: Option<&'static str>, kind: ButtonKind) {
        self.add(r, Some(hit), Kind::Button { label: label.into(), icon, kind, on: false });
    }

    pub fn letter(&mut self, x: f32, y: f32, hit: Hit, s: &'static str, on: bool, warn: bool) {
        self.add((x, y, 20.0, 20.0), Some(hit), Kind::Letter { s, on, warn });
    }

    pub fn select(&mut self, r: R, s: S, label: impl Into<String>) {
        self.add(r, Some(Hit::Select(s)), Kind::Select(label.into()));
    }

    pub fn knob(&mut self, x: f32, y: f32, p: P, small: bool) {
        let (w, h) = if small { (SMALL_W, SMALL_H) } else { (lite_ui::dial::W, lite_ui::dial::H) };
        self.add((x, y, w, h), Some(Hit::Knob(p)), Kind::Knob { p, small });
    }

    pub fn field(&mut self, r: R, f: F, value: impl Into<String>, hint: impl Into<String>, size: f32) {
        self.add(r, Some(Hit::Field(f)), Kind::Field { f, value: value.into(), hint: hint.into(), size });
    }
}

/// A small dial: knob, then its label.
pub const SMALL: f32 = 36.0;
pub const SMALL_W: f32 = 46.0;
pub const SMALL_H: f32 = 54.0;

/// Lays a run of controls out in rows inside a width.
pub struct Flow {
    pub x: f32,
    pub y: f32,
    left: f32,
    right: f32,
    row: f32,
    gap: f32,
}

impl Flow {
    pub fn new(x: f32, y: f32, w: f32, gap: f32) -> Flow {
        Flow { x, y, left: x, right: x + w, row: 0.0, gap }
    }

    /// The place of the next control.
    pub fn next(&mut self, w: f32, h: f32) -> (f32, f32) {
        if self.x > self.left && self.x + w > self.right {
            self.x = self.left;
            self.y += self.row + self.gap;
            self.row = 0.0;
        }
        let at = (self.x, self.y);
        self.x += w + self.gap;
        self.row = self.row.max(h);
        at
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    /// The next control starts a row.
    pub fn wrap(&mut self) {
        self.x = self.right;
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        let mut b = Build::default();
        b.zone(Zone::Main).button((0.0, 0.0, 50.0, 20.0), Hit::Play, "a", None, ButtonKind::Ghost);
        b.button((400.0, 300.0, 50.0, 20.0), Hit::Stop, "b", None, ButtonKind::Ghost);
        b.zone(Zone::Left).button((0.0, 0.0, 30.0, 20.0), Hit::Loop, "c", None, ButtonKind::Ghost);
        let mut v = View::default();
        v.set((10.0, 20.0, 240.0, 120.0), (40.0, 20.0), (450.0, 320.0), b.items);
        v
    }

    #[test]
    fn items_are_hit_where_they_are_scrolled_to() {
        let mut v = view();
        assert_eq!(v.at(55.0, 45.0).unwrap().hit, Some(Hit::Play));
        assert_eq!(v.at(15.0, 45.0).unwrap().hit, Some(Hit::Loop));
        assert!(v.at(55.0, 25.0).is_none() && v.at(5.0, 5.0).is_none());
        v.sx.jump(250.0);
        v.sy.jump(220.0);
        // Scrolled to the end: the second button shows at the right bottom.
        assert_eq!(v.at(50.0 + 400.0 - 250.0 + 5.0, 40.0 + 300.0 - 220.0 + 5.0).unwrap().hit, Some(Hit::Stop));
        let i = v.find(Hit::Play).unwrap().clone();
        assert_eq!(v.on_screen(&i), None);
    }

    #[test]
    fn controls_wrap_into_rows() {
        let mut f = Flow::new(10.0, 0.0, 100.0, 4.0);
        assert_eq!([f.next(48.0, 20.0), f.next(48.0, 30.0), f.next(48.0, 20.0)], [(10.0, 0.0), (62.0, 0.0), (10.0, 34.0)]);
        assert_eq!(f.bottom(), 54.0);
    }
}
