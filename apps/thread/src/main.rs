//! lite-thread: Lite's home as one line in time.
//!
//! A question goes to the assistant and its answer comes on the thread ([`talks`]): a chat
//! is one thing of the day, and opened it is the thread, a bubble for who asked and one for
//! who answered. What is in focus decides what writing does: in a chat, or on one that was
//! gone to, it is the next question; anywhere else it searches, and asking is the last of
//! what was found.
//!
//! The thread holds what happened, what is live and what comes. It stands at the left
//! edge: the pointer there, or the Super key, brings it out and the window makes room;
//! with no window it stays, as the home. The wheel goes from thing to thing, a click
//! opens that very thing; typing searches; what is held can be put off to another time
//! or put beside the window. Notifications are points that light up.
//!
//! No bar, no dock, no launcher: the state of the machine stands on top of the thread
//! and is seen when it comes out ([`strip`]).
//!
//! `lite-thread show|hide|toggle|search` controls the running one. On a phone it is the
//! home of Lite's Android app ([`phone`]).

mod cards;
mod data;
mod day;
mod desk;
mod feeds;
mod light;
// How Traveler draws its maps, for the one on a board.
#[allow(dead_code)]
#[path = "../../traveler/src/map.rs"]
mod map;
mod mcp;
// Formulas in answers, as lite-chat reads them.
#[allow(dead_code)]
#[path = "../../chat/src/math.rs"]
mod math;
// The same notifications as lite-notifications, for which the thread stands in.
#[allow(dead_code)]
#[path = "../../notifications/src/model.rs"]
mod model;
mod notices;
mod phone;
#[allow(dead_code)]
#[path = "../../traveler/src/render.rs"]
mod render;
mod rows;
mod search;
#[allow(dead_code)]
#[path = "../../notifications/src/server.rs"]
mod server;
mod signs;
mod stage;
mod strip;
mod talks;

use std::collections::{HashMap, HashSet};
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_core::{bus, widgets};
use lite_sys::media::{self, Do, Track};
use lite_thread_core::ask::{self, Request, What};
use lite_thread_core::level::Level;
use lite_thread_core::moment::day_of;
use lite_thread_core::place::{offered, Place};
use lite_thread_core::sources::Sources;
use lite_thread_core::store::Subject;
use lite_thread_core::{words, Moment, Open, When};
use lite_ui::gpu;
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{fill_rrect, soft_shadow};
use lite_ui::clipboard::Clipboard;
use lite_ui::color::rgba;
use lite_ui::dnd::Dropped;
use lite_ui::scene::Scene;
use lite_ui::i18n::{t, tf, tp};
use lite_ui::talk::{self, Talk};
use lite_ui::thread::{Body, Head, Hit, Row, Side, Thread};
use lite_ui::thumbs::{Fit, Thumb, Thumbs, Want};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, keys, theme, Canvas, Key, Text, Weight};
use lite_voice::client::{self as voice, Reply};

use data::{Data, Job, News};
use feeds::Feeds;
use desk::{Desk, Event};
use lite_thread_core::board::{Board, Point};
use notices::{Came, Entry, Notices};
use rows::Programs;
use stage::{Act, Stage};
use talks::{Said, Talks, Turn};

const NAME: &str = "lite-thread";
const WIDTH: u32 = 470;
/// Wider, for answers with code or tables.
const WIDE: u32 = 820;
/// The answer asked for from the day.
const TALK: &str = "talk";
/// The question being written in a chat, and the one a search can become.
const DRAFT: &str = "draft";
const ASK: &str = "ask";
/// A deleted chat can be taken back for so long.
const REGRET: Duration = Duration::from_secs(8);
/// How far the window moves aside for a notification, and for how long.
const PEEK: i32 = 44;
const PEEK_FOR: Duration = Duration::from_millis(2600);
/// Held still this long, a thing is lifted.
const HOLD: Duration = Duration::from_millis(340);
/// The files are looked at again this often, while somebody looks.
const AGAIN: Duration = Duration::from_secs(60);

fn now() -> i64 {
    chrono::Local::now().timestamp()
}

/// What the pressed button is doing.
#[derive(Debug, PartialEq)]
enum Drag {
    /// Not known yet: a click, a scroll or a lift.
    Press { x: f32, y: f32, at: Instant, hit: Option<Hit> },
    Scroll { y: f32 },
    /// A finger goes sideways: to the subject and back.
    Side { x: f32, dx: f32 },
    /// A thing is carried: where it is now.
    Lift { key: String, x: f32, y: f32 },
}

/// A way back from the last change.
enum Undo {
    Subject(Option<Subject>),
    Hidden(String),
    Later(String),
    Chat,
    /// Not a way back: there is no assistant yet, and this goes to choose one.
    Setup,
}

struct Home {
    text: Text,
    thread: Thread,
    data: Option<Data>,
    desk: Option<Desk>,
    notices: Notices,
    programs: Programs,
    thumbs: Option<Thumbs>,

    /// The strip of two pixels that waits for the pointer, the thread, and what covers
    /// the windows while the thread is out.
    edge: Option<Id>,
    line: Option<Id>,
    veil: Option<Id>,
    /// Out because asked for; the thread also stays with no window at all.
    out: bool,
    /// When it last went back behind the edge.
    went: Option<Instant>,
    /// Somebody moved the thread since it started.
    touched: bool,
    peek: Option<(Instant, Color)>,
    came_in: Option<Instant>,
    /// The carried thing over the windows: they show where it goes.
    aside: bool,

    level: Level,
    /// The groups opened one inside the other, and the levels they were in.
    path: Vec<(Level, Option<Moment>)>,
    group: Option<Moment>,
    /// What the level holds, and what was found.
    base: Vec<Moment>,
    found: Vec<Moment>,
    found_for: String,
    later: Vec<lite_thread_core::store::Later>,
    pocket: Vec<Moment>,
    kept: Option<Subject>,
    subject: Option<Subject>,
    subject_rows: Vec<Moment>,
    query: Option<String>,
    said: Option<String>,
    undo: Option<Undo>,
    /// The number of the last search.
    find: u64,
    talks: Talks,
    /// The boards, and the strip at the right edge that goes back to them.
    stage: Stage,
    aft: Option<Id>,
    aft_since: Option<Instant>,
    /// The first screen, what was read for it and when, and what the assistant shows on it.
    light: light::Light,
    /// Its dots, where the graphics card draws them.
    dots: Option<gpu::Layer>,
    /// Where its cards are, if the compositor can move them.
    lifts: Option<lite_ui::sprites::Stage>,
    no_card: bool,
    raw: day::Raw,
    read_day: Option<Instant>,
    /// What waits for an answer and needs none, as the user said, and the last one with the time.
    sure: Option<HashSet<String>>,
    just: Option<(String, i64)>,
    shown_light: Option<light::Answer>,
    song: Option<(f64, i64)>,
    /// The chat whose last answer stands in the day, and whether it was not seen yet.
    asked: Option<String>,
    unseen: bool,
    /// A chat that opens as soon as its questions are here: at which one, out of what.
    entering: Option<(Moment, Option<usize>, String)>,
    /// What an answer was about: only that stays beside it.
    near: Option<Vec<Moment>>,
    near_for: u64,
    /// The words that were searched, lit in the answers.
    lit: Vec<String>,
    /// What is written goes to the assistant: it is a question, or names nothing here.
    asking: bool,
    /// Enter came before the search was done, or the chat.
    hurry: bool,
    /// The focus was moved by hand: what is in it was chosen.
    picked: bool,
    /// The first letters for a chat that is opening because of them.
    speaking: bool,
    /// Only the chats are on the thread, all of them.
    only: bool,
    chats: Vec<Moment>,
    chats_ask: u64,
    /// The bubbles as they were laid out, by their row, with what they were made of.
    cards: HashMap<String, (u64, Rc<Talk>)>,
    /// Files for the next question.
    files: Vec<PathBuf>,
    /// Files just left on the thread: they go with a question asked before it is put away.
    fresh: Vec<PathBuf>,
    /// The chat that gets the name being written.
    naming: Option<String>,
    /// The models are on the thread to choose from.
    picking: bool,
    doomed: Option<(String, Instant)>,
    /// The assistant did something: what changed lights up.
    did: bool,
    clip: Option<Clipboard>,
    /// When a tall answer was last scrolled.
    read: Option<Instant>,
    wide: bool,
    widen: Option<Instant>,
    listening: bool,
    /// What is heard now was called for by name: it is a question.
    called: bool,
    /// The next question was said aloud; the one being answered was.
    aloud: bool,
    spoken: bool,
    /// The answer is being said, and whether it asks something back.
    telling: Option<bool>,
    /// The row whose choices are open.
    chosen: Option<String>,
    number: u64,
    /// The question whose answer is the level shown.
    view: u64,
    seen: HashMap<String, Moment>,

    playing: Arc<Mutex<Option<Track>>>,
    lite_track: Option<Track>,
    /// The window in front and since when, for the journal.
    front: Option<(i64, String, String, i64)>,
    strip: strip::Strip,
    drag: Option<Drag>,
    pointer: (f32, f32),
    wheel: f32,
    follow: Option<Instant>,
    looked: Option<Instant>,
    last: Instant,
    scale: f32,
    words: ask::Words,
    phone: phone::State,
    /// When the finger that is down came.
    finger: Option<Instant>,
}

fn ask_words() -> ask::Words {
    let l = |k: &str| ask::list(t(k));
    let apps = ["notes", "tasks", "calendar", "photos", "mail", "files", "chat", "contacts"];
    ask::Words {
        only: l("lite.thread.words.only"),
        without: l("lite.thread.words.without"),
        add: l("lite.thread.words.add"),
        back: l("lite.thread.words.back"),
        show: l("lite.thread.words.show"),
        next: l("lite.thread.words.next"),
        yesterday: l("lite.thread.yesterday"),
        today: l("lite.thread.today"),
        days: rows::DAYS.iter().map(|k| words::plain(t(k))).collect(),
        apps: apps.iter().map(|a| (a.to_string(), l(&format!("lite.thread.words.{a}")))).collect(),
        question: l("lite.thread.words.question"),
        small: l("lite.thread.words.small"),
    }
}

/// The network's name, by which home is known.
fn network() -> Option<String> {
    lite_core::system::wifi_quality().and_then(|(iface, _)| lite_core::system::wifi_ssid(&iface))
}

/// This thread gives way to the others: maps are drawn beside what the user does.
pub fn nice() {
    // SAFETY: plain system calls on this thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid as _, 5);
    }
}

/// The microphone waits for the assistant's name.
fn waits() -> bool {
    let c = lite_voice::Config::load();
    c.wake_word && c.stt != "off"
}

impl Home {
    fn new() -> Home {
        let share = lite_core::paths::data_dir("thread");
        let sources = Sources { data: share.parent().map_or_else(|| PathBuf::from("."), PathBuf::from) };
        let own = Sources { data: sources.data.clone() };
        let mut h = Home {
            text: Text::new(),
            thread: Thread::new(),
            data: Data::start(sources, share.join("thread.db")).map_err(|e| eprintln!("lite-thread: {e}")).ok(),
            desk: if phone::on() { None } else { Desk::connect() },
            notices: Notices::start(),
            programs: Programs::default(),
            thumbs: Thumbs::new().ok(),
            edge: None,
            line: None,
            veil: None,
            out: false,
            went: None,
            peek: None,
            touched: false,
            came_in: None,
            aside: false,
            level: Level::Day(None),
            path: Vec::new(),
            group: None,
            base: Vec::new(),
            found: Vec::new(),
            found_for: String::new(),
            later: Vec::new(),
            pocket: Vec::new(),
            kept: None,
            subject: None,
            subject_rows: Vec::new(),
            query: None,
            said: None,
            undo: None,
            find: 0,
            talks: Talks::default(),
            stage: Stage::new(own),
            aft: None,
            aft_since: None,
            light: light::Light::new(),
            dots: None,
            lifts: None,
            no_card: false,
            raw: day::Raw::default(),
            read_day: None,
            sure: None,
            just: None,
            shown_light: None,
            song: None,
            asked: None,
            unseen: false,
            entering: None,
            near: None,
            near_for: 0,
            lit: Vec::new(),
            asking: false,
            hurry: false,
            picked: false,
            speaking: false,
            only: false,
            chats: Vec::new(),
            chats_ask: 0,
            cards: HashMap::new(),
            files: Vec::new(),
            fresh: Vec::new(),
            naming: None,
            picking: false,
            doomed: None,
            did: false,
            clip: None,
            read: None,
            wide: false,
            widen: None,
            listening: false,
            called: false,
            aloud: false,
            spoken: false,
            telling: None,
            chosen: None,
            number: 0,
            view: 0,
            seen: HashMap::new(),
            playing: Arc::default(),
            lite_track: None,
            front: None,
            strip: strip::Strip::default(),
            drag: None,
            pointer: (0.0, 0.0),
            wheel: 0.0,
            follow: None,
            looked: None,
            last: Instant::now(),
            scale: 1.0,
            words: ask_words(),
            phone: phone::State::default(),
            finger: None,
        };
        h.thread.still = theme::current().flag("style.reduced_motion");
        if phone::on() {
            return h;
        }
        h.stage.still = h.thread.still;
        h.light.still = h.thread.still;
        signs::follow();
        if let Some(d) = &h.data {
            d.ask(Job::Points(0, false));
        }
        h.clip = Clipboard::connect();
        h.talks.connect();
        h.await_name();
        signs::player();
        media::follow(h.playing.clone(), || {
            bus::send(NAME, "media");
        });
        h
    }

    fn ask(&mut self, f: impl FnOnce(u64) -> Job) -> u64 {
        self.number += 1;
        if let Some(d) = &self.data {
            d.ask(f(self.number));
        }
        self.number
    }

    fn write(&self, f: impl FnOnce(&lite_thread_core::store::Store) + Send + 'static) {
        if let Some(d) = &self.data {
            d.write(f);
        }
    }

    /// Reads the level again.
    fn look(&mut self) {
        let level = self.level;
        if let (true, Level::Day(Some(d))) = (phone::on(), level) {
            // The computer knows its own files of that day.
            let (a, b) = lite_thread_core::moment::bounds(d);
            phone::say("things", serde_json::json!({ "from": a, "to": b }));
        }
        let home = self.at_home();
        self.view = self.ask(|n| Job::View(n, level, home));
        self.looked = Some(Instant::now());
        self.look_day();
    }

    fn at_home(&self) -> bool {
        self.strip.home.is_some() && self.strip.home == self.strip.network
    }

    fn set_home(&mut self, name: Option<String>) {
        self.strip.home = name.clone();
        self.write(move |s| {
            let _ = s.set("home", &name.unwrap_or_default());
        });
    }

    // The surfaces.

    fn no_window(&self) -> bool {
        self.desk.as_ref().is_none_or(|d| d.front().is_none())
    }

    fn shown(&self) -> bool {
        phone::on() || !self.stage.is_open() && self.out
    }

    /// With no window open, and no board, the first screen is there.
    fn first(&self) -> bool {
        !phone::on() && !self.stage.is_open() && self.no_window()
    }

    /// It is what one sees and writes on.
    fn on_light(&self) -> bool {
        self.light.is_open() && !self.out
    }

    /// Makes the surfaces that the state asks for, and takes away the others.
    /// The dots of the first screen, on their own surface where there is a card for them.
    fn lay_dots(&mut self, cx: &mut Cx<Home>, id: Id) {
        let qh = cx.qh.clone();
        let Some(w) = cx.win(id).filter(|w| w.ui.shown() && !self.no_card) else { return };
        if self.dots.is_none() {
            self.dots = gpu::Layer::new(&w.ui.wl);
        }
        let Some(layer) = &mut self.dots else {
            self.no_card = true;
            return;
        };
        let ready = layer.ready(w.ui.device_size(), w.ui.size());
        if ready && !w.ui.frame_pending() && (self.light.fresh || !self.light.is_split()) {
            let mut list = gpu::List::new(w.ui.scale());
            self.light.dots(&mut list);
            let drawn = layer.draw(list);
            // Both change with the same commit: the dots leave the picture when they are here.
            if self.light.set_split(drawn != gpu::Drawn::Broken) {
                w.ui.invalidate_all();
            }
            self.light.fresh = drawn == gpu::Drawn::Later;
            let mut changed = drawn == gpu::Drawn::Shown;
            if drawn != gpu::Drawn::Broken {
                if self.lifts.is_none() {
                    self.lifts = lite_ui::sprites::Stage::new(&w.ui.wl);
                }
                if let Some(s) = self.lifts.as_mut().filter(|s| s.moves()) {
                    s.pump();
                    changed |= self.light.lift(s, layer, w.ui.scale(), &mut self.text, self.stage.feeds.as_mut());
                }
            }
            if changed && !w.ui.dirty() {
                w.ui.commit_frame(&qh);
            }
        } else if !ready {
            self.light.set_split(false);
            self.light.drop_cards();
        }
        if layer.broken() {
            self.light.drop_cards();
            (self.dots, self.no_card) = (None, true);
        }
    }

    fn arrange(&mut self, cx: &mut Cx<Home>) {
        if phone::on() {
            if self.line.is_none() {
                self.line = Some(cx.open_window(WindowSpec { app_id: NAME, title: "Lite".into(), size: (400, 800), min_size: (200, 200) }));
            }
            return;
        }
        if self.edge.is_none() {
            // (A pixel is its own: a program hands on what is dragged once the pointer left its window.)
            self.edge = Some(cx.create(LayerSpec { layer: Layer::Overlay, namespace: "lite-thread-edge", anchor: Anchor::Top | Anchor::Bottom | Anchor::Left, size: (2, 0), exclusive: 1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::None }));
        }
        // The screen of boards covers everything; the strip that goes back to it is there
        // with the thread.
        match self.stage.win {
            None if self.stage.is_open() => {
                self.stage.win = Some(cx.create(LayerSpec { layer: Layer::Overlay, namespace: "lite-thread-board", anchor: Anchor::all(), size: (0, 0), exclusive: -1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::Exclusive }));
            }
            Some(id) if !self.stage.is_open() => {
                cx.destroy(id);
                self.stage.win = None;
            }
            _ => {}
        }
        match self.light.win {
            None if self.first() => {
                self.light.win = Some(cx.create(LayerSpec { layer: Layer::Top, namespace: "lite-thread-light", anchor: Anchor::all(), size: (0, 0), exclusive: -1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::Exclusive }));
                self.light.show();
                self.look_day();
            }
            Some(id) if !self.first() => {
                self.light.drop_cards();
                (self.dots, self.lifts) = (None, None);
                cx.destroy(id);
                self.light.win = None;
                self.light.hide();
            }
            _ => {}
        }
        let back = (self.shown() || self.first()) && self.stage.any();
        match self.aft {
            None if back => self.aft = Some(cx.create(LayerSpec { layer: Layer::Overlay, namespace: "lite-thread-aft", anchor: Anchor::Top | Anchor::Bottom | Anchor::Right, size: (3, 0), exclusive: -1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::None })),
            Some(id) if !back => {
                cx.destroy(id);
                (self.aft, self.aft_since) = (None, None);
            }
            _ => {}
        }
        let shown = self.shown();
        let peek = self.peek.is_some() && !shown;
        let width = if self.wide { self.widest(cx) } else { WIDTH };
        let zone = if shown { width as i32 } else { PEEK };
        match self.line {
            None if shown || peek => {
                // The veil first: the thread stands over it.
                if shown {
                    self.make_veil(cx);
                }
                let id = cx.create(LayerSpec {
                    layer: Layer::Overlay,
                    namespace: "lite-thread",
                    anchor: Anchor::Top | Anchor::Bottom | Anchor::Left,
                    size: (if shown { width } else { PEEK as u32 }, 0),
                    exclusive: zone,
                    // (Over the edge's pixel.)
                    margin: (0, 0, 0, -1),
                    keyboard: if shown { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None },
                });
                self.line = Some(id);
                self.came_in = Some(Instant::now());
            }
            Some(id) if !shown && !peek => {
                cx.destroy(id);
                self.line = None;
                if let Some(v) = self.veil.take() {
                    cx.destroy(v);
                }
            }
            Some(id) => {
                let wide = cx.size(id).is_none_or(|s| s.0 >= WIDTH);
                if wide != shown {
                    // Another size: made anew, so nothing is stretched.
                    cx.destroy(id);
                    self.line = None;
                    return self.arrange(cx);
                }
                if shown && self.veil.is_none() {
                    // It has to stand under the thread.
                    cx.destroy(id);
                    self.line = None;
                    return self.arrange(cx);
                }
                if !shown {
                    if let Some(v) = self.veil.take() {
                        cx.destroy(v);
                    }
                }
            }
            None => {}
        }
    }

