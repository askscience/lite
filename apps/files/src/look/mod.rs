//! The preview of a file, one for the side panel and for the quick look
//! (Space): the same card (`lite_ui::preview`), content and controls, only its
//! place differs. What it shows is read by [`load`] off the UI thread; the
//! file's thumbnail, or its icon, stands in at once.
//!
//! A video starts by itself, without sound: the picture is on a subsurface
//! (`lite_ui::video`), so a frame never repaints the window. The engine, its
//! ffmpeg and its buffers go when the selection moves, when the preview closes
//! and when the window is not seen: while something plays the window repaints
//! its control bar twice a second and asks the compositor for a frame callback;
//! when none comes for two seconds nobody is looking. The first paint after
//! that starts it again where it was.

pub mod load;
pub mod office;
pub mod paint;

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_audio::player::{self as sound, Item};
use lite_ui::app::{Cx, Id};
use lite_ui::code::highlight::Highlight;
use lite_ui::code::{CodeView, SpanStyle};
use lite_ui::imageview::ImageView;
use lite_ui::preview::{self, Place};
use lite_ui::richtext::{self, Doc, Layout};
use lite_ui::scroll::Scroll;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::transport::{self, Part, Transport};
use lite_ui::video::{self, VideoView};
use lite_ui::{Text, R};
use lite_video::{self as film, Engine};
use serde_json::Value;

use crate::model::{self, Entry};
use load::{Kind, Loaded, Loader, Req, Row};

/// Files passed over faster than this are not read (an arrow held down).
const REST: Duration = Duration::from_millis(90);
/// A video or a sound waits a little longer: a program starts for it.
const REST_MEDIA: Duration = Duration::from_millis(180);
/// A zoom or a resize settles before the picture is made again.
const SETTLE: Duration = Duration::from_millis(200);
/// How often the control bar follows what plays.
const BEAT: Duration = Duration::from_millis(500);
/// Not painted for this long, the window is not seen.
const UNSEEN: Duration = Duration::from_secs(2);
/// The height of a row of a folder or an archive, and of the path over them.
pub const ROW: f32 = 32.0;
/// The height of a waveform.
const WAVE: f32 = 56.0;

/// What a press in the preview reaches.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PHit {
    Prev,
    Next,
    Close,
    /// Opens the file in its app (a folder: goes there).
    Open,
    /// The big button of a file that has no preview.
    OpenBig,
    /// From the side panel to the quick look.
    Expand,
    Extract,
    Body,
    Bar(Part),
    /// The waveform.
    Wave,
    PageUp,
    PageDown,
    /// Up a folder in an archive.
    Up,
    Row(u16),
}

/// What is being dragged in the preview.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PDrag {
    /// Along this bar (the seek bar, or the waveform).
    Seek(R),
    Volume,
    /// A zoomed picture, from the last point.
    Pan(f32, f32),
}

pub struct Pic {
    pub pm: Pixmap,
    pub iv: ImageView,
    pub page: usize,
    pub pages: usize,
    /// The page asked for (another one while it is drawn).
    to: usize,
    /// An animation: its frames, the one on screen and when the next is due.
    pub frames: Vec<(Pixmap, Duration)>,
    pub frame: usize,
    next: Option<Instant>,
    /// The long side last asked for.
    asked: u32,
}

impl Pic {
    pub fn pixmap(&self) -> &Pixmap {
        self.frames.get(self.frame).map_or(&self.pm, |f| &f.0)
    }
}

pub struct Rows {
    /// An archive's whole listing, and the folder of it on screen.
    pub archive: Option<Value>,
    pub dir: String,
    pub rows: Vec<Row>,
    /// Items in all, their bytes once counted, and whether that is the start only.
    pub count: usize,
    pub bytes: Option<u64>,
    pub cut: bool,
    pub scroll: Scroll,
}

pub struct Tune {
    pub tags: lite_audio::decode::Tags,
    pub cover: Option<Pixmap>,
    pub peaks: Option<(Vec<i8>, Vec<i8>)>,
    source: Option<Box<film::Source>>,
}

pub struct Rich {
    pub doc: Doc,
    pub lay: Layout,
    pub width: f32,
    pub scroll: Scroll,
}

pub struct Code {
    pub view: CodeView,
    pub hl: Highlight,
    pub styles: Vec<SpanStyle>,
}

pub enum Body {
    /// Being read: the thumbnail or the icon shows.
    Waiting,
    Picture(Box<Pic>),
    Video(Box<film::Source>),
    /// A video on a machine without ffmpeg.
    NoPlayer,
    Audio(Box<Tune>),
    Code(Box<Code>),
    Rich(Box<Rich>),
    Rows(Box<Rows>),
    Font { name: String, lines: Vec<Pixmap>, scroll: Scroll },
    /// Nothing to show but the file itself.
    Plain,
}

enum Play {
    /// The engine first: it stops drawing before its surfaces go.
    Film { engine: Engine, view: VideoView, heard: bool, room: (f32, f32) },
    Sound(sound::Engine),
}

