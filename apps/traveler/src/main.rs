//! lite-traveler: a map to search, plan routes on and drive with, trips with
//! their recorded track, and travel tools for the assistant (LiteAura's
//! `traveler` plugin with the travel services of its server).
//!
//! The map is OpenFreeMap's vector tiles drawn on the CPU by a worker
//! ([`map`], [`render`]) into one picture that the window moves about
//! (`lite_ui::mapview`). Places, addresses and routes are asked for on another
//! worker ([`net`]); positions come from gpsd on a thread of its own
//! (`lite_traveler_core::gps`). An idle window sleeps.
//!
//! Commands (also the messages a running window takes):
//!
//! | Command | Does |
//! |---|---|
//! | (none), `show` | the window |
//! | `place LAT LON [NAME]` | that place, marked and with its card |
//! | `directions LAT LON PROFILE [NAME]` | the routes there from your position |
//! | `navigate LAT LON PROFILE [NAME]` | turn-by-turn guidance there, at once |
//! | `trip ID`, `card ID` | a trip with its track, a saved plan or guide |
//! | `refresh` | read trips and cards again |

mod fmt;
mod input;
mod map;
mod mcp;
mod net;
mod panel;
mod render;
mod state;
mod view;
mod widget;

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_traveler_core::cards::Artifact;
use lite_traveler_core::gps::{self, Event, Gpsd};
use lite_traveler_core::guide::{self, Destination, Puck, Session};
use lite_traveler_core::osm::smooth::{Raw, Smoother};
use lite_traveler_core::osm::{haversine_km, Avoid, DirectionsRequest, DirectionsRoute, Units};
use lite_traveler_core::store::{self, Trip};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::autocomplete::Autocomplete;
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::clipboard::Clipboard;
use lite_ui::column::Column;
use lite_ui::dialog::{Confirm, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::field::TextField;
use lite_ui::mapview::{Camera, MapView, Wanted};
use lite_ui::menu::ContextMenu;
use lite_ui::panes::PaneStack;
use lite_ui::tiny_skia::Color;
use lite_ui::pinned::{TagGroup, Pinned, Tag};
use lite_ui::top::Top;
use lite_ui::{i18n, theme, Canvas, Key, Text, R};

use map::{Ask, MapWorker};
use net::{Done, For, Job, Net};
use render::{Line, Look};
use state::{Place, Settings, Source, PROFILES};

pub const APP: &str = "lite-traveler";
/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";
/// A point is stored this often while a trip records.
const STORE_EVERY: Duration = Duration::from_secs(30);
/// A fix older than this is no longer where you are.
const FIX_OLD: Duration = Duration::from_secs(30);
/// Guidance ends by itself this long after the arrival.
const ARRIVED_FOR: Duration = Duration::from_secs(15);
/// A wheel or a pinch has ended when nothing came for this long.
const SETTLE: Duration = Duration::from_millis(90);

pub fn t(key: &str) -> &'static str {
    i18n::tn("plugin.traveler", key)
}

/// The nearby categories: key, OSM tag, icon.
pub const CATEGORIES: [(&str, &str, &str); 10] = [
    ("restaurant", "restaurant", "artifacts/food"),
    ("cafe", "cafe", "artifacts/food"),
    ("bar", "bar", "artifacts/nightlife"),
    ("hotel", "tourism=hotel", "ui/home"),
    ("museum", "tourism=museum", "insights/place-museum"),
    ("sights", "tourism=attraction", "artifacts/monument"),
    ("fuel", "fuel", "ui/car"),
    ("parking", "parking", "ui/car"),
    ("pharmacy", "pharmacy", "ui/plus"),
    ("supermarket", "shop=supermarket", "ui/archive"),
];

fn category_tag(i: usize) -> Tag {
    let (key, _, icon) = CATEGORIES[i];
    Tag::new(format!("near:{key}"), t(&format!("category.{key}")), icon)
}

/// The menu of the tags button.
pub fn tag_groups() -> Vec<TagGroup> {
    vec![TagGroup::new(t("explore.nearby"), (0..CATEGORIES.len()).map(category_tag).collect())]
}

pub mod icons {
    use lite_ui::icon;
    use lite_ui::tiny_skia::Color;
    use lite_ui::Canvas;

    macro_rules! named {
        ($($f:ident = $n:literal),* $(,)?) => {
            $(pub fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) { icon::draw(cv, $n, x, y, s, c); })*
        };
    }
    named!(
        car = "ui/car", bike = "ui/bike", walk = "ui/walk", plus = "ui/plus",
        compass = "ui/compass", route = "ui/route", flag = "ui/flag", star = "ui/star", layers = "ui/layers", settings = "ui/settings",
        volume = "ui/volume", close = "ui/close", start = "ui/location-arrow", record = "ui/record", stop = "ui/stop", pin = "ui/pin",
        search = "ui/search", warning = "ui/warning", trash = "ui/trash",
    );
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Section(u8),
    Search,
    SearchClear,
    /// The magnifier of a narrow window.
    SearchOpen,
    /// The categories, from the top.
    Tags,
    Style,
    Settings,
    Voice,
    Overview,
    End,
    More,
    MoreRow(u8),
    Back,
    // The panel.
    /// The categories, about the place shown.
    Nearby,
    /// What a route avoids.
    Avoid,
    Result(u16),
    Recent(u16),
    Saved(u16),
    Unsave(u16),
    Here,
    Directions,
    Go,
    Star,
    Copy,
    ClosePlace,
    Profile(u8),
    From,
    To,
    Swap,
    Route(u8),
    GoRoute,
    NewTrip,
    Trip(u16),
    EndTrip,
    StartTrip,
    Card(u16),
    DropCard,
    Origin(u8),
    UseCenter,
    ClearManual,
    MapStyle(u8),
    Unit(u8),
    VoiceRow,
    // Over the map.
    Map,
    North,
    Locate,
    ZoomIn,
    ZoomOut,
    Recenter,
    Peek,
    PeekGo,
    Edge,
    DlgOk,
    DlgCancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Map,
    Panel,
}