    fn widest(&self, cx: &Cx<Home>) -> u32 {
        WIDE.min(cx.screen_size().0 * 3 / 5).max(WIDTH)
    }

    /// Room for an answer with code or a table, as long as it is in focus.
    fn fit_width(&mut self, cx: &mut Cx<Home>) {
        let Some(id) = self.line.filter(|_| !phone::on() && self.shown()) else { return };
        let asks = |r: &Row| matches!(&r.body, Body::Talk(t) if t.wide || self.wide && t.has_code());
        // A chat keeps its width while the next question is written.
        let want = if self.in_chat().is_some() { self.thread.near().any(asks) } else { self.thread.focus().is_some_and(asks) };
        if want == self.wide || self.drag.is_some() {
            self.widen = None;
        } else if self.widen.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(260) {
            self.widen = None;
            self.wide = want;
            let w = if want { self.widest(cx) } else { WIDTH };
            if let Some(d) = cx.win(id) {
                d.layer().set_size(w, 0);
                d.layer().set_exclusive_zone(w as i32);
                d.ui.wl.commit();
            }
            cx.mark(id);
        }
    }

    fn make_veil(&mut self, cx: &mut Cx<Home>) {
        if self.veil.is_none() {
            self.veil = Some(cx.create(LayerSpec { layer: Layer::Overlay, namespace: "lite-thread-veil", anchor: Anchor::all(), size: (0, 0), exclusive: -1, margin: (0, 0, 0, 0), keyboard: KeyboardInteractivity::None }));
        }
    }

    fn show(&mut self, cx: &mut Cx<Home>) {
        let was = self.shown() && self.line.is_some();
        self.out = true;
        self.peek = None;
        self.arrange(cx);
        if !was {
            self.picked = false;
            self.talks.wake();
            self.strip.read();
            self.look();
            if let Some(d) = &self.data {
                d.ask(Job::Index);
            }
            let front = self.desk.as_ref().and_then(|d| d.front()).map(|w| format!("window:{}", w.id));
            let fresh = self.notices.fresh.last().map(|e| format!("notice:{}", e.id));
            let talk = std::mem::take(&mut self.unseen) || self.talks.busy();
            let talk = self.asked.as_ref().filter(|_| talk).map(|_| TALK.to_string());
            self.fill(fresh.or(talk).or(front).as_deref(), None);
        }
    }

    /// Back behind the edge, on today.
    fn hide(&mut self, cx: &mut Cx<Home>) {
        if phone::on() {
            // The home stays; the way out of it is Android's.
            self.query = None;
            return phone::say("back", serde_json::json!({}));
        }
        self.out = false;
        self.went = Some(Instant::now());
        self.stop_listening();
        self.query = None;
        self.said = None;
        self.undo = None;
        self.chosen = None;
        self.follow = None;
        self.forget_question();
        self.lit.clear();
        self.near = None;
        self.entering = None;
        (self.picked, self.speaking, self.only) = (false, false, false);
        self.cards.clear();
        self.wide = false;
        self.widen = None;
        self.fresh.clear();
        self.drop_chat();
        if !self.talks.busy() && !self.unseen {
            // Seen: from now on it is one of the day's things.
            self.asked = None;
        }
        self.drag = None;
        self.thread.lifted = None;
        self.aside = false;
        self.level = Level::Day(None);
        self.group = None;
        self.path.clear();
        self.arrange(cx);
        if self.line.is_some() {
            self.look();
            self.fill(None, None);
        }
    }

    // What is on the thread.

    /// What is live: open windows, music, what was left on the thread, notifications.
    fn live(&mut self) -> Vec<Moment> {
        let at = now();
        let mut v = Vec::new();
        for m in &self.pocket {
            v.push(Moment { when: When::Now, at, ..m.clone() });
        }
        if let Some(tr) = self.track() {
            v.push(Moment { id: "playing".into(), app: "music".into(), title: tr.title.clone(), sub: tr.artist.clone(), at, when: When::Now, open: Open::App { app: "lite-music".into(), message: "show".into() }, picture: self.phone.music.as_ref().map(|m| m.cover.clone()).filter(|c| !c.is_empty()), ..Default::default() });
        }
        if let Some(d) = &self.desk {
            for w in d.windows() {
                v.push(Moment { id: format!("window:{}", w.id), app: w.app_id.clone(), title: if w.title.is_empty() { w.app_id.clone() } else { w.title.clone() }, at, when: When::Now, open: Open::Window(w.id), ..Default::default() });
            }
        }
        v.extend(self.phone.computer(at));
        for e in &self.notices.fresh {
            v.push(Moment { id: format!("notice:{}", e.id), app: e.app_id.clone(), title: e.title.clone(), sub: e.body.lines().next().unwrap_or("").into(), at: e.at, when: When::Now, open: Open::Inside, ..Default::default() });
        }
        if let (Some(_), Some(tn)) = (&self.asked, self.turn(TALK)) {
            v.push(Moment { id: TALK.into(), app: "chat".into(), title: tn.ask.clone(), words: tn.answer.clone(), at, when: When::Now, open: Open::Inside, ..Default::default() });
        }
        v
    }

    fn track(&self) -> Option<Track> {
        if phone::on() {
            return self.phone.track();
        }
        let other = self.playing.lock().ok().and_then(|o| o.clone());
        media::pick(self.lite_track.as_ref(), other.as_ref())
    }

    /// The moments to show now, and which of them a search leaves out.
    fn compose(&mut self) -> Vec<(Moment, bool)> {
        if let Some(Drag::Lift { key, .. }) = &self.drag {
            let mut v: Vec<(Moment, bool)> = self.seen.get(key).cloned().into_iter().map(|m| (m, false)).collect();
            let at = now();
            let away = self.strip.home.is_some() && !self.at_home();
            let next: Vec<Moment> = self.base.iter().filter(|m| m.when == When::Next && m.id != *key).cloned().collect();
            let mut slots: Vec<Moment> = offered(at, away)
                .into_iter()
                .map(|p| Moment { id: format!("place:{}", p.name()), title: t(&format!("lite.thread.place.{}", p.name())).into(), at: p.due(at).unwrap_or(at + 4 * 3600), when: When::Next, ..Default::default() })
                .collect();
            slots.extend(next);
            slots.sort_by_key(|m| m.at);
            v.extend(slots.into_iter().map(|m| (m, false)));
            return v;
        }
        if self.picking {
            let model = |m: &String| Moment { id: format!("model:{m}"), app: "chat".into(), title: m.clone(), at: i64::MAX / 8, when: When::Next, open: Open::Inside, ..Default::default() };
            return self.talks.models.iter().map(|m| (model(m), false)).collect();
        }
        if let Some(id) = self.in_chat() {
            return self.compose_chat(&id);
        }
        let today = self.level == Level::Day(None) && self.group.is_none() && !self.only;
        let typed = self.query.as_deref().map(str::trim).filter(|q| !q.is_empty() && self.naming.is_none() && !self.speaking).map(str::to_string);
        let asked = std::mem::take(&mut self.asking);
        if let (Some(near), None) = (&self.near, &typed) {
            let mut v: Vec<(Moment, bool)> = near.iter().map(|m| (m.clone(), false)).collect();
            let at = v.iter().position(|(m, _)| m.when == When::Next).unwrap_or(v.len());
            v.splice(at..at, self.live().into_iter().filter(|m| m.id == TALK).map(|m| (m, false)));
            return v;
        }
        let request = typed.as_deref().and_then(|q| self.request(q));
        if phone::on() && typed.is_none() && self.query.is_some() && !self.listening {
            // There is no other place to find the apps.
            return self.phone.apps("", now()).into_iter().map(|m| (m, false)).collect();
        }
        let mut rows: Vec<Moment> = if self.only {
            self.chats.clone()
        } else if self.subject.is_some() && typed.is_none() {
            self.subject_rows.clone()
        } else if let Some(g) = &self.group {
            data::inside(g)
        } else {
            self.base.clone()
        };
        if (today || typed.is_some()) && self.subject.is_none() && !self.only {
            let at = rows.iter().position(|m| m.when == When::Next).unwrap_or(rows.len());
            rows.splice(at..at, self.live());
        }
        let gone = self.doomed.as_ref().map(|d| d.0.clone());
        let of = |m: &Moment, id: &str| m.id.strip_prefix("chat:") == Some(id) || m.id.strip_prefix("turn:").and_then(|t| t.rsplit_once(':')).is_some_and(|t| t.0 == id);
        rows.retain(|m| m.id.strip_prefix("chat:").is_none_or(|c| self.only || self.asked.as_deref() != Some(c)) && gone.as_deref().is_none_or(|g| !of(m, g)));
        if phone::on() && self.group.is_none() && self.subject.is_none() && typed.is_none() {
            // The files that went, among the things of their hour.
            let (a, b) = match self.level {
                Level::Day(None) => (rows.first().map_or(i64::MAX, |m| m.at).min(lite_thread_core::moment::bounds(day_of(now())).0), i64::MAX),
                Level::Day(Some(d)) => lite_thread_core::moment::bounds(d),
                _ => (0, 0),
            };
            for m in lite_thread_core::group::gather(self.phone.moved(a, b), 7) {
                let at = rows.iter().position(|o| (o.when, o.at) > (m.when, m.at)).unwrap_or(rows.len());
                rows.insert(at, m);
            }
        }
        let Some(q) = typed.filter(|_| request.is_none()) else { return rows.into_iter().map(|m| (m, false)).collect() };
        let question = !phone::on() && ask::question(&q, &self.words);
        let q = words::split(&q);
        let last = self.turn(TALK).filter(|_| self.asked.is_some()).map(|t| t.n);
        let programs = &mut self.programs;
        let mut out: Vec<(Moment, bool)> = rows
            .into_iter()
            // The search finds what the days and the months hold, not them.
            .filter(|m| !m.id.starts_with("day:") && !m.id.starts_with("month:"))
            .map(|m| {
                let hit = words::matches(&q, &format!("{} {} {} {} {}", rows::name(&m), m.sub, m.place, m.words, programs.name(&m.app)));
                (m, !hit)
            })
            .collect();
        for m in &self.found {
            // The last answer stays until the next one, as far as it still fits.
            let fits = self.found_for == self.query.as_deref().unwrap_or("") || words::matches(&q, &format!("{} {} {} {}", m.title, m.sub, m.place, m.words));
            // (The answer in the day is there already.)
            let twice = self.asked.as_ref().zip(last).is_some_and(|(c, n)| m.id == format!("turn:{c}:{n}"));
            if !fits || twice || self.only && m.app != "chat" || gone.as_deref().is_some_and(|g| of(m, g)) || out.iter().any(|(o, _)| o.id == m.id) {
                continue;
            }
            let at = out.iter().position(|(o, _)| (o.when, o.at) > (m.when, m.at)).unwrap_or(out.len());
            out.insert(at, (m.clone(), false));
        }
        if phone::on() {
            out.extend(self.phone.found(&q).into_iter().map(|m| (m, false)));
            out.sort_by_key(|(m, _)| (m.when, m.at));
            let at = out.iter().position(|(o, _)| o.when == When::Next).unwrap_or(out.len());
            let apps = self.phone.apps(self.query.as_deref().unwrap_or(""), now());
            out.splice(at..at, apps.into_iter().map(|m| (m, false)));
            return out;
        }
        // Apps by the start of their names.
        let typed = words::plain(self.query.as_deref().unwrap_or("").trim());
        for a in self.strip.programs().iter().filter(|a| !self.only && phone::called(&a.name, &a.id, &typed)).take(4) {
            let at = out.iter().position(|(o, _)| o.when == When::Next).unwrap_or(out.len());
            out.insert(at, (Moment { id: format!("app:{}", a.id), app: a.id.clone(), title: a.name.clone(), at: now(), when: When::Now, open: Open::Program(a.id.clone()), ..Default::default() }, false));
        }
        // A chat found by what is in it shows that, not itself.
        let inside: Vec<String> = out.iter().filter_map(|(m, _)| Some(m.id.strip_prefix("turn:")?.rsplit_once(':')?.0.to_string())).collect();
        out.iter_mut().filter(|(m, _)| m.id.strip_prefix("chat:").is_some_and(|c| inside.iter().any(|i| i == c))).for_each(|m| m.1 = true);
        // Until the search is done, what it was before holds: nothing blinks between two letters.
        self.asking = question || if self.found_now() { out.iter().all(|m| m.1) } else { asked && out.iter().all(|m| m.1) };
        // Asking is always there, after all that was found.
        let name = self.talks.called();
        let title = tf("lite.thread.talk.put", &[("name", name), ("text", self.query.as_deref().unwrap_or("").trim())]);
        out.push((Moment { id: ASK.into(), app: "chat".into(), title, at: i64::MAX / 8, when: When::Next, open: Open::Inside, ..Default::default() }, false));
        out
    }

    /// Whether what was found belongs to the words as they are now.
    fn found_now(&self) -> bool {
        self.query.as_ref().is_some_and(|q| *q == self.found_for)
    }

    /// The questions of a chat with their answers, one after the other, and the next one as
    /// it is written.
    fn compose_chat(&mut self, id: &str) -> Vec<(Moment, bool)> {
        if self.talks.view.as_deref() != Some(id) {
            return Vec::new();
        }
        let live = self.talks.busy();
        let mut v: Vec<(Moment, bool)> = self
            .talks
            .turns
            .iter()
            .map(|t| {
                let when = if t.live && live { When::Now } else { When::Past };
                (Moment { id: format!("turn:{id}:{}", t.n), app: "chat".into(), title: t.ask.clone(), at: t.at, when, open: Open::Inside, ..Default::default() }, false)
            })
            .collect();
        self.asking = self.query.as_ref().is_some_and(|q| !q.trim().is_empty());
        if self.query.is_some() && !self.listening {
            v.push((Moment { id: DRAFT.into(), app: "chat".into(), title: t("lite.thread.talk.go").into(), when: When::Now, open: Open::Inside, ..Default::default() }, false));
        }
        v
    }

    // The assistant's chats.

    /// The chat that is the thread now.
    fn in_chat(&self) -> Option<String> {
        self.group.as_ref().and_then(|g| g.id.strip_prefix("chat:")).map(str::to_string)
    }

    /// The question a row stands for, of the chat looked at.
    fn turn(&self, key: &str) -> Option<&Turn> {
        if key == TALK {
            return self.talks.now().filter(|_| self.asked.is_some() && self.asked == self.talks.view);
        }
        let (id, n) = key.strip_prefix("turn:")?.rsplit_once(':')?;
        let n: usize = n.parse().ok()?;
        self.talks.turns.iter().find(|t| t.n == n && self.talks.view.as_deref() == Some(id))
    }

    /// The chat that was gone to in the day, or that waits there for words: what is written
    /// is for it.
    fn chosen_chat(&self) -> Option<Moment> {
        let m = self.focused().filter(|_| !phone::on() && self.in_chat().is_none())?;
        let waits = m.id == TALK && self.turn(TALK).is_some_and(|t| t.wait.as_ref().is_some_and(|w| w.field));
        ((m.id == TALK || m.id.starts_with("chat:")) && (self.picked || waits)).then_some(m)
    }

    /// What the assistant waits for where the writing goes.
    fn waiting(&self) -> Option<&talks::Wait> {
        let turn = if self.in_chat().is_some() { self.talks.now() } else { self.thread.focus().and_then(|r| self.turn(&r.key)) };
        turn?.wait.as_ref().filter(|w| w.field)
    }