/// Where the preview is, for this turn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frame {
    pub card: R,
    pub how: Place,
    /// Over the window (the quick look), or at the side.
    pub over: bool,
}

pub struct Preview {
    loader: Option<Loader>,
    pub file: Option<Entry>,
    path: PathBuf,
    home: PathBuf,
    pub kind: Kind,
    gen: u64,
    /// When what is on screen is asked for.
    due: Option<Instant>,
    changed: Option<Instant>,
    /// When a picture is made again, sharper.
    sharpen: Option<Instant>,
    pub body: Body,
    pub frame: Option<Frame>,
    pub parts: preview::Parts,
    pub bar: transport::Parts,
    pub wave: R,
    pub scale: f32,
    small: bool,
    play: Option<Play>,
    /// The user wants it to go on (a video does from the start).
    wants: bool,
    pub muted: bool,
    pub volume: f32,
    pos: f64,
    /// Where a seek being dragged would go.
    seeking: Option<f64>,
    pub failed: Option<String>,
    /// Something of the window lies over the picture.
    covered: bool,
    beat: Option<Instant>,
    painted: bool,
    last_paint: Instant,
    unseen: bool,
    resume: bool,
    /// Zoomed or dragged just now: painted fast, finely once it settles.
    pub rough: bool,
}

impl Preview {
    pub fn new(home: PathBuf) -> Preview {
        Preview {
            loader: None,
            file: None,
            path: PathBuf::new(),
            home,
            kind: Kind::Unknown,
            gen: 0,
            due: None,
            changed: None,
            sharpen: None,
            body: Body::Plain,
            frame: None,
            parts: preview::Parts::default(),
            bar: transport::Parts::default(),
            wave: (0.0, 0.0, 0.0, 0.0),
            scale: 1.0,
            small: lite_hw::machine().tier == lite_hw::Tier::Minimal,
            play: None,
            wants: false,
            muted: true,
            volume: 0.8,
            pos: 0.0,
            seeking: None,
            failed: None,
            covered: false,
            beat: None,
            painted: true,
            last_paint: Instant::now(),
            unseen: false,
            resume: false,
            rough: false,
        }
    }

    // ---------- the file ----------

    /// Shows `e`, or nothing. True when that is another file (or the same one
    /// changed on disk).
    pub fn show(&mut self, e: Option<&Entry>) -> bool {
        let same = match (&self.file, e) {
            (Some(a), Some(b)) => a.rel == b.rel && a.modified == b.modified && a.size == b.size,
            (None, None) => true,
            _ => false,
        };
        if same {
            return false;
        }
        self.halt();
        if let Some(l) = &self.loader {
            l.stop();
        }
        self.gen += 1;
        self.file = e.cloned();
        self.pos = 0.0;
        self.seeking = None;
        self.failed = None;
        self.sharpen = None;
        self.unseen = false;
        self.resume = false;
        self.due = None;
        self.body = Body::Plain;
        let Some(e) = e else { return true };
        self.kind = Kind::of(e);
        self.path = model::abs(&self.home, &e.rel).unwrap_or_default();
        self.body = Body::Waiting;
        self.wants = self.kind == Kind::Video;
        self.muted = self.kind == Kind::Video;
        // At once after a pause; while files fly by, only the one stayed on.
        let now = Instant::now();
        let rest = if matches!(self.kind, Kind::Video | Kind::Audio) { REST_MEDIA } else { REST };
        let quiet = self.changed.is_none_or(|t| now - t > Duration::from_millis(400));
        self.changed = Some(now);
        self.due = Some(if quiet { now } else { now + rest });
        true
    }

    /// The colours that are in the content.
    pub fn theme_changed(&mut self) {
        match &mut self.body {
            Body::Code(c) => c.styles = lite_ui::code::highlight::styles(),
            Body::Font { .. } => {
                if let Some(e) = self.file.take() {
                    self.show(Some(&e));
                }
            }
            _ => {}
        }
    }

    /// The long side a picture is worth making at now, in device pixels.
    fn picture_px(&self) -> u32 {
        let b = self.parts.body;
        let room = b.2.max(b.3);
        let side = match &self.body {
            Body::Picture(p) => {
                let d = p.iv.dest();
                let side = d.2.max(d.3) * self.scale;
                // No finer than the picture is.
                if self.kind == Kind::Picture { side.min(p.iv.source().0.max(p.iv.source().1) as f32) } else { side }
            }
            _ => match self.file.as_ref().and_then(|e| e.dims).filter(|d| d.0 > 0 && d.1 > 0) {
                Some((w, h)) => (b.2 / w as f32).min(b.3 / h as f32) * w.max(h) as f32 * self.scale,
                None => room * self.scale,
            },
        };
        side.clamp(64.0, if self.small { 2048.0 } else { 4096.0 }).ceil() as u32
    }