/// What the panel shows over its section.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    None,
    Settings,
    Trip(Trip),
    Card(Box<Artifact>),
}

/// The results of a search or a category.
#[derive(Default)]
pub struct Results {
    pub title: String,
    pub items: Vec<Place>,
    pub loading: bool,
    pub failed: bool,
    ticket: u64,
}

#[derive(Default)]
pub struct Plan {
    /// `None`: your position.
    pub from: Option<Place>,
    pub to: Option<Place>,
    pub routes: Vec<DirectionsRoute>,
    pub selected: usize,
    pub loading: bool,
    /// An i18n key.
    pub error: Option<&'static str>,
    lang: String,
    ticket: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GpsState {
    Off,
    Searching,
    Live,
    Manual,
    Unavailable,
}

pub struct Nav {
    pub session: Session,
    pub follow: bool,
    pub arrived: Option<(Instant, chrono::DateTime<chrono::Local>)>,
    ticket: u64,
}

pub enum Ask2 {
    EndTrip(Trip),
    DropCard(String),
}

/// What the pointer holds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hold {
    None,
    /// The map: where it was pressed, the last place, whether it moved.
    Map { from: (f32, f32), last: (f32, f32), at: Instant, moved: bool },
    Edge,
}

pub struct Traveler {
    pub win: Option<Id>,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub set: Settings,
    db: Db,

    pub view: MapView,
    worker: MapWorker,
    asked: Option<(Wanted, f32)>,
    /// Pictures wait for this while the zoom still changes.
    settle: Instant,
    retry: Option<Instant>,
    lines: Arc<Vec<Line>>,

    net: Net,
    gpsd: Option<Gpsd>,
    gps_rx: Receiver<Event>,
    gps_tx: std::sync::mpsc::Sender<Event>,
    gps_wake: UnixStream,
    gps_tell: Arc<UnixStream>,
    pub gps: GpsState,
    clock: Instant,
    smoother: Smoother,
    /// The last live report and when it came.
    fix: Option<(gps::Fix, Instant)>,
    pub puck: Option<Puck>,
    pub accuracy: Option<f64>,
    stored: Option<Instant>,

    pub page: Page,
    pub place: Option<Place>,
    pub results: Option<Results>,
    pub category: Option<usize>,
    /// The name of where you are, for this ~100 m cell.
    here: Option<((i64, i64), Option<String>)>,
    pub plan: Plan,
    /// The answer being waited for starts the guidance.
    go_when_planned: bool,
    pub nav: Option<Nav>,
    pub trips: Vec<Trip>,
    pub cards: Vec<Artifact>,
    track: Option<Arc<Vec<[f64; 2]>>>,
    pub stats: serde_json::Value,

    pub panes: PaneStack<Pane>,
    pub strip: Top<Hit>,
    pub col: Column<Hit>,
    /// The categories behind the button beside the search, and the ones the
    /// user pinned.
    pub tags: Pinned,
    /// Where the panel and the map start: under the bar, and in a narrow
    /// window under the line of tags.
    pub top: f32,
    pub search_r: Option<R>,
    pub search_open: bool,
    pub panel_r: R,
    pub map_r: R,
    pub hits: Vec<(R, Hit)>,
    pub search: TextField,
    pub from: TextField,
    pub to: TextField,
    /// The field with the keyboard.
    pub focus: Option<Hit>,
    pub ac: Autocomplete,
    ac_items: Vec<Place>,
    /// The first suggestion is the search itself.
    ac_search: bool,
    fill_ticket: u64,
    pub fx: Fades<Hit>,
    fx_running: bool,
    hold: Hold,
    last_click: Option<(Instant, f32, f32)>,
    pub menu: Option<ContextMenu>,
    menu_at: (f64, f64),
    pub prompt: Option<Prompt>,
    pub confirm: Option<(Confirm, Ask2)>,
    pub toast: Toast,
    clip: Option<Clipboard>,
}

/// The map worker gives way to everything else.
pub fn nice() {
    // SAFETY: plain syscalls on this thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid as _, 5);
    }
}

/// `[west, south, east, north]` of some points.
pub fn bounds(points: impl IntoIterator<Item = [f64; 2]>) -> Option<[f64; 4]> {
    let b = points.into_iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
    (b[0] <= b[2]).then_some(b)
}

impl Traveler {
    // ---------- the map ----------

    pub fn look(&self) -> Look {
        match self.set.style {
            1 => Look::Light,
            2 => Look::Dark,
            3 => Look::Color,
            _ if lite_ui::icon::is_dark(theme::current().color("palette.panel")) => Look::Dark,
            _ => Look::Light,
        }
    }

    /// The colour of routes: the accent, or the usual blue when the accent is
    /// so grey that a route would look like a road.
    pub fn route_ink(&self) -> Color {
        let a = theme::current().color("palette.accent");
        let (lo, hi) = (a.red().min(a.green()).min(a.blue()), a.red().max(a.green()).max(a.blue()));
        if hi - lo >= 0.16 {
            a
        } else if self.look() == Look::Dark {
            Color::from_rgba8(76, 141, 255, 255)
        } else {
            Color::from_rgba8(26, 115, 232, 255)
        }
    }