    /// The bubbles of a question, whole; of a chat in the day the last ones, in a frame; or,
    /// as a search found it, the one with the word.
    fn talk(&mut self, m: &Moment) -> Option<Rc<Talk>> {
        let wide = self.thread.card_width();
        let lit = std::mem::take(&mut self.lit);
        let on = |w: &str| words::matches(&lit, w) || lit.iter().any(|q| words::plain(w).starts_with(q.as_str()));
        let light: Option<&dyn Fn(&str) -> bool> = if lit.is_empty() { None } else { Some(&on) };
        let own = self.chosen.as_deref() == Some(&m.id);
        let mut buttons: Vec<String> = if own { self.choices(m).into_iter().map(|c| c.1).collect() } else { Vec::new() };
        // In the day the frame says what writing and Enter do.
        let (title, tip) = if m.id == TALK || m.id.starts_with("chat:") {
            let title = if m.id == TALK { Some(self.talks.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| m.title.clone()) } else { m.title.clone() };
            (title, t(if self.picked { "lite.thread.talk.tip" } else { "lite.thread.talk.tip.open" }))
        } else {
            Default::default()
        };
        let mut kept = self.cards.remove(&m.id);
        let text = &self.text;
        let mut make = |p: talk::Parts| -> Rc<Talk> {
            use std::hash::{Hash, Hasher};
            let mut h = std::hash::DefaultHasher::new();
            (wide.to_bits(), p.title, p.ask, p.answer, p.below, p.buttons, p.hint, (p.draft, p.waits, p.grows)).hash(&mut h);
            p.steps.iter().for_each(|s| (&s.icon, &s.text, s.failed).hash(&mut h));
            p.picture.as_ref().map(|p| p.data().as_ptr() as usize).hash(&mut h);
            p.lit.map(|_| &lit).hash(&mut h);
            let h = h.finish();
            match kept.take().filter(|k| k.0 == h) {
                Some(k) => {
                    let made = k.1.clone();
                    kept = Some(k);
                    made
                }
                None => {
                    let made = Rc::new(Talk::new(&p, wide, text));
                    kept = Some((h, made.clone()));
                    made
                }
            }
        };
        let made = if m.id == DRAFT {
            let q = self.query.clone().unwrap_or_default();
            let secret = self.waiting().is_some_and(|w| w.secret);
            let q = if secret { "•".repeat(q.chars().count()) } else { q };
            let with = if self.files.is_empty() { self.fresh.len() } else { self.files.len() };
            let below = if with > 0 { tp("lite.thread.talk.files", with as i64, &[]) } else { String::new() };
            Some(make(talk::Parts { ask: &q, draft: true, hint: t("lite.thread.talk.go"), below: &below, ..Default::default() }))
        } else if let Some(tn) = self.turn(&m.id).filter(|_| m.id == TALK || self.in_chat().is_some()).cloned() {
            let mut answer = tn.answer.clone();
            if let Some(w) = &tn.wait {
                answer.push_str(&format!("\n\n{}", w.text));
                if !w.code.trim().is_empty() {
                    answer.push_str(&format!("\n\n{}", talks::shown(&w.code, |app, id| self.named(app, id))));
                }
                if !own {
                    buttons = w.buttons.iter().map(|b| b.0.clone()).collect();
                }
            }
            let picture = tn.picture.as_deref().and_then(|p| talk_picture(self.thumbs.as_mut(), self.scale, p, wide));
            let waits = tn.live && tn.answer.is_empty() && tn.wait.is_none();
            Some(make(talk::Parts { title: &title, below: tip, ask: &tn.ask, answer: &answer, steps: &tn.steps, buttons: &buttons, picture, lit: light, waits, grows: tn.live && tn.wait.is_none(), ..Default::default() }))
        } else if m.id.starts_with("turn:") && !m.place.is_empty() {
            let below = tf("lite.thread.talk.in", &[("title", &m.place)]);
            // Only who said it.
            let mine = words::split(&m.title).iter().any(|w| on(w));
            let (ask, answer) = if mine || m.sub.is_empty() { (m.title.as_str(), "") } else { ("", m.sub.as_str()) };
            Some(make(talk::Parts { ask, answer, below: &below, buttons: &buttons, lit: light, ..Default::default() }))
        } else if m.id.starts_with("chat:") && !phone::on() {
            let (ask, answer) = m.words.split_once('\n').unwrap_or((&m.words, ""));
            Some(make(talk::Parts { title: &title, below: tip, ask, answer, buttons: &buttons, lit: light, ..Default::default() }))
        } else {
            None
        };
        if let Some(k) = kept {
            self.cards.insert(m.id.clone(), k);
        }
        self.lit = lit;
        made
    }

    /// The cards that are open or may be soon get their answers; `again`: also the ones
    /// that have it.
    fn near_talks(&mut self, again: bool) {
        let keys: Vec<String> = self.thread.near().filter(|r| talks_row(&r.key) && (again || matches!(r.body, Body::Plain))).map(|r| r.key.clone()).collect();
        for k in keys {
            let Some(m) = self.seen.get(&k).cloned() else { continue };
            let Some(b) = self.talk(&m) else { continue };
            if self.chosen.as_ref() == Some(&k) && !b.is_open() && k != TALK || matches!(self.thread.row(&k).map(|r| &r.body), Some(Body::Talk(o)) if Rc::ptr_eq(o, &b)) {
                continue;
            }
            self.thread.change(&k, |r| r.body = Body::Talk(b));
        }
    }

    /// The row of the answer that is being written.
    fn writing(&self) -> Option<String> {
        let last = self.talks.now()?;
        match self.in_chat() {
            Some(id) => (self.talks.view.as_ref() == Some(&id)).then(|| format!("turn:{id}:{}", last.n)),
            None => (self.asked.is_some() && self.asked == self.talks.view).then(|| TALK.to_string()),
        }
    }

    /// Opens a chat on the thread, at a question or at its last one.
    fn enter_chat(&mut self, m: &Moment) {
        let from = m.id.clone();
        let (id, n) = if m.id == TALK {
            (self.asked.clone().unwrap_or_default(), self.talks.turns.last().map(|t| t.n))
        } else if let Some((id, n)) = m.id.strip_prefix("turn:").and_then(|t| t.rsplit_once(':')) {
            (id.to_string(), n.parse().ok())
        } else {
            (m.id.trim_start_matches("chat:").to_string(), None)
        };
        if id.is_empty() || self.in_chat().as_ref() == Some(&id) {
            return;
        }
        let title = if m.id.starts_with("chat:") { m.title.clone() } else { m.place.clone() };
        self.entering = Some((Moment { id: format!("chat:{id}"), app: "chat".into(), title, ..Default::default() }, n, from));
        if self.talks.open(&id) {
            self.entered();
        }
    }

    fn entered(&mut self) {
        let Some((m, n, from)) = self.entering.take() else { return };
        let id = m.id.trim_start_matches("chat:").to_string();
        if self.talks.turns.is_empty() {
            // It was deleted meanwhile.
            return self.refused("gone");
        }
        let n = n.filter(|n| *n != usize::MAX).or(self.talks.now().map(|t| t.n)).unwrap_or(0);
        if self.asked.as_ref().is_some_and(|a| *a != id) {
            self.asked = None;
        }
        self.path.push((self.level, self.group.take()));
        self.group = Some(m);
        self.chosen = None;
        let key = format!("turn:{id}:{n}");
        // What was written on the way here is the next question.
        let speaking = std::mem::take(&mut self.speaking) && self.query.is_some();
        if !speaking {
            self.query = None;
        }
        self.fill(Some(if speaking { DRAFT } else { &key }), Some(&from));
        self.near_talks(true);
        self.thread.ripple(&key, true);
        if speaking && std::mem::take(&mut self.hurry) {
            let q = self.query.clone().unwrap_or_default();
            if !self.reply(&q) {
                self.question(&q);
            }
        }
    }

    /// What was typed for the assistant is dropped.
    fn forget_question(&mut self) {
        self.files.clear();
        self.naming = None;
        self.picking = false;
        self.asking = false;
        self.hurry = false;
        self.speaking = false;
    }

    /// Asks the assistant: in the chat on the thread, or in a new one that becomes it.
    fn question(&mut self, text: &str) {
        if self.talks.here() && !self.talks.ready {
            return self.refused("setup");
        }
        self.talks.wake();
        let mut c = text.trim().chars();
        let text: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
        let here = self.in_chat();
        let chat = here.clone().unwrap_or_default();
        let fresh = std::mem::take(&mut self.fresh);
        let files = Some(std::mem::take(&mut self.files)).filter(|f| !f.is_empty()).unwrap_or(fresh);
        self.query = None;
        self.said = None;
        self.undo = None;
        self.lit.clear();
        self.near = None;
        self.picked = false;
        self.forget_question();
        self.stage.asked = None;
        self.hush();
        self.spoken = std::mem::take(&mut self.aloud);
        self.talks.ask(&chat, &text, &files, "");
        self.asked = Some(chat);
        if here.is_none() {
            // The answer is of today.
            self.subject = None;
            self.only = false;
            self.path = vec![(Level::Day(None), None)];
            self.group = Some(Moment { id: "chat:".into(), app: "chat".into(), title: text, ..Default::default() });
            if self.level != Level::Day(None) {
                self.level = Level::Day(None);
                self.look();
            }
        }
        let key = self.writing();
        self.fill(key.as_deref(), None);
        self.near_talks(true);
        if let Some(k) = key {
            self.thread.ripple(&k, true);
        }
    }

    /// A new chat has its number: what stands for it takes that name, and nothing moves.
    fn adopt(&mut self) {
        let Some(id) = self.talks.view.clone().filter(|v| !v.is_empty()) else { return };
        if self.asked.as_deref() == Some("") {
            self.asked = Some(id.clone());
        }
        if self.in_chat().as_deref() == Some("") {
            for t in &self.talks.turns {
                self.thread.rename(&format!("turn::{}", t.n), &format!("turn:{id}:{}", t.n));
            }
            if let Some(g) = &mut self.group {
                g.id = format!("chat:{id}");
            }
        }
    }

    /// Every chat there is, and nothing else; or the day again.
    fn show_chats(&mut self, on: bool) {
        self.only = on;
        self.picked = false;
        self.query = None;
        self.lit.clear();
        self.chosen = None;
        self.near = None;
        if on {
            self.subject = None;
            self.group = None;
            self.path.clear();
            self.chats_ask = self.ask(Job::Chats);
        }
        self.fill(Some(""), None);
    }

    fn refused(&mut self, why: &str) {
        if self.asked.as_deref() == Some("") {
            self.asked = None;
        }
        self.speaking = false;
        self.entering = None;
        if self.in_chat().as_deref() == Some("") {
            self.path.pop();
            self.group = None;
        }
        self.undo = (why == "setup").then_some(Undo::Setup);
        self.said = Some(t(match why {
            "setup" => "lite.thread.talk.setup",
            "busy" => "lite.thread.talk.busy",
            _ => "lite.thread.none",
        }).into());
        self.query = None;
        self.fill(None, None);
    }

    /// lite-chat said something.
    fn told(&mut self, cx: &mut Cx<Home>, all: Vec<Said>) {
        self.adopt();
        if self.stage.asked.is_some() {
            return self.told_board(cx, all);
        }
        if self.light.asked {
            return self.told_light(cx, all);
        }
        for s in all {
            match s {
                Said::Who if self.picking => {
                    self.await_name();
                    self.fill(Some(&format!("model:{}", self.talks.model)), None);
                }
                Said::Who => self.await_name(),
                Said::Rows => {
                    let there = self.entering.as_ref().is_some_and(|e| self.talks.view.as_deref() == e.0.id.strip_prefix("chat:"));
                    if there {
                        self.entered();
                    } else {
                        self.refresh_live();
                        self.near_talks(true);
                    }
                    if self.talks.turns.last().is_some_and(|t| t.wait.is_some()) {
                        self.call(cx);
                    }
                }
                Said::Text => {
                    if let Some(k) = self.writing().filter(|_| self.line.is_some()) {
                        if self.thread.near().any(|r| r.key == k) {
                            if let Some(b) = self.seen.get(&k).cloned().and_then(|m| self.talk(&m)) {
                                self.thread.change(&k, |r| r.body = Body::Talk(b));
                            }
                        } else {
                            self.thread.change(&k, |r| r.body = Body::Plain);
                        }
                        self.title();
                    }
                }
                Said::Ended => {
                    let last = self.talks.turns.last().cloned().unwrap_or_default();
                    self.tell(&last.answer);
                    self.call(cx);
                    self.refresh_live();
                    self.near_talks(true);
                    if last.steps.iter().any(|s| !s.failed) {
                        self.did = true;
                        self.look();
                        // What it was about comes beside it, when it is in the day.
                        if self.in_chat().is_none() && self.asked.is_some() && self.thread.focus().is_some_and(|r| r.key == TALK) {
                            self.near_for = self.ask(|n| Job::Named(n, last.answer));
                        }
                    }
                }
                Said::No(why) => self.refused(&why),
            }
        }
        self.thread.thinking = self.talks.busy() && self.writing().is_some();
    }

    /// An answer, or a question of the assistant's, while nobody looks: the thread shows
    /// for a moment.
    fn call(&mut self, cx: &mut Cx<Home>) {
        if self.shown() || self.asked.is_none() || self.unseen {
            return;
        }
        self.unseen = true;
        if self.light.is_open() {
            let (title, line) = light::halves(&self.talks.turns.last().map(|t| t.answer.clone()).unwrap_or_default());
            let chat = self.talks.view.clone().unwrap_or_default();
            return self.light.tell(light::Signal { scene: Scene::Call, color: day::BLUE, name: if title.is_empty() { self.talks.called().into() } else { title }, line, open: Open::App { app: NAME.into(), message: format!("chat {chat}") }, ..Default::default() });
        }
        self.peek = Some((Instant::now(), rows::color("chat")));
        self.arrange(cx);
        self.fill(Some(TALK), None);
        self.thread.ripple(TALK, true);
    }

    /// The assistant's own question is answered in words.
    fn reply(&mut self, text: &str) -> bool {
        let Some(w) = self.waiting().cloned() else { return false };
        // The words of a button are that button.
        let said = words::plain(text);
        let own = w.buttons.iter().find(|b| words::plain(&b.0) == said).map(|b| b.1.clone());
        self.talks.answer(&w, &own.unwrap_or_else(|| serde_json::json!({ "choice": "text", "text": text })));
        self.write_query(None);
        true
    }

    /// Deletes for good the chat that nobody took back.
    fn drop_chat(&mut self) {
        if let Some((id, _)) = self.doomed.take() {
            self.talks.delete(&id);
            self.base.retain(|m| m.id != format!("chat:{id}"));
            if matches!(self.undo, Some(Undo::Chat)) {
                (self.undo, self.said) = (None, None);
            }
        }
    }

    /// A search, or every chat when that is what was written.
    fn search(&mut self, words: Vec<String>) {
        let chats = self.words.apps.iter().find(|a| a.0 == "chat").is_some_and(|a| a.1.contains(&words.join(" ")));
        self.find = self.ask(|n| if chats && !phone::on() { Job::Chats(n) } else { Job::Find(n, words) });
    }

    fn request(&self, text: &str) -> Option<Request> {
        // An app of that name comes first ("To do" is also a way to ask what is left).
        let typed = words::plain(text.trim());
        let named = |name: &str| words::plain(name) == typed;
        if self.phone.apps.iter().any(|a| named(&a.name)) || self.strip.programs().iter().any(|a| named(&a.name)) {
            return None;
        }
        ask::read(text, &self.words, day_of(now()), self.subject.is_some())
    }

