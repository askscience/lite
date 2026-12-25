//! lite-notifications: the session's notifications.
//!
//! - **Banners**: a notification slides in at the top right, under the bar
//!   (lite-ui's [`notification::Banner`], LiteAura's `notifications.js`): the
//!   app's icon and name, the title, the body, its action buttons and a close
//!   button. It goes after 4 s (low), 7 s (normal) or stays (critical); the
//!   pointer over the stack holds them. At most three show, the rest wait.
//! - **The center**: the bell in the bar opens the history under it, in the look of the
//!   bar's other menus and in the tone of the window in use (lite-ui's `hudmenu`;
//!   LiteAura's `notificationCenter.js`): today and earlier, a click opens
//!   what a notification is about, Do not disturb (banners stop, critical
//!   ones still show, everything is still recorded) and Clear all.
//! - **Two ways in**: Lite's apps send `notify <json>` on this app's socket
//!   ([`model::from_json`]); every other program calls
//!   `org.freedesktop.Notifications` on the session bus ([`server`]).
//! - **Background checks** ([`checks`]): Store's update check and Contacts'
//!   birthdays, run at their intervals.
//!
//! Idle it sleeps in the poll loop (no timer while nothing shows), with no
//! surface at all: the banners' surface exists only while one shows, the
//! center's only once opened.
//!
//! Messages: `notify <json>`, `withdraw <app> <key>`, `open|close|toggle [x w]`
//! (the center, under the bar button at x with width w), `dnd on|off|toggle`,
//! `hold <pid>|off` (no banners while that process records the screen),
//! `clear`, `state` (tells the bar the unread count), `check <name>`.
//! `lite-notifications post TITLE [BODY]` posts one from a shell.

mod checks;
mod model;
mod server;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::bus;
use lite_core::overlay::Overlay;
use lite_ui::anim::Fades;
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::hudmenu::{self, Figure, Fresh, Part, Round, Sheet};
use lite_ui::notification::{self as note, Banner, Hover, Layout, Row, RowLayout};
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, icons, inside, keys, theme, widgets, Canvas, Key, Text, R};

use model::{Entry, History, Source, Urgency};
use server::{Closed, Incoming, Server};

pub const APP: &str = "lite-notifications";

/// The shadow's room around the banners on their surface.
const SH: f32 = 14.0;
/// The most banners on screen at once.
const MAX_SHOWN: usize = 3;
/// After the pointer leaves the banners, each stays at least this long.
const LINGER: Duration = Duration::from_secs(2);
/// The gap between the bar and the center.
const TOP: f32 = 6.0;

fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

/// A banner on screen.
struct Shown {
    e: Entry,
    /// When it goes (`None`: stays until dismissed).
    until: Option<Instant>,
    layout: Layout,
    /// Its labels, kept with it (the banner borrows them while painting).
    buttons: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum BHit {
    Card(u32),
    Close(u32),
    Action(u32, usize),
}

/// What can be pressed in the center: its two buttons, then two ids for every row, the row
/// and the button that removes it.
const DND: u32 = 1;
const CLEAR: u32 = 2;
const ROWS: u32 = 10;

/// The row an id belongs to, and whether it is the one that removes it.
fn row_of(id: u32) -> Option<(usize, bool)> {
    let n = id.checked_sub(ROWS)?;
    Some((n as usize / 2, n % 2 == 1))
}

/// A row of the center: which notification, and how it is laid out.
struct Line {
    id: u32,
    when: String,
    layout: RowLayout,
}

/// Icons of desktop apps and of files named by bus clients, found once each.
#[derive(Default)]
struct Icons {
    apps: HashMap<String, Option<DesktopApp>>,
    files: HashMap<String, Option<Rc<Pixmap>>>,
}

impl Icons {
    fn app(&mut self, id: &str) -> Option<&DesktopApp> {
        if !self.apps.contains_key(id) {
            let a = apps::find(id, i18n::language()).or_else(|| apps::find(&format!("lite-{id}"), i18n::language()));
            self.apps.insert(id.to_string(), a);
        }
        self.apps.get(id).and_then(Option::as_ref)
    }