    /// Works out the lines on the map again and asks for a picture with them.
    pub fn redraw_map(&mut self, cx: &mut Cx<Self>) {
        let dark = self.look() == Look::Dark;
        let casing = if dark { Color::from_rgba8(10, 12, 16, 255) } else { Color::WHITE };
        let ink = self.route_ink();
        let line = |r: &DirectionsRoute, color, width| Line { points: Arc::new(r.geometry.clone()), color, width, casing: Some(casing) };
        let mut lines = Vec::new();
        if let Some(n) = &self.nav {
            lines.push(line(n.session.route(), ink, 7.0));
        } else if self.set.section == 1 {
            let grey = if dark { Color::from_rgba8(107, 116, 131, 255) } else { Color::from_rgba8(154, 163, 178, 255) };
            for (_, r) in self.plan.routes.iter().enumerate().filter(|(i, _)| *i != self.plan.selected) {
                lines.push(line(r, grey, 5.0));
            }
            if let Some(r) = self.plan.routes.get(self.plan.selected) {
                lines.push(line(r, ink, 6.0));
            }
        } else if let Some(t) = &self.track {
            lines.push(Line { points: t.clone(), color: Color::from_rgba8(168, 85, 247, 255), width: 5.0, casing: Some(casing) });
        } else if let Page::Card(c) = &self.page {
            if c.geometry.len() > 1 {
                let points = c.geometry.iter().map(|p| [p[1], p[0]]).collect();
                lines.push(Line { points: Arc::new(points), color: ink, width: 6.0, casing: Some(casing) });
            }
        }
        if lines != *self.lines {
            self.lines = Arc::new(lines);
            self.view.stale();
            self.asked = None;
        }
        self.mark(cx, self.map_r);
    }

    /// The map's look changed.
    pub fn restyle(&mut self, cx: &mut Cx<Self>) {
        self.view.stale();
        self.asked = None;
        self.redraw_map(cx);
    }

    fn ask_picture(&mut self, now: Instant) {
        if now < self.settle || self.win.is_none() {
            return;
        }
        let Some(want) = self.view.wants() else { return };
        let scale = lite_ui::canvas::paint_scale();
        if self.asked == Some((want, scale)) {
            return;
        }
        self.asked = Some((want, scale));
        self.worker.ask(Ask { want, scale, look: self.look(), lang: i18n::language().into(), lines: self.lines.clone() });
    }

    pub fn fly(&mut self, cx: &mut Cx<Self>, lon: f64, lat: f64, zoom: f64) {
        self.view.go(Camera::at(lon, lat, zoom), true);
        self.mark(cx, self.map_r);
    }

    pub fn fit(&mut self, cx: &mut Cx<Self>, b: Option<[f64; 4]>) {
        let Some(b) = b else { return };
        let c = self.view.fitting(b, (self.map_r.3 * 0.12).clamp(36.0, 90.0));
        self.view.go(c, true);
        self.mark(cx, self.map_r);
    }

    fn fit_route(&mut self, cx: &mut Cx<Self>) {
        let b = self.nav.as_ref().map(|n| n.session.route()).or(self.plan.routes.get(self.plan.selected)).map(|r| r.bbox);
        self.fit(cx, b);
    }

    // ---------- the position ----------

    /// Whether gpsd is one of the sources in use.
    fn wants_gpsd(&self) -> bool {
        self.set.source != Source::Manual
    }

    pub fn start_gps(&mut self, cx: &mut Cx<Self>) {
        if !self.wants_gpsd() {
            self.gpsd = None;
            self.fix = None;
        } else if self.gpsd.is_none() {
            let (tx, tell) = (self.gps_tx.clone(), self.gps_tell.clone());
            self.gpsd = Some(Gpsd::start(move |e| {
                let _ = tx.send(e);
                let mut t = &*tell;
                let _ = t.write_all(b"1");
            }));
            self.gps = GpsState::Searching;
        }
        self.settle_gps(cx);
    }

    /// With no live fix: the hand-set place, or say why not.
    fn settle_gps(&mut self, cx: &mut Cx<Self>) {
        if self.fix.is_some() {
            return;
        }
        self.accuracy = None;
        match (&self.set.manual, self.set.source) {
            (Some(p), Source::Auto | Source::Manual) => {
                self.puck = Some(Puck { lat: p.lat, lon: p.lon, heading: None, speed: 0.0, still: true });
                self.gps = GpsState::Manual;
            }
            _ => {
                self.puck = None;
                self.gps = if self.gpsd.is_some() && self.gps == GpsState::Searching { GpsState::Searching } else { GpsState::Unavailable };
            }
        }
        self.position_moved(cx);
    }

    /// Where you are now, for a route.
    pub fn my_position(&self) -> Option<Place> {
        self.puck.map(|p| Place { lat: p.lat, lon: p.lon, name: t("dir.myPosition").into(), address: String::new() })
    }

    fn gps_event(&mut self, cx: &mut Cx<Self>, e: Event) {
        match e {
            Event::Fix(f) => {
                let first = self.fix.is_none();
                self.fix = Some((f, Instant::now()));
                self.gps = GpsState::Live;
                self.accuracy = f.accuracy;
                self.set.last = Some((f.lat, f.lon));
                let s = self.smoother.update(Raw { lat: f.lat, lon: f.lon, accuracy: f.accuracy, speed: f.speed, heading: f.heading, t: self.clock.elapsed().as_secs_f64() });
                self.record(&f);
                if self.nav.is_some() {
                    return self.navigate_on(cx, &s, f.accuracy);
                }
                self.puck = Some(guide::free_puck(&s));
                if first {
                    // The tools read where you are from the settings.
                    self.set.save();
                    if self.place.is_none() && self.plan.routes.is_empty() && self.results.is_none() && self.page == Page::None {
                        self.view.go(Camera::at(s.lon, s.lat, self.view.camera().zoom.max(14.0)), false);
                    }
                }
                if self.plan.to.is_some() && self.plan.from.is_none() && self.plan.routes.is_empty() && !self.plan.loading && self.set.section == 1 {
                    self.compute_routes(cx);
                }
                self.position_moved(cx);
            }
            Event::NoFix | Event::Offline => {
                self.fix = None;
                self.gps = if e == Event::NoFix { GpsState::Searching } else { GpsState::Unavailable };
                if self.nav.is_none() {
                    self.settle_gps(cx);
                }
            }
        }
    }

    fn position_moved(&mut self, cx: &mut Cx<Self>) {
        self.mark(cx, self.map_r);
        if self.set.section == 0 && self.place.is_none() && self.results.is_none() && self.page == Page::None && self.nav.is_none() {
            self.relayout(cx);
        } else if self.page == Page::Settings {
            self.relayout(cx);
        }
    }