    fn ask(&mut self, page: usize, px: u32) {
        let ink = lite_ui::theme::current().color("palette.text");
        let Some(e) = &self.file else { return };
        if self.loader.is_none() {
            self.loader = Loader::start();
        }
        let Some(l) = &self.loader else { return };
        l.ask(Req { gen: self.gen, kind: self.kind, path: self.path.clone(), rel: e.rel.clone(), home: self.home.clone(), px, width: self.parts.body.2, page, ink, scale: self.scale, small: self.small });
    }

    /// Takes what the reader made. True when the card must be repainted.
    fn arrived(&mut self, text: &Text) -> bool {
        let Some(l) = &mut self.loader else { return false };
        let mut any = false;
        for (gen, what) in l.take() {
            if gen == self.gen {
                self.put(what, text);
                any = true;
            }
        }
        if any {
            self.layout(text);
        }
        any
    }

    fn put(&mut self, what: Loaded, text: &Text) {
        self.body = match (what, std::mem::replace(&mut self.body, Body::Plain)) {
            (Loaded::Picture { pm, page, pages, .. }, Body::Picture(mut p)) if p.page == page => {
                // The same one, finer.
                p.pm = pm;
                (p.pages, p.to) = (pages, page);
                Body::Picture(p)
            }
            (Loaded::Picture { pm, size, page, pages }, _) => {
                let asked = pm.width().max(pm.height());
                // A page fills the room; a small picture keeps its size.
                let mut iv = ImageView { upscale: self.kind != Kind::Picture, ..ImageView::default() };
                iv.set_source(size.0, size.1);
                if let (Some(e), Kind::Picture) = (&mut self.file, self.kind) {
                    e.dims = Some(size);
                }
                Body::Picture(Box::new(Pic { pm, iv, page, pages, to: page, frames: Vec::new(), frame: 0, next: None, asked }))
            }
            (Loaded::Frames(f), Body::Picture(mut p)) => {
                p.next = f.first().map(|f| Instant::now() + f.1);
                (p.frames, p.frame) = (f, 0);
                self.painted = true;
                self.last_paint = Instant::now();
                Body::Picture(p)
            }
            (Loaded::Video(s), _) => {
                self.resume = self.wants;
                Body::Video(s)
            }
            (Loaded::NoPlayer, _) => Body::NoPlayer,
            (Loaded::Audio { tags, cover, source }, _) => Body::Audio(Box::new(Tune { tags: *tags, cover, peaks: None, source })),
            (Loaded::Peaks { min, max }, Body::Audio(mut a)) => {
                a.peaks = Some((min, max));
                Body::Audio(a)
            }
            (Loaded::Text(s), _) => {
                let name = self.file.as_ref().map_or("", |e| e.name.as_str());
                let lang = match lite_ui::code::syntax::detect(name) {
                    "plain" => lite_ui::code::syntax::sniff(&s).unwrap_or("plain"),
                    l => l,
                };
                let mut view = CodeView::new(12.5);
                view.compact = true;
                view.set_text(&s, text);
                view.set_wrap(true, text);
                Body::Code(Box::new(Code { view, hl: Highlight::new(lang), styles: lite_ui::code::highlight::styles() }))
            }
            (Loaded::Doc(doc), _) => Body::Rich(Box::new(Rich { doc: *doc, lay: Layout::default(), width: 0.0, scroll: Scroll::default() })),
            (Loaded::Archive(v), _) => {
                let rows = crate::input::archive_rows(&v, "");
                let (count, bytes) = (v["total_entries"].as_u64().unwrap_or(0) as usize, v["total_size"].as_u64());
                Body::Rows(Box::new(Rows { rows, count, bytes, cut: v["truncated"].as_bool() == Some(true), dir: String::new(), archive: Some(v), scroll: Scroll::default() }))
            }
            (Loaded::Folder { rows, count }, _) => Body::Rows(Box::new(Rows { cut: false, rows, count, bytes: None, dir: String::new(), archive: None, scroll: Scroll::default() })),
            (Loaded::FolderSize { bytes, .. }, Body::Rows(mut r)) => {
                r.bytes = Some(bytes);
                Body::Rows(r)
            }
            (Loaded::Font { name, lines, .. }, _) => Body::Font { name, lines, scroll: Scroll::default() },
            // A finer picture that could not be made: the one there stays.
            (Loaded::Failed, Body::Picture(mut p)) => {
                p.to = p.page;
                Body::Picture(p)
            }
            (Loaded::Failed, _) => Body::Plain,
            (_, old) => old,
        };
    }

    // ---------- layout ----------

    pub fn has_foot(&self) -> bool {
        match (&self.body, self.kind) {
            (Body::NoPlayer, _) => false,
            // From the start, so the picture does not jump when it is ready.
            (Body::Waiting | Body::Video(_) | Body::Audio(_), Kind::Video | Kind::Audio) => true,
            (Body::Picture(p), _) => p.pages > 1,
            (Body::Waiting, Kind::Pdf) => true,
            _ => false,
        }
    }