    /// Draws `e`'s icon in the middle of `r`: its library glyph (`glyph` large, in `ink`),
    /// its app's icon or a file a bus client named (`s` large), or the bell.
    #[allow(clippy::too_many_arguments)]
    fn draw(&mut self, cv: &mut Canvas, text: &mut Text, r: R, e: &Entry, glyph: f32, s: f32, ink: Color) {
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        if !e.icon.is_empty() && !e.icon.starts_with('/') && lite_ui::icon::exists(&e.icon) {
            lite_ui::icon::draw(cv, &e.icon, cx, cy, glyph, ink);
            return;
        }
        if let Some(a) = self.app(&e.app_id) {
            lite_core::theme::app_icon(cv, text, Some(a), &a.name.clone(), cx - s / 2.0, cy - s / 2.0, s);
            return;
        }
        if e.icon.starts_with('/') {
            let px = (s * cv.scale()).round() as u32;
            let pm = self.files.entry(e.icon.clone()).or_insert_with(|| apps::load_icon(std::path::Path::new(&e.icon), px).map(Rc::new)).clone();
            if let Some(pm) = pm {
                widgets::icon_tile(cv, text, Some(&pm), &e.app, cx - s / 2.0, cy - s / 2.0, s, 1.0);
                return;
            }
        }
        icons::bell(cv, cx, cy, glyph, ink);
    }
}

struct Notifications {
    text: Text,
    /// For the icons' initials (the banners hold `text` while painting).
    itext: Text,
    hist: History,
    path: PathBuf,
    server: Option<Server>,
    checks: checks::Checks,
    shown: Vec<Shown>,
    queue: VecDeque<Entry>,
    banner_id: Option<Id>,
    banner_size: (u32, u32),
    over_banners: bool,
    bfx: Fades<BHit>,
    icons: RefCell<Icons>,
    // The center.
    ov: Overlay,
    anchor: Option<(f32, f32)>,
    sheet: Sheet,
    /// The size of its surface, once it is known.
    win: (f32, f32),
    lines: Vec<Line>,
    /// What the lines were laid out for: the history, the day, the text size.
    lines_for: Option<(u64, i64)>,
    cfx: Fades<u32>,
    scrolling: bool,
    /// Unread when the center opened (their dot shows until it closes).
    fresh: HashSet<u32>,
    fx_running: bool,
    /// What the bar was told: unread, Do not disturb.
    bar_sent: Option<(usize, bool)>,
    /// The process that records the screen now ([`Center::held`]).
    hold: Option<u32>,
    /// Bumped on every change of the history (the lines are made again).
    generation: u64,
}

/// The center's panel, on a layer of its own beside the banners'.
fn center() -> Overlay {
    Overlay::new(APP, "panel.menu_backdrop").on("lite-notifications-center")
}

/// The row of `e` in the center.
fn row<'a>(e: &'a Entry, when: &'a str, unread: bool) -> Row<'a> {
    Row { app: &e.app, when, title: &e.title, body: &e.body, unread, critical: e.urgency == Urgency::Critical }
}

/// The words of a count without its number, which stands above them.
fn counted(key: &str, n: usize) -> String {
    i18n::tp(key, n as i64, &[]).replacen(&n.to_string(), "", 1).trim().to_string()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// "14:05" today, "Yesterday", else the day and the month.
fn when(at: i64, now: chrono::DateTime<chrono::Local>) -> String {
    use chrono::{Datelike, TimeZone, Timelike};
    let Some(d) = chrono::Local.timestamp_opt(at, 0).single() else { return String::new() };
    let days = (now.date_naive() - d.date_naive()).num_days();
    if days <= 0 {
        return format!("{:02}:{:02}", d.hour(), d.minute());
    }
    if days == 1 {
        return t("lite.notifications.yesterday").to_string();
    }
    let month = t("lite.notifications.months").split(',').nth(d.month0() as usize).unwrap_or("");
    let weekday = t("lite.notifications.weekdays").split(',').nth(d.weekday().num_days_from_monday() as usize).unwrap_or("");
    i18n::tf("lite.notifications.date", &[("weekday", weekday), ("day", &d.day().to_string()), ("month", month)])
}

impl Notifications {
    fn save(&mut self) {
        self.generation += 1;
        if let Err(e) = lite_core::paths::write_atomic(&self.path, self.hist.to_json().as_bytes()) {
            eprintln!("{APP}: {}: {e}", self.path.display());
        }
        self.tell_bar(false);
    }

    /// Tells the bar the unread count and Do not disturb (only changes,
    /// unless `always`).
    fn tell_bar(&mut self, always: bool) {
        let now = (self.hist.unread(), self.hist.dnd);
        if always || self.bar_sent != Some(now) {
            let msg = format!("notifications {} {}", now.0, now.1 as u8);
            bus::send(bus::BAR, &msg);
            // The lock screen shows how many wait, while it is up.
            bus::send(bus::LOCK_SCREEN, &msg);
            self.bar_sent = Some(now);
        }
    }

    fn app_name(&self, e: &mut Entry) {
        if e.app.is_empty() {
            let mut icons = self.icons.borrow_mut();
            e.app = icons.app(&e.app_id).map(|a| a.name.clone()).unwrap_or_else(|| e.app_id.trim_start_matches("lite-").to_string());
        }
    }

    /// A new notification: recorded, and shown unless Do not disturb holds it.
    fn post(&mut self, cx: &mut Cx<Self>, mut e: Entry) {
        self.app_name(&mut e);
        if self.ov.is_open() {
            // Seen at once: the center is up.
            e.read = true;
        }
        let (id, _) = self.hist.add(e.clone());
        e.id = id;
        if let Some(s) = self.server.as_ref() {
            s.seen_id(self.hist.last_id);
        }
        if e.history {
            self.save();
        }
        let quiet = (self.hist.dnd || self.held()) && e.urgency != Urgency::Critical;
        if let Some(i) = self.shown.iter().position(|s| s.e.id == id) {
            // Replaces the banner on screen: same place, its time starts over.
            self.shown[i] = self.shown_of(e);
        } else if let Some(q) = self.queue.iter_mut().find(|q| q.id == id) {
            *q = e;
        } else if !quiet {
            if self.shown.len() < MAX_SHOWN {
                let s = self.shown_of(e);
                self.shown.insert(0, s);
            } else {
                self.queue.push_back(e);
            }
        }
        self.relayout(cx);
        self.update_center(cx);
    }

    fn shown_of(&self, e: Entry) -> Shown {
        let ms = e.banner_ms();
        let until = (ms > 0).then(|| Instant::now() + Duration::from_millis(ms as u64));
        let buttons = e.buttons().map(|a| a.label.clone()).collect();
        Shown { e, until, layout: Layout::default(), buttons }
    }

    /// Takes banner `id` off the screen (the next waiting one comes up).
    fn unshow(&mut self, cx: &mut Cx<Self>, id: u32, why: Option<Closed>) {
        let Some(i) = self.shown.iter().position(|s| s.e.id == id) else {
            self.queue.retain(|q| q.id != id);
            return;
        };
        let s = self.shown.remove(i);
        if let (Some(why), Source::Bus(_)) = (why, &s.e.source) {
            if let Some(srv) = self.server.as_mut() {
                srv.closed(id, why);
            }
        }
        while self.shown.len() < MAX_SHOWN {
            let Some(q) = self.queue.pop_front() else { break };
            let s = self.shown_of(q);
            self.shown.push(s);
        }
        self.relayout(cx);
    }

    /// Lays the banners out and sizes their surface (made when the first one
    /// shows, dropped with the last one).
    fn relayout(&mut self, cx: &mut Cx<Self>) {
        if self.shown.is_empty() {
            if let Some(id) = self.banner_id.take() {
                cx.destroy(id);
            }
            self.over_banners = false;
            self.bfx.hover(None);
            return;
        }
        // Narrower than the screen on a phone.
        let screen = cx.screen_size().0 as f32;
        let wide = if screen > 0.0 { note::WIDTH.min(screen - 2.0 * SH) } else { note::WIDTH };
        // The shadow falls far at the left and below; above and at the right the screen ends.
        let (reach, _, _, under) = hudmenu::covers((0.0, 0.0, 0.0, 0.0));
        let left = if screen > 0.0 { (-reach).min(screen - wide - SH).max(0.0) } else { -reach };
        let mut y = SH;
        for s in &mut self.shown {
            let labels: Vec<&str> = s.buttons.iter().map(String::as_str).collect();
            let b = Banner { app: &s.e.app, title: &s.e.title, body: &s.e.body, actions: &labels, critical: s.e.urgency == Urgency::Critical };
            s.layout = b.layout(&self.text, left, y, wide);
            y += s.layout.card.3 + note::GAP;
        }
        let size = ((left + wide + SH) as u32, (y - note::GAP + under + reach).ceil() as u32);
        let id = match self.banner_id.filter(|id| cx.exists(*id)) {
            Some(id) => {
                if size != self.banner_size {
                    if let Some(w) = cx.win(id) {
                        w.layer().set_size(size.0, size.1);
                        w.ui.wl.commit();
                    }
                }
                id
            }
            None => {
                let id = cx.create(LayerSpec {
                    layer: Layer::Overlay,
                    namespace: APP,
                    anchor: Anchor::Top | Anchor::Right,
                    size,
                    // Under the bar, which keeps its zone.
                    exclusive: 0,
                    margin: (0, 0, 0, 0),
                    keyboard: KeyboardInteractivity::None,
                });
                self.banner_id = Some(id);
                id
            }
        };
        self.banner_size = size;
        let stack = (left, SH, wide, y - note::GAP - SH);
        cx.set_input_region(id, Some(stack));
        let radius = hudmenu::card_radius();
        let areas: Vec<(R, f32)> = self.shown.iter().map(|s| (s.layout.card, radius)).collect();
        lite_ui::glass::set_region(cx, id, &areas);
        cx.mark(id);
    }

    fn banner_hit(&self, x: f32, y: f32) -> Option<BHit> {
        let s = self.shown.iter().find(|s| inside(s.layout.card, x, y))?;
        let id = s.e.id;
        if inside(s.layout.close, x, y) {
            return Some(BHit::Close(id));
        }
        if let Some(i) = s.layout.actions.iter().position(|r| inside(*r, x, y)) {
            return Some(BHit::Action(id, i));
        }
        Some(BHit::Card(id))
    }

    /// Opens what `e` is about, or runs its button `action` (an index into
    /// [`Entry::buttons`]).
    fn activate(&mut self, e: &Entry, action: Option<usize>) {
        match &e.source {
            Source::Lite => {
                let cmd = match action {
                    Some(i) => e.buttons().nth(i).map(|a| a.cmd.clone()).unwrap_or_default(),
                    None => e.open.clone(),
                };
                // Only Lite's own apps are started with a command.
                if !cmd.is_empty() && e.app_id.starts_with("lite-") && !e.app_id.contains('/') {
                    bus::send_or_start(&e.app_id, &cmd);
                }
            }
            Source::Bus(_) => {
                let key = match action {
                    Some(i) => e.buttons().nth(i).map(|a| a.key.clone()),
                    None => e.actions.iter().any(|a| a.key == "default").then(|| "default".to_string()),
                };
                if let (Some(k), Some(srv)) = (key, self.server.as_mut()) {
                    srv.action(e.id, &k);
                }
            }
        }
        if self.hist.mark_read(e.id) {
            self.save();
        }
    }

    fn banner_press(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let Some(h) = self.banner_hit(x, y) else { return };
        let (id, action) = match h {
            BHit::Close(id) => {
                self.unshow(cx, id, Some(Closed::Dismissed));
                return;
            }
            BHit::Card(id) => (id, None),
            BHit::Action(id, i) => (id, Some(i)),
        };
        let Some(e) = self.shown.iter().find(|s| s.e.id == id).map(|s| s.e.clone()) else { return };
        if action.is_some() || e.openable() {
            self.activate(&e, action);
        }
        self.unshow(cx, id, Some(Closed::Dismissed));
    }

    // ---------- the center ----------

    fn open_center(&mut self, cx: &mut Cx<Self>, anchor: Option<(f32, f32)>, over: Option<&str>) {
        if anchor.is_some() {
            self.anchor = anchor;
        }
        if self.ov.is_open() {
            return;
        }
        self.cfx.reset();
        self.scrolling = false;
        self.fresh = self.hist.entries.iter().filter(|e| !e.read).map(|e| e.id).collect();
        self.ov.open(cx);
        self.ov.take_tone(cx, over);
        if self.hist.mark_all_read() {
            self.save();
        }
        self.sheet.reset();
        self.lines_for = None;
        self.lay_out();
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    /// Lays out what the center shows now.
    fn lay_out(&mut self) -> Fresh {
        let (w, h) = self.win;
        if w <= 0.0 {
            return Fresh::Same;
        }
        let width = hudmenu::WIDTH.min(w - 2.0 * hudmenu::EDGE);
        let parts = self.parts(width);
        let fresh = self.sheet.show(&self.text, parts, width, h - TOP - hudmenu::EDGE);
        if fresh == Fresh::All {
            let size = self.sheet.size();
            let anchor = self.anchor.unwrap_or((w - hudmenu::EDGE - size.0, size.0));
            self.sheet.place(&self.text, hudmenu::place(anchor, size, w, TOP, false, hudmenu::EDGE));
        }
        fresh
    }

    /// The history changed: paints what did in the open center.
    fn update_center(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open()) else { return };
        let before = self.sheet.rect();
        match self.lay_out() {
            Fresh::Same => {}
            Fresh::Areas(list) => list.into_iter().for_each(|r| cx.mark_area(id, r)),
            Fresh::All => {
                for r in [before, self.sheet.rect()] {
                    cx.mark_area(id, hudmenu::covers(r));
                }
            }
        }
    }

    /// The count of what is new, or of all there is.
    fn figure(&self) -> Figure {
        let (all, new) = (self.hist.entries.len(), self.hist.entries.iter().filter(|e| self.fresh.contains(&e.id)).count());
        let mut sub = match (all, new) {
            (0, _) => t("notif.empty").to_string(),
            (n, 0) => counted("notif.count", n),
            (_, n) => counted("lite.notifications.new", n),
        };
        if self.hist.dnd {
            sub = format!("{sub} · {}", t("notif.dndOn"));
        }
        let button = |id, icon, name, on, disabled| Round { id, icon, name: t(name).into(), on, disabled };
        Figure {
            value: if new > 0 { new } else { all }.to_string(),
            off: all == 0,
            sub,
            buttons: vec![button(DND, "ui/moon", "notif.dnd", self.hist.dnd, false), button(CLEAR, "ui/trash", "notif.clear", false, all == 0)],
            ..Figure::default()
        }
    }

    fn parts(&mut self, width: f32) -> Vec<Part> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let now = chrono::Local::now();
        let today = {
            use chrono::TimeZone;
            now.date_naive().and_hms_opt(0, 0, 0).and_then(|t| chrono::Local.from_local_datetime(&t).earliest()).map_or(0, |t| t.timestamp())
        };
        let w = width - 2.0 * hudmenu::PAD;
        // The lines, laid out again only when the history or the day changed.
        if self.lines_for != Some((self.generation, today)) {
            self.lines.clear();
            for e in &self.hist.entries {
                let when = when(e.at, now);
                let layout = row(e, &when, false).layout(&self.text, w);
                self.lines.push(Line { id: e.id, when, layout });
            }
            self.lines_for = Some((self.generation, today));
        }
        let split = self.hist.split_today(today);
        let mut v = vec![Part::Figure(self.figure())];
        if self.lines.is_empty() {
            v.push(Part::Note(t("notif.emptyBody").into()));
        }
        for (i, (l, e)) in self.lines.iter().zip(&self.hist.entries).enumerate() {
            if i == 0 || i == split {
                v.push(Part::Heading(t(if i < split { "notif.today" } else { "notif.earlier" }).into(), Vec::new()));
            }
            let mut state = DefaultHasher::new();
            (e.id, &e.title, &e.body, &l.when, self.fresh.contains(&e.id)).hash(&mut state);
            let r = (-hudmenu::INSET, 0.0, w, l.layout.h);
            let id = ROWS + 2 * i as u32;
            v.push(Part::Own { id, h: l.layout.h, state: state.finish(), zones: vec![(r, id), (note::row_remove(r), id + 1)] });
        }
        v
    }

    /// A screen recording runs: what comes waits in the center. Only as long as
    /// its process lives.
    fn held(&self) -> bool {
        self.hold.is_some_and(|pid| std::path::Path::new(&format!("/proc/{pid}")).exists())
    }

    fn set_dnd(&mut self, cx: &mut Cx<Self>, on: bool) {
        if self.hist.dnd == on {
            return;
        }
        self.hist.dnd = on;
        self.save();
        if on {
            // What is up stays; what waits is only recorded.
            self.queue.retain(|e| e.urgency == Urgency::Critical);
        }
        self.update_center(cx);
    }

    fn clear(&mut self, cx: &mut Cx<Self>) {
        self.hist.entries.clear();
        self.fresh.clear();
        self.save();
        self.update_center(cx);
    }

    fn paint_center(&mut self, cv: &mut Canvas) {
        let win = (cv.width() as f32, cv.height() as f32);
        if self.win != win {
            self.win = win;
            self.sheet.reset();
            self.lines_for = None;
            self.lay_out();
        }
        let ink = theme::current().color("palette.text");
        let fx = &self.cfx;
        let hover = |id: u32| fx.get(id);
        let (lines, hist, fresh, icons, itext) = (&self.lines, &self.hist, &self.fresh, &self.icons, &mut self.itext);
        self.sheet.paint(cv, &mut self.text, &hover, 0.0, |cv, text, id, r| {
            let Some(l) = row_of(id).and_then(|(i, _)| lines.get(i)) else { return };
            let Some(e) = hist.get(l.id) else { return };
            let r = (r.0 - hudmenu::INSET, r.1, r.2 + 2.0 * hudmenu::INSET, r.3);
            // On its button the pointer is on the row too.
            let over = hover(id).max(hover(id + 1));
            let lit = if e.openable() { over } else { 0.0 };
            row(e, &l.when, fresh.contains(&l.id)).paint(cv, text, r, &l.layout, lit, (over, hover(id + 1)), |cv, ir| {
                icons.borrow_mut().draw(cv, itext, ir, e, 20.0, 24.0, ink);
            });
        });
    }

    fn center_press(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        if !inside(self.sheet.rect(), x, y) {
            return self.ov.close(cx);
        }
        let Some(hit) = self.sheet.hit(x, y) else { return };
        let Some((i, remove)) = row_of(hit) else {
            return if hit == DND { self.set_dnd(cx, !self.hist.dnd) } else { self.clear(cx) };
        };
        let Some(id) = self.lines.get(i).map(|l| l.id) else { return };
        if remove {
            self.hist.remove(id);
            self.save();
            // The row after it is under the pointer now, at once lit.
            return self.update_center(cx);
        }
        let Some(e) = self.hist.get(id).cloned() else { return };
        if e.openable() {
            self.activate(&e, None);
            self.ov.close(cx);
        }
    }

    // ---------- messages ----------

    fn command(&mut self, cx: &mut Cx<Self>, msg: &str) {
        let (verb, rest) = msg.split_once(' ').unwrap_or((msg, ""));
        let rest = rest.trim();
        match verb {
            "notify" => match model::from_json(rest, now_secs()) {
                Some(e) => self.post(cx, e),
                None => eprintln!("{APP}: a notification with nothing to show"),
            },
            // The same notification with new words, without showing it again.
            "update" => {
                if let Some(e) = model::from_json(rest, now_secs()).and_then(|e| self.hist.correct(e)) {
                    if let Some(i) = self.shown.iter().position(|s| s.e.id == e.id) {
                        self.shown[i] = self.shown_of(e);
                    } else if let Some(q) = self.queue.iter_mut().find(|q| q.id == e.id) {
                        *q = e;
                    }
                    self.save();
                    self.relayout(cx);
                    self.update_center(cx);
                }
            }
            "withdraw" => {
                let (app, key) = rest.split_once(' ').unwrap_or((rest, ""));
                let ids: Vec<u32> = self.hist.entries.iter().filter(|e| e.app_id == app && e.key == key).map(|e| e.id).collect();
                for id in ids {
                    self.hist.remove(id);
                    self.unshow(cx, id, None);
                }
                self.save();
                self.update_center(cx);
            }
            "open" | "toggle" | "close" => {
                let anchor = parse_anchor(rest);
                match verb {
                    "close" => self.ov.close(cx),
                    "toggle" if self.ov.is_open() => self.ov.close(cx),
                    // After the button's place: the app of the window in use.
                    _ => self.open_center(cx, anchor, rest.split_whitespace().nth(2)),
                }
            }
            "dnd" => {
                let on = match rest {
                    "on" => true,
                    "off" => false,
                    _ => !self.hist.dnd,
                };
                self.set_dnd(cx, on);
            }
            "hold" => self.hold = rest.parse().ok(),
            "clear" => self.clear(cx),
            "state" => self.tell_bar(true),
            "check" => self.checks.run_now(rest, Instant::now()),
            _ => {}
        }
    }

    fn bus_ready(&mut self, cx: &mut Cx<Self>) {
        let Some(srv) = self.server.as_mut() else { return };
        let got = match srv.take() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{APP}: session bus: {e}");
                self.server = None;
                return;
            }
        };
        for i in got {
            match i {
                Incoming::Notify(id, n) => {
                    let mut e = model::from_bus(&n, now_secs());
                    e.id = id;
                    self.post(cx, e);
                }
                Incoming::Close(id) => {
                    if let Some(srv) = self.server.as_mut() {
                        srv.closed(id, Closed::ByCall);
                    }
                    self.unshow(cx, id, None);
                }
            }
        }
    }
}