    /// Stores a point of the active trip.
    fn record(&mut self, f: &gps::Fix) {
        if self.stored.is_some_and(|t| t.elapsed() < STORE_EVERY) {
            return;
        }
        let Some(trip) = self.trips.iter().find(|t| t.status == "active") else { return };
        let p = store::Point { lat: f.lat, lon: f.lon, altitude: f.altitude, speed: f.speed, heading: f.heading, accuracy: f.accuracy };
        match store::add_location(&self.db, USER, Some(&trip.id), &p, "gps") {
            Ok(_) => {
                self.stored = Some(Instant::now());
                notify_widgets();
            }
            Err(e) => eprintln!("{APP}: {e}"),
        }
    }

    /// The name of where you are, asked once per ~100 m.
    pub fn here_name(&mut self) -> Option<String> {
        let p = self.puck?;
        let cell = ((p.lat * 1000.0).round() as i64, (p.lon * 1000.0).round() as i64);
        if self.here.as_ref().is_none_or(|h| h.0 != cell) {
            let known = self.set.manual.as_ref().filter(|m| self.gps == GpsState::Manual && !m.name.is_empty()).map(|m| m.name.clone());
            if known.is_none() {
                self.net.send(Job::Reverse(For::Here, p.lat, p.lon));
            }
            self.here = Some((cell, known));
        }
        self.here.as_ref().and_then(|h| h.1.clone())
    }

    /// "1.2 km" from where you are.
    pub fn away(&self, p: &Place) -> String {
        self.puck.map(|me| fmt::distance(haversine_km(me.lat, me.lon, p.lat, p.lon) * 1000.0, self.set.miles())).unwrap_or_default()
    }

    // ---------- places ----------

    pub fn show_place(&mut self, cx: &mut Cx<Self>, p: Place, fly: bool) {
        self.set.remember(&p);
        self.page = Page::None;
        self.track = None;
        if self.nav.is_none() {
            self.set.section = 0;
        }
        self.set.save();
        self.place = Some(p.clone());
        self.col.scroll.reset();
        self.redraw_map(cx);
        if fly {
            let z = self.view.camera().zoom.max(15.0);
            self.fly(cx, p.lon, p.lat, z);
        }
        self.relayout(cx);
    }

    pub fn show_near(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(&(key, kind, _)) = CATEGORIES.get(i) else { return };
        // About a place, else about what the map shows.
        let (lon, lat) = match &self.place {
            Some(p) => (p.lon, p.lat),
            None => self.view.camera().center(),
        };
        if self.place.is_some() {
            self.fly(cx, lon, lat, 15.0);
        }
        self.place = None;
        self.category = Some(i);
        let ticket = self.net.send(Job::Near(kind, lat, lon));
        self.results = Some(Results { title: t(&format!("category.{key}")).into(), loading: true, ticket, ..Results::default() });
        self.col.scroll.reset();
        self.relayout(cx);
        self.mark(cx, self.map_r);
    }

    /// The tag in use: the category shown, or a search kept as a tag.
    pub fn active_tags(&self) -> Vec<Tag> {
        if let Some(i) = self.category {
            return vec![category_tag(i)];
        }
        let t = self.results.as_ref().map(|r| Tag::saved(&r.title));
        t.filter(|t| self.tags.pins.has(&t.id)).into_iter().collect()
    }

    pub fn use_tag(&mut self, cx: &mut Cx<Self>, tag: &Tag) {
        if let Some(q) = tag.text() {
            self.place = None;
            self.search.set(q);
            self.run_search(cx, q);
        } else if let Some(i) = tag.id.strip_prefix("near:").and_then(|k| CATEGORIES.iter().position(|c| c.0 == k)) {
            let place = self.place.clone();
            self.section(cx, 0);
            self.place = place;
            self.search.set("");
            self.show_near(cx, i);
            self.panes.show(Pane::Panel);
            self.relayout(cx);
        }
    }

    pub fn run_search(&mut self, cx: &mut Cx<Self>, q: &str) {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.section(cx, 0);
        self.category = None;
        let ticket = self.net.send(Job::Search(q.clone(), 12));
        self.results = Some(Results { title: q, loading: true, ticket, ..Results::default() });
        self.panes.show(Pane::Panel);
        self.relayout(cx);
    }

    // ---------- directions ----------

    pub fn open_directions(&mut self, cx: &mut Cx<Self>, to: Place, from: Option<Place>) {
        self.plan.from = from;
        self.plan.to = Some(to);
        self.place = None;
        self.section(cx, 1);
        self.panes.show(Pane::Panel);
        self.compute_routes(cx);
    }

    fn avoid(&self) -> Avoid {
        Avoid { tolls: self.set.avoid_tolls, highways: self.set.avoid_highways, ferries: self.set.avoid_ferries }
    }

    fn units(&self) -> Units {
        if self.set.miles() { Units::Miles } else { Units::Kilometers }
    }

    pub fn compute_routes(&mut self, cx: &mut Cx<Self>) {
        self.from.set(self.plan.from.as_ref().map_or("", |p| &p.name));
        self.to.set(self.plan.to.as_ref().map_or("", |p| &p.name));
        self.plan.routes.clear();
        self.plan.selected = 0;
        self.plan.error = None;
        self.plan.loading = false;
        self.plan.ticket = 0;
        let from = self.plan.from.clone().or_else(|| self.my_position());
        match (&self.plan.to, from) {
            (Some(to), Some(from)) => {
                let mut r = DirectionsRequest::new((from.lat, from.lon), (to.lat, to.lon), PROFILES[self.set.profile]);
                r.lang = i18n::language().into();
                r.alternatives = 2;
                r.avoid = self.avoid();
                r.units = self.units();
                self.plan.loading = true;
                self.plan.ticket = self.net.send(Job::Route(r));
            }
            (Some(_), None) => self.plan.error = Some("dir.noPosition"),
            _ => {}
        }
        self.redraw_map(cx);
        self.relayout(cx);
    }