    /// The buttons of the head for where it is and what it shows.
    pub fn actions(&self) -> Vec<PHit> {
        let Some(f) = self.frame else { return Vec::new() };
        let mut v = Vec::new();
        if self.kind == Kind::Archive && matches!(self.body, Body::Rows(_)) {
            v.push(PHit::Extract);
        }
        v.push(PHit::Open);
        if f.over {
            v.extend([PHit::Prev, PHit::Next, PHit::Close]);
        } else {
            v.push(PHit::Expand);
        }
        v
    }

    pub fn duration(&self) -> f64 {
        match &self.body {
            Body::Video(s) => s.duration,
            Body::Audio(a) => a.tags.duration.unwrap_or(0.0),
            _ => 0.0,
        }
    }

    fn has_sound(&self) -> bool {
        match &self.body {
            Body::Video(s) => s.has_audio,
            Body::Audio(_) => true,
            _ => false,
        }
    }

    pub fn layout(&mut self, text: &Text) {
        let Some(f) = self.frame else { return };
        let foot = self.has_foot();
        self.parts = preview::place(f.card, f.how, if self.file.is_some() { self.actions().len() } else { 0 }, foot);
        let b = self.parts.body;
        self.bar = if foot && matches!(self.kind, Kind::Video | Kind::Audio) {
            let r = self.parts.foot;
            transport::place(text, (r.0, r.1 + (r.3 - transport::H) / 2.0, r.2, transport::H), self.duration(), self.has_sound())
        } else {
            transport::Parts::default()
        };
        self.wave = (0.0, 0.0, 0.0, 0.0);
        match &mut self.body {
            Body::Picture(p) => {
                p.iv.layout(b);
                let want = self.picture_px();
                if let Body::Picture(p) = &self.body {
                    if p.frames.is_empty() && want as f32 > p.asked as f32 * 1.1 {
                        self.sharpen = Some(Instant::now() + SETTLE);
                    }
                }
            }
            Body::Audio(a) if a.peaks.is_some() && b.3 > 200.0 => self.wave = (b.0, b.1 + b.3 - WAVE, b.2, WAVE),
            Body::Code(c) => c.view.set_rect(b, text),
            Body::Rich(r) => {
                let w = (b.2 - 20.0).clamp(60.0, 720.0);
                if r.width != w {
                    r.lay = richtext::layout(&r.doc, 14.0, w, text);
                    r.width = w;
                }
                r.scroll.layout(r.lay.height + 24.0, b.3);
            }
            Body::Rows(r) => {
                let head = if r.dir.is_empty() { 0.0 } else { ROW };
                r.scroll.layout(r.rows.len() as f32 * ROW, b.3 - head);
            }
            Body::Font { lines, scroll, .. } => {
                let h: f32 = lines.iter().map(|l| l.height() as f32 / self.scale + 10.0).sum();
                scroll.layout(h + 16.0, b.3);
            }
            _ => {}
        }
    }

    /// Where a video's picture goes.
    pub fn picture_rect(&self) -> R {
        let b = self.parts.body;
        match &self.body {
            Body::Video(s) if s.width > 0 => video::fit(b, s.width, s.height),
            _ => match self.file.as_ref().and_then(|e| e.dims) {
                Some((w, h)) => {
                    let r = video::fit(b, w, h);
                    // A small picture is not blown up.
                    if self.kind == Kind::Picture && r.2 > w as f32 { (b.0 + ((b.2 - w as f32) / 2.0).round(), b.1 + ((b.3 - h as f32) / 2.0).round(), w as f32, h as f32) } else { r }
                }
                None => match self.kind {
                    Kind::Video => video::fit(b, 16, 9),
                    Kind::Pdf => video::fit(b, 210, 297),
                    _ => video::fit(b, 4, 3),
                },
            },
        }
    }

    // ---------- playing ----------

    pub fn transport(&self) -> Transport {
        Transport { playing: self.wants, position: self.seeking.unwrap_or(self.position()), duration: self.duration(), muted: self.muted, volume: self.volume }
    }

    fn position(&self) -> f64 {
        match &self.play {
            // Until the first frame the engine still says where it starts.
            Some(Play::Film { engine, .. }) => engine.status().position,
            Some(Play::Sound(e)) => e.status().position,
            None => self.pos,
        }
    }

    /// Whether the moving picture is over the window now.
    pub fn film_shows(&self) -> bool {
        matches!(&self.play, Some(Play::Film { engine, view, .. }) if view.rect().is_some() && engine.status().shown > 0)
    }

    pub fn loading(&self) -> bool {
        matches!(self.body, Body::Waiting)
    }

    /// Stops and frees what plays, keeping the position.
    fn release(&mut self) {
        if self.play.is_some() {
            self.pos = self.position();
            self.play = None;
            // ffmpeg's frames were tens of megabytes: back to the system.
            // SAFETY: malloc_trim has no preconditions.
            #[cfg(target_env = "gnu")]
            unsafe {
                libc::malloc_trim(0);
            }
        }
        self.beat = None;
        self.painted = true;
    }