    /// The pictures of a row that are ready; the others are asked for.
    fn pictures(&mut self, m: &Moment) -> Vec<Rc<Pixmap>> {
        let Some(thumbs) = &mut self.thumbs else { return Vec::new() };
        let mut files: Vec<&String> = Vec::new();
        fn collect<'a>(m: &'a Moment, out: &mut Vec<&'a String>) {
            if out.len() >= 3 {
                return;
            }
            if m.is_group() { m.inside.iter().rev().for_each(|c| collect(c, out)) } else { out.extend(&m.picture) }
        }
        collect(m, &mut files);
        let k = self.scale;
        let wide = self.thread.card_width().max(200.0);
        let one = files.len() < 3;
        files
            .into_iter()
            .take(if one { 1 } else { 3 })
            .enumerate()
            .filter_map(|(i, f)| {
                let path = PathBuf::from(f);
                let stamp = lite_ui::thumbs::stamp(&path);
                let (w, h) = if one { (wide, 176.0) } else if i == 0 { (wide * 0.67, 176.0) } else { (wide * 0.33, 87.0) };
                let want = Want { path, stamp, w: (w * k) as u32, h: (h * k) as u32, fit: Fit::Cover, radius: 0 };
                match thumbs.get(&want).as_deref() {
                    Some(Thumb::Picture(p, _)) => Some(Rc::new(p.clone())),
                    _ => None,
                }
            })
            .collect()
    }

    /// Puts everything on the thread again. The focus goes to `focus` if given.
    fn fill(&mut self, focus: Option<&str>, from: Option<&str>) {
        let list = self.compose();
        let at = now();
        let lifting = matches!(self.drag, Some(Drag::Lift { .. }));
        self.seen = list.iter().map(|(m, _)| (m.id.clone(), m.clone())).collect();
        let near = self.thread.focus().map(|r| r.key.clone());
        let mut out: Vec<Row> = Vec::with_capacity(list.len());
        for (i, (m, dim)) in list.iter().enumerate() {
            // Pictures are read only for what may be a card soon.
            let close = near.as_ref().is_none_or(|n| list.iter().position(|(o, _)| o.id == *n).is_none_or(|j| i.abs_diff(j) <= 3));
            let pictures = if close && !dim && !lifting { self.pictures(m) } else { Vec::new() };
            let mut r = rows::row(m, at, pictures, &mut self.programs, self.scale);
            r.dim = *dim;
            r.slot = m.id.starts_with("place:");
            if let Some(l) = self.later.iter().find(|l| l.moment.id == m.id) {
                if m.when == When::Now {
                    r.note = t("lite.thread.later.was").into();
                } else if l.due.is_none() {
                    r.time = t("lite.thread.place.home").into();
                }
            }
            if self.pocket.iter().any(|p| p.id == m.id) {
                r.note = t("lite.thread.pocket.sub").into();
            }
            if let Some(e) = m.id.strip_prefix("notice:").and_then(|n| self.notices.fresh.iter().find(|e| e.id.to_string() == n)) {
                r.fresh = true;
                r.time = rows::clock(e.at);
                r.body = Body::Actions(notice_buttons(e));
            }
            if m.id == "playing" {
                let on = self.track().is_some_and(|t| t.playing);
                r.note = if r.note.is_empty() { t(if on { "lite.thread.playing" } else { "lite.thread.paused" }).into() } else { r.note };
            }
            if let Some(c) = self.phone.computer.as_ref().filter(|c| m.id == "computer" && !c.actions.is_empty()) {
                r.body = Body::Actions(c.actions.iter().map(|a| a.name.clone()).collect());
            }
            if m.id == ASK {
                r.icon = "ui/message-circle";
                r.color = lite_ui::thread::light();
                r.time.clear();
                r.body = Body::Press("Enter".into());
            }
            if talks_row(&m.id) {
                if m.at == 0 {
                    r.time.clear();
                }
                r.note.clear();
                if self.in_chat().is_some() {
                    r.side = Side::Now;
                }
                // Far ones are one line until they come near.
                let to = focus.or(near.as_deref()).and_then(|f| list.iter().position(|(o, _)| o.id == f)).unwrap_or(list.len());
                if let Some(b) = Some(m).filter(|_| i.abs_diff(to) <= 10 && !dim).and_then(|m| self.talk(m)) {
                    r.body = Body::Talk(b);
                }
            }
            if m.parts > 0 {
                r.note = tp("lite.thread.talk.count", i64::from(m.parts), &[]);
                r.amount = (m.parts as f32 / 40.0).min(0.5);
            }
            if m.id.strip_prefix("model:") == Some(self.talks.model.as_str()) {
                r.note = t("lite.thread.talk.model.now").into();
            }
            if self.chosen.as_ref() == Some(&m.id) && m.id != ASK && !matches!(&r.body, Body::Talk(t) if t.is_open() || m.id == TALK) {
                r.body = Body::Actions(self.choices(m).into_iter().map(|c| c.1).collect());
            }
            out.push(r);
        }
        if out.is_empty() && self.query.is_none() {
            out.push(Row { key: "empty".into(), name: t("lite.thread.empty").into(), note: t("lite.thread.empty.sub").into(), time: String::new(), side: Side::Now, ..Default::default() });
        }
        self.thread.talking = self.in_chat().is_some();
        self.thread.set(out, focus, from);
        if self.query.is_some() && !self.picked && self.in_chat().is_none() && !phone::on() {
            // Where Enter goes: to what was found, to the question when it is one.
            let there = self.thread.focus().is_some_and(|r| r.key == ASK);
            if self.asking {
                self.thread.go(ASK);
            } else if there {
                self.thread.aim();
            }
        }
        self.press_key();
        self.thread.thinking = self.talks.busy() && self.writing().is_some();
        self.title();
    }

    /// Asking says which key does it: Enter in focus, with Ctrl from anywhere.
    fn press_key(&mut self) {
        let on = self.thread.focus().is_some_and(|r| r.key == ASK);
        let key = t(if on { "lite.thread.key.enter" } else { "lite.thread.key.ctrl" });
        if matches!(self.thread.row(ASK).map(|r| &r.body), Some(Body::Press(k)) if k != key) {
            self.thread.change(ASK, |r| r.body = Body::Press(key.into()));
        }
    }

    /// What can be done with a thing besides opening it.
    fn choices(&mut self, m: &Moment) -> Vec<(&'static str, String)> {
        if let Some(p) = self.phone.music.as_ref().filter(|_| m.id == "playing") {
            return p.actions.iter().map(|a| ("", a.name.clone())).collect();
        }
        if m.id.starts_with("model:") {
            return Vec::new();
        }
        if !phone::on() && (m.id == TALK || m.id.starts_with("turn:")) {
            let mut v = vec![("copy", t("lite.thread.talk.copy").to_string())];
            if self.turn(&m.id).is_some_and(|t| t.live) {
                v = vec![("stop", t("lite.thread.talk.stop").to_string())];
            }
            v.push(("model", t("lite.thread.talk.model").into()));
            return v;
        }
        let mut v = vec![("open", t("lite.thread.open").to_string())];
        if !phone::on() && m.id.starts_with("chat:") {
            v.push(("rename", t("lite.thread.talk.rename").into()));
            v.push(("delete", t("lite.thread.talk.delete").into()));
            return v;
        }
        if m.id.starts_with("window:") {
            v.push(("close", t("lite.thread.menu.close").into()));
        } else if self.pocket.iter().any(|p| p.id == m.id) {
            v.push(("unpocket", t("lite.thread.menu.off").into()));
        } else if !m.is_group() && !m.id.starts_with("app:") && !m.id.starts_with("settings:") && m.id != "playing" {
            v.push(("off", t("lite.thread.menu.off").into()));
        }
        v
    }

    /// The words on top.
    fn title(&mut self) {
        let mut h = Head::default();
        let typed = self.query.clone().filter(|_| self.in_chat().is_none() || self.listening || self.naming.is_some());
        if self.aside {
            h.big = t("lite.thread.beside").into();
            h.small = t("lite.thread.beside.sub").into();
        } else if matches!(self.drag, Some(Drag::Lift { .. })) {
            match self.thread.over.as_deref().and_then(|k| self.thread.row(k)) {
                Some(r) => {
                    h.big = r.name.clone();
                    h.small = t("lite.thread.later.here").into();
                }
                None => {
                    h.big = t("lite.thread.later").into();
                    h.small = t("lite.thread.later.where").into();
                }
            }
        } else if self.listening {
            h.big = typed.filter(|q| !q.is_empty()).unwrap_or_else(|| t("lite.thread.listen").into());
            h.small = t("lite.thread.listen.sub").into();
        } else if self.picking {
            h.big = t("lite.thread.talk.model").into();
            h.small = if !self.talks.note.is_empty() { self.talks.note.clone() } else if self.talks.models.is_empty() { t("lite.thread.thinking").into() } else { self.talks.model.clone() };
        } else if let Some(q) = typed {
            h.typing = true;
            if q.is_empty() {
                h.hint = true;
                h.big = t("lite.thread.ask").into();
                h.small = t("lite.thread.ask.sub").into();
            } else if self.speaking {
                h.small = t("lite.thread.talk.go.sub").into();
                h.big = q;
            } else if self.naming.is_some() {
                h.small = t("lite.thread.talk.rename.sub").into();
                h.big = q;
            } else if self.asking && !phone::on() && self.request(&q).is_none() {
                let name = self.talks.called();
                h.small = tf("lite.thread.talk.ask", &[("name", name)]);
                h.big = q;
            } else {
                h.small = if self.request(&q).is_some() { t("lite.thread.ask.go").into() } else { self.found_words() };
                h.big = q;
            }
        } else if let Some(k) = self.in_chat().and_then(|_| self.thread.focus()).map(|r| r.key.clone()) {
            // The chat's name, and which of its questions this is.
            h.big = Some(self.talks.title.clone()).filter(|s| !s.is_empty()).or_else(|| self.group.as_ref().map(|g| g.title.clone())).unwrap_or_default();
            let last = self.talks.turns.last().is_some_and(|t| k.ends_with(&format!(":{}", t.n)));
            if self.waiting().is_some() && self.query.is_some() {
                h.small = t("lite.thread.talk.enter").into();
            } else if last || k == DRAFT {
                h.small = t("lite.thread.talk.go.sub").into();
            } else if let Some(m) = self.seen.get(&k).filter(|_| self.turn(&k).is_some()) {
                let i = self.talks.turns.iter().position(|t| k.ends_with(&format!(":{}", t.n))).unwrap_or(0) + 1;
                let of = tf("lite.thread.talk.of", &[("n", &i.to_string()), ("count", &self.talks.turns.len().to_string())]);
                h.small = if m.at > 0 { format!("{}, {of}", if m.when == When::Now { rows::clock(m.at) } else { rows::when(m, now()) }) } else { of };
            }
            let k = if k == DRAFT { self.writing().unwrap_or(k) } else { k };
            self.step(&k, &mut h);
        } else if let Some(k) = self.thread.focus().filter(|r| r.key == TALK).map(|r| r.key.clone()) {
            h.big = t("lite.thread.now").into();
            let name = self.talks.called();
            h.small = tf("lite.thread.talk.from", &[("name", name)]);
            self.step(&k, &mut h);
        } else if self.only {
            h.big = t("lite.thread.chats").into();
            h.small = tp("lite.thread.chats.count", self.chats.len() as i64, &[]);
        } else if let Some(s) = &self.subject {
            h.big = s.name.clone();
            h.color = Some(rows::color(&s.color));
        } else if let Some(m) = self.focused() {
            let at = now();
            h.big = rows::when(&m, at);
            h.small = rows::far(&m, at);
            if h.big.is_empty() {
                h.big = rows::name(&m);
            }
        }
        let with = if self.files.is_empty() && self.asking { self.fresh.len() } else { self.files.len() };
        if h.typing && with > 0 {
            h.small = tp("lite.thread.talk.files", with as i64, &[]);
        }
        if let Some(s) = self.said.clone().filter(|_| !h.typing) {
            h.small = s;
            h.link = match self.undo {
                Some(Undo::Setup) => t("lite.thread.talk.setup.go").into(),
                Some(_) => t("lite.thread.undo").into(),
                None => String::new(),
            };
        } else if self.subject.is_some() && h.small.is_empty() {
            if let Some(m) = self.focused() {
                h.small = [rows::when(&m, now()), rows::far(&m, now())].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            }
        }
        if !h.typing && self.drag.is_none() {
            if !phone::on() && self.in_chat().is_none() && !self.listening && !self.picking && !self.aside {
                h.tab = Some((t("lite.thread.chats").into(), self.only));
            }
            h.aside = if self.only && self.in_chat().is_none() {
                // The word that turned them on turns them off.
                String::new()
            } else if self.only && self.path.len() == 1 {
                t("lite.thread.chats").into()
            } else if self.picking || self.near.is_some() && self.in_chat().is_none() {
                t("lite.thread.day").into()
            } else if self.subject.is_some() && self.in_chat().is_none() {
                t("lite.thread.day").into()
            } else if let Some((l, g)) = self.path.last() {
                self.level_name(*l, g.as_ref())
            } else {
                self.kept.as_ref().map(|s| s.name.clone()).unwrap_or_default()
            };
        }
        self.thread.set_head(h);
    }

    /// While the answer in focus is being written: how it goes, and how to stop it.
    fn step(&self, key: &str, h: &mut Head) {
        if self.turn(key).is_some_and(|t| t.live || t.wait.is_some()) && self.talks.busy() {
            let step = self.talks.live.as_ref().map(|l| l.step.clone()).filter(|s| !s.is_empty());
            h.small = step.unwrap_or_else(|| t("lite.thread.thinking").into());
            h.link = t("lite.thread.talk.stop").into();
        }
    }

    fn level_name(&self, l: Level, g: Option<&Moment>) -> String {
        let today = day_of(now());
        match (g, l) {
            (Some(g), _) => rows::name(g),
            (_, Level::Day(None)) => t("lite.thread.day").into(),
            (_, Level::Day(Some(d))) => rows::day(d, today),
            (_, Level::Month(y, m)) => rows::month_name(y, m, today),
            (_, Level::Year(y)) => y.to_string(),
        }
    }

    /// "5 things, from 3 weeks ago to Saturday".
    fn found_words(&mut self) -> String {
        let hits: Vec<Moment> = self.compose().into_iter().filter(|(m, dim)| !dim && m.id != ASK && !m.id.starts_with("app:") && !m.id.starts_with("settings:")).map(|x| x.0).collect();
        let at = now();
        match (hits.first(), hits.last()) {
            (Some(a), Some(b)) => {
                let (n, a, b) = (tp("lite.thread.things", hits.len() as i64, &[]), rows::when(a, at), rows::when(b, at));
                if a == b { n } else { tf("lite.thread.found", &[("count", &n), ("from", &a), ("to", &b)]) }
            }
            _ if self.thread.is_empty() => t("lite.thread.none").into(),
            _ => String::new(),
        }
    }

    fn focused(&self) -> Option<Moment> {
        self.seen.get(&self.thread.focus()?.key).cloned()
    }

    // Doing.

    /// Opens a thing.
    fn open(&mut self, cx: &mut Cx<Home>, m: &Moment) {
        if self.later.iter().any(|l| l.moment.id == m.id) {
            let id = m.id.clone();
            self.write(move |s| {
                let _ = s.done_later(&id);
            });
        }
        if let Some(e) = self.notice(&m.id) {
            self.notices.press(&e, None);
            return self.hide(cx);
        }
        if phone::on() {
            return self.open_there(m);
        }
        if let Some(model) = m.id.strip_prefix("model:") {
            self.talks.choose(model);
            self.picking = false;
            self.said = Some(tf("lite.thread.talk.model.set", &[("model", model)]));
            return self.fill(None, None);
        }
        if m.id == ASK {
            let q = self.query.clone().unwrap_or_default();
            return self.question(&q);
        }
        if m.id == DRAFT {
            return self.go(cx);
        }
        if m.id == TALK || m.id.starts_with("turn:") || m.id.starts_with("chat:") {
            self.enter_chat(m);
            return self.fill(None, None);
        }
        if let Some(root) = m.id.strip_prefix("board:").and_then(|r| r.parse().ok()) {
            if self.stage.root() == root {
                return self.show_board(cx);
            }
            if let Some(d) = &self.data {
                d.ask(Job::Points(root, true));
            }
            return;
        }
        if m.id == "playing" {
            if let Some(tr) = self.track() {
                media::act(&tr.source, Do::Toggle, bus::send);
            }
            return;
        }
        match &m.open {
            Open::Inside => return self.enter(m.clone()),
            Open::Nothing => return,
            Open::Window(id) => {
                if let Some(d) = &mut self.desk {
                    d.show(*id);
                }
            }
            Open::App { app, message } => {
                if !self.go_to(app) || message != "show" {
                    widgets::open_app(app, Some(message));
                }
            }
            Open::Program(id) => {
                if !self.go_to(id) {
                    if let Some(a) = lite_core::apps::find(id, i18n::language()) {
                        lite_core::apps::launch(&a);
                    }
                }
            }
            Open::File(p) => {
                let p = p.clone();
                let _ = std::thread::Builder::new().name("open".into()).spawn(move || lite_core::open::target(&p) || lite_core::open::spawn(&["lite-files".into(), format!("look {p}")]));
            }
        }
        self.hide(cx);
    }

    /// On the phone the Android app opens it, out of the card that was touched.
    fn open_there(&mut self, m: &Moment) {
        let at = self.thread.card_area(&m.id).map(|r| [r.0, r.1, r.2, r.3]);
        let color = rows::color(&m.app).to_color_u8();
        let color = format!("#{:02x}{:02x}{:02x}", color.red(), color.green(), color.blue());
        match &m.open {
            _ if m.id == "playing" => phone::say("media", serde_json::json!({ "what": "toggle" })),
            Open::Inside => self.enter(m.clone()),
            Open::Nothing | Open::Window(_) => {}
            Open::App { app, message } => phone::say("open", serde_json::json!({ "app": app, "message": message, "at": at, "color": color })),
            Open::Program(id) => phone::say("open", serde_json::json!({ "app": id, "at": at, "color": color })),
            Open::File(uri) => phone::say("file", serde_json::json!({ "uri": uri })),
        }
        if self.query.is_some() {
            self.write_query(None);
        }
    }

    /// The window of a running app comes to the front.
    fn go_to(&mut self, app: &str) -> bool {
        let Some(d) = &mut self.desk else { return false };
        let of = lite_core::apps::find(app, i18n::language());
        let Some(id) = d.windows().find(|w| w.app_id == app || of.as_ref().is_some_and(|a| a.owns(&w.app_id))).map(|w| w.id) else { return false };
        d.show(id);
        true
    }

    fn notice(&self, id: &str) -> Option<Entry> {
        let n = id.strip_prefix("notice:")?;
        self.notices.fresh.iter().find(|e| e.id.to_string() == n).cloned()
    }

    /// Closer: a day, a month or a group opens on the thread.
    fn enter(&mut self, m: Moment) {
        if !phone::on() && m.app == "chat" && !m.is_group() {
            return self.enter_chat(&m);
        }
        let (level, group) = if let Some(d) = m.id.strip_prefix("day:") {
            (d.parse().map_or(self.level, |d| Level::Day(Some(d))), None)
        } else if let Some((y, mo)) = m.id.strip_prefix("month:").and_then(|r| r.split_once('-')) {
            (Level::Month(y.parse().unwrap_or(1970), mo.parse().unwrap_or(1)), None)
        } else {
            (self.level, Some(m.clone()))
        };
        self.path.push((self.level, self.group.take()));
        let far = level != self.level;
        self.level = level;
        self.group = group;
        self.chosen = None;
        if far {
            // Shown at once from what the point holds; the exact answer follows.
            self.base = match level {
                Level::Day(_) => lite_thread_core::group::gather(m.inside.clone(), 12),
                _ => lite_thread_core::level::far(m.inside.clone(), level, now()),
            };
            self.look();
        }
        self.fill(Some(""), Some(&m.id));
        if let Some(k) = self.thread.focus().map(|r| r.key.clone()) {
            self.thread.ripple(&k, true);
        }
    }

    /// Farther: out of a group, else from the day to the month and the year.
    fn leave(&mut self) {
        let today = day_of(now());
        let was = self.group.as_ref().map(|g| g.id.clone()).or(match self.level {
            Level::Day(d) => Some(format!("day:{}", d.unwrap_or(today))),
            Level::Month(y, m) => Some(format!("month:{y}-{m:02}")),
            Level::Year(_) => None,
        });
        if let Some((level, group)) = self.path.pop() {
            let far = level != self.level;
            self.level = level;
            self.group = group;
            if far {
                self.look();
            }
        } else if let Some(up) = self.level.up(today) {
            self.level = up;
            self.look();
        } else {
            return;
        }
        self.chosen = None;
        self.picked = false;
        self.lit.clear();
        if self.only && self.group.is_none() {
            self.chats_ask = self.ask(Job::Chats);
        }
        if was.as_deref().is_some_and(|w| w.starts_with("chat:")) {
            // With what was said now.
            self.look();
        }
        let was = if was.as_deref().and_then(|w| w.strip_prefix("chat:")).is_some_and(|c| self.asked.as_deref() == Some(c)) { Some(TALK.to_string()) } else { was };
        self.fill(was.as_deref(), None);
    }

    /// Search begins, or goes on with other words.
    fn write_query(&mut self, q: Option<String>) {
        if q.is_none() {
            self.forget_question();
        }
        let starts = self.query.as_deref().unwrap_or("").is_empty() && self.naming.is_none() && q.as_deref().is_some_and(|q| !q.is_empty());
        let chat = if starts { self.chosen_chat() } else { None };
        self.query = q;
        self.said = None;
        self.chosen = None;
        self.hurry = false;
        self.picked = false;
        if let Some(m) = chat {
            // The first letter for the chat in focus opens it.
            self.speaking = true;
            self.enter_chat(&m);
            if self.speaking {
                self.title();
            }
            return;
        }
        if self.speaking {
            return self.title();
        }
        if self.in_chat().is_some() && self.naming.is_none() {
            self.lit.clear();
            return self.fill(self.query.as_ref().map(|_| DRAFT), None);
        }
        let words = self.query.as_deref().filter(|_| self.naming.is_none()).map(words::split).unwrap_or_default();
        if !phone::on() {
            // A letter or two would light half of an answer.
            self.lit = words.iter().filter(|w| w.chars().count() > 2 || w.chars().any(|c| c as u32 > 0x0e00)).cloned().collect();
        }
        if words.is_empty() {
            self.found.clear();
            self.found_for.clear();
        } else {
            if phone::on() {
                phone::say("find", serde_json::json!({ "text": self.query }));
            }
            self.search(words);
        }
        self.fill(None, None);
    }

    /// Enter: the thing in focus opens, a search with enough things becomes a subject, a
    /// request changes the thread.
    fn go(&mut self, cx: &mut Cx<Home>) {
        let Some(q) = self.query.clone().map(|q| q.trim().to_string()) else {
            if let Some(m) = self.focused() {
                self.open(cx, &m);
            }
            return;
        };
        if let Some(id) = self.naming.take() {
            if !q.is_empty() {
                self.talks.rename(&id, &q);
                self.base.iter_mut().filter(|m| m.id == format!("chat:{id}")).for_each(|m| m.title = q.clone());
            }
            return self.write_query(None);
        }
        if q.is_empty() && self.files.is_empty() {
            return self.write_query(None);
        }
        if !phone::on() {
            if self.speaking {
                self.hurry = true;
                return;
            }
            if !q.is_empty() && self.reply(&q) {
                return;
            }
            if q.is_empty() || cx.modifiers().0 || !self.files.is_empty() {
                return self.question(&q);
            }
            if self.in_chat().is_some() || self.picked && self.thread.focus().is_some_and(|r| r.key == ASK) {
                return self.question(&q);
            }
        }
        if let Some(r) = self.request(&q) {
            self.query = None;
            return self.obey(r);
        }
        let hits: Vec<Moment> = self.compose().into_iter().filter(|x| !x.1 && x.0.id != ASK).map(|x| x.0).collect();
        if !phone::on() && !self.picked && !ask::question(&q, &self.words) && !self.found_now() {
            // The search answers first.
            self.hurry = true;
            return;
        }
        if self.asking && !self.picked && !phone::on() {
            return self.question(&q);
        }
        let things = hits.iter().filter(|m| !m.id.starts_with("app:") && !m.id.starts_with("settings:") && !m.id.starts_with("window:")).count();
        let app = hits.iter().any(|m| m.id.starts_with("app:"));
        if things > 2 && !app && !self.picked && !self.only && q.chars().count() > 3 {
            return self.keep(&q, hits);
        }
        if let Some(m) = self.focused().filter(|m| hits.iter().any(|h| h.id == m.id)) {
            self.query = None;
            return self.open(cx, &m);
        }
        if phone::on() {
            // Anything else is for the assistant on the computer.
            phone::say("ask", serde_json::json!({ "text": q }));
            return self.write_query(None);
        }
    }

    /// The things a request is about.
    fn listed(&self) -> Vec<Moment> {
        if self.subject.is_some() { self.subject_rows.clone() } else { self.base.clone() }
    }

    fn keep(&mut self, q: &str, hits: Vec<Moment>) {
        let mut c = q.chars();
        let name = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
        let color = hits.iter().rev().map(|m| m.app.clone()).next().unwrap_or_default();
        let rows: Vec<Moment> = hits.into_iter().filter(|m| !m.id.starts_with("app:") && !m.id.starts_with("settings:") && !m.id.starts_with("window:")).collect();
        let s = Subject { id: 0, name, query: q.into(), color, ..Default::default() };
        let keep = s.clone();
        self.write(move |st| {
            let _ = st.keep(&keep);
        });
        self.query = None;
        self.show_subject(s, rows);
        self.look();
    }

    fn show_subject(&mut self, s: Subject, rows: Vec<Moment>) {
        self.subject_rows = rows;
        self.subject = Some(s.clone());
        self.kept = Some(s);
        self.said = None;
        self.fill(None, None);
        if let Some(k) = self.thread.focus().map(|r| r.key.clone()) {
            self.thread.ripple(&k, true);
        }
    }

    /// The word on the right: between the day and the subject, or one step farther.
    fn aside(&mut self) {
        if std::mem::take(&mut self.picking) || self.in_chat().is_none() && self.near.take().is_some() {
            self.fill(None, None);
        } else if self.in_chat().is_some() {
            self.leave();
        } else if self.only {
            self.show_chats(false);
        } else if self.subject.take().is_some() {
            self.said = None;
            self.undo = None;
            self.fill(None, None);
        } else if !self.path.is_empty() {
            self.leave();
        } else if let Some(s) = self.kept.clone() {
            let words = words::split(&s.query);
            self.subject = Some(s);
            self.search(words);
            self.fill(None, None);
        }
    }

    /// The things of a subject, out of what its words found.
    fn subject_of(s: &Subject, found: &[Moment], all: &[Moment]) -> Vec<Moment> {
        let mut v: Vec<Moment> = found.iter().filter(|m| !m.id.starts_with("settings:") && !s.without.contains(&m.id)).cloned().collect();
        for id in &s.with {
            if let Some(m) = all.iter().find(|m| m.id == *id).filter(|_| !v.iter().any(|m| m.id == *id)) {
                v.push(m.clone());
            }
        }
        v.sort_by_key(|m| (m.when, m.at));
        v
    }

    fn obey(&mut self, r: Request) {
        let before = self.subject.clone();
        match r {
            Request::Back => return self.aside(),
            Request::Day(d) => {
                self.subject = None;
                let today = day_of(now());
                self.path = vec![(Level::Day(None), None)];
                self.group = None;
                self.level = if d == today { Level::Day(None) } else { Level::Day(Some(d)) };
                if d == today {
                    self.path.clear();
                }
                self.base.clear();
                self.look();
                return self.fill(None, None);
            }
            Request::Only(w) if !self.sift(|m| w.holds(m), None) => return,
            Request::Without(w) if !self.sift(|m| !w.holds(m), None) => return,
            Request::Only(_) | Request::Without(_) => {}
            Request::Add(w) => {
                let q = match &w {
                    What::Words(ws) => ws.clone(),
                    What::App(a) => vec![a.clone()],
                    What::Next => Vec::new(),
                };
                // What it finds is added when the answer comes.
                if self.subject.is_some() && !q.is_empty() {
                    self.undo = Some(Undo::Subject(before));
                    self.found_for = "+".into();
                    self.ask(|n| Job::Find(n, q));
                }
                return self.fill(None, None);
            }
        }
        self.undo = Some(Undo::Subject(before));
        self.title();
    }

    /// Leaves on the thread only what `stays`. What goes is not deleted: the thread
    /// becomes a subject without it. Whether anything went.
    fn sift(&mut self, stays: impl Fn(&Moment) -> bool, say: Option<String>) -> bool {
        let all = self.listed();
        let (keep, off): (Vec<Moment>, Vec<Moment>) = all.into_iter().partition(|m| stays(m));
        let gone = off.len();
        if gone == 0 {
            self.undo = None;
            self.said = Some(t("lite.thread.none").into());
            self.fill(None, None);
            return false;
        }
        match &mut self.subject {
            Some(s) => {
                s.without.extend(off.into_iter().map(|m| m.id));
                let s = s.clone();
                self.kept = Some(s.clone());
                self.write(move |st| {
                    let _ = st.keep(&s);
                });
            }
            // The day itself is only seen through: nothing is kept of it.
            None => self.subject = Some(Subject { name: t("lite.thread.day").into(), color: keep.last().map(|m| m.app.clone()).unwrap_or_default(), ..Default::default() }),
        }
        self.subject_rows = keep;
        self.said = Some(say.unwrap_or_else(|| tp("lite.thread.said.without", gone as i64, &[])));
        self.fill(None, None);
        true
    }

    fn take_back(&mut self) {
        if self.undo.is_none() && self.talks.busy() {
            return self.talks.stop();
        }
        self.said = None;
        match self.undo.take() {
            Some(Undo::Subject(s)) => {
                match &s {
                    Some(s) if s.id > 0 => {
                        let (s, words) = (s.clone(), words::split(&s.query));
                        self.kept = Some(s.clone());
                        self.write(move |st| {
                            let _ = st.keep(&s);
                        });
                        self.search(words);
                    }
                    Some(s) => {
                        let words = words::split(&s.query);
                        self.search(words);
                    }
                    None => {}
                }
                self.subject = s;
            }
            Some(Undo::Hidden(id)) => {
                self.write(move |s| {
                    let _ = s.show(&id);
                });
                self.look();
            }
            Some(Undo::Later(id)) => {
                self.write(move |s| {
                    let _ = s.done_later(&id);
                });
                self.look();
            }
            Some(Undo::Chat) => self.doomed = None,
            Some(Undo::Setup) => {
                bus::send_or_start(bus::SETTINGS, "assistant");
                self.out = false;
            }
            None => {}
        }
        self.fill(None, None);
    }

    fn act(&mut self, cx: &mut Cx<Home>, key: &str, n: usize) {
        if let Some(e) = self.notice(key) {
            let own = e.buttons().count().min(2);
            if n < own {
                self.notices.press(&e, Some(n));
                self.hide(cx);
            } else if n == own {
                self.notices.press(&e, None);
                self.hide(cx);
            } else {
                // Later: it stays where a carried thing would be left.
                self.lift(key.to_string(), self.pointer.0, self.pointer.1);
            }
            return;
        }
        let Some(m) = self.seen.get(key).cloned() else { return };
        if self.phone_act(key, n) {
            self.chosen = None;
            return self.fill(None, None);
        }
        if self.chosen.as_deref() != Some(key) {
            if let Some((w, b)) = self.turn(key).and_then(|t| t.wait.clone()).and_then(|w| Some((w.buttons.get(n)?.1.clone(), w))).map(|(b, w)| (w, b)) {
                return self.talks.answer(&w, &b);
            }
        }
        let what = self.choices(&m).get(n).map(|c| c.0).unwrap_or("");
        self.chosen = None;
        match what {
            "open" => return self.open(cx, &m),
            "close" => {
                if let (Open::Window(id), Some(d)) = (&m.open, &mut self.desk) {
                    d.close(*id);
                }
            }
            "off" => {
                let id = m.id.clone();
                self.write(move |s| {
                    let _ = s.hide(&id);
                });
                self.base.retain(|b| b.id != m.id);
                self.subject_rows.retain(|b| b.id != m.id);
                self.undo = Some(Undo::Hidden(m.id));
                self.said = Some(t("lite.thread.off").into());
            }
            "copy" => {
                let text = self.turn(key).map_or(m.words.clone(), |t| t.answer.clone());
                self.copy(text);
            }
            "stop" => self.talks.stop(),
            "model" => {
                self.picking = true;
                self.talks.list_models();
            }
            "rename" => {
                self.naming = Some(m.id.trim_start_matches("chat:").into());
                self.query = Some(m.title.clone());
                self.found.clear();
            }
            "delete" => {
                self.drop_chat();
                let id = m.id.trim_start_matches("chat:").to_string();
                self.doomed = Some((id, Instant::now()));
                self.undo = Some(Undo::Chat);
                self.said = Some(t("lite.thread.talk.deleted").into());
            }
            "unpocket" => {
                let id = m.id.clone();
                self.write(move |s| {
                    let _ = s.unpocket(&id);
                });
                self.pocket.retain(|p| p.id != m.id);
            }
            _ => {}
        }
        self.fill(None, None);
    }

    fn copy(&mut self, text: String) {
        if let Some(c) = self.clip.as_mut().filter(|_| !text.is_empty()) {
            c.set(text);
            self.said = Some(t("lite.thread.talk.copied").into());
        }
    }

    /// The buttons of the computer and of its music.
    fn phone_act(&mut self, key: &str, n: usize) -> bool {
        let (what, all) = match (key, &self.phone.computer, &self.phone.music) {
            ("computer", Some(c), _) => ("computer", &c.actions),
            ("playing", _, Some(m)) if !m.actions.is_empty() => ("media", &m.actions),
            _ => return false,
        };
        if let Some(a) = all.get(n) {
            phone::say(what, serde_json::json!({ "what": a.id }));
        }
        true
    }

    // Carrying.

    fn lift(&mut self, key: String, x: f32, y: f32) {
        self.thread.lifted = Some(key.clone());
        self.thread.over = None;
        self.thread.eye_to = Some(150.0);
        self.chosen = None;
        self.drag = Some(Drag::Lift { key: key.clone(), x, y });
        self.fill(Some(&key), None);
    }

    fn carry(&mut self, cx: &mut Cx<Home>, x: f32, y: f32) {
        let Some(Drag::Lift { key, x: ox, y: oy }) = &mut self.drag else { return };
        (*ox, *oy) = (x, y);
        // The window in front cannot stand beside itself.
        let front = self.desk.as_ref().and_then(|d| d.front()).is_some_and(|w| *key == format!("window:{}", w.id));
        let over = if x < self.thread.size.0 || phone::on() { self.thread.slot_at(y).map(|r| r.key.clone()) } else { None };
        let aside = x > self.thread.size.0 + 20.0 && !self.no_window() && !front;
        if aside != self.aside {
            self.aside = aside;
            if let Some(v) = self.veil {
                cx.mark(v);
            }
        }
        if over != self.thread.over {
            self.thread.over = over;
        }
        self.title();
        if let Some(id) = self.line {
            cx.mark(id);
        }
    }

    fn put_down(&mut self, cx: &mut Cx<Home>) {
        let Some(Drag::Lift { key, .. }) = self.drag.take() else { return };
        let place = self.thread.over.take().and_then(|k| Place::from_name(k.strip_prefix("place:")?));
        let aside = std::mem::take(&mut self.aside);
        self.thread.lifted = None;
        self.thread.eye_to = None;
        let m = self.seen.get(&key).cloned();
        if let (Some(p), Some(m)) = (place, &m) {
            self.put_off(m.clone(), p);
        } else if let (true, Some(m)) = (aside, &m) {
            self.beside(cx, m);
            return;
        }
        self.fill(Some(&key), None);
        if place.is_some() {
            self.thread.ripple(&key, true);
        }
    }

    fn put_off(&mut self, mut m: Moment, p: Place) {
        if let Some(e) = self.notice(&m.id) {
            // A notification comes back as what it is about.
            m.open = if e.open.is_empty() { Open::Program(e.app_id.clone()) } else { Open::App { app: e.app_id.clone(), message: e.open.clone() } };
            self.notices.seen(e.id);
        }
        if let Open::Window(id) = m.open {
            // A window's number is gone after it closes: the program is what stays.
            if let Some(w) = self.desk.as_ref().and_then(|d| d.windows().find(|w| w.id == id)) {
                m.open = Open::Program(w.app_id.clone());
                m.id = format!("window:{}:{}", w.app_id, w.title);
            }
        }
        let due = p.due(now());
        let l = lite_thread_core::store::Later { moment: m.clone(), place: p.name().into(), due };
        self.base.retain(|b| b.id != m.id);
        self.base.push(Moment { when: When::Next, at: due.unwrap_or(i64::MAX / 4), ..m.clone() });
        self.base.sort_by_key(|m| (m.when, m.at));
        self.undo = Some(Undo::Later(m.id.clone()));
        self.said = Some(t("lite.thread.later.back").into());
        self.later.push(l);
        self.write(move |s| {
            let _ = s.put_off(&m, p.name(), due);
        });
        self.look();
    }

    /// A finger on the phone moves the thread itself; held first, it lifts the thing under
    /// it; quickly sideways, it goes to the subject and back. False: like a pointer.
    fn finger(&mut self, cx: &mut Cx<Home>, ev: &Pointer) -> bool {
        match *ev {
            Pointer::Enter { .. } => {
                self.finger = Some(Instant::now());
                false
            }
            Pointer::Scroll { dy } => {
                self.touched = true;
                self.thread.drag(-dy);
                self.chosen = None;
                self.said = None;
                self.title();
                true
            }
            Pointer::Leave => {
                self.finger = None;
                self.thread.release();
                if self.query.is_none() && self.phone.wide {
                    self.follow = Some(Instant::now() + Duration::from_millis(400));
                }
                self.title();
                true
            }
            Pointer::Motion { x, y } => match &mut self.drag {
                Some(Drag::Press { x: px, hit, .. }) => {
                    let held = self.finger.is_some_and(|f| f.elapsed() >= Duration::from_millis(250));
                    match hit {
                        Some(Hit::Row(k)) if held && self.query.is_none() && k != "computer" && k != "empty" && k != "playing" => {
                            let k = k.clone();
                            self.lift(k, x, y);
                        }
                        _ => self.drag = Some(Drag::Side { x: *px, dx: x - *px }),
                    }
                    true
                }
                Some(Drag::Side { x: from, dx }) => {
                    *dx = x - *from;
                    true
                }
                _ => false,
            },
            Pointer::Release { .. } => match self.drag {
                Some(Drag::Side { dx, .. }) => {
                    self.drag = None;
                    if dx.abs() > 60.0 && self.query.is_none() && (self.subject.is_some() || !self.path.is_empty() || self.kept.is_some()) {
                        self.aside();
                    }
                    true
                }
                _ => {
                    let _ = cx;
                    false
                }
            },
            _ => false,
        }
    }

    /// Opens a thing next to the window in front.
    fn beside(&mut self, cx: &mut Cx<Home>, m: &Moment) {
        let running = match &m.open {
            Open::Window(id) => Some(*id),
            Open::App { app, .. } | Open::Program(app) => self.desk.as_ref().and_then(|d| d.windows().find(|w| w.app_id == *app)).map(|w| w.id),
            _ => None,
        };
        if let Some(d) = &mut self.desk {
            match running {
                Some(id) => d.beside(id),
                None => d.join = true,
            }
        }
        match (&m.open, running) {
            (Open::Window(_), _) => self.hide(cx),
            (Open::App { app, message }, Some(_)) => {
                bus::send(app, message);
                self.hide(cx);
            }
            _ => self.open(cx, m),
        }
    }

    // Voice.

    /// The microphone waits for "hey" and the assistant's name, unless the user does not
    /// want it to.
    fn await_name(&self) {
        if phone::on() || !voice::installed() {
            return;
        }
        if waits() {
            voice::wake(NAME, self.talks.called());
        } else {
            voice::send(&format!("wake {NAME}"));
        }
    }

    /// Somebody called the assistant by name: what follows is for it.
    fn woken(&mut self, cx: &mut Cx<Home>) {
        self.hush();
        self.listening = true;
        self.called = true;
        if self.stage.is_open() {
            return self.stage.hear(Some(0.0), None);
        }
        if self.on_light() {
            return self.light.hear(Some(0.0), None);
        }
        self.show(cx);
        self.forget_question();
        self.thread.voice = Some(0.0);
        self.query = Some(String::new());
        self.title();
    }

    /// The shape of what is heard goes on the thread that is there.
    fn sounds(&mut self, points: &[i8]) {
        if self.thread.still || !self.listening && self.telling.is_none() {
            return;
        }
        let sound = if self.stage.is_open() { &mut self.stage.sound } else if self.on_light() { &mut self.light.sound } else { &mut self.thread.sound };
        sound.hear(points, !self.listening);
    }

    /// An answer to something said aloud is said aloud (voice.json's `speak_replies`).
    fn tell(&mut self, answer: &str) {
        let spoken = std::mem::take(&mut self.spoken);
        let cfg = lite_voice::Config::load();
        let wanted = cfg.speak_replies == "always" || cfg.speak_replies == "voice" && spoken;
        if phone::on() || !wanted || cfg.tts == "off" || answer.trim().is_empty() || !voice::installed() {
            return;
        }
        self.telling = Some(spoken && answer.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '»' | '”' | ')' | '*')).ends_with('?'));
        voice::say(NAME, answer.trim());
    }

    /// It says no more.
    fn hush(&mut self) {
        if self.telling.take().is_some() {
            voice::stop();
        }
        self.quiet();
    }

    fn quiet(&mut self) {
        self.stage.sound.end();
        self.light.sound.end();
        self.thread.sound.end();
    }

    fn listen(&mut self) {
        self.hush();
        if self.listening {
            return self.stop_listening();
        }
        if phone::on() {
            self.listening = true;
            self.thread.voice = Some(0.0);
            self.query = Some(String::new());
            phone::say("listen", serde_json::json!({}));
        } else if voice::installed() {
            self.listening = true;
            self.thread.voice = Some(0.0);
            self.query = Some(String::new());
            voice::hear(NAME);
        }
        self.title();
    }

    fn stop_listening(&mut self) {
        if std::mem::take(&mut self.listening) {
            if phone::on() { phone::say("deaf", serde_json::json!({})) } else { voice::stop() }
        }
        self.called = false;
        self.quiet();
        self.thread.voice = None;
    }

    fn heard(&mut self, cx: &mut Cx<Home>, r: Reply) {
        match &r {
            Reply::Woke => return self.woken(cx),
            Reply::Wave(points) => return self.sounds(points),
            Reply::Spoken | Reply::Error { .. } if self.telling.is_some() => {
                self.quiet();
                if self.telling.take() == Some(true) && r == Reply::Spoken {
                    // It asked something: the answer needs no name.
                    voice::hear(NAME);
                    self.woken(cx);
                }
                return;
            }
            Reply::Text(_) | Reply::Nothing | Reply::Error { .. } => self.quiet(),
            _ => {}
        }
        if !self.listening {
            return;
        }
        if self.stage.is_open() {
            match r {
                Reply::Level(l) => self.stage.hear(Some(l.clamp(0.0, 1.0)), None),
                Reply::Partial(s) => self.stage.hear(Some(0.0), Some(s)),
                Reply::Text(s) => {
                    self.listening = false;
                    self.stage.hear(None, None);
                    let s = s.trim().to_string();
                    if !s.is_empty() {
                        self.aloud = true;
                        self.stage_act(cx, Act::Ask(s));
                    }
                }
                Reply::Nothing | Reply::Error { .. } => {
                    self.listening = false;
                    self.stage.hear(None, None);
                }
                _ => {}
            }
            return;
        }
        if self.on_light() {
            match r {
                Reply::Level(l) => self.light.hear(Some(l.clamp(0.0, 1.0)), None),
                Reply::Partial(s) => self.light.hear(Some(0.0), Some(s)),
                Reply::Text(s) => {
                    self.listening = false;
                    self.called = false;
                    let s = s.trim().to_string();
                    if s.is_empty() {
                        return self.light.hear(None, None);
                    }
                    self.aloud = true;
                    self.light_act(cx, light::Act::Ask(s));
                }
                Reply::Nothing | Reply::Error { .. } => {
                    self.listening = false;
                    self.light.hear(None, None);
                }
                _ => {}
            }
            return;
        }
        match r {
            Reply::Level(l) => self.thread.voice = Some(l.clamp(0.0, 1.0)),
            Reply::Partial(s) => {
                self.query = Some(s);
                self.title();
            }
            Reply::Text(s) => {
                self.listening = false;
                self.thread.voice = None;
                let aloud = s.trim().to_string();
                let called = std::mem::take(&mut self.called);
                self.aloud = true;
                if !phone::on() && (called || self.in_chat().is_some() || ask::question(&aloud, &self.words)) && self.request(aloud.trim_end_matches(['.', '?', '!'])).is_none() {
                    return self.question(&aloud);
                }
                let s = aloud.trim_end_matches(['.', '?', '!']).to_string();
                self.aloud = false;
                let request = self.request(&s).is_some();
                self.write_query(Some(s));
                // On the phone what was said aloud is done at once: there is no Enter to say.
                if request || phone::on() {
                    self.go(cx);
                }
            }
            Reply::Nothing | Reply::Error { .. } => {
                self.listening = false;
                self.thread.voice = None;
                self.write_query(None);
            }
            _ => {}
        }
    }

    // What happens around.

    /// The window in front changed: the journal keeps what was used and how long.
    fn journal(&mut self) {
        let at = now();
        let front = self.desk.as_ref().and_then(|d| d.front()).map(|w| (w.id, w.app_id.clone(), w.title.clone()));
        let same = match (&self.front, &front) {
            (Some(a), Some(b)) => a.0 == b.0 && a.2 == b.2,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        // Lite's own things stand on the thread by themselves; a private window never.
        let kept = |app: &str, title: &str| !app.starts_with("lite-") && !app.is_empty() && !private(title);
        if let Some((_, app, title, since)) = self.front.take() {
            if kept(&app, &title) {
                self.write(move |s| {
                    let _ = s.left(at - since);
                });
            }
        }
        if let Some((id, app, title)) = front {
            if kept(&app, &title) {
                let (a, ti) = (app.clone(), title.clone());
                self.write(move |s| {
                    let _ = s.used(&a, &ti, at);
                });
            }
            self.front = Some((id, app, title, at));
        }
    }

    fn event(&mut self, cx: &mut Cx<Home>, e: Event) {
        match e {
            Event::Super => {
                // (Brought out by the pointer it is not searching yet: Super does that first.)
                if self.out && self.query.is_some() {
                    self.hide(cx);
                } else {
                    self.show(cx);
                    self.write_query(Some(String::new()));
                }
            }
            Event::Windows | Event::Front => {
                self.journal();
                self.arrange(cx);
                if self.line.is_some() && self.drag.is_none() {
                    self.fill(None, None);
                }
            }
        }
    }

    fn came(&mut self, cx: &mut Cx<Home>, c: Came) {
        match c {
            Came::New(e) => {
                let key = format!("notice:{}", e.id);
                let full = self.desk.as_ref().and_then(|d| d.front()).is_some_and(|w| w.fullscreen);
                let quiet = (self.notices.quiet() || full) && e.urgency != notices::Urgency::Critical;
                if self.on_light() && !quiet {
                    let (scene, color) = signs::of_app(&e.app_id);
                    let line = e.body.lines().next().unwrap_or("").to_string();
                    self.light.tell(light::Signal { scene, color, name: e.title.clone(), line, open: Open::App { app: NAME.into(), message: format!("notice {}", e.id) }, ..Default::default() });
                } else if !self.shown() && !quiet {
                    self.peek = Some((Instant::now(), rows::color(&e.app_id)));
                    self.arrange(cx);
                    self.fill(Some(&key), None);
                } else if self.line.is_some() && self.drag.is_none() {
                    self.fill(None, None);
                }
                self.thread.ripple(&key, true);
            }
            Came::Gone => {
                if self.line.is_some() && self.drag.is_none() {
                    self.fill(None, None);
                }
            }
        }
    }

    fn news(&mut self, cx: &mut Cx<Home>, n: News) {
        match n {
            News::View { ask, rows, later, pocket, subjects, home } => {
                if ask != self.view {
                    return;
                }
                self.strip.home = home;
                let new: Vec<String> = if std::mem::take(&mut self.did) {
                    let same = |m: &Moment| self.base.iter().any(|o| o.id == m.id && o.at == m.at && o.title == m.title && o.sub == m.sub);
                    rows.iter().filter(|m| m.app != "chat" && !m.is_group() && !same(m)).map(|m| m.id.clone()).take(3).collect()
                } else {
                    Vec::new()
                };
                self.base = rows;
                self.later = later;
                let mut to = None;
                let read = self.in_chat().is_none() && !self.unseen && !self.talks.busy() && self.talks.now().is_none_or(|t| t.wait.is_none());
                if let Some(id) = self.asked.as_ref().map(|a| format!("chat:{a}")).filter(|id| read && self.base.iter().any(|m| m.id == *id)) {
                    // Read: from now on it is one of the day's things.
                    self.asked = None;
                    to = self.thread.focus().filter(|r| r.key == TALK).map(|_| id);
                }
                self.pocket = pocket;
                if self.kept.as_ref().is_none_or(|k| k.id == 0) {
                    let same = |s: &&Subject| self.kept.as_ref().is_none_or(|k| k.query == s.query);
                    if let Some(s) = subjects.iter().find(same) {
                        self.kept = Some(s.clone());
                        if let Some(on) = self.subject.as_mut().filter(|on| on.query == s.query) {
                            on.id = s.id;
                        }
                    }
                }
                if self.drag.is_none() {
                    self.fill(to.as_deref(), None);
                }
                new.iter().for_each(|k| self.thread.ripple(k, true));
            }
            News::Day(raw) => {
                self.raw = *raw;
                // (What was set aside meanwhile is only here.)
                self.sure.get_or_insert_with(|| self.raw.sure.iter().cloned().collect());
                self.build_day();
            }
            News::Points { points, at, go, look } => {
                self.stage.look = cards::Look::of(&look);
                self.light.dress(self.stage.look);
                // What came meanwhile stays.
                if !points.is_empty() && (go || !self.stage.any()) {
                    self.stage.load(points, at);
                    if go {
                        self.show_board(cx);
                    } else {
                        self.arrange(cx);
                    }
                }
            }
            News::Found { ask, rows } if ask == self.chats_ask => {
                self.chats = rows;
                if self.only && self.in_chat().is_none() && self.drag.is_none() {
                    self.fill(self.thread.focus().filter(|r| r.key == "empty").map(|_| ""), None);
                }
            }
            News::Found { ask, rows } if ask == self.find && self.on_light() => self.found_light(rows),
            News::Found { ask, rows } => {
                if self.query.is_some() {
                    if ask == self.find {
                        self.found_for = self.query.clone().unwrap_or_default();
                    }
                    self.found = rows;
                    if self.hurry && self.found_now() {
                        self.fill(None, None);
                        return self.go(cx);
                    }
                } else if let Some(s) = self.subject.as_mut() {
                    if self.found_for == "+" {
                        self.found_for.clear();
                        let new: Vec<Moment> = rows.into_iter().filter(|m| !m.id.starts_with("settings:") && !self.subject_rows.iter().any(|o| o.id == m.id)).collect();
                        s.with.extend(new.iter().map(|m| m.id.clone()));
                        s.without.retain(|w| !new.iter().any(|m| m.id == *w));
                        let s = s.clone();
                        self.said = Some(tp("lite.thread.said.add", new.len() as i64, &[]));
                        let first = new.last().map(|m| m.id.clone());
                        self.subject_rows.extend(new);
                        self.subject_rows.sort_by_key(|m| (m.when, m.at));
                        self.kept = Some(s.clone());
                        self.write(move |st| {
                            let _ = st.keep(&s);
                        });
                        self.fill(first.as_deref(), None);
                        if let Some(f) = first {
                            self.thread.ripple(&f, true);
                        }
                        return;
                    }
                    self.subject_rows = Home::subject_of(s, &rows, &self.base);
                }
                self.fill(None, None);
            }
            News::Files => self.look(),
            News::Named { ask, rows } => {
                let here = self.in_chat().is_none() && self.query.is_none() && self.drag.is_none() && self.thread.focus().is_some_and(|r| r.key == TALK);
                if ask == self.near_for && here && !rows.is_empty() {
                    self.near = Some(rows);
                    self.fill(Some(TALK), None);
                }
            }
        }
    }

    /// While the thread is out the window behind shows what is in focus.
    fn follow_soon(&mut self) {
        self.picked = true;
        self.near_talks(true);
        self.press_key();
        self.said = None;
        self.follow = Some(Instant::now() + Duration::from_millis(240));
        self.title();
    }

    fn follow_now(&mut self) {
        if phone::on() {
            // On a tablet the app beside the thread turns to the thing in focus.
            if let Some(Open::App { app, message }) = self.focused().filter(|_| self.phone.wide).map(|m| m.open) {
                phone::say("open", serde_json::json!({ "app": app, "message": message, "color": "#000000", "follow": true }));
            }
            return;
        }
        let Some(m) = self.focused().filter(|_| self.out) else { return };
        match &m.open {
            Open::Window(id) => {
                if let Some(d) = &mut self.desk {
                    if d.front().is_none_or(|w| w.id != *id) {
                        d.show(*id);
                    }
                }
            }
            // Only an app that is open already turns to the thing: scrolling by starts
            // nothing.
            Open::App { app, message } if self.desk.as_ref().is_some_and(|d| d.windows().any(|w| w.app_id == *app)) => {
                bus::send(app, message);
                self.go_to(&app.clone());
            }
            _ => {}
        }
    }

    fn click(&mut self, cx: &mut Cx<Home>, hit: Option<Hit>) {
        match hit {
            Some(Hit::Head) => {
                if self.query.is_none() {
                    self.write_query(Some(String::new()));
                }
            }
            Some(Hit::Link) => self.take_back(),
            Some(Hit::Aside) => self.aside(),
            Some(Hit::Tab) => self.show_chats(!self.only),
            // (Where the name wakes it, that is the way to talk to it.)
            Some(Hit::Dots) if self.listening || phone::on() || !waits() => self.listen(),
            Some(Hit::Dots) => self.hush(),
            Some(Hit::Action(k, n)) => self.act(cx, &k, n),
            Some(Hit::Web(l)) => {
                lite_core::open::later(l);
                self.hide(cx);
            }
            Some(Hit::Picture(k)) => {
                if let Some(p) = self.turn(&k).and_then(|t| t.picture.clone()) {
                    lite_core::open::later(p);
                    self.hide(cx);
                }
            }
            Some(Hit::Row(k)) => {
                self.thread.go(&k);
                if let Some(m) = self.seen.get(&k).cloned() {
                    if k != ASK && k != DRAFT && self.in_chat().is_none() {
                        self.query = None;
                    }
                    self.open(cx, &m);
                }
            }
            None if self.query.as_deref() == Some("") => self.write_query(None),
            None => {}
        }
        if let Some(id) = self.line {
            cx.mark(id);
        }
    }
}