    // ---------- navigation ----------

    /// Guidance along a planned route, or to a place by the fastest one.
    pub fn start_navigation(&mut self, cx: &mut Cx<Self>, to: Place) {
        let route = self.plan.routes.get(self.plan.selected).filter(|_| self.set.section == 1).cloned();
        match route {
            Some(r) => self.enter_navigation(cx, r, to),
            None if self.puck.is_none() => self.say_toast(cx, t("nav.noPosition"), true),
            None => {
                // Planned first; the answer starts it (`go`).
                self.open_directions(cx, to, None);
                self.go_when_planned = true;
            }
        }
    }

    fn enter_navigation(&mut self, cx: &mut Cx<Self>, route: DirectionsRoute, to: Place) {
        let to = Destination { lat: to.lat, lon: to.lon, name: to.name };
        let lang = if self.plan.lang.is_empty() { i18n::language().to_string() } else { self.plan.lang.clone() };
        let session = Session::new(route, to, PROFILES[self.set.profile], &lang, self.avoid(), self.units());
        self.nav = Some(Nav { session, follow: true, arrived: None, ticket: 0 });
        self.place = None;
        self.page = Page::None;
        self.blur();
        self.panes.reset();
        self.col.scroll.reset();
        if let Some(g) = &self.gpsd {
            g.set_fast(true);
        }
        self.redraw_map(cx);
        self.relayout(cx);
        // From where you are now; without a live fix, the route as a whole.
        match (self.smoother.last(), self.fix) {
            (Some(s), Some((f, _))) => self.navigate_on(cx, &s, f.accuracy),
            _ => self.fit_route(cx),
        }
    }

    pub fn end_navigation(&mut self, cx: &mut Cx<Self>) {
        if self.nav.take().is_none() {
            return;
        }
        if let Some(g) = &self.gpsd {
            g.set_fast(false);
        }
        lite_voice::client::stop();
        let c = Camera { bearing: 0.0, ..self.view.camera() };
        self.view.go(c, false);
        self.redraw_map(cx);
        self.fit_route(cx);
        self.relayout(cx);
        if self.win.is_none() {
            self.leave_if_idle(cx);
        }
    }

    /// A steadied position while navigating.
    fn navigate_on(&mut self, cx: &mut Cx<Self>, s: &lite_traveler_core::osm::smooth::Steady, accuracy: Option<f64>) {
        let Some(n) = &mut self.nav else { return };
        let step = n.session.progress.as_ref().map(|p| p.step_index);
        let (puck, reroute) = n.session.update(s, accuracy, Instant::now());
        if let Some(r) = reroute {
            n.ticket = self.net.send(Job::Reroute(r));
        }
        if n.session.arrived() && n.arrived.is_none() {
            n.arrived = Some((Instant::now(), chrono::Local::now()));
        }
        let speech = n.session.take_speech();
        let changed = n.session.progress.as_ref().map(|p| p.step_index) != step;
        self.puck = Some(puck);
        if let Some(line) = speech.filter(|_| self.set.voice && lite_voice::client::installed()) {
            lite_voice::client::speak(APP, &line);
        }
        self.follow();
        if changed {
            self.relayout(cx);
        }
        self.mark(cx, self.map_r);
    }

    /// Turns and moves the map with the traveller.
    fn follow(&mut self) {
        let (Some(n), Some(p)) = (&self.nav, self.puck) else { return };
        if !n.follow {
            return;
        }
        let zoom = if p.speed > 20.0 { 15.5 } else { 17.0 };
        // In steps of 5 degrees: each new bearing is a new picture.
        let cur = self.view.camera();
        let bearing = p.heading.map_or(cur.bearing, |h| {
            let turn = (h - cur.bearing + 540.0).rem_euclid(360.0) - 180.0;
            if turn.abs() < 5.0 { cur.bearing } else { (h / 5.0).round() * 5.0 }
        });
        // The traveller low in the view: what comes matters more.
        let at = Camera { bearing, ..Camera::at(p.lon, p.lat, zoom) };
        let (x, y) = at.from_offset(0.0, -(self.map_r.3 as f64) * 0.22);
        let to = Camera { x, y, ..at };
        // On a slow machine the map steps once a second instead of gliding.
        self.view.go(to, !lite_ui::machine::is_slow() && bearing == cur.bearing);
    }

    pub fn set_follow(&mut self, cx: &mut Cx<Self>, on: bool) {
        if let Some(n) = &mut self.nav {
            n.follow = on;
            self.follow();
            self.mark(cx, self.map_r);
        }
    }

    // ---------- trips and cards ----------

    fn load(&mut self) {
        match store::trips(&self.db, USER) {
            Ok(v) => self.trips = v,
            Err(e) => eprintln!("{APP}: {e}"),
        }
        self.cards = store::cards(&self.db, USER).unwrap_or_default();
    }

    pub fn open_trip(&mut self, cx: &mut Cx<Self>, trip: Trip) {
        let points = store::track(&self.db, &trip.id).unwrap_or_default();
        self.stats = store::trip_stats(&trip, &points, chrono::Utc::now().naive_utc());
        let track: Vec<[f64; 2]> = points.iter().map(|p| [p.longitude, p.latitude]).collect();
        let b = bounds(track.iter().copied()).filter(|_| track.len() > 1);
        self.track = Some(Arc::new(track));
        self.set.section = 2;
        self.place = None;
        self.page = Page::Trip(trip);
        self.panes.show(Pane::Panel);
        self.col.scroll.reset();
        self.redraw_map(cx);
        self.fit(cx, b);
        self.relayout(cx);
    }