    /// Stops, to play again when asked (the file was opened in its app).
    pub fn rest(&mut self) {
        self.halt();
    }

    /// Stops for good: the preview goes, or another file comes.
    fn halt(&mut self) {
        self.release();
        self.wants = false;
    }

    fn start(&mut self, cx: &mut Cx<crate::Files>, id: Id) {
        if self.play.is_some() || self.failed.is_some() || self.frame.is_none() {
            return;
        }
        let dur = self.duration();
        if dur > 0.0 && self.pos >= dur - 0.3 {
            self.pos = 0.0;
        }
        let gain = if self.muted { 0.0 } else { self.volume };
        let source = match &self.body {
            Body::Video(s) => Some((**s).clone()),
            Body::Audio(a) => a.source.as_deref().cloned(),
            _ => return,
        };
        self.play = match source {
            Some(mut s) => {
                let Some(win) = cx.win(id) else { return };
                let (wl, scale, frac) = (win.ui.wl.clone(), win.ui.scale(), win.ui.has_viewport());
                let mut view = match VideoView::new(&wl, scale, frac) {
                    Ok(v) => v,
                    Err(e) => {
                        self.failed = Some(e);
                        return;
                    }
                };
                let Some(target) = view.target() else { return };
                let mut o = film::Options::detect();
                // Decoded as small as it shows: half the work of a whole frame
                // on the netbook.
                let b = self.parts.body;
                let room = (b.2 * scale, b.3 * scale);
                o.max_size = (o.max_size.0.min(room.0.max(160.0) as u32), o.max_size.1.min(room.1.max(90.0) as u32));
                // Without sound no card is opened and none is decoded.
                let heard = s.has_audio && (!self.muted || !s.has_video);
                s.has_audio = heard;
                let engine = Engine::new(target, o);
                engine.set_volume(gain);
                engine.open(s, self.pos);
                Some(Play::Film { engine, view, heard, room })
            }
            None => {
                let e = sound::Engine::start(lite_audio::sink::Spec::from_env());
                e.set_volume(gain);
                e.play(Item::file("preview", &self.path), self.pos, false);
                Some(Play::Sound(e))
            }
        };
        self.beat = Some(Instant::now() + BEAT);
        self.painted = true;
        self.last_paint = Instant::now();
    }

    /// Play or pause.
    pub fn toggle(&mut self, cx: &mut Cx<crate::Files>, id: Id) {
        if !matches!(self.body, Body::Video(_) | Body::Audio(_)) {
            return;
        }
        self.wants = !self.wants;
        self.failed = None;
        match &self.play {
            Some(p) => {
                match (p, self.wants) {
                    (Play::Film { engine, .. }, true) => engine.play(),
                    (Play::Film { engine, .. }, false) => engine.pause(),
                    (Play::Sound(e), true) => e.resume(),
                    (Play::Sound(e), false) => e.pause(),
                }
                self.beat = self.wants.then(|| Instant::now() + BEAT);
                self.painted = true;
                self.last_paint = Instant::now();
            }
            None if self.wants => self.start(cx, id),
            None => {}
        }
    }

    pub fn seek(&mut self, cx: &mut Cx<crate::Files>, id: Id, to: f64) {
        let to = to.clamp(0.0, self.duration().max(0.0));
        self.pos = to;
        match &self.play {
            Some(Play::Film { engine, .. }) => engine.seek(to),
            Some(Play::Sound(e)) => e.seek(to),
            // The picture of that moment shows, playing or not.
            None if matches!(self.body, Body::Video(_)) => {
                self.start(cx, id);
                if let (Some(Play::Film { engine, .. }), false) = (&self.play, self.wants) {
                    engine.pause();
                    self.beat = None;
                }
            }
            None => {}
        }
    }

    /// Follows a seek being dragged; `None` lets go there.
    pub fn drag_seek(&mut self, cx: &mut Cx<crate::Files>, id: Id, frac: Option<f32>) {
        match frac {
            Some(k) => self.seeking = Some(self.duration() * k as f64),
            None => {
                if let Some(to) = self.seeking.take() {
                    self.seek(cx, id, to);
                }
            }
        }
    }

    pub fn set_volume(&mut self, cx: &mut Cx<crate::Files>, id: Id, muted: bool, volume: f32) {
        self.muted = muted;
        self.volume = volume.clamp(0.0, 1.0);
        let gain = if muted { 0.0 } else { self.volume };
        match &self.play {
            // It was opened without its sound: again, with it.
            Some(Play::Film { heard: false, .. }) if !muted && self.has_sound() => {
                let paused = !self.wants;
                self.release();
                self.start(cx, id);
                if let (Some(Play::Film { engine, .. }), true) = (&self.play, paused) {
                    engine.pause();
                    self.beat = None;
                }
            }
            Some(Play::Film { engine, .. }) => engine.set_volume(gain),
            Some(Play::Sound(e)) => e.set_volume(gain),
            None => {}
        }
    }