/// The picture of an answer, or nothing until it is made.
fn talk_picture(thumbs: Option<&mut Thumbs>, k: f32, file: &str, wide: f32) -> Option<Rc<Pixmap>> {
    let (w, h) = Talk::picture_size(wide);
    let path = PathBuf::from(file);
    let want = Want { stamp: lite_ui::thumbs::stamp(&path), path, w: (w * k) as u32, h: (h * k) as u32, fit: Fit::Cover, radius: (14.0 * k) as u32 };
    match thumbs?.get(&want).as_deref() {
        Some(Thumb::Picture(p, _)) => Some(Rc::new(p.clone())),
        _ => None,
    }
}

/// The rows that are bubbles.
fn talks_row(key: &str) -> bool {
    key == TALK || key == DRAFT || key.starts_with("turn:") || key.starts_with("chat:") && !phone::on()
}

/// Browsers write it in the title of their private windows.
fn private(title: &str) -> bool {
    let t = words::plain(title);
    ["private browsing", "incognito", "inprivate", "navigazione anonima", "navigation privee", "navegacion privada", "privater modus"].iter().any(|w| t.contains(w))
}

/// A notification's own buttons, then the two every one has.
fn notice_buttons(e: &Entry) -> Vec<String> {
    e.buttons().take(2).map(|a| a.label.clone()).chain([t("lite.thread.open").to_string(), t("lite.thread.later").to_string()]).collect()
}

