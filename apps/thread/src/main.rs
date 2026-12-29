//! lite-thread: Lite's home as one line in time.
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

mod data;
mod desk;
// The same notifications as lite-notifications, for which the thread stands in.
#[allow(dead_code)]
#[path = "../../notifications/src/model.rs"]
mod model;
mod notices;
mod phone;
mod rows;
#[allow(dead_code)]
#[path = "../../notifications/src/server.rs"]
mod server;
mod strip;

use std::collections::HashMap;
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
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, WindowSpec, BTN_LEFT, BTN_RIGHT};
use lite_ui::canvas::{fill_rrect, soft_shadow};
use lite_ui::color::rgba;
use lite_ui::dnd::Dropped;
use lite_ui::i18n::{t, tf, tp};
use lite_ui::thread::{Body, Head, Hit, Row, Side, Thread};
use lite_ui::thumbs::{Fit, Thumb, Thumbs, Want};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, keys, theme, Canvas, Key, Text, Weight};
use lite_voice::client::{self as voice, Reply};

use data::{Data, Job, News};
use desk::{Desk, Event};
use notices::{Came, Entry, Notices};
use rows::Programs;

const NAME: &str = "lite-thread";
const WIDTH: u32 = 470;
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
    asked: Option<u64>,
    listening: bool,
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
        small: l("lite.thread.words.small"),
    }
}

/// The network's name, by which home is known.
fn network() -> Option<String> {
    lite_core::system::wifi_quality().and_then(|(iface, _)| lite_core::system::wifi_ssid(&iface))
}

impl Home {
    fn new() -> Home {
        let share = lite_core::paths::data_dir("thread");
        let sources = Sources { data: share.parent().map_or_else(|| PathBuf::from("."), PathBuf::from) };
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
            asked: None,
            listening: false,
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
        bus::send(media::PLAYER, &format!("subscribe {NAME}"));
        bus::send(media::PLAYER, "state");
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
        self.out || phone::on() || self.no_window()
    }