    /// Creates a trip and starts recording it.
    pub fn new_trip(&mut self, cx: &mut Cx<Self>, name: &str) {
        let r = store::create_trip(&self.db, USER, name, None).and_then(|t| match store::active_trip(&self.db, USER)? {
            // One records already: the new one waits, planned.
            Some(_) => Ok((t, false)),
            None => Ok((store::start_trip(&self.db, USER, &t.id)?, true)),
        });
        match r {
            Ok((_, true)) => self.say_toast(cx, t("trip.started"), false),
            Ok(_) => {}
            Err(e) => {
                eprintln!("{APP}: {e}");
                self.say_toast(cx, t("trip.failed"), true);
            }
        }
        self.stored = None;
        self.load();
        notify_widgets();
        self.relayout(cx);
    }

    pub fn change_trip(&mut self, cx: &mut Cx<Self>, id: &str, start: bool) {
        let r = if start { store::start_trip(&self.db, USER, id) } else { store::end_trip(&self.db, USER, id) };
        self.load();
        notify_widgets();
        match r {
            Ok(trip) => {
                self.stored = None;
                if !start {
                    self.write_diary();
                }
                if matches!(self.page, Page::Trip(_)) {
                    return self.open_trip(cx, trip);
                }
            }
            Err(e) => {
                eprintln!("{APP}: {e}");
                self.say_toast(cx, t("trip.failed"), true);
            }
        }
        self.relayout(cx);
    }

    /// The day's diary at the end of a trip, off the UI thread: each stop's
    /// name is asked from the network.
    fn write_diary(&self) {
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        std::thread::spawn(move || {
            if mcp::write_diary(&today, None).is_ok() {
                notify_widgets();
            }
        });
    }

    pub fn open_card(&mut self, cx: &mut Cx<Self>, a: Artifact) {
        self.set.section = 3;
        self.place = None;
        self.track = None;
        let at = a.coordinates.clone();
        let b = bounds(a.geometry.iter().map(|p| [p[1], p[0]])).filter(|_| a.geometry.len() > 1);
        self.page = Page::Card(Box::new(a));
        self.panes.show(Pane::Panel);
        self.col.scroll.reset();
        self.redraw_map(cx);
        match (b, at) {
            (Some(b), _) => self.fit(cx, Some(b)),
            (None, Some(c)) => self.fly(cx, c.lon, c.lat, 13.0),
            _ => {}
        }
        self.relayout(cx);
    }

    // ---------- the window ----------

    pub fn section(&mut self, cx: &mut Cx<Self>, i: usize) {
        self.set.section = i;
        self.set.save();
        self.page = Page::None;
        self.track = None;
        self.place = None;
        self.blur();
        self.col.scroll.reset();
        if i == 2 || i == 3 {
            self.load();
        }
        self.redraw_map(cx);
        if i == 1 {
            self.from.set(self.plan.from.as_ref().map_or("", |p| &p.name));
            self.to.set(self.plan.to.as_ref().map_or("", |p| &p.name));
            self.fit_route(cx);
        }
        self.relayout(cx);
    }

    pub fn say_toast(&mut self, cx: &mut Cx<Self>, msg: &str, error: bool) {
        self.toast.show(msg.to_string(), error);
        self.mark_all(cx);
    }

    pub fn mark(&self, cx: &mut Cx<Self>, r: R) {
        if let Some(w) = self.win {
            cx.mark_area(w, r);
        }
    }

    /// The panel scrolled, or is on its way: its pixels move.
    pub fn mark_panel(&self, cx: &mut Cx<Self>) {
        if let Some(w) = self.win {
            cx.mark_scroll(w, self.col.view(), &self.col.scroll);
        }
    }

    pub fn mark_all(&self, cx: &mut Cx<Self>) {
        if let Some(w) = self.win {
            cx.mark(w);
        }
    }

    fn open_window(&mut self, cx: &mut Cx<Self>) {
        if self.win.is_none() {
            let win = cx.open_window(window_spec());
            cx.set_window_controls(win, Some(lite_ui::top::CY));
            cx.set_tint(win, Some(view::OWN));
            self.win = Some(win);
            (self.w, self.h) = (0.0, 0.0);
        }
    }

    /// Whether positions are still worth taking with the window closed.
    fn recording(&self) -> bool {
        self.gpsd.is_some() && self.trips.iter().any(|t| t.status == "active")
    }

    fn leave_if_idle(&mut self, cx: &mut Cx<Self>) {
        if self.win.is_none() && !self.recording() {
            cx.quit();
        }
    }

    fn remember_view(&mut self) {
        let c = self.view.camera();
        let (lon, lat) = c.center();
        self.set.view = Some((lon, lat, c.zoom));
        self.set.save();
    }

    pub fn command(&mut self, cx: &mut Cx<Self>, line: &str) {
        let line = line.trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        if cmd == "refresh" {
            self.load();
            if let Page::Trip(t) = &self.page {
                let id = t.id.clone();
                if let Some(t) = self.trips.iter().find(|t| t.id == id).cloned() {
                    self.open_trip(cx, t);
                }
            }
            self.relayout(cx);
            return self.leave_if_idle(cx);
        }
        if cmd == "pins" {
            self.tags.reload();
            return self.relayout(cx);
        }
        if cmd == "voice" || cmd == "background" {
            return;
        }
        self.open_window(cx);
        let spot = |s: &str, words: usize| -> Option<(Place, usize)> {
            let mut it = s.splitn(2 + words + 1, ' ');
            let (lat, lon) = (it.next()?.parse::<f64>().ok()?, it.next()?.parse::<f64>().ok()?);
            if !(lat.abs() <= 90.0 && lon.abs() <= 180.0) {
                return None;
            }
            let profile = if words > 0 { PROFILES.iter().position(|p| Some(*p) == it.next()).unwrap_or(0) } else { 0 };
            let name = it.next().unwrap_or("").trim();
            Some((if name.is_empty() { Place::at(lat, lon) } else { Place { lat, lon, name: name.into(), address: String::new() } }, profile))
        };
        match cmd {
            "place" => {
                if let Some((p, _)) = spot(rest, 0) {
                    self.show_place(cx, p, true);
                    self.panes.show(Pane::Panel);
                }
            }
            "directions" | "navigate" => {
                if let Some((p, profile)) = spot(rest, 1) {
                    self.set.profile = profile;
                    self.end_navigation(cx);
                    self.plan.routes.clear();
                    if cmd == "navigate" {
                        self.start_navigation(cx, p);
                    } else {
                        self.open_directions(cx, p, None);
                    }
                }
            }
            "trip" => {
                self.load();
                if let Some(t) = self.trips.iter().find(|t| t.id == rest).cloned() {
                    self.open_trip(cx, t);
                }
            }
            "card" => {
                self.load();
                if let Some(a) = self.cards.iter().find(|a| a.id == rest).cloned() {
                    self.open_card(cx, a);
                }
            }
            _ => {}
        }
        self.relayout(cx);
    }