impl App for Home {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if Some(id) == self.stage.win {
            return self.stage.paint(cv, &mut self.text);
        }
        if Some(id) == self.light.win {
            return self.light.paint(cv, &mut self.text, self.stage.feeds.as_mut());
        }
        if Some(id) == self.edge || Some(id) == self.aft {
            return cv.fill(rgba(0, 0, 0, 0.0));
        }
        if Some(id) == self.veil {
            cv.fill(rgba(0, 0, 0, 0.0));
            if self.aside {
                let (w, h) = (cv.width() as f32, cv.height() as f32);
                let from = self.thread.size.0;
                let left = from + (w - from) / 2.0 + 5.0;
                fill_rrect(cv, left, 10.0, w - left - 10.0, h - 20.0, 22.0, rgba(169, 193, 255, 0.22));
            }
            if let Some(Drag::Lift { key, x, y }) = &self.drag {
                ghost(cv, &mut self.text, self.seen.get(key), *x, *y);
            }
            return;
        }
        if (cv.scale() - self.scale).abs() > 0.01 {
            self.scale = cv.scale();
            self.programs.forget();
        }
        let t0 = self.came_in.map_or(1.0, |t| (t.elapsed().as_secs_f32() / 0.22).min(1.0));
        let slide = -28.0 * (1.0 - t0).powi(3);
        let (thread, text) = (&mut self.thread, &mut self.text);
        if slide < -0.5 {
            cv.fill(lite_ui::thread::ground());
            cv.shifted(slide, 0.0, |cv| thread.paint(cv, text));
        } else {
            thread.paint(cv, text);
        }
        if cv.width() >= WIDTH && !phone::on() {
            self.strip.paint(cv, &mut self.text);
        }
        if let Some(Drag::Lift { key, x, y }) = &self.drag {
            ghost(cv, &mut self.text, self.seen.get(key), *x, *y);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Home>, id: Id, w: u32, h: u32) {
        if Some(id) == self.stage.win {
            return self.stage.resize(w as f32, h as f32);
        }
        if Some(id) == self.light.win {
            return self.light.resize(w as f32, h as f32);
        }
        if Some(id) == self.line {
            let was = self.thread.size.0;
            self.thread.resize(if phone::on() { w } else { w.max(WIDTH) } as f32, h as f32);
            if was != self.thread.size.0 {
                // The answers are laid out for their width.
                self.near_talks(true);
            }
        }
    }

    fn closed(&mut self, cx: &mut Cx<Home>, id: Id) {
        if phone::on() {
            return cx.quit();
        }
        for s in [&mut self.edge, &mut self.line, &mut self.veil, &mut self.aft, &mut self.stage.win, &mut self.light.win] {
            if *s == Some(id) {
                *s = None;
            }
        }
        self.arrange(cx);
    }

    fn takes_drops(&self) -> bool {
        true
    }

    fn drag_over(&mut self, cx: &mut Cx<Home>, id: Id, at: Option<(f32, f32)>, _picture: bool) -> bool {
        if at.is_some() && !self.shown() {
            self.show(cx);
        }
        Some(id) == self.line || Some(id) == self.edge
    }