    /// Makes the surfaces that the state asks for, and takes away the others.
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
        let (shown, windows) = (self.shown(), !self.no_window());
        let peek = self.peek.is_some() && !shown;
        let zone = if shown { WIDTH as i32 } else { PEEK };
        match self.line {
            None if shown || peek => {
                // The veil first: the thread stands over it.
                if shown && windows {
                    self.make_veil(cx);
                }
                let id = cx.create(LayerSpec {
                    layer: Layer::Overlay,
                    namespace: "lite-thread",
                    anchor: Anchor::Top | Anchor::Bottom | Anchor::Left,
                    size: (if shown { WIDTH } else { PEEK as u32 }, 0),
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
                if windows && shown && self.veil.is_none() {
                    // It has to stand under the thread.
                    cx.destroy(id);
                    self.line = None;
                    return self.arrange(cx);
                }
                if !windows {
                    if let Some(v) = self.veil.take() {
                        cx.destroy(v);
                    }
                }
            }
            None => {}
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
            self.strip.read();
            self.look();
            if let Some(d) = &self.data {
                d.ask(Job::Index);
            }
            let front = self.desk.as_ref().and_then(|d| d.front()).map(|w| format!("window:{}", w.id));
            let fresh = self.notices.fresh.last().map(|e| format!("notice:{}", e.id));
            self.fill(fresh.or(front).as_deref(), None);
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
        let today = self.level == Level::Day(None) && self.group.is_none();
        let typed = self.query.as_deref().map(str::trim).filter(|q| !q.is_empty()).map(str::to_string);
        let request = typed.as_deref().and_then(|q| self.request(q));
        if phone::on() && typed.is_none() && self.query.is_some() && !self.listening {
            // There is no other place to find the apps.
            return self.phone.apps("", now()).into_iter().map(|m| (m, false)).collect();
        }
        let mut rows: Vec<Moment> = if self.subject.is_some() && typed.is_none() {
            self.subject_rows.clone()
        } else if let Some(g) = &self.group {
            data::inside(g)
        } else {
            self.base.clone()
        };
        if (today || typed.is_some()) && self.subject.is_none() {
            let at = rows.iter().position(|m| m.when == When::Next).unwrap_or(rows.len());
            rows.splice(at..at, self.live());
        }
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
        let q = words::split(&q);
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
            if !fits || out.iter().any(|(o, _)| o.id == m.id) {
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
        for a in self.strip.programs().iter().filter(|a| phone::called(&a.name, &a.id, &typed)).take(4) {
            let at = out.iter().position(|(o, _)| o.when == When::Next).unwrap_or(out.len());
            out.insert(at, (Moment { id: format!("app:{}", a.id), app: a.id.clone(), title: a.name.clone(), at: now(), when: When::Now, open: Open::Program(a.id.clone()), ..Default::default() }, false));
        }
        out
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
            if self.chosen.as_ref() == Some(&m.id) {
                r.body = Body::Actions(self.choices(m).into_iter().map(|c| c.1).collect());
            }
            out.push(r);
        }
        if out.is_empty() && self.query.is_none() {
            out.push(Row { key: "empty".into(), name: t("lite.thread.empty").into(), note: t("lite.thread.empty.sub").into(), time: String::new(), side: Side::Now, ..Default::default() });
        }
        self.thread.set(out, focus, from);
        self.title();
    }

    /// What can be done with a thing besides opening it.
    fn choices(&mut self, m: &Moment) -> Vec<(&'static str, String)> {
        if let Some(p) = self.phone.music.as_ref().filter(|_| m.id == "playing") {
            return p.actions.iter().map(|a| ("", a.name.clone())).collect();
        }
        let mut v = vec![("open", t("lite.thread.open").to_string())];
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
        let typed = self.query.clone();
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
        } else if self.asked.is_some() {
            h.big = typed.unwrap_or_default();
            h.small = t("lite.thread.thinking").into();
        } else if let Some(q) = typed {
            h.typing = true;
            if q.is_empty() {
                h.hint = true;
                h.big = t("lite.thread.ask").into();
                h.small = t("lite.thread.ask.sub").into();
            } else {
                h.small = if self.request(&q).is_some() { t("lite.thread.ask.go").into() } else { self.found_words() };
                h.big = q;
            }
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
        if let Some(s) = self.said.clone().filter(|_| !h.typing) {
            h.small = s;
            if self.undo.is_some() {
                h.link = t("lite.thread.undo").into();
            }
        } else if self.subject.is_some() && h.small.is_empty() {
            if let Some(m) = self.focused() {
                h.small = [rows::when(&m, now()), rows::far(&m, now())].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            }
        }
        if !h.typing && self.drag.is_none() {
            h.aside = if self.subject.is_some() {
                t("lite.thread.day").into()
            } else if let Some((l, g)) = self.path.last() {
                self.level_name(*l, g.as_ref())
            } else {
                self.kept.as_ref().map(|s| s.name.clone()).unwrap_or_default()
            };
        }
        self.thread.set_head(h);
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
        let hits: Vec<Moment> = self.compose().into_iter().filter(|(m, dim)| !dim && !m.id.starts_with("app:") && !m.id.starts_with("settings:")).map(|x| x.0).collect();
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
        self.fill(was.as_deref(), None);
    }

    /// Search begins, or goes on with other words.
    fn write_query(&mut self, q: Option<String>) {
        self.query = q;
        self.said = None;
        self.chosen = None;
        let words = self.query.as_deref().map(words::split).unwrap_or_default();
        if words.is_empty() {
            self.found.clear();
            self.found_for.clear();
        } else {
            if phone::on() {
                phone::say("find", serde_json::json!({ "text": self.query }));
            }
            self.ask(|n| Job::Find(n, words));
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
        if q.is_empty() {
            return self.write_query(None);
        }
        if let Some(r) = self.request(&q) {
            self.query = None;
            return self.obey(r);
        }
        let hits: Vec<Moment> = self.compose().into_iter().filter(|x| !x.1).map(|x| x.0).collect();
        let things = hits.iter().filter(|m| !m.id.starts_with("app:") && !m.id.starts_with("settings:") && !m.id.starts_with("window:")).count();
        let app = hits.iter().any(|m| m.id.starts_with("app:"));
        if things > 2 && !app && q.chars().count() > 3 {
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
        // Nothing by that name: a sentence may be a request in other words.
        if q.split_whitespace().count() > 2 && lite_ai::Config::load().ready() {
            let titles: Vec<String> = self.listed().iter().map(|m| format!("{}, {}, {}", rows::name(m), self.programs.name(&m.app), rows::when(m, now()))).collect();
            self.asked = Some(self.ask(|n| Job::Ask(n, q, titles)));
            self.title();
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
        if self.subject.take().is_some() {
            self.said = None;
            self.undo = None;
            self.fill(None, None);
        } else if !self.path.is_empty() {
            self.leave();
        } else if let Some(s) = self.kept.clone() {
            let words = words::split(&s.query);
            self.subject = Some(s);
            self.ask(|n| Job::Find(n, words));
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
                        self.ask(|n| Job::Find(n, words));
                    }
                    Some(s) => {
                        let words = words::split(&s.query);
                        self.ask(|n| Job::Find(n, words));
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
        let over = if x < WIDTH as f32 || phone::on() { self.thread.slot_at(y).map(|r| r.key.clone()) } else { None };
        let aside = x > WIDTH as f32 + 20.0 && self.veil.is_some() && !front;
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

    fn listen(&mut self) {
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
            voice::listen(NAME);
        }
        self.title();
    }

    fn stop_listening(&mut self) {
        if std::mem::take(&mut self.listening) {
            if phone::on() { phone::say("deaf", serde_json::json!({})) } else { voice::stop() }
        }
        self.thread.voice = None;
    }

    fn heard(&mut self, cx: &mut Cx<Home>, r: Reply) {
        if !self.listening {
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
                let s = s.trim().trim_end_matches(['.', '?', '!']).to_string();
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
                if !self.shown() && !quiet {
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

    fn news(&mut self, n: News) {
        match n {
            News::View { ask, rows, later, pocket, subjects, home } => {
                if ask != self.view {
                    return;
                }
                self.strip.home = home;
                self.base = rows;
                self.later = later;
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
                    self.fill(None, None);
                }
            }
            News::Found { ask, rows } => {
                if self.query.is_some() {
                    if ask == self.number {
                        self.found_for = self.query.clone().unwrap_or_default();
                    }
                    self.found = rows;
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
            News::Answer { ask, answer } => {
                if self.asked != Some(ask) {
                    return;
                }
                self.asked = None;
                self.query = None;
                let before = self.subject.clone();
                match answer {
                    Some(a) => {
                        let ids: Vec<String> = self.listed().iter().enumerate().filter(|(i, _)| a.keep.contains(i)).map(|(_, m)| m.id.clone()).collect();
                        self.sift(|m| ids.contains(&m.id), Some(a.say).filter(|s| !s.is_empty()));
                        self.undo = Some(Undo::Subject(before));
                    }
                    None => self.said = Some(t("lite.thread.said.no").into()),
                }
                self.fill(None, None);
            }
        }
    }

    /// While the thread is out the window behind shows what is in focus.
    fn follow_soon(&mut self) {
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
            Some(Hit::Dots) => {
                self.listen();
            }
            Some(Hit::Action(k, n)) => self.act(cx, &k, n),
            Some(Hit::Row(k)) => {
                self.thread.go(&k);
                if let Some(m) = self.seen.get(&k).cloned() {
                    self.query = None;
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
        if Some(id) == self.edge {
            return cv.fill(rgba(0, 0, 0, 0.0));
        }
        if Some(id) == self.veil {
            cv.fill(rgba(0, 0, 0, 0.0));
            if self.aside {
                let (w, h) = (cv.width() as f32, cv.height() as f32);
                let left = WIDTH as f32 + (w - WIDTH as f32) / 2.0 + 5.0;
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
        if Some(id) == self.line {
            self.thread.resize(if phone::on() { w } else { w.max(WIDTH) } as f32, h as f32);
        }
    }

    fn closed(&mut self, cx: &mut Cx<Home>, id: Id) {
        if phone::on() {
            return cx.quit();
        }
        for s in [&mut self.edge, &mut self.line, &mut self.veil] {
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
        if Some(id) == self.edge {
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
                                        Some(f) if self.pocket.iter().any(|p| p.id == k) || self.veil.is_some() => {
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
        self.touched = true;
        use keys::code;
        match k.code {
            code::ESC => {
                if matches!(self.drag, Some(Drag::Lift { .. })) {
                    self.thread.over = None;
                    self.aside = false;
                    self.put_down(cx);
                } else if self.listening || self.query.is_some() {
                    self.stop_listening();
                    self.asked = None;
                    self.write_query(None);
                } else if let Some(k) = self.chosen.take() {
                    self.fill(Some(&k), None);
                } else if self.subject.is_some() || !self.path.is_empty() {
                    self.aside();
                } else {
                    self.hide(cx);
                }
            }
            code::ENTER => self.go(cx),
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
            _ => {
                if let Some(c) = k.ch.filter(|c| !c.is_control() && !k.ctrl && !k.alt) {
                    let mut q = self.query.take().unwrap_or_default();
                    if q.len() < 200 && !(q.is_empty() && c == ' ') {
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
            "look" => self.look(),
            "player" => {
                self.lite_track = media::lite(rest);
                self.refresh_live();
            }
            "media" => self.refresh_live(),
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
        if self.follow.is_some_and(|f| f <= t) {
            self.follow = None;
            self.follow_now();
        }
        let Some(id) = self.line else { return };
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
        Some(id) == self.line && (self.thread.moving() || self.came_in.is_some())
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
        if let Some(Drag::Press { at, .. }) = &self.drag {
            // Past the time a thing that cannot be lifted waits for the next event.
            v.extend(Some(left(*at + HOLD)).filter(|d| !d.is_zero()));
        }
        v.into_iter().min()
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        // In the order of `fd_ready`.
        [self.desk.as_ref().map(Desk::fd), self.data.as_ref().map(Data::fd), self.thumbs.as_ref().map(Thumbs::fd), self.notices.ear(), self.notices.bus()].into_iter().flatten().collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Home>, index: usize) {
        let there = [self.desk.is_some(), self.data.is_some(), self.thumbs.is_some(), self.notices.ear().is_some(), self.notices.bus().is_some()];
        let which = (0..there.len()).filter(|&i| there[i]).nth(index);
        match which {
            Some(0) => match self.desk.as_mut().and_then(Desk::take) {
                Some(v) => v.into_iter().for_each(|e| self.event(cx, e)),
                None => cx.quit(),
            },
            Some(1) => {
                let v = self.data.as_ref().map(Data::take).unwrap_or_default();
                v.into_iter().for_each(|n| self.news(n));
            }
            Some(2) => {
                if self.thumbs.as_mut().is_some_and(Thumbs::take) && self.drag.is_none() {
                    self.refresh_pictures();
                }
            }
            Some(_) => {
                let v = self.notices.take();
                v.into_iter().for_each(|c| self.came(cx, c));
            }
            None => {}
        }
        if let Some(id) = self.line {
            cx.mark(id);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Home>) {
        self.thread.still = theme::current().flag("style.reduced_motion");
        self.programs.forget();
        self.thread.redraw();
        cx.mark_all();
    }
}

impl Home {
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