/// "900 40": the bar button's x and width.
fn parse_anchor(s: &str) -> Option<(f32, f32)> {
    let mut it = s.split_whitespace().map(|v| v.parse::<f32>().ok());
    Some((it.next()??, it.next()??))
}

impl App for Notifications {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if self.ov.id == Some(id) {
            let mut ov = std::mem::replace(&mut self.ov, center());
            ov.paint(cv, |cv| self.paint_center(cv));
            self.ov = ov;
            return;
        }
        if self.banner_id != Some(id) {
            return;
        }
        lite_ui::glass::set_origin(None);
        let icons = &self.icons;
        let accent = theme::current().color("palette.accent");
        let cards: Vec<R> = self.shown.iter().map(|s| s.layout.card).collect();
        hudmenu::shadow_of(cv, &cards, hudmenu::card_radius());
        for s in &self.shown {
            let labels: Vec<&str> = s.buttons.iter().map(String::as_str).collect();
            let b = Banner { app: &s.e.app, title: &s.e.title, body: &s.e.body, actions: &labels, critical: s.e.urgency == Urgency::Critical };
            let id = s.e.id;
            let fx = &self.bfx;
            let hover = Hover {
                card: if s.e.openable() { fx.get(BHit::Card(id)) } else { 0.0 },
                close: fx.get(BHit::Close(id)),
                action: (0..labels.len()).map(|i| (i, fx.get(BHit::Action(id, i)))).find(|(_, v)| *v > 0.0),
            };
            let itext = &mut self.itext;
            let e = &s.e;
            b.paint(cv, &mut self.text, &s.layout, hover, |cv, r| icons.borrow_mut().draw(cv, itext, r, e, 26.0, r.2, accent));
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if Some(id) == self.banner_id {
            match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    self.over_banners = true;
                    let h = self.banner_hit(x, y);
                    if self.bfx.current() != h {
                        self.bfx.hover(h);
                        cx.mark(id);
                    }
                }
                Pointer::Leave => {
                    self.over_banners = false;
                    self.bfx.hover(None);
                    let at_least = Instant::now() + LINGER;
                    for s in &mut self.shown {
                        if let Some(u) = s.until.as_mut() {
                            *u = (*u).max(at_least);
                        }
                    }
                    cx.mark(id);
                }
                Pointer::Press { button: BTN_LEFT, x, y } => self.banner_press(cx, x, y),
                _ => {}
            }
            return;
        }
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.sheet.hit(x, y);
                if self.cfx.current() != h {
                    self.cfx.hover(h);
                }
            }
            Pointer::Leave => {
                self.cfx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.center_press(cx, x, y),
            Pointer::Scroll { dy } => self.scrolling |= self.sheet.scroll(dy),
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == keys::code::ESC && self.ov.is_open() {
            self.ov.close(cx);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if !self.ov.message(cx, msg) {
            self.command(cx, msg);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let now = Instant::now();
        if !self.over_banners {
            let gone: Vec<u32> = self.shown.iter().filter(|s| s.until.is_some_and(|u| u <= now)).map(|s| s.e.id).collect();
            for id in gone {
                self.unshow(cx, id, Some(Closed::Expired));
            }
        }
        let outstanding = self.hist.entries.iter().any(|e| e.app_id == "lite-store" && e.key == "updates");
        self.checks.watch_packages(now, outstanding);
        self.checks.run_due(now);
        // Hover fades.
        let b = self.bfx.running();
        let c = self.cfx.running();
        self.fx_running = !b.is_empty() || !c.is_empty();
        if !b.is_empty() {
            if let Some(id) = self.banner_id {
                cx.mark(id);
            }
        }
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) else { return };
        for hit in c {
            // The light of a row is all of it, also from its button.
            let whole = row_of(hit).map_or(hit, |(i, _)| ROWS + 2 * i as u32);
            if let Some(r) = self.sheet.zone(whole) {
                cx.mark_area(id, r);
            }
        }
        if self.scrolling {
            self.scrolling = self.sheet.moving();
            cx.mark_area(id, self.sheet.moved(&self.text));
        }
    }

    fn animating(&self, id: Id) -> bool {
        (self.ov.is(id) && (self.ov.animating() || self.scrolling)) || self.fx_running
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let banner = if self.over_banners { None } else { self.shown.iter().filter_map(|s| s.until).min().map(|u| u.saturating_duration_since(now)) };
        match (banner, self.checks.wake_in(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.server.as_ref().map(|s| s.bus.fd()).into_iter().collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        self.bus_ready(cx);
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, _w: u32, _h: u32) {
        cx.mark(id);
    }

    fn closed(&mut self, _cx: &mut Cx<Self>, id: Id) {
        if self.banner_id == Some(id) {
            self.banner_id = None;
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.lines_for = None;
        self.sheet.reset();
        self.lay_out();
        self.relayout(cx);
        cx.mark_all();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `post TITLE [BODY]`: one notification from a shell, through the daemon.
    if args.first().map(String::as_str) == Some("post") {
        let n = serde_json::json!({ "app": APP, "title": args.get(1).cloned().unwrap_or_default(), "body": args.get(2).cloned().unwrap_or_default() });
        std::process::exit(if bus::send(APP, &format!("notify {n}")) { 0 } else { 1 });
    }
    let start = args.join(" ");
    if !start.is_empty() && app::send(APP, &start) {
        return;
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let path = lite_core::paths::data_dir(APP).join("history.json");
    let hist = History::parse(&std::fs::read_to_string(&path).unwrap_or_default());
    app::run(APP, |cx: &mut Cx<Notifications>| {
        let server = Server::start(hist.last_id);
        let mut me = Notifications {
            text: Text::new(),
            itext: Text::new(),
            hist,
            path,
            server,
            checks: checks::Checks::new(),
            shown: Vec::new(),
            queue: VecDeque::new(),
            banner_id: None,
            banner_size: (0, 0),
            over_banners: false,
            bfx: Fades::default(),
            icons: RefCell::default(),
            ov: center(),
            anchor: None,
            sheet: Sheet::default(),
            win: (0.0, 0.0),
            lines: Vec::new(),
            lines_for: None,
            cfx: Fades::default(),
            scrolling: false,
            fresh: HashSet::new(),
            fx_running: false,
            bar_sent: None,
            hold: None,
            generation: 1,
        };
        me.tell_bar(true);
        if !start.is_empty() {
            me.command(cx, &start);
        }
        me
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_anchors_and_dates() {
        assert_eq!(parse_anchor("900 40"), Some((900.0, 40.0)));
        assert_eq!(parse_anchor(""), None);
        lite_ui::i18n::load_str(include_str!("../i18n/en.json"), None);
        let now = chrono::Local::now();
        let today = when(now.timestamp() - 60, now);
        assert!(today.contains(':') || today == t("lite.notifications.yesterday"));
        assert!(!when(now.timestamp() - 10 * 86400, now).is_empty());
    }

    #[test]
    fn a_count_stands_over_its_words() {
        lite_ui::i18n::load_str(include_str!("../i18n/en.json"), None);
        assert_eq!((counted("notif.count", 1), counted("notif.count", 12)), ("notification".to_string(), "notifications".to_string()));
        assert_eq!(counted("lite.notifications.new", 3), "new notifications");
    }

    #[test]
    fn ids_tell_the_row_and_its_button() {
        assert_eq!((row_of(DND), row_of(CLEAR)), (None, None));
        assert_eq!((row_of(ROWS), row_of(ROWS + 1), row_of(ROWS + 6)), (Some((0, false)), Some((0, true)), Some((3, false))));
    }
}