    fn answer(&mut self, cx: &mut Cx<Self>, ticket: u64, d: Done) {
        match d {
            Done::Search(r) | Done::Near(r) => {
                let Some(res) = self.results.as_mut().filter(|x| x.ticket == ticket) else { return };
                res.loading = false;
                res.failed = r.is_err();
                res.items = r.unwrap_or_default();
                let points: Vec<[f64; 2]> = res.items.iter().map(|p| [p.lon, p.lat]).collect();
                if self.category.is_none() {
                    match points.len() {
                        0 => {}
                        1 => self.fly(cx, points[0][0], points[0][1], 15.0),
                        _ => self.fit(cx, bounds(points)),
                    }
                }
                self.mark(cx, self.map_r);
                self.relayout(cx);
            }
            Done::Fill(f, r) => {
                if self.fill_ticket != ticket {
                    return;
                }
                match r {
                    Err(()) => self.say_toast(cx, t("search.failed"), true),
                    Ok(v) if v.is_empty() => self.say_toast(cx, t("search.none"), true),
                    Ok(v) => self.offer(cx, if f == For::From { Hit::From } else { Hit::To }, v, None),
                }
            }
            Done::Reverse(f, p) => match f {
                For::Show if self.nav.is_none() => self.show_place(cx, p, false),
                For::Show => {}
                For::Here => {
                    if let Some(h) = &mut self.here {
                        h.1 = Some(p.name);
                    }
                    if self.set.section == 0 && self.nav.is_none() {
                        self.relayout(cx);
                    }
                }
                For::From | For::To => {
                    if f == For::From {
                        self.plan.from = Some(p);
                    } else {
                        self.plan.to = Some(p);
                    }
                    if self.set.section != 1 {
                        self.section(cx, 1);
                    }
                    self.compute_routes(cx);
                }
                For::Manual => {
                    self.set.manual = Some(p);
                    self.set.save();
                    self.here = None;
                    self.settle_gps(cx);
                    self.relayout(cx);
                }
            },
            Done::Route(r) => {
                if self.plan.ticket != ticket {
                    return;
                }
                self.plan.loading = false;
                match r {
                    Ok(d) => {
                        self.plan.error = d.routes.is_empty().then_some("dir.noRoute");
                        self.plan.lang = d.instructions_lang;
                        self.plan.routes = d.routes;
                    }
                    Err(()) => self.plan.error = Some("dir.failed"),
                }
                if std::mem::take(&mut self.go_when_planned) {
                    match (self.plan.routes.first().cloned(), self.plan.to.clone()) {
                        (Some(r), Some(to)) => return self.enter_navigation(cx, r, to),
                        _ => self.say_toast(cx, t("nav.failed"), true),
                    }
                }
                self.redraw_map(cx);
                self.fit_route(cx);
                self.relayout(cx);
            }
            Done::Reroute(r) => {
                let Some(n) = self.nav.as_mut().filter(|n| n.ticket == ticket) else { return };
                if let Some(route) = r.and_then(|d| d.routes.into_iter().next()) {
                    n.session.rerouted(route);
                    let line = n.session.take_speech();
                    if let Some(line) = line.filter(|_| self.set.voice && lite_voice::client::installed()) {
                        lite_voice::client::speak(APP, &line);
                    }
                    self.redraw_map(cx);
                    self.relayout(cx);
                }
            }
        }
    }
}

/// Widgets read their data again.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn window_spec() -> WindowSpec {
    WindowSpec { app_id: APP, title: t("title").to_string(), size: (980, 620), min_size: (340, 420) }
}