    /// Hears the engine. True when the card must be repainted.
    fn engine_said(&mut self) -> bool {
        let (ended, error, state) = match &self.play {
            Some(Play::Film { engine, .. }) => {
                engine.drain();
                let st = engine.status();
                (st.state == film::State::Ended, (st.state == film::State::Error).then_some(st.error), true)
            }
            Some(Play::Sound(e)) => {
                let ev = e.events();
                let error = ev.iter().find_map(|e| if let sound::Event::Error { message, .. } = e { Some(message.clone()) } else { None });
                (ev.iter().any(|e| matches!(e, sound::Event::Ended { .. })), error, !ev.is_empty())
            }
            None => return false,
        };
        if ended || error.is_some() {
            self.halt();
            self.pos = 0.0;
            self.failed = error;
        }
        ended || self.failed.is_some() || state
    }

    // ---------- the loop ----------

    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(l) = &self.loader {
            v.push(l.fd());
        }
        match &self.play {
            Some(Play::Film { engine, .. }) => v.push(engine.fd()),
            Some(Play::Sound(e)) => v.push(e.fd()),
            None => {}
        }
        v
    }

    /// Something of [`Preview::fds`] is ready. True to repaint the card.
    pub fn ready(&mut self, text: &Text) -> bool {
        let a = self.arrived(text);
        self.engine_said() || a
    }

    pub fn wake_in(&self) -> Option<Duration> {
        if self.resume {
            return Some(Duration::ZERO);
        }
        let now = Instant::now();
        let frame = match &self.body {
            Body::Picture(p) if !self.unseen => p.next,
            _ => None,
        };
        [self.due, self.sharpen, self.beat, frame].into_iter().flatten().min().map(|t| t.saturating_duration_since(now))
    }

    /// Whether the next repaint asks to be told when it was seen, or a scroll glides.
    pub fn animating(&self) -> bool {
        self.frame.is_some() && (!self.painted || self.scrolling())
    }

    fn scrolling(&self) -> bool {
        match &self.body {
            Body::Code(c) => c.view.scrolling(),
            Body::Rich(r) => r.scroll.running(),
            Body::Rows(r) => r.scroll.running(),
            Body::Font { scroll, .. } => scroll.running(),
            _ => false,
        }
    }

    /// The window was painted with the preview in it: it is seen.
    pub fn seen(&mut self) {
        self.painted = true;
        self.last_paint = Instant::now();
        if self.unseen {
            self.unseen = false;
            self.resume = true;
        }
    }

    /// One turn of the loop: asks for what is due, moves the picture on, stops
    /// when nobody looks. Returns the area to repaint.
    pub fn tick(&mut self, cx: &mut Cx<crate::Files>, id: Id, covered: bool) -> Option<R> {
        let f = self.frame?;
        let now = Instant::now();
        let mut mark: Option<R> = None;
        let mut add = |r: R| mark = Some(mark.map_or(r, |m| lite_ui::geom::union(m, r)));
        if self.due.is_some_and(|t| now >= t) {
            self.due = None;
            let px = self.picture_px();
            self.ask(0, px);
        }
        if self.sharpen.is_some_and(|t| now >= t) {
            self.sharpen = None;
            if std::mem::take(&mut self.rough) {
                add(self.parts.body);
            }
            let px = self.picture_px();
            let page = match &mut self.body {
                Body::Picture(p) if px > p.asked => {
                    p.asked = px;
                    Some(p.page)
                }
                _ => None,
            };
            if let Some(page) = page {
                self.ask(page, px);
            }
        }
        if self.scrolling() {
            add(self.parts.body);
        }
        // An animation's next frame, once the last one was seen.
        let body = self.parts.body;
        let (painted, stale) = (self.painted, now - self.last_paint > UNSEEN);
        if self.resume {
            if let Body::Picture(p) = &mut self.body {
                p.next = (!p.frames.is_empty()).then_some(now);
            }
        }
        let mut stepped = None;
        if let (Body::Picture(p), false) = (&mut self.body, self.unseen) {
            if p.next.is_some_and(|t| now >= t) {
                if painted {
                    p.frame = (p.frame + 1) % p.frames.len().max(1);
                    p.next = Some(now + p.frames[p.frame].1);
                    stepped = Some(true);
                } else if stale {
                    // Not seen: nothing to do until it is painted again.
                    self.painted = true;
                    stepped = Some(false);
                } else {
                    p.next = Some(now + Duration::from_millis(100));
                }
            }
        }
        match stepped {
            Some(true) => {
                self.painted = false;
                add(body);
            }
            Some(false) => self.unseen = true,
            None => {}
        }
        // What plays.
        if self.beat.is_some_and(|t| now >= t) {
            if !self.painted && stale {
                self.release();
                self.unseen = true;
                // A sound does not come back by itself.
                self.wants &= self.muted;
            } else {
                self.painted = false;
                self.beat = Some(now + BEAT);
                add(if self.wave.2 > 0.0 { lite_ui::geom::union(self.wave, self.parts.foot) } else { self.parts.foot });
            }
        }
        if std::mem::take(&mut self.resume) && self.wants && self.play.is_none() {
            self.start(cx, id);
            add(f.card);
        }
        if covered != self.covered {
            self.covered = covered;
            if let (Some(Play::Film { engine, .. }), true) = (&self.play, self.wants) {
                if covered {
                    engine.pause();
                } else {
                    engine.play();
                }
            }
            add(f.card);
        }
        // The picture's place, applied with the window's next commit.
        let want = if self.covered { None } else { Some(self.picture_rect()) };
        let grown = match &mut self.play {
            Some(Play::Film { view, room, .. }) => {
                // Its place counts from the surface's corner: the shadow is around the window.
                let m = if cx.is_fullscreen(id) { 0.0 } else { lite_ui::app::window_frame() as f32 };
                let r = want.map(|r| (r.0 + m, r.1 + m, r.2, r.3));
                let before = view.rect();
                view.place(r);
                if before != view.rect() {
                    add((0.0, 0.0, 1.0, 1.0));
                }
                // From the panel to the quick look: decoded finer.
                body.2 * self.scale > room.0 * 1.4 && body.3 * self.scale > room.1 * 1.4
            }
            _ => false,
        };
        if grown {
            let wants = self.wants;
            self.release();
            self.start(cx, id);
            if let (Some(Play::Film { engine, .. }), false) = (&self.play, wants) {
                engine.pause();
                self.beat = None;
            }
        }
        mark
    }

    // ---------- pages, zoom, scroll ----------

    /// Another page of a document.
    pub fn page(&mut self, by: isize) -> bool {
        let px = self.picture_px();
        let Body::Picture(p) = &mut self.body else { return false };
        let to = p.to.saturating_add_signed(by).min(p.pages.saturating_sub(1));
        if to == p.to || p.pages < 2 {
            return false;
        }
        p.to = to;
        // The one there stays until the next is drawn.
        self.gen += 1;
        p.asked = u32::MAX;
        self.ask(to, px);
        true
    }

    /// The page on screen, and how many there are.
    pub fn pages(&self) -> Option<(usize, usize)> {
        match &self.body {
            Body::Picture(p) if p.pages > 1 => Some((p.page, p.pages)),
            _ => None,
        }
    }

    pub fn zoom(&mut self, steps: f32, x: f32, y: f32) -> bool {
        let Body::Picture(p) = &mut self.body else { return false };
        let moved = p.iv.wheel(steps, x, y);
        if moved {
            self.sharpen = Some(Instant::now() + SETTLE);
            self.rough = true;
        }
        moved
    }

    pub fn zoom_toggle(&mut self, x: f32, y: f32) -> bool {
        let Body::Picture(p) = &mut self.body else { return false };
        self.sharpen = Some(Instant::now() + SETTLE);
        p.iv.toggle(x, y)
    }

    pub fn can_pan(&self) -> bool {
        matches!(&self.body, Body::Picture(p) if p.iv.can_pan())
    }

    pub fn pan(&mut self, dx: f32, dy: f32) -> bool {
        let moved = if let Body::Picture(p) = &mut self.body { p.iv.pan(dx, dy) } else { false };
        if moved {
            self.sharpen = Some(Instant::now() + SETTLE);
            self.rough = true;
        }
        moved
    }

    /// The wheel over the content.
    pub fn wheel(&mut self, dy: f32, x: f32, y: f32, ctrl: bool) -> bool {
        match &mut self.body {
            Body::Picture(p) if p.pages > 1 && !ctrl => {
                // A page taller than the room scrolls, then turns: one page at a
                // time, however fast a touchpad goes.
                if p.iv.pan(0.0, -dy) {
                    true
                } else if p.to != p.page {
                    false
                } else {
                    self.page(if dy > 0.0 { 1 } else { -1 })
                }
            }
            Body::Picture(_) => self.zoom(dy, x, y),
            Body::Code(c) => c.view.scroll_by(dy, false),
            Body::Rich(r) => r.scroll.by(dy),
            Body::Rows(r) => r.scroll.by(dy),
            Body::Font { scroll, .. } => scroll.by(dy),
            _ => false,
        }
    }

    /// Into a folder of an archive, or up from it.
    pub fn enter(&mut self, row: Option<u16>, text: &Text) -> bool {
        let Body::Rows(r) = &mut self.body else { return false };
        let Some(v) = &r.archive else { return false };
        let to = match row {
            Some(k) => match r.rows.get(k as usize).filter(|r| r.1) {
                Some(row) => model::join(&r.dir, &row.0),
                None => return false,
            },
            None => model::parent_of(&r.dir),
        };
        r.rows = crate::input::archive_rows(v, &to);
        r.dir = to;
        r.scroll = Scroll::default();
        self.layout(text);
        true
    }

    /// The link under a point of a document.
    pub fn link_at(&self, x: f32, y: f32) -> Option<String> {
        let Body::Rich(r) = &self.body else { return None };
        let o = paint::rich_origin(self.parts.body, r);
        match richtext::hit(&r.lay, x - o.0, y - o.1)? {
            richtext::Hit::Link(i) => r.doc.links.get(i as usize).filter(|u| ["http://", "https://", "mailto:"].iter().any(|s| u.starts_with(s))).cloned(),
            _ => None,
        }
    }

    /// Where it goes this turn: not anywhere frees everything.
    pub fn set_frame(&mut self, f: Option<Frame>, text: &Text) -> bool {
        if f == self.frame {
            return false;
        }
        let was = self.frame;
        self.frame = f;
        match f {
            Some(_) => self.layout(text),
            None => {
                self.show(None);
                self.loader = None;
            }
        }
        was != f
    }

    /// Stayed on long enough to be read.
    pub fn settled(&self) -> bool {
        self.due.is_none()
    }

    /// For the tests and `debug preview`: what it shows, in a word.
    pub fn state(&self) -> String {
        let body = match &self.body {
            Body::Waiting => "waiting",
            Body::Picture(p) if !p.frames.is_empty() => "animation",
            Body::Picture(_) => "picture",
            Body::Video(_) => "video",
            Body::NoPlayer => "no-player",
            Body::Audio(_) => "audio",
            Body::Code(_) => "code",
            Body::Rich(_) => "document",
            Body::Rows(_) => "rows",
            Body::Font { .. } => "font",
            Body::Plain => "plain",
        };
        let (shown, dropped, hw) = match &self.play {
            Some(Play::Film { engine, .. }) => {
                let s = engine.status();
                (s.shown, s.dropped, s.hardware)
            }
            _ => (0, 0, false),
        };
        let name = self.file.as_ref().map_or("", |e| e.name.as_str());
        format!("{name}: {body}, at {:.1} of {:.1}, wants {}, engine {}, unseen {}, shown {shown}, dropped {dropped}, hardware {hw}", self.position(), self.duration(), self.wants, self.play.is_some(), self.unseen)
    }
}