    fn dropped(&mut self, _cx: &mut Cx<Home>, _id: Id, _at: (f32, f32), what: Dropped) {
        let Dropped::Files(files) = what else { return };
        if !phone::on() && (self.query.is_some() || self.in_chat().is_some()) {
            // They go with the question being written.
            self.files.extend(files.into_iter().take(12));
            self.query.get_or_insert_with(String::new);
            return self.title();
        }
        self.fresh = files.iter().take(12).cloned().collect();
        for f in files.into_iter().take(12) {
            let path = f.to_string_lossy().into_owned();
            let picture = matches!(lite_ui::thumbs::kind(&path), Some(lite_ui::thumbs::Kind::Picture)).then(|| path.clone());
            let m = Moment { id: format!("files:{path}"), app: if picture.is_some() { "photos" } else { "files" }.into(), title: f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), at: now(), when: When::Now, open: Open::File(path), picture, ..Default::default() };
            self.pocket.retain(|p| p.id != m.id);
            self.pocket.push(m.clone());
            self.write(move |s| {
                let _ = s.pocket(&m);
            });
        }
        self.said = Some(t("lite.thread.pocket").into());
        let last = self.pocket.last().map(|m| m.id.clone());
        self.fill(last.as_deref(), None);
        if let Some(k) = last {
            self.thread.ripple(&k, true);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Home>, id: Id, ev: Pointer) {
        if Some(id) == self.stage.win {
            let act = match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    self.stage.moved(x, y);
                    None
                }
                Pointer::Leave => {
                    self.stage.moved(-1.0, -1.0);
                    None
                }
                Pointer::Press { button, x, y } => self.stage.press(button, x, y),
                Pointer::Release { button: BTN_LEFT, .. } => self.stage.release(),
                Pointer::Release { .. } => None,
                Pointer::Scroll { dy } => {
                    self.stage.scroll(dy);
                    None
                }
            };
            if let Some(a) = act {
                self.stage_act(cx, a);
            }
            return;
        }
        if Some(id) == self.light.win {
            let act = match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    self.light.moved(x, y);
                    None
                }
                Pointer::Leave => {
                    self.light.moved(-1.0, -1.0);
                    None
                }
                Pointer::Press { button, x, y } => self.light.press(button, x, y),
                Pointer::Release { button: BTN_LEFT, .. } => self.light.release(),
                Pointer::Release { .. } => None,
                Pointer::Scroll { dy } => {
                    self.light.scroll(dy);
                    None
                }
            };
            if let Some(a) = act {
                self.light_act(cx, a);
            }
            return;
        }
        if Some(id) == self.aft {
            // Its corners go back by themselves, the rest of the side with a touch.
            let h = cx.size(id).map_or(0.0, |s| s.1 as f32);
            match ev {
                Pointer::Enter { y, .. } | Pointer::Motion { y, .. } => {
                    let corner = y < 60.0 || y > h - 60.0;
                    self.aft_since = if corner { self.aft_since.or(Some(Instant::now())) } else { None };
                }
                Pointer::Leave => self.aft_since = None,
                // (On the first screen the side goes on, as the rest of it does.)
                Pointer::Press { y, .. } if self.on_light() && y >= 60.0 && y <= h - 60.0 => self.light.go(1),
                Pointer::Press { .. } => self.show_board(cx),
                _ => {}
            }
            return;
        }
        if Some(id) == self.edge {
            if self.stage.is_open() {
                return;
            }
            // The pointer that finds the edge under it as the thread goes did not ask for it.
            let left = self.went.is_some_and(|t| t.elapsed().as_millis() < 250);
            if matches!(ev, Pointer::Enter { .. }) && !self.out && !left {
                self.show(cx);
            }
            return;
        }
        if Some(id) == self.veil {
            match ev {
                Pointer::Press { .. } => self.hide(cx),
                Pointer::Scroll { dy } => self.pointer(cx, self.line.unwrap_or(id), Pointer::Scroll { dy }),
                _ => {}
            }
            return;
        }
        if self.line == Some(id) && !self.shown() {
            // The strip of a notification: the pointer there brings the thread out.
            if matches!(ev, Pointer::Enter { .. } | Pointer::Press { .. }) {
                self.show(cx);
            }
            return;
        }
        if phone::on() && self.finger(cx, &ev) {
            cx.mark(id);
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                match &mut self.drag {
                    Some(Drag::Press { x: px, y: py, hit, .. }) => {
                        let (dx, dy) = (x - *px, y - *py);
                        if dx.hypot(dy) > 7.0 {
                            let key = match hit {
                                Some(Hit::Row(k)) => Some(k.clone()),
                                _ => None,
                            };
                            match key.filter(|_| dx.abs() > dy.abs() * 1.4 && self.query.is_none()) {
                                Some(k) => {
                                    // A file goes out as a file, to be dropped into any program.
                                    let file = self.seen.get(&k).and_then(|m| match &m.open {
                                        Open::File(p) => Some(PathBuf::from(p)),
                                        _ => m.picture.as_ref().filter(|_| !m.is_group()).map(PathBuf::from),
                                    });
                                    match file {
                                        Some(f) if self.pocket.iter().any(|p| p.id == k) || !self.no_window() => {
                                            self.drag = None;
                                            cx.drag_files(id, vec![f]);
                                            // The windows below have to see it.
                                            if let Some(v) = self.veil.take() {
                                                cx.destroy(v);
                                            }
                                        }
                                        _ => self.lift(k, x, y),
                                    }
                                }
                                None => self.drag = Some(Drag::Scroll { y }),
                            }
                        }
                    }
                    Some(Drag::Scroll { y: was }) => {
                        let dy = y - *was;
                        *was = y;
                        self.thread.drag(dy);
                        self.title();
                    }
                    Some(Drag::Lift { .. }) => self.carry(cx, x, y),
                    Some(Drag::Side { .. }) => {}
                    None => {
                        if self.strip.hover(x, y) {
                            cx.mark(id);
                        }
                    }
                }
            }
            Pointer::Leave => {
                if self.strip.hover(-1.0, -1.0) {
                    cx.mark(id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                self.touched = true;
                self.pointer = (x, y);
                if let Some(b) = self.strip.at(x, y) {
                    if let Some((app, message)) = b.command() {
                        bus::send_or_start(app, &message);
                    }
                    return;
                }
                let hit = self.thread.hit(x, y, &self.text);
                self.drag = Some(Drag::Press { x, y, at: Instant::now(), hit });
            }
            // The network in use becomes the one of home, or stops being it.
            Pointer::Press { button: BTN_RIGHT, x, y } if matches!(self.strip.at(x, y), Some(b) if b.kind == strip::Kind::Network) => {
                if let Some(name) = network() {
                    let was = self.at_home();
                    self.set_home((!was).then(|| name.clone()));
                    self.said = Some(tf(if was { "lite.thread.home.off" } else { "lite.thread.home" }, &[("name", &name)]));
                    self.title();
                }
            }
            Pointer::Press { button: BTN_RIGHT, x, y } => {
                if let Some(Hit::Row(k) | Hit::Action(k, _)) = self.thread.hit(x, y, &self.text) {
                    if self.notice(&k).is_none() && k != "empty" {
                        self.chosen = if self.chosen.as_deref() == Some(&k) { None } else { Some(k.clone()) };
                        self.fill(Some(&k), None);
                    }
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => match self.drag.take() {
                Some(Drag::Press { hit, .. }) => self.click(cx, hit),
                Some(Drag::Scroll { .. }) => {
                    self.thread.release();
                    self.follow_soon();
                }
                Some(l @ Drag::Lift { .. }) => {
                    self.drag = Some(l);
                    self.put_down(cx);
                }
                Some(Drag::Side { .. }) | None => {}
            },
            // An answer taller than the thread is read first; what is left of the same turn
            // of the wheel does not jump on.
            Pointer::Scroll { dy } if !cx.modifiers().0 && self.thread.read(if dy.abs() >= 14.0 { dy * 6.0 } else { dy * 1.6 }) => {
                self.wheel = 0.0;
                self.read = Some(Instant::now());
            }
            Pointer::Scroll { dy } if dy.abs() < 14.0 && self.read.is_some_and(|r| r.elapsed() < Duration::from_millis(350)) => self.read = Some(Instant::now()),
            Pointer::Scroll { dy } => {
                // One notch of a wheel (15) is one thing; a touchpad comes in small bits.
                self.wheel += dy;
                if (self.wheel.abs() < 30.0 && dy.abs() < 14.0) || self.drag.is_some() {
                    return;
                }
                let by = self.wheel.signum() as i32;
                self.wheel = 0.0;
                if cx.modifiers().0 {
                    if by > 0 {
                        self.leave();
                    } else if let Some(m) = self.focused().filter(Moment::is_group) {
                        self.enter(m);
                    }
                } else if self.thread.step(by) {
                    self.chosen = None;
                    self.follow_soon();
                }
            }
            _ => {}
        }
        if let Some(id) = self.line.filter(|_| self.thread.moving()) {
            cx.mark(id);
        }
    }

    fn key(&mut self, cx: &mut Cx<Home>, k: Key) {
        if self.stage.is_open() {
            if k.ctrl && k.letter == Some('v') {
                if let Some(s) = self.clip.as_mut().and_then(Clipboard::request) {
                    self.stage.paste(&s);
                }
                return;
            }
            if k.code == keys::code::ESC && (self.listening || self.telling.is_some()) {
                self.hush();
                self.stop_listening();
                return self.stage.hear(None, None);
            }
            if let Some(a) = self.stage.key(&k) {
                self.stage_act(cx, a);
            }
            return;
        }
        if self.on_light() {
            if k.ctrl && k.letter == Some('v') {
                if let Some(a) = self.clip.as_mut().and_then(Clipboard::request).and_then(|s| self.light.paste(&s)) {
                    self.light_act(cx, a);
                }
                return;
            }
            if k.code == keys::code::ESC && (self.listening || self.telling.is_some()) {
                self.hush();
                self.stop_listening();
                self.light.land();
                return;
            }
            if let Some(a) = self.light.key(&k) {
                self.light_act(cx, a);
            }
            return;
        }
        self.touched = true;
        use keys::code;
        match k.code {
            code::ESC if self.telling.is_some() => self.hush(),
            code::ESC => {
                if matches!(self.drag, Some(Drag::Lift { .. })) {
                    self.thread.over = None;
                    self.aside = false;
                    self.put_down(cx);
                } else if self.listening || self.query.is_some() {
                    self.stop_listening();
                    self.write_query(None);
                } else if let Some(k) = self.chosen.take() {
                    self.fill(Some(&k), None);
                } else if self.picking || self.near.is_some() || self.only || self.subject.is_some() || !self.path.is_empty() {
                    self.aside();
                } else {
                    self.hide(cx);
                }
            }
            code::ENTER => self.go(cx),
            code::UP | code::DOWN if self.thread.read(if k.code == code::UP { -90.0 } else { 90.0 }) => {}
            code::UP | code::DOWN => {
                if self.thread.step(if k.code == code::UP { -1 } else { 1 }) {
                    self.follow_soon();
                }
            }
            code::PAGE_UP => self.leave(),
            code::PAGE_DOWN => {
                if let Some(m) = self.focused().filter(Moment::is_group) {
                    self.enter(m);
                }
            }
            code::BACKSPACE => {
                if let Some(mut q) = self.query.take() {
                    if k.ctrl {
                        let cut = q.trim_end().rfind(' ').map_or(0, |i| i + 1);
                        q.truncate(cut);
                    } else {
                        q.pop();
                    }
                    self.write_query(Some(q));
                }
            }
            _ if k.ctrl && k.letter == Some('c') => {
                if let Some(text) = self.thread.focus().and_then(|r| self.turn(&r.key)).map(|t| t.answer.clone()) {
                    self.copy(text);
                    self.title();
                }
            }
            _ if k.ctrl && k.letter == Some('v') => {
                if let Some(s) = self.clip.as_mut().and_then(Clipboard::request) {
                    self.paste(&s);
                }
            }
            _ => {
                if let Some(c) = k.ch.filter(|c| !c.is_control() && !k.ctrl && !k.alt) {
                    let mut q = self.query.take().unwrap_or_default();
                    if q.len() < 2000 && !(q.is_empty() && c == ' ') {
                        q.push(c);
                    }
                    self.write_query(Some(q));
                }
            }
        }
        if let Some(id) = self.line {
            cx.mark(id);
        }
    }

    fn repeats(&self, k: &Key) -> bool {
        k.code == keys::code::BACKSPACE || k.code == keys::code::UP || k.code == keys::code::DOWN
    }

    fn message(&mut self, cx: &mut Cx<Home>, msg: &str) {
        let (verb, rest) = msg.split_once(' ').unwrap_or((msg, ""));
        match verb {
            "show" => self.show(cx),
            "hide" => self.hide(cx),
            "toggle" if self.out => self.hide(cx),
            "toggle" => self.show(cx),
            "search" => {
                self.show(cx);
                self.write_query(Some(rest.into()));
            }
            // For the tests: Enter, and a step.
            "go" => self.go(cx),
            // The assistant's own hand (lite-thread --mcp); the last board.
            "board" if !rest.is_empty() => self.board(cx, rest),
            "board" => self.show_board(cx),
            "light" => {
                self.shown_light = serde_json::from_str(rest).ok().filter(|_| self.light.asked).map(|v: serde_json::Value| {
                    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                    let (scene, color) = signs::scene(&s("scene"), &s("number"), now());
                    light::Answer { scene, color, number: s("number"), title: s("title"), line: s("line"), none: v["found"] == false, open: Open::Nothing }
                });
            }
            // The keys of the session, a device, the recorder, a notification of the first screen.
            "key" => self.pressed(rest),
            "sign" => {
                if let Some(s) = signs::device(rest).filter(|_| self.on_light()) {
                    self.light.tell(s);
                }
            }
            "capture" => self.light.recording(rest == "recording" || rest == "paused"),
            "notice" => {
                if let Some(e) = self.notice(&format!("notice:{rest}")) {
                    self.notices.press(&e, None);
                }
            }
            "look" if !rest.is_empty() => self.stage_act(cx, Act::Look(cards::Look::of(rest))),
            // lite-chat, which has no window here: to write to it, its chats, one of them.
            "ask" => {
                self.show(cx);
                self.write_query(Some(String::new()));
            }
            "chats" => {
                self.show(cx);
                self.show_chats(true);
            }
            "chat" if !rest.is_empty() => {
                self.show(cx);
                self.write_query(None);
                // At what was said last.
                self.enter_chat(&Moment { id: format!("turn:{rest}:{}", usize::MAX), ..Default::default() });
            }
            // Settings changed whether it waits for its name.
            "wake" => self.await_name(),
            "listen" if self.on_light() && voice::installed() => {
                if self.listening {
                    self.stop_listening();
                    self.light.hear(None, None);
                } else {
                    self.hush();
                    self.listening = true;
                    self.light.hear(Some(0.0), None);
                    voice::hear(NAME);
                }
            }
            "listen" => {
                self.show(cx);
                self.listen();
            }
            "step" => {
                self.thread.step(rest.parse().unwrap_or(1));
                self.follow_soon();
            }
            "far" => self.leave(),
            "near" => {
                if let Some(m) = self.focused().filter(Moment::is_group) {
                    self.enter(m);
                }
            }
            "home" => {
                // The network in use is the one of home, or no longer.
                self.strip.read();
                self.set_home(if rest == "off" { None } else { network() });
            }
            "phone" => match serde_json::from_str(rest) {
                Ok(p) if p != self.phone => {
                    let fresh = |p: &phone::State| p.moved.first().map(|m| (m.at, m.name.clone()));
                    let file = fresh(&p).filter(|f| fresh(&self.phone).is_some_and(|o| o != *f));
                    self.phone = p;
                    self.refresh_live();
                    if !self.touched {
                        // What the phone tells comes after the first look: that starts at now.
                        self.fill(Some(""), None);
                    }
                    if let Some((at, name)) = file {
                        self.thread.ripple(&format!("moved:{at}:{name}"), true);
                    }
                }
                Ok(_) => {}
                Err(e) => eprintln!("lite-thread: {e}"),
            },
            // The apps' files changed under it.
            "look" => {
                self.stage.reread();
                self.look();
            }
            "player" => {
                self.lite_track = media::lite(rest);
                self.song = serde_json::from_str::<serde_json::Value>(rest).ok().and_then(|v| Some((v["position"].as_f64()?, v["at"].as_i64()? / 1000)));
                self.stage.plays(self.track().map(|t| (t.title, t.playing)));
                self.refresh_live();
                self.build_day();
            }
            "media" => {
                self.stage.plays(self.track().map(|t| (t.title, t.playing)));
                self.refresh_live();
                self.build_day();
            }
            "voice" => {
                if let Some(r) = Reply::parse(msg) {
                    self.heard(cx, r);
                }
            }
            "status" | "sync" => {
                self.strip.read();
            }
            _ => {}
        }
        if let Some(id) = self.line {
            cx.mark(id);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Home>) {
        let t = Instant::now();
        let dt = t.duration_since(self.last).as_secs_f32();
        self.last = t;
        if if phone::on() { self.line.is_none() } else { self.edge.is_none() } {
            self.arrange(cx);
            self.look();
            if let Some(d) = &self.data {
                d.ask(Job::Index);
            }
            self.strip.read();
            self.journal();
            self.fill(None, None);
        }
        let (area, act) = self.stage.tick(dt);
        if let (Some(id), Some(r)) = (self.stage.win, area) {
            cx.mark_area(id, r);
        }
        if let Some(a) = act {
            self.stage_act(cx, a);
        }
        if let Some(id) = self.light.win {
            for r in self.light.tick(dt, &mut self.text) {
                cx.mark_area(id, r);
            }
            self.lay_dots(cx, id);
            if let Some(a) = self.light.act.take() {
                self.light_act(cx, a);
            }
            if self.just.as_ref().is_some_and(|j| now() - j.1 > day::BACK) {
                self.just = None;
                self.build_day();
            }
            if self.read_day.is_none_or(|l| l.elapsed() >= AGAIN) {
                self.look_day();
            }
        }
        if self.aft_since.is_some_and(|s| s.elapsed() >= Duration::from_millis(180)) {
            self.aft_since = None;
            self.show_board(cx);
        }
        if self.peek.is_some_and(|p| p.0.elapsed() >= PEEK_FOR) {
            self.peek = None;
            self.arrange(cx);
        }
        if let Some(Drag::Press { x, y, at, hit: Some(Hit::Row(k)) }) = &self.drag {
            if at.elapsed() >= HOLD && self.query.is_none() && !k.starts_with("app:") && k != "empty" {
                let (k, x, y) = (k.clone(), *x, *y);
                self.lift(k, x, y);
            }
        }
        if self.talks.due().is_some_and(|d| d <= t) {
            self.talks.connect();
        }
        if self.doomed.as_ref().is_some_and(|d| d.1.elapsed() >= REGRET) {
            self.drop_chat();
            self.refresh_live();
        }
        if self.follow.is_some_and(|f| f <= t) {
            self.follow = None;
            self.follow_now();
        }
        let Some(id) = self.line else { return };
        self.near_talks(false);
        self.fit_width(cx);
        if self.looked.is_none_or(|l| l.elapsed() >= AGAIN) && self.query.is_none() && self.drag.is_none() {
            self.strip.read();
            self.look();
            cx.mark(id);
        }
        if self.came_in.is_some_and(|c| c.elapsed() < Duration::from_millis(240)) {
            self.thread.tick(dt);
            cx.mark(id);
            return;
        }
        if self.came_in.take().is_some() {
            cx.mark(id);
        }
        if let Some(r) = self.thread.tick(dt) {
            cx.mark_area(id, r);
        }
    }

    fn animating(&self, id: Id) -> bool {
        Some(id) == self.line && (self.thread.moving() || self.came_in.is_some()) || Some(id) == self.stage.win && self.stage.moving() || Some(id) == self.light.win && self.light.moving()
    }

    fn wake_in(&self) -> Option<Duration> {
        let t = Instant::now();
        let left = |end: Instant| end.saturating_duration_since(t);
        let mut v = Vec::new();
        if self.line.is_some() {
            v.extend(self.thread.next().map(Duration::from_secs_f32));
            v.extend(self.looked.map(|l| left(l + AGAIN)));
        }
        v.extend(self.peek.map(|p| left(p.0 + PEEK_FOR)));
        v.extend(self.follow.map(left));
        v.extend(self.stage.wake_in());
        if self.light.win.is_some() {
            v.extend(self.light.wake_in());
            v.extend(self.read_day.map(|l| left(l + AGAIN)));
            v.extend(self.just.as_ref().map(|j| Duration::from_secs((j.1 + day::BACK + 1 - now()).clamp(0, 9) as u64)));
        }
        v.extend(self.aft_since.map(|s| left(s + Duration::from_millis(180))));
        v.extend(self.talks.due().map(left));
        v.extend(self.doomed.as_ref().map(|d| left(d.1 + REGRET)));
        v.extend(self.widen.map(|w| left(w + Duration::from_millis(260))));
        if let Some(Drag::Press { at, .. }) = &self.drag {
            // Past the time a thing that cannot be lifted waits for the next event.
            v.extend(Some(left(*at + HOLD)).filter(|d| !d.is_zero()));
        }
        v.into_iter().min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        // In the order of `fd_ready`.
        [self.desk.as_ref().map(Desk::fd), self.data.as_ref().map(Data::fd), self.thumbs.as_ref().map(Thumbs::fd), self.notices.ear(), self.notices.bus(), self.talks.fd(), self.clip.as_ref().map(Clipboard::fd), self.clip.as_ref().and_then(Clipboard::paste_fd)].into_iter().flatten().chain(self.stage.feeds.iter().flat_map(Feeds::fds)).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Home>, index: usize) {
        let there = [self.desk.is_some(), self.data.is_some(), self.thumbs.is_some(), self.notices.ear().is_some(), self.notices.bus().is_some(), self.talks.fd().is_some(), self.clip.is_some(), self.clip.as_ref().is_some_and(|c| c.paste_fd().is_some())];
        let which = (0..there.len()).filter(|&i| there[i]).nth(index);
        match which {
            Some(0) => match self.desk.as_mut().and_then(Desk::take) {
                Some(v) => v.into_iter().for_each(|e| self.event(cx, e)),
                None => cx.quit(),
            },
            Some(1) => {
                let v = self.data.as_ref().map(Data::take).unwrap_or_default();
                v.into_iter().for_each(|n| self.news(cx, n));
            }
            Some(2) => {
                if self.thumbs.as_mut().is_some_and(Thumbs::take) && self.drag.is_none() {
                    self.refresh_pictures();
                    self.near_talks(true);
                }
            }
            Some(5) => {
                let v = self.talks.take();
                self.told(cx, v);
            }
            Some(6) => {
                if let Some(c) = &mut self.clip {
                    c.dispatch();
                }
            }
            Some(7) => {
                if let Some(s) = self.clip.as_mut().and_then(Clipboard::paste_ready) {
                    if self.stage.is_open() {
                        return self.stage.paste(&s);
                    }
                    if self.on_light() {
                        if let Some(a) = self.light.paste(&s) {
                            self.light_act(cx, a);
                        }
                        return;
                    }
                    self.paste(&s);
                }
            }
            None => {
                self.stage.fed();
                self.light.fed();
            }
            Some(_) => {
                let v = self.notices.take();
                v.into_iter().for_each(|c| self.came(cx, c));
            }
        }
        if let Some(id) = self.line {
            cx.mark(id);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Home>) {
        self.thread.still = theme::current().flag("style.reduced_motion");
        self.stage.still = self.thread.still;
        self.light.still = self.thread.still;
        self.programs.forget();
        self.cards.clear();
        self.thread.redraw();
        cx.mark_all();
    }
}

impl Home {
    // The boards.

    /// The assistant built a board: for what was asked, or by itself.
    fn board(&mut self, cx: &mut Cx<Home>, msg: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
        let Ok(board) = Board::read(&v["board"]) else { return };
        let name = v["point"].as_str().unwrap_or("");
        let mine = self.stage.asked.is_some() || self.light.asked || self.asked.is_some() && self.talks.busy();
        if !mine {
            // Asked elsewhere (the phone, another program): it waits on the day.
            let at = chrono::Local::now();
            let p = Point { id: at.timestamp_millis(), root: at.timestamp_millis(), name: name.into(), board, at: at.timestamp(), ..Default::default() };
            self.write(move |s| {
                let _ = s.add_point(&p);
            });
            return self.look();
        }
        let ask = self.talks.turns.last().map(|t| t.ask.clone()).unwrap_or_default();
        if self.stage.asked.is_none() {
            // It was asked on the day: the first point of a new thread.
            self.stage.asked = Some(None);
            self.asked = None;
            self.path.clear();
            self.group = None;
            self.thread.thinking = false;
        }
        let known = self.stage.now().map(|p| p.id);
        let p = self.stage.built(board, name, self.talks.view.as_deref().unwrap_or(""), &ask, now());
        let again = known == Some(p.id);
        self.write(move |s| {
            let _ = if again { s.set_point(&p) } else { s.add_point(&p) };
        });
        self.show_board(cx);
    }

    fn show_board(&mut self, cx: &mut Cx<Home>) {
        if phone::on() || !self.stage.any() {
            return;
        }
        self.stop_listening();
        self.write_query(None);
        self.stage.plays(self.track().map(|t| (t.title, t.playing)));
        self.stage.show();
        self.out = false;
        self.peek = None;
        self.arrange(cx);
    }

    /// Back to the day, with the thread out.
    fn leave_board(&mut self, cx: &mut Cx<Home>) {
        self.stop_listening();
        self.stage.hear(None, None);
        self.stage.hide();
        self.look();
        if self.no_window() {
            return self.arrange(cx);
        }
        self.show(cx);
    }

    /// The title of an app's thing.
    fn named(&self, app: &str, id: &str) -> Option<String> {
        let id = format!("{app}:{id}");
        self.base.iter().find(|m| m.id == id).map(|m| m.title.clone())
    }

    /// What the assistant says to a question asked from a board.
    fn told_board(&mut self, cx: &mut Cx<Home>, all: Vec<Said>) {
        for s in all {
            let last = self.talks.turns.last().cloned().unwrap_or_default();
            match s {
                Said::Who => self.await_name(),
                Said::Rows => {
                    let w = self.talks.now().and_then(|t| t.wait.clone());
                    let what = w.as_ref().map(|w| talks::spelled(&w.code, |app, id| self.named(app, id))).unwrap_or_default();
                    if stage::fits(&what) {
                        self.stage.waits(w, what);
                    } else {
                        // Nothing is allowed unseen: the chat has room for all of it.
                        let chat = self.talks.view.clone().unwrap_or_default();
                        self.leave_board(cx);
                        bus::send(NAME, &format!("chat {chat}"));
                    }
                }
                Said::Text => self.stage.saying(&last.answer),
                Said::Ended => {
                    self.tell(&last.answer);
                    let chat = self.talks.view.clone().unwrap_or_default();
                    if let Some(a) = self.stage.answered(&last.answer, &chat, &last.ask, now()) {
                        self.stage_act(cx, a);
                    }
                    self.look();
                }
                Said::No(why) => {
                    let s = match why.as_str() {
                        "setup" => "lite.thread.talk.setup",
                        "busy" => "lite.thread.talk.busy",
                        _ => "lite.thread.none",
                    };
                    self.stage.refused(t(s));
                }
            }
        }
    }

    fn stage_act(&mut self, cx: &mut Cx<Home>, a: Act) {
        match a {
            Act::Home => self.leave_board(cx),
            Act::Ask(text) => {
                if self.talks.here() && !self.talks.ready {
                    return self.stage.refused(t("lite.thread.talk.setup"));
                }
                self.talks.wake();
                let chat = self.stage.chat();
                let note = self.stage.now().map(|p| mcp::note(&p.board)).unwrap_or_default();
                self.asked = None;
                self.stage.asking(&text);
                self.hush();
                self.spoken = std::mem::take(&mut self.aloud);
                self.talks.ask(&chat, &text, &[], &note);
            }
            Act::Answer(w, v) => self.talks.answer(&w, &v),
            Act::Stop => self.talks.stop(),
            Act::Listen => {
                if self.listening {
                    self.stop_listening();
                    self.stage.hear(None, None);
                } else if voice::installed() && !waits() {
                    self.hush();
                    self.listening = true;
                    self.stage.hear(Some(0.0), None);
                    voice::hear(NAME);
                }
            }
            Act::Play(song) => self.play(&song),
            Act::Open(app, message) => {
                self.stage.hide();
                self.arrange(cx);
                bus::send_or_start(app, &message);
            }
            Act::File(p) => {
                self.stage.hide();
                self.arrange(cx);
                let _ = std::thread::Builder::new().name("open".into()).spawn(move || lite_core::open::target(&p));
            }
            Act::New(p) => self.write(move |s| {
                let _ = s.add_point(&p);
            }),
            Act::Keep(p) => self.write(move |s| {
                let _ = s.set_point(&p);
            }),
            Act::Look(l) => {
                self.stage.dress(l);
                self.light.dress(l);
                // The applications wear it too (docs/boards.md).
                lite_ui::loom::Look::save(l.id());
                self.write(move |s| {
                    let _ = s.set("board-look", l.id());
                });
            }
            Act::Over(min) => {
                let title = tf("lite.thread.board.over", &[("n", &cards::number(min))]);
                let _ = std::thread::Builder::new().name("over".into()).spawn(move || {
                    let _ = std::process::Command::new("notify-send").args(["-a", "Lite", "-u", "critical", &title]).status();
                });
            }
        }
    }

    // The first screen.

    fn look_day(&mut self) {
        if !self.first() {
            return;
        }
        let home = self.at_home();
        if let Some(d) = &self.data {
            d.ask(Job::Day(home));
        }
        self.read_day = Some(Instant::now());
        // The hour is right even while the files are read.
        self.build_day();
    }

    fn build_day(&mut self) {
        if self.light.is_open() || self.first() {
            let track = self.track();
            let song = self.song.filter(|_| track.as_ref().is_some_and(|t| t.source == media::Source::Lite));
            let live = day::Live { track, song, battery: lite_sys::power::battery(), timer: self.stage.timer_ends(now()), sure: self.sure.clone().unwrap_or_default(), just: self.just.clone() };
            self.light.set(day::build(&self.raw, &live, now()));
        }
    }

    /// What was typed on the first screen found these.
    fn found_light(&mut self, mut rows: Vec<Moment>) {
        let typed = words::plain(self.light.typed().trim());
        let mut v: Vec<Moment> = self.strip.programs().iter().filter(|a| typed.chars().count() > 1 && phone::called(&a.name, &a.id, &typed)).take(3).map(|a| Moment { id: format!("app:{}", a.id), app: a.id.clone(), title: a.name.clone(), sub: t("lite.thread.light.program").into(), when: When::Now, open: Open::Program(a.id.clone()), ..Default::default() }).collect();
        let sure = v.first().is_some_and(|m| words::plain(&m.title).starts_with(&typed));
        // The nearest in time first.
        let at = now();
        rows.sort_by_key(|m| (m.at.min(i64::MAX / 16) - at).abs());
        let whole = rows.iter().any(|m| words::plain(&m.title).starts_with(&typed)) && typed.chars().count() > 3 && !ask::question(&typed, &self.words);
        rows.sort_by_key(|m| !words::plain(&m.title).starts_with(&typed));
        v.extend(rows.into_iter().take(6));
        self.light.found(v, sure || whole);
    }

    /// Plays a song, or stops it when it plays.
    fn play(&mut self, song: &str) {
        match self.track().filter(|t| cards::same_song(&t.title, song)) {
            Some(t) => media::act(&t.source, Do::Toggle, bus::send),
            None => feeds::call("lite-music", "music_play", serde_json::json!({ "query": song.replace(',', " ") })),
        }
    }

    fn light_act(&mut self, cx: &mut Cx<Home>, a: light::Act) {
        use light::Act;
        match a {
            Act::Find(s) => {
                let w = words::split(&s);
                self.find = if w.is_empty() { 0 } else { self.ask(|n| Job::Find(n, w)) };
            }
            Act::Ask(s) => {
                let plain = s.trim_end_matches(['.', '?', '!']).to_string();
                if self.request(&plain).is_some() {
                    // Words that change the thread are for the thread.
                    self.light.land();
                    self.aloud = false;
                    self.show(cx);
                    self.write_query(Some(plain));
                    return self.go(cx);
                }
                if self.talks.here() && !self.talks.ready {
                    self.light.land();
                    self.show(cx);
                    return self.refused("setup");
                }
                self.talks.wake();
                let mut c = s.trim().chars();
                let text: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
                let chat = self.light.chat.clone();
                (self.asked, self.stage.asked, self.shown_light) = (None, None, None);
                self.hush();
                self.spoken = std::mem::take(&mut self.aloud);
                self.light.asking(&text);
                self.talks.ask(&chat, &text, &[], &mcp::first_screen(&self.light.says()));
            }
            Act::Go(m) => {
                self.light.land();
                if m.open == Open::Inside || ["chat:", "turn:"].iter().any(|p| m.id.starts_with(p)) {
                    self.show(cx);
                }
                self.open(cx, &m);
            }
            Act::Open(Open::App { app, message }) if app == NAME => self.message(cx, &message),
            Act::Open(open) => self.open(cx, &Moment { id: "light:".into(), open, ..Default::default() }),
            Act::Tick(id, done) => {
                if let Some(m) = self.raw.rows.iter_mut().find(|m| m.id.strip_prefix("tasks:") == Some(&id)) {
                    (m.when, m.at) = (if done { When::Past } else { When::Next }, now());
                }
                if let Some(f) = &mut self.stage.feeds {
                    f.tick("", &id, done);
                }
                self.build_day();
            }
            Act::Sure(id, on) => {
                let mut sure = self.sure.take().unwrap_or_default();
                if on {
                    sure.insert(id.clone());
                } else {
                    sure.remove(&id);
                }
                // Those that are no longer asked are forgotten, when they are many.
                if sure.len() > 200 {
                    sure.retain(|s| self.raw.waits.iter().any(|w| w.id == *s));
                }
                let all = serde_json::to_string(&sure).unwrap_or_default();
                self.write(move |s| {
                    let _ = s.set("sure", &all);
                });
                (self.sure, self.just) = (Some(sure), on.then(|| (id, now())));
                self.build_day();
            }
            Act::Play(song) => self.play(&song),
            Act::Look(l) => self.stage_act(cx, stage::Act::Look(l)),
            Act::Day => self.show(cx),
            Act::Stop => self.talks.stop(),
            Act::Record => record(),
        }
    }

    /// A key of the session: on the first screen it is told in light.
    fn pressed(&mut self, what: &str) {
        let here = self.on_light() && !self.light.talking();
        if what == "record" {
            if here && !self.light.is_recording() {
                return self.light.tell(light::Signal { scene: Scene::Recording, number: "3".into(), color: day::ORANGE, name: t("lite.thread.light.rec").into(), line: t("lite.thread.light.rec-soon").into(), count: true, ..Default::default() });
            }
            return record();
        }
        match here.then(|| signs::key(what)).flatten() {
            Some(s) => self.light.tell(s),
            None => {
                bus::send("lite-quick", what);
            }
        }
    }

    /// What the assistant says to a question of the first screen.
    fn told_light(&mut self, cx: &mut Cx<Home>, all: Vec<Said>) {
        for s in all {
            match s {
                Said::Who => self.await_name(),
                Said::Text => {}
                Said::Rows if self.talks.now().is_none_or(|t| t.wait.is_none()) => {}
                Said::Rows => {
                    // What needs the user's word is read whole, in its chat.
                    let chat = self.talks.view.clone().unwrap_or_default();
                    self.light.asked = false;
                    self.asked = Some(chat.clone());
                    self.light.land();
                    bus::send(NAME, &format!("chat {chat}"));
                }
                Said::Ended => {
                    let last = self.talks.turns.last().cloned().unwrap_or_default();
                    self.tell(&last.answer);
                    self.light.chat = self.talks.view.clone().unwrap_or_default();
                    let open = Open::App { app: NAME.into(), message: format!("chat {}", self.light.chat) };
                    let a = self.shown_light.take().map(|a| light::Answer { open: open.clone(), ..a });
                    self.light.answer(a.unwrap_or_else(|| {
                        let (title, line) = light::halves(&last.answer);
                        let number = light::figure(&last.answer);
                        let (scene, color) = signs::scene(signs::guess(&last.ask), &number, now());
                        let none = title.is_empty();
                        light::Answer { scene, number, color, title: if none { t("lite.thread.none").into() } else { title }, line, none, open }
                    }));
                    self.look();
                }
                Said::No(why) => {
                    self.light.asked = false;
                    self.light.land();
                    self.show(cx);
                    self.refused(&why);
                }
            }
        }
    }

    /// Pasted words go on with what is being written, on one line.
    fn paste(&mut self, s: &str) {
        let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut q = self.query.take().unwrap_or_default();
        q.extend(words.chars().take(2000usize.saturating_sub(q.len())));
        self.write_query(Some(q));
    }

    fn refresh_live(&mut self) {
        if self.line.is_some() && self.drag.is_none() {
            self.fill(None, None);
        }
    }

    /// Pictures that were being made go into their rows, and nothing moves.
    fn refresh_pictures(&mut self) {
        let list: Vec<Moment> = self.seen.values().filter(|m| m.picture.is_some() || m.is_group()).cloned().collect();
        for m in list {
            let has = self.thread.row(&m.id).is_some_and(|r| matches!(&r.body, Body::Pictures(p) if !p.is_empty()));
            if has || self.chosen.as_ref() == Some(&m.id) {
                continue;
            }
            let p = self.pictures(&m);
            if !p.is_empty() {
                self.thread.change(&m.id, |r| r.body = Body::Pictures(p));
            }
        }
    }
}

/// The carried thing, small, over everything.
fn ghost(cv: &mut Canvas, text: &mut Text, m: Option<&Moment>, x: f32, y: f32) {
    let Some(m) = m else { return };
    let (w, h) = (236.0, 72.0);
    let (x, y) = (x - w * 0.35, y - h - 14.0);
    if !cv.visible(x - 30.0, y - 30.0, w + 60.0, h + 80.0) {
        return;
    }
    let color = rows::color(&m.app);
    soft_shadow(cv, (x, y, w, h, 20.0), 26.0, 10.0, rgba(0, 0, 0, 0.6));
    fill_rrect(cv, x, y, w, h, 20.0, lite_ui::color::mix_ok(rgba(16, 18, 25, 1.0), color, 0.22));
    let base = lite_ui::text::baseline(y, h, 17.0);
    text.draw_fit(cv, &rows::name(m), x + 18.0, base, 17.0, Weight::Medium, rgba(245, 246, 250, 1.0), w - 36.0);
}

/// Starts a recording, or stops the one that is on.
fn record() {
    let _ = std::thread::Builder::new().name("record".into()).spawn(|| {
        let _ = std::process::Command::new(talks::program("lite-capture")).arg("toggle").env("LITE_LOOM", "1").status();
    });
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--mcp") {
        std::process::exit(mcp::run());
    }
    if args == ["brave-key"] {
        std::process::exit(search::set_key());
    }
    let msg = args.join(" ");
    if !msg.is_empty() && bus::send(NAME, &msg) {
        return;
    }
    if bus::send(NAME, "status") {
        return;
    }
    lite_core::theme::init();
    i18n::load("lite-thread", include_str!("../i18n/en.json"));
    app::run(NAME, move |_cx| Home::new());
}