impl App for Traveler {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    /// Tab takes the place that is offered.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB && self.ac.is_open()
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        if (self.w, self.h) != (w as f32, h as f32) {
            (self.w, self.h) = (w as f32, h as f32);
            self.layout();
            self.tags.resize((self.w, self.h));
        }
        self.mark_all(cx);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        self.remember_view();
        self.end_navigation(cx);
        cx.destroy(id);
        self.win = None;
        // A trip being recorded goes on without the window.
        self.leave_if_idle(cx);
    }

    fn closed(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.win = None;
        self.leave_if_idle(cx);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        self.on_pointer(cx, ev);
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        self.on_key(cx, key);
    }

    fn key_repeat(&self) -> bool {
        self.focus.is_some() || self.prompt.is_some()
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        self.command(cx, msg);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if self.fx_running {
            let running = self.fx.running();
            self.fx_running = !running.is_empty();
            for k in running {
                if let Some(r) = self.rect_of(k) {
                    self.mark(cx, lite_ui::geom::inflate(r, 4.0));
                }
            }
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            self.mark(cx, r);
        }
        if self.panes.running() {
            self.panes.tick();
            self.mark_all(cx);
        }
        if self.view.tick() {
            self.mark(cx, self.map_r);
        }
        if self.shows(Pane::Panel) {
            self.mark_panel(cx);
        }
        if self.toast.expire(now) {
            self.mark_all(cx);
        }
        if self.shows(Pane::Panel) {
            if let Some(r) = self.col.spinner_rect() {
                self.mark(cx, r);
            }
        }
        if let Some(d) = self.worker.take() {
            self.view.set_picture(d.picture);
            if !d.partial {
                self.retry = d.offline.then(|| now + Duration::from_secs(30));
            }
            self.mark(cx, self.map_r);
        }
        for (ticket, d) in self.net.take() {
            self.answer(cx, ticket, d);
        }
        let mut buf = [0u8; 64];
        while matches!(self.gps_wake.read(&mut buf), Ok(n) if n > 0) {}
        while let Ok(e) = self.gps_rx.try_recv() {
            self.gps_event(cx, e);
        }
        if self.fix.is_some_and(|f| f.1.elapsed() >= FIX_OLD) {
            self.gps_event(cx, Event::NoFix);
        }
        if self.nav.as_ref().and_then(|n| n.arrived).is_some_and(|a| a.0.elapsed() >= ARRIVED_FOR) {
            self.end_navigation(cx);
        }
        if let Hold::Map { from, at, moved: false, .. } = self.hold {
            // A long press asks what is there.
            if at.elapsed() >= input::LONG_PRESS {
                self.hold = Hold::None;
                self.whats_at(from.0, from.1);
            }
        }
        if self.retry.is_some_and(|t| now >= t) {
            self.retry = None;
            self.view.stale();
            self.asked = None;
        }
        self.ask_picture(now);
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.tags.animating() || self.panes.running() || self.view.running() || self.col.scroll.running() || (self.col.spins() && self.shows(Pane::Panel))
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next = self.toast.deadline();
        let mut take = |t: Instant| next = Some(next.map_or(t, |n: Instant| n.min(t)));
        if self.settle > now {
            take(self.settle);
        }
        if let (Some(t), Some(_)) = (self.retry, self.win) {
            take(t);
        }
        if let Some((_, at)) = self.fix {
            take(at + FIX_OLD);
        }
        if let Some(a) = self.nav.as_ref().and_then(|n| n.arrived) {
            take(a.0 + ARRIVED_FOR);
        }
        if let Hold::Map { at, moved: false, .. } = self.hold {
            take(at + input::LONG_PRESS);
        }
        if let Some(d) = self.tags.wake_in() {
            take(now + d);
        }
        next.map(|t| t.saturating_duration_since(now) + Duration::from_millis(1))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let mut v = vec![self.worker.fd(), self.net.fd(), self.gps_wake.as_fd()];
        if let Some(c) = &self.clip {
            v.push(c.fd());
            v.extend(c.paste_fd());
        }
        v
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {
        match index {
            3 => {
                if let Some(c) = &mut self.clip {
                    c.dispatch();
                }
            }
            4 => {
                if let Some(s) = self.clip.as_mut().and_then(Clipboard::paste_ready) {
                    self.paste(cx, &s);
                }
            }
            _ => {}
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.restyle(cx);
        self.mark_all(cx);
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
    // `lite-traveler --mcp`: the MCP server on stdin/stdout, no window.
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
    if app::send(APP, &msg) || msg == "refresh" {
        return;
    }
    let Some(db) = state::open_db() else {
        eprintln!("{APP}: cannot open {}", state::dir().join("traveler.db").display());
        std::process::exit(1);
    };
    let (Ok(worker), Ok(net), Ok((gps_wake, gps_tell))) = (MapWorker::new(), Net::new(), UnixStream::pair()) else {
        eprintln!("{APP}: no file descriptors left");
        std::process::exit(1);
    };
    let _ = gps_wake.set_nonblocking(true);
    let _ = gps_tell.set_nonblocking(true);
    app::run(APP, move |cx: &mut Cx<Traveler>| {
        let set = Settings::load();
        let (gps_tx, gps_rx) = channel();
        let mut a = Traveler {
            win: None,
            w: 0.0,
            h: 0.0,
            text: Text::new(),
            db,
            view: MapView::default(),
            worker,
            asked: None,
            settle: Instant::now(),
            retry: None,
            lines: Arc::default(),
            net,
            gpsd: None,
            gps_rx,
            gps_tx,
            gps_wake,
            gps_tell: Arc::new(gps_tell),
            gps: GpsState::Off,
            clock: Instant::now(),
            smoother: Smoother::new(),
            fix: None,
            puck: None,
            accuracy: None,
            stored: None,
            page: Page::None,
            place: None,
            results: None,
            category: None,
            here: None,
            plan: Plan::default(),
            go_when_planned: false,
            nav: None,
            trips: Vec::new(),
            cards: Vec::new(),
            track: None,
            stats: serde_json::Value::Null,
            panes: PaneStack::new(&[Pane::Map, Pane::Panel]),
            strip: Top::default(),
            col: Column::default(),
            tags: Pinned::new(APP, true),
            top: view::BAR,
            search_r: None,
            search_open: false,
            panel_r: (0.0, 0.0, 0.0, 0.0),
            map_r: (0.0, 0.0, 0.0, 0.0),
            hits: Vec::new(),
            search: TextField::new(""),
            from: TextField::new(""),
            to: TextField::new(""),
            focus: None,
            ac: Autocomplete::new(t("search.placeholder")),
            ac_items: Vec::new(),
            ac_search: false,
            fill_ticket: 0,
            fx: Fades::default(),
            fx_running: false,
            hold: Hold::None,
            last_click: None,
            menu: None,
            menu_at: (0.0, 0.0),
            prompt: None,
            confirm: None,
            toast: Toast::default(),
            clip: Clipboard::connect(),
            set,
        };
        a.load();
        // Near where you were, else the last view, else Italy as in LiteAura.
        let cam = match (a.set.last.or(a.set.manual.as_ref().map(|m| (m.lat, m.lon))), a.set.view) {
            (Some((lat, lon)), _) => Camera::at(lon, lat, 14.0),
            (None, Some((lon, lat, z))) => Camera::at(lon, lat, z),
            _ => Camera::at(12.5, 42.5, 4.5),
        };
        a.view.layout((0.0, 0.0, 900.0, 600.0));
        a.view.go(cam, false);
        a.start_gps(cx);
        a.command(cx, &msg);
        a
    });
}