/// The quick look's card in a window of `w` x `h`.
pub fn over(w: f32, h: f32) -> Frame {
    let (card, how) = preview::over((w, h), crate::HEADER);
    Frame { card, how, over: true }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> Entry {
        let mut e = Entry::read(std::path::Path::new("/"), name.into()).unwrap();
        e.name = name.into();
        e.dir = false;
        e.ext = name.rsplit('.').next().unwrap_or("").into();
        e.class = model::Class::of(std::path::Path::new(name), false);
        e
    }

    #[test]
    fn a_held_arrow_reads_only_where_it_stops() {
        let mut p = Preview::new("/".into());
        assert!(p.show(Some(&entry("a.txt"))));
        // The first one at once, the next only when it is stayed on.
        assert!(p.due.unwrap() <= Instant::now());
        assert!(p.show(Some(&entry("b.txt"))));
        assert!(p.due.unwrap() > Instant::now() + Duration::from_millis(50));
        assert!(!p.show(Some(&entry("b.txt"))));
        assert!(p.show(None) && p.file.is_none() && p.due.is_none());
    }

    #[test]
    fn a_video_wants_to_play_in_silence_and_a_sound_waits() {
        let mut p = Preview::new("/".into());
        p.show(Some(&entry("a.mp4")));
        assert!(p.wants && p.muted);
        p.show(Some(&entry("a.mp3")));
        assert!(!p.wants && !p.muted);
    }

    #[test]
    fn a_picture_keeps_its_zoom_when_it_comes_finer() {
        let text = Text::new();
        let mut p = Preview::new("/".into());
        p.show(Some(&entry("a.png")));
        p.set_frame(Some(over(1024.0, 600.0)), &text);
        let pic = |w, h| Loaded::Picture { pm: Pixmap::new(w, h).unwrap(), size: (4000, 3000), page: 0, pages: 1 };
        p.put(pic(400, 300), &text);
        p.layout(&text);
        assert!(p.sharpen.is_some(), "too coarse for the room");
        assert!(p.zoom(-1.0, 300.0, 300.0));
        p.put(pic(1200, 900), &text);
        let Body::Picture(q) = &p.body else { panic!() };
        assert!(!q.iv.is_fit() && q.pm.width() == 1200);
        assert!(p.picture_px() > 600);
    }

    #[test]
    fn unseen_then_seen_goes_on() {
        let mut p = Preview::new("/".into());
        p.unseen = true;
        p.seen();
        assert!(p.resume && !p.unseen && p.wake_in() == Some(Duration::ZERO));
    }
}
