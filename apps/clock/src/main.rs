//! lite-clock: alarms, timers, stopwatch and world clock.
//!
//! Ported from LiteAura's Clock plugin: the same data and rules (the crate
//! lite-clock-core, detached from the plugin, on a SQLite file) and the same
//! translations (`i18n/`, read with `lite_ui::i18n`). Three pages in the strip of
//! the window: Alarms and World under the time (`face`), Timer under the stopwatch.
//! Editors open as a page over them, with a back button.
//!
//! LiteAura rings from its host; here the app does what the host's scheduler
//! did while it runs: it calls `store::process_due` when the next alarm, snooze
//! or timer is due (and at least once a minute) and shows what rings at the top
//! of every view, with Snooze and Stop, playing the ring tone (`sound`). Closing
//! the window while an alarm or a timer is pending keeps the app running without
//! a window (and without its glyph caches); it opens the window again when
//! something rings, or when `lite-clock` is started again, and ends when nothing
//! is left to ring.
//!
//! Painting: only what changes is repainted. A running timer repaints its digits
//! and its bar once a second, the stopwatch its digits ten times a second; the
//! loop sleeps until then, or until the next minute when nothing runs.
//!
//! Keyboard: Left and Right change tab, N adds, Space starts or pauses the
//! stopwatch and L takes a lap; in an editor Tab moves between the fields, Up
//! and Down change a number, Enter saves and Esc goes back.

mod alarms;
mod editor;
mod face;
mod icons;
mod mcp;
mod model;
mod sound;
mod stopwatch;
mod timers;
mod widget;
mod world;

use std::time::{Duration, Instant};

use lite_clock_core::store::{self, Ring};
use lite_clock_core::MIGRATIONS;
use lite_compat::db::Db;
use lite_compat::errors::AppError;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::backdrop::Backdrops;
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::fill_rrect;
use lite_ui::chrome::{self, MenuEntry};
use lite_ui::color::fade;
use lite_ui::compact::Action;
use lite_ui::geom::inflate;
use lite_ui::head::Head;
use lite_ui::icons::IconFn;
use lite_ui::menu::{Click, ContextMenu};
use lite_ui::pinned::{Pinned, TagEvent, TagGroup, Took};
use lite_ui::scroll::Scroll;
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini, Top};
use lite_ui::{dialog, editorial, feedback, field, i18n, inside, keys, media, parts, Canvas, Key, Text, R};

const APP: &str = "lite-clock";
/// Text size of the Clock's buttons.
const BUTTON_TEXT: f32 = 13.5;

/// A button in the Clock's text size.
fn text_button(label: &str, icon: Option<IconFn>, kind: ButtonKind) -> Button<'_> {
    Button { icon, ..Button::new(label, kind).size(BUTTON_TEXT) }
}

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
const USER: &str = "local";
/// The app's own tint, until there is a picture.
const OWN: Tint = Tint::new(240.0, 0.07);
/// Where a page with no head begins, and the heading of an editor.
const PAGE_TOP: f32 = 76.0;
/// A tile with a time and a line under it.
const TILE_H: f32 = 102.0;
const RING_H: f32 = 58.0;

/// Everything that can be pressed or hovered. Indexes point into the lists of
/// the view that is shown.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Tab(u8),
    Add,
    Tags,
    Back,
    More,
    MoreRow(u8),
    RingSnooze(u16),
    RingStop(u16),
    Alarm(u16),
    AlarmSwitch(u16),
    TimerToggle(u16),
    TimerExtend(u16),
    TimerRestart(u16),
    TimerDelete(u16),
    SwMain,
    SwSecondary,
    CityUp(u16),
    CityRemove(u16),
    SpinUp(u8),
    SpinDown(u8),
    SpinValue(u8),
    Day(u8),
    Sound(u8),
    Preview,
    Snooze(u8),
    Label,
    Delete,
    Cancel,
    Save,
    SavePreset,
    /// The form's sound and snooze, as selects.
    SoundMenu,
    SnoozeMenu,
    Search,
    SearchClear,
    Result(u16),
    DialogCancel,
    DialogOk,
}

/// The pages, by the number they are saved with (2 was the stopwatch, now over the
/// timers).
pub const ALARMS: usize = 0;
pub const TIMERS: usize = 1;
pub const WORLD: usize = 3;
/// In the order of the strip.
const TABS: [usize; 3] = [ALARMS, TIMERS, WORLD];

/// An editor shown over the tabs.
pub enum Page {
    Alarm(Box<editor::AlarmForm>),
    Timer(Box<editor::TimerForm>),
    City(Box<editor::CitySearch>),
}

/// A ring at the top of the views: an alarm or timer that went off.
pub struct RingItem {
    pub ring: Ring,
    pub title: String,
    pub sub: String,
    pub snooze: String,
    pub r: R,
    pub snooze_r: Option<R>,
    pub stop_r: R,
}

pub struct Clock {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    pub db: Db,
    pub tab: usize,
    pub page: Option<Page>,
    /// A question over everything, and the alarm it would delete.
    pub confirm: Option<(dialog::Confirm, String)>,
    pub toast: feedback::Toast,
    pub rings: Vec<RingItem>,
    pub alarms: Vec<alarms::AlarmItem>,
    pub timers: Vec<timers::TimerItem>,
    pub presets: Vec<timers::Preset>,
    pub preset_groups: Vec<TagGroup>,
    /// The timer presets behind the button beside "+", and the pinned ones.
    pub tags: Pinned,
    /// Where their line is in the page.
    pub tags_y: f32,
    /// The menu of the form's sounds, or (`true`) of its snooze lengths.
    pub menu: Option<(ContextMenu, bool)>,
    pub cities: Vec<world::CityItem>,
    pub sw: stopwatch::SwView,
    /// The top of the window and the head under it.
    pub top: Top<Hit>,
    pub head: Head,
    pub face: face::Face,
    pub backs: Option<Backdrops>,
    /// Whether the top was a bar at the last layout or scroll.
    barred: bool,
    pub empty: feedback::Empty,
    pub empty_r: Option<R>,
    pub scroll: [Scroll; 4],
    pub page_scroll: Scroll,
    /// Hit areas: (rect, what, moves with the scrolled body).
    pub hits: Vec<(R, Hit, bool)>,
    pub fx: Fades<Hit>,
    fx_running: bool,
    pointer: (f32, f32),
    /// When the next alarm, snooze, timer or ring timeout is due (epoch ms).
    next_due: Option<i64>,
    /// The minute the minute-dependent text was made for.
    minute: i64,
    wake: Option<Instant>,
    pub ringer: sound::Ringer,
    /// The window is open. Closed while an alarm or a timer is pending, the app
    /// stays to ring it and opens the window again when it does.
    shown: bool,
    /// A ring started since the last look (to open the window for it).
    new_ring: bool,
}

/// `r` moved up by the scroll offset.
pub fn up(r: R, off: f32) -> R {
    (r.0, r.1 - off, r.2, r.3)
}

/// "07:30" for an instant, in local time.
pub fn local_hm(ms: i64) -> String {
    use chrono::Timelike;
    let Some(d) = chrono::DateTime::from_timestamp_millis(ms) else { return String::new() };
    let d = d.with_timezone(&chrono::Local);
    let mut s = String::new();
    model::clock_label(&mut s, d.hour(), d.minute());
    s
}

/// "in 7 h 12 min".
pub fn until_label(ms: i64) -> String {
    let (d, h, m) = model::until_parts(ms);
    let (ds, hs, ms) = (d.to_string(), h.to_string(), m.max(1).to_string());
    if d > 0 {
        i18n::tf("plugin.clock.until.dh", &[("d", &ds), ("h", &hs)])
    } else if h > 0 {
        i18n::tf("plugin.clock.until.hm", &[("h", &hs), ("m", &ms)])
    } else {
        i18n::tf("plugin.clock.until.m", &[("m", &ms)])
    }
}

/// The desktop widgets' process (`--widgets`) reads the data again.
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// The tab named in a `show <tab>` message or command (`show timers`).
fn tab_of(msg: &str) -> Option<usize> {
    match msg.strip_prefix("show")?.trim() {
        "alarms" => Some(ALARMS),
        "timers" | "stopwatch" => Some(TIMERS),
        "world" => Some(WORLD),
        _ => None,
    }
}

fn state_path() -> std::path::PathBuf {
    lite_core::paths::data_dir("clock").join("window.txt")
}

/// The tab and the stopwatch, kept between runs (LiteAura keeps them in the
/// browser's storage).
fn load_state() -> (usize, model::Stopwatch) {
    let s = std::fs::read_to_string(state_path()).unwrap_or_default();
    let mut tab = ALARMS;
    let mut sw = model::Stopwatch::default();
    for line in s.lines() {
        if let Some(v) = line.strip_prefix("tab ") {
            tab = match v.trim().parse() {
                Ok(2) => TIMERS,
                Ok(n) if TABS.contains(&n) => n,
                _ => ALARMS,
            };
        } else if let Some(v) = line.strip_prefix("stopwatch ") {
            sw = model::Stopwatch::parse(v);
        }
    }
    (tab, sw)
}

impl Clock {
    pub fn save_state(&self) {
        let s = format!("tab {}\nstopwatch {}\n", self.tab, self.sw.sw.to_text());
        if let Err(e) = lite_core::paths::write_atomic(&state_path(), s.as_bytes()) {
            eprintln!("{APP}: saving the window state: {e}");
        }
    }

    /// The page, all of the window: its top floats over it.
    pub fn body(&self) -> R {
        (0.0, 0.0, self.w, self.h)
    }

    /// The room at the sides of the page.
    pub fn pad(&self) -> f32 {
        parts::page_pad(self.w)
    }

    /// Tile `i` of a page's two columns (one in a narrow window), the first at `y`.
    pub fn cell(&self, i: usize, y: f32) -> R {
        let (pad, gap) = (self.pad(), parts::TILE_GAP);
        let cols = if self.w <= chrome::NARROW { 1 } else { 2 };
        let w = (self.w - 2.0 * pad - gap * (cols - 1) as f32) / cols as f32;
        (pad + (i % cols) as f32 * (w + gap), y + (i / cols) as f32 * (TILE_H + gap), w, TILE_H)
    }

    /// The bottom of `n` tiles that begin at `y`.
    pub fn cells_end(&self, n: usize, y: f32) -> f32 {
        if n == 0 { y } else { self.cell(n - 1, y).1 + TILE_H }
    }

    /// The width of form content, centered in wide windows.
    pub fn column(&self) -> (f32, f32) {
        let w = (self.w - 2.0 * self.pad()).min(480.0);
        (((self.w - w) / 2.0).round(), w)
    }

    pub fn scroller(&mut self) -> &mut Scroll {
        if self.page.is_some() {
            &mut self.page_scroll
        } else {
            &mut self.scroll[self.tab]
        }
    }

    pub fn offset(&self) -> f32 {
        if self.page.is_some() {
            self.page_scroll.offset()
        } else {
            self.scroll[self.tab].offset()
        }
    }

    /// A failed action: a toast, and the details on stderr.
    pub fn failed(&mut self, e: AppError) {
        eprintln!("{APP}: {e}");
        self.toast.show(i18n::t("plugin.clock.toast.failed").to_string(), true);
    }

    // ---------- Data ----------

    /// Fires what is due, reads everything the views show, and tells the
    /// desktop widgets to read again.
    pub fn reload(&mut self) {
        self.reload_data();
        notify_widgets();
    }

    /// [`Clock::reload`] without telling the widgets (a change they made).
    fn reload_data(&mut self) {
        let now = chrono::Local::now();
        match store::process_due(&self.db, &now) {
            Ok(next) => self.next_due = next,
            Err(e) => {
                eprintln!("{APP}: scheduling: {e}");
                self.next_due = Some(store::now_ms() + 30_000);
            }
        }
        let rings = store::ringing(&self.db, USER).unwrap_or_else(|e| {
            eprintln!("{APP}: {e}");
            Vec::new()
        });
        self.new_ring |= rings.iter().any(|r| !self.rings.iter().any(|o| o.ring.id == r.id));
        self.rings = rings.into_iter().map(ring_item).collect();
        match self.rings.first() {
            Some(r) => {
                let sound = if r.ring.sound.is_empty() { store::DEFAULT_ALARM_SOUND.to_string() } else { r.ring.sound.clone() };
                self.ringer.ring(&sound);
            }
            None => self.ringer.stop(),
        }
        self.load_alarms();
        self.publish_next();
        self.load_timers();
        self.load_cities();
        self.refresh_minute();
        self.layout();
    }

    /// Leaves the next alarm where the clock's menu looks (lite-quick), on a change only.
    fn publish_next(&self) {
        let next = self.alarms.iter().filter_map(|i| i.a.snoozed_until.or(i.a.next_at.filter(|_| i.a.enabled)).map(|t| (t, &i.a.label))).min();
        let file = lite_core::paths::next_alarm_file();
        let text = next.map(|(t, label)| format!("{t} {}", label.replace('\n', " ")));
        if std::fs::read_to_string(&file).ok() == text {
            return;
        }
        let r = match text {
            Some(t) => lite_core::paths::write_atomic(&file, t.as_bytes()),
            None => std::fs::remove_file(&file),
        };
        if let Err(e) = r {
            eprintln!("{APP}: {}: {e}", file.display());
        }
    }

    /// Text that changes with the minute: "in 2 h", the world's times.
    fn refresh_minute(&mut self) {
        let now = store::now_ms();
        self.minute = now / 60_000;
        for a in &mut self.alarms {
            a.sub = alarms::alarm_sub(&a.a);
        }
        self.refresh_cities();
        self.refresh_face();
    }

    // ---------- Layout ----------

    /// Places everything for the size, the tab or page and the data; hit areas
    /// are made here, painting only reads them.
    pub fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        self.hits.clear();
        self.empty_r = None;
        // The presets' button is the top's own.
        self.tags.button = R::default();
        if self.page.is_some() || self.tab != TIMERS {
            self.tags.place(&self.text, R::default());
        }
        let pages = pages();
        let fill = self.fill(&pages);
        self.top.layout(&self.text, self.w, &fill);
        let bottom = match self.page.take() {
            Some(mut p) => {
                let titled = !matches!(p, Page::City(_));
                let top = self.layout_rings(if titled { PAGE_TOP + 44.0 } else { PAGE_TOP });
                let b = match &mut p {
                    Page::Alarm(f) => self.layout_alarm_form(f, top),
                    Page::Timer(f) => self.layout_timer_form(f, top),
                    Page::City(c) => self.layout_city(c, top),
                };
                self.page = Some(p);
                b
            }
            None => {
                self.layout_head();
                let y = self.layout_rings(self.head.h + 6.0);
                match self.tab {
                    ALARMS => self.layout_alarms(y),
                    TIMERS => self.layout_timers(y),
                    _ => self.layout_world(y),
                }
            }
        };
        // The top lies over the page.
        self.hits.extend(self.top.hits().map(|(r, h)| (r, h.unwrap_or(Hit::More), false)));
        let view = self.h;
        self.scroller().layout(bottom + 30.0, view);
        self.barred = self.bar();
        if let Some((c, _)) = &mut self.confirm {
            c.layout(&self.text, self.w, self.h);
        }
        if self.toast.shown() {
            self.toast.place(&self.text, self.w, self.h);
        }
    }

    /// What the top of the window has now.
    fn fill<'a>(&self, pages: &'a [(Hit, &'static str, &'static str); 3]) -> Fill<'a, Hit> {
        let mut fill = Fill { pages, page: TABS.iter().position(|t| *t == self.tab).unwrap_or(0), ..Fill::default() };
        match &self.page {
            Some(p) => {
                fill.back = Some((Hit::Back, i18n::t("plugin.clock.action.cancel")));
                if matches!(p, Page::City(_)) {
                    fill.search = Some((Hit::Search, i18n::t("plugin.clock.world.searchPlaceholder")));
                    fill.searching = true;
                }
            }
            None => {
                if self.tab == TIMERS {
                    fill.actions.push(Action::named(Hit::Tags, "ui/filter", i18n::t("plugin.clock.timers.presets")).active(self.tags.is_open()));
                }
                fill.actions.push(Action::named(Hit::Add, "ui/plus", i18n::t(self.add_key())));
            }
        }
        fill
    }

    /// What a new one is called on the page.
    fn add_key(&self) -> &'static str {
        match self.tab {
            ALARMS => "plugin.clock.action.newAlarm",
            TIMERS => "plugin.clock.action.newTimer",
            _ => "plugin.clock.action.addCity",
        }
    }

    /// Whether the page is scrolled so far that the top is a bar.
    fn bar(&self) -> bool {
        match self.page {
            // An editor has no head: its fields go under the top at once.
            Some(_) => self.offset() > 14.0,
            None => top::scrolled(self.offset()),
        }
    }

    /// The rings, on top of every view.
    fn layout_rings(&mut self, y: f32) -> f32 {
        let mut y = y;
        let x = self.pad();
        let w = self.w - 2.0 * x;
        for (i, item) in self.rings.iter_mut().enumerate() {
            item.r = (x, y, w, RING_H);
            let stop_w = text_button(i18n::t("plugin.clock.ring.stop"), Some(lite_ui::icons::stop), ButtonKind::Primary).width(&self.text);
            item.stop_r = (x + w - 10.0 - stop_w, y + (RING_H - 34.0) / 2.0, stop_w, 34.0);
            item.snooze_r = (item.ring.kind == "alarm" && item.ring.snooze_min > 0).then(|| {
                let full = text_button(&item.snooze, Some(icons::night), ButtonKind::Secondary).width(&self.text);
                // Narrow: the icon alone.
                let sw = if w - stop_w - full - 60.0 < 110.0 { 34.0 } else { full };
                (item.stop_r.0 - 6.0 - sw, item.stop_r.1, sw, 34.0)
            });
            self.hits.push((item.stop_r, Hit::RingStop(i as u16), true));
            if let Some(r) = item.snooze_r {
                self.hits.push((r, Hit::RingSnooze(i as u16), true));
            }
            y += RING_H + parts::TILE_GAP;
        }
        y
    }

    // ---------- Painting ----------

    /// The page is painted first and the top over it.
    fn paint_all(&mut self, cv: &mut Canvas) {
        let th = lite_ui::theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let off = self.offset();
        match self.page.take() {
            Some(p) => {
                lite_ui::head::tone_down(cv, (0.0, -off, self.w, 330.0));
                let title = match &p {
                    Page::Alarm(f) if f.editing.is_some() => i18n::t("plugin.clock.editor.editAlarm"),
                    Page::Alarm(_) => i18n::t("plugin.clock.action.newAlarm"),
                    Page::Timer(_) => i18n::t("plugin.clock.action.newTimer"),
                    Page::City(_) => "",
                };
                let (x, w) = self.column();
                media::heading(cv, &mut self.text, x, PAGE_TOP + 20.0 - off, title, w);
                self.paint_rings(cv, off);
                match &p {
                    Page::Alarm(f) => self.paint_alarm_form(cv, f, off),
                    Page::Timer(f) => self.paint_timer_form(cv, f, off),
                    Page::City(c) => self.paint_city(cv, c, off),
                }
                self.page = Some(p);
            }
            None => {
                self.paint_head(cv, off);
                self.paint_rings(cv, off);
                match self.tab {
                    ALARMS => self.paint_alarms(cv, off),
                    TIMERS => self.paint_timers(cv, off),
                    _ => self.paint_world(cv, off),
                }
            }
        }
        let y = if self.barred { top::H } else { 0.0 };
        let bar = (0.0, y, self.w, self.h - y);
        if self.page.is_some() {
            self.page_scroll.paint_bar(cv, bar);
        } else {
            self.scroll[self.tab].paint_bar(cv, bar);
        }
        let page = self.body();
        self.scroller().pane(cv, page);
        self.paint_top(cv);
        if let Some((m, _)) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        self.tags.paint_menu(cv, &mut self.text);
        self.toast.paint(cv, &mut self.text);
        if let Some((c, _)) = &self.confirm {
            let hover = [self.fx.get(Hit::DialogCancel), self.fx.get(Hit::DialogOk)];
            c.paint(cv, &mut self.text, (0.0, 0.0, self.w, self.h), hover);
        }
    }

    fn paint_top(&mut self, cv: &mut Canvas) {
        let pages = pages();
        let fill = self.fill(&pages);
        let fx = &self.fx;
        if cv.visible(0.0, 0.0, self.w, top::H) {
            let mini = self.page.is_none().then_some(Mini { picture: None, title: &self.face.time });
            self.top.paint(cv, &mut self.text, &fill, mini, self.barred, |h| fx.get(h), fx.get(Hit::More));
            if let (Some(r), Some(Page::City(c))) = (self.top.field, &self.page) {
                field::search_bar(cv, &mut self.text, r, &c.field, i18n::t("plugin.clock.world.searchPlaceholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            }
        }
        self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
    }

    fn paint_rings(&mut self, cv: &mut Canvas, off: f32) {
        let th = lite_ui::theme::current();
        let accent = th.color("palette.accent");
        for (i, item) in self.rings.iter().enumerate() {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            parts::tile(cv, r);
            fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(16.0), fade(accent, 0.16));
            let cy = r.1 + r.3 / 2.0;
            let icon: IconFn = if item.ring.kind == "timer" { icons::timer } else { icons::alarm };
            icon(cv, r.0 + 22.0, cy, 20.0, accent);
            let text_x = r.0 + 42.0;
            let right = item.snooze_r.map_or(item.stop_r.0, |s| s.0) - 8.0;
            editorial::two_lines(cv, &mut self.text, text_x, r.1, r.3, &item.title, &item.sub, th.color("palette.text"), right - text_x);
            if let Some(s) = item.snooze_r {
                let label = if s.2 > 40.0 { item.snooze.as_str() } else { "" };
                text_button(label, Some(icons::night), ButtonKind::Secondary).paint(cv, &mut self.text, up(s, off), self.fx.get(Hit::RingSnooze(i as u16)));
            }
            text_button(i18n::t("plugin.clock.ring.stop"), Some(lite_ui::icons::stop), ButtonKind::Primary).paint(cv, &mut self.text, up(item.stop_r, off), self.fx.get(Hit::RingStop(i as u16)));
        }
    }

    /// Paints the empty state laid out in `empty_r`.
    pub fn paint_empty(&mut self, cv: &mut Canvas, off: f32, icon: IconFn, title: &str, body: &str) {
        if let Some(r) = self.empty_r {
            self.empty.paint(cv, &mut self.text, up(r, off), icon, title, body);
        }
    }

    /// Lays out the empty state at `y`; returns its bottom.
    pub fn layout_empty(&mut self, y: f32, body: &str) -> f32 {
        let h = self.empty.layout(&self.text, body, self.w);
        let r = (0.0, y + 28.0, self.w, h);
        self.empty_r = Some(r);
        r.1 + r.3
    }

    // ---------- Input ----------

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some((c, _)) = &self.confirm {
            return if inside(c.ok_r, x, y) {
                Some(Hit::DialogOk)
            } else if inside(c.cancel_r, x, y) {
                Some(Hit::DialogCancel)
            } else {
                None
            };
        }
        if self.top.bar.menu_open() {
            return self.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8));
        }
        let off = self.offset();
        // What went up under the bar is not there to press.
        let covered = self.barred && y < top::H;
        self.hits
            .iter()
            .rev()
            .find(|(r, _, scrolled)| if *scrolled { !covered && inside(*r, x, y + off) } else { inside(*r, x, y) })
            .map(|h| h.1)
    }

    /// Where `hit` is on screen now.
    fn rect_of(&self, hit: Hit) -> Option<R> {
        if let Some((c, _)) = &self.confirm {
            return match hit {
                Hit::DialogOk => Some(c.ok_r),
                Hit::DialogCancel => Some(c.cancel_r),
                _ => None,
            };
        }
        if let Hit::MoreRow(i) = hit {
            return self.top.bar.menu_rows().find(|(_, k)| *k == i as usize).map(|(r, _)| r);
        }
        let off = self.offset();
        self.hits.iter().find(|h| h.1 == hit).map(|&(r, _, s)| if s { up(r, off) } else { r })
    }

    /// Repaints the page after a scroll.
    fn scrolled(&mut self, cx: &mut Cx<Self>) {
        let bar = self.bar();
        if std::mem::replace(&mut self.barred, bar) != bar {
            return cx.mark_area(self.id, self.body());
        }
        let (id, view) = (self.id, self.body());
        cx.mark_scroll(id, view, self.scroller());
    }

    /// Gives the window the tint of its picture.
    fn retint(&mut self, cx: &mut Cx<Self>) {
        cx.set_tint(self.id, Some(self.backs.as_ref().and_then(|b| b.tint(0)).unwrap_or(OWN)));
    }

    /// `debug ...` for the screenshot tests.
    fn debug(&mut self, cx: &mut Cx<Self>, d: &str) {
        let (verb, arg) = d.split_once(' ').unwrap_or((d, ""));
        match verb {
            "hits" => lite_ui::hitmap::print(APP, self.w, self.h, |x, y| self.hit_at(x, y)),
            "add" => self.add(cx),
            "scroll" => {
                if self.scroller().by(arg.parse().unwrap_or(400.0)) {
                    self.scrolled(cx);
                }
            }
            "click" => {
                let mut at = arg.split_whitespace().filter_map(|v| v.parse::<f32>().ok());
                let (Some(x), Some(y)) = (at.next(), at.next()) else { return };
                self.pointer(cx, self.id, Pointer::Motion { x, y });
                self.pointer(cx, self.id, Pointer::Press { button: BTN_LEFT, x, y });
            }
            _ => {}
        }
    }

    /// Everything moved: lay out again and repaint the window.
    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        self.layout();
        self.fx.reset();
        cx.mark(self.id);
    }

    pub fn show_tab(&mut self, cx: &mut Cx<Self>, tab: usize) {
        if tab != self.tab || self.page.is_some() {
            self.tab = tab;
            self.page = None;
            self.save_state();
            self.relayout(cx);
        }
    }

    fn add(&mut self, cx: &mut Cx<Self>) {
        match self.tab {
            ALARMS => self.open_alarm(None),
            TIMERS => self.open_timer(),
            _ => self.open_city(),
        }
        self.page_scroll.reset();
        self.relayout(cx);
    }

    /// Runs a change; reloads and repaints after it, or shows that it failed.
    pub fn change(&mut self, cx: &mut Cx<Self>, f: impl FnOnce(&Db) -> Result<(), AppError>) {
        if let Err(e) = f(&self.db) {
            self.failed(e);
        }
        self.reload();
        self.fx.reset();
        cx.mark(self.id);
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        match hit {
            Hit::Tab(i) => self.show_tab(cx, i as usize),
            Hit::Add => self.add(cx),
            Hit::Tags => _ = self.tags_did(cx, Took { used: true, event: Some(TagEvent::Open), mark: None }),
            Hit::More | Hit::MoreRow(_) => {
                let pages = pages();
                let fill = self.fill(&pages);
                let chosen = match hit {
                    Hit::MoreRow(i) => self.top.menu_action(&fill, i as usize),
                    _ => None,
                };
                self.top.toggle_menu(&self.text, &fill, (self.w, self.h));
                cx.mark(self.id);
                if let Some(h) = chosen {
                    self.press(cx, h);
                }
            }
            Hit::Back => {
                self.page = None;
                self.relayout(cx);
            }
            Hit::RingSnooze(i) | Hit::RingStop(i) => {
                let Some(id) = self.rings.get(i as usize).map(|r| r.ring.id.clone()) else { return };
                let op = if matches!(hit, Hit::RingSnooze(_)) { "snooze" } else { "dismiss" };
                self.change(cx, |db| store::ring_op(db, USER, &id, op, store::now_ms()).map(|_| ()));
            }
            Hit::DialogCancel => {
                self.confirm = None;
                self.fx.reset();
                cx.mark(self.id);
            }
            Hit::DialogOk => {
                if let Some((_, id)) = self.confirm.take() {
                    self.page = None;
                    self.change(cx, |db| store::delete_alarm(db, USER, &id));
                }
            }
            Hit::Alarm(_) | Hit::AlarmSwitch(_) => self.press_alarms(cx, hit),
            Hit::TimerToggle(_) | Hit::TimerExtend(_) | Hit::TimerRestart(_) | Hit::TimerDelete(_) => self.press_timers(cx, hit),
            Hit::SwMain | Hit::SwSecondary => self.press_stopwatch(cx, hit),
            Hit::CityUp(_) | Hit::CityRemove(_) => self.press_world(cx, hit),
            _ => self.press_page(cx, hit),
        }
    }

    /// Closes the window; the app ends unless an alarm or a timer is pending.
    fn close_window(&mut self, cx: &mut Cx<Self>) {
        self.save_state();
        if self.next_due.is_none() && self.rings.is_empty() {
            cx.quit();
            return;
        }
        cx.destroy(self.id);
        self.shown = false;
        self.page = None;
        self.confirm = None;
        self.fx.reset();
        // The glyph caches and the picture go with the window.
        self.text = Text::new();
        self.backs = None;
    }

    fn open_window(&mut self, cx: &mut Cx<Self>) {
        if !self.shown {
            self.id = cx.open_window(window_spec());
            cx.set_window_controls(self.id, Some(top::CY));
            self.shown = true;
            self.backs = Backdrops::new().ok();
            self.retint(cx);
            self.reload();
        }
    }

    fn mark_fades(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            if let Some(r) = self.rect_of(h) {
                cx.mark_area(self.id, inflate(r, 2.0));
            }
        }
    }

    /// When the loop has to wake next.
    fn plan_wake(&mut self, now: Instant, now_ms: i64) {
        let at = |ms: i64| now + Duration::from_millis((ms - now_ms).max(0) as u64);
        // The next minute: alarms' "in ..." text, world times, clock jumps.
        let mut next = at((now_ms / 60_000 + 1) * 60_000 + 20);
        if let Some(d) = self.next_due {
            next = next.min(at(d));
        }
        if self.page.is_none() && self.tab == TIMERS {
            if let Some(t) = timers::next_second(&self.timers, now_ms) {
                next = next.min(at(t));
            }
        }
        if self.page.is_none() && self.tab == TIMERS {
            if let Some(t) = self.stopwatch_wake() {
                next = next.min(at(t));
            }
        }
        for d in [self.toast.deadline(), self.ringer.deadline(), self.tags.wake_in().map(|d| now + d)].into_iter().flatten() {
            next = next.min(d);
        }
        self.wake = Some(next);
    }
}

/// The pages, for the strip of the window's top.
fn pages() -> [(Hit, &'static str, &'static str); 3] {
    [
        (Hit::Tab(ALARMS as u8), i18n::t("plugin.clock.view.alarms"), "ui/bell"),
        (Hit::Tab(TIMERS as u8), i18n::t("plugin.clock.view.timers"), "ui/history"),
        (Hit::Tab(WORLD as u8), i18n::t("plugin.clock.view.world"), "ui/globe"),
    ]
}

fn window_spec() -> WindowSpec {
    WindowSpec { app_id: APP, title: i18n::t("plugin.clock.app").to_string(), size: (980, 640), min_size: (340, 420) }
}

fn ring_item(ring: Ring) -> RingItem {
    let timer = ring.kind == "timer";
    let title = if !ring.label.is_empty() {
        ring.label.clone()
    } else if timer {
        i18n::t("plugin.clock.ring.timer").to_string()
    } else {
        i18n::t("plugin.clock.ring.alarm").to_string()
    };
    let sub = if timer {
        i18n::t("plugin.clock.ring.timerDone").to_string()
    } else {
        i18n::tf("plugin.clock.ring.alarmAt", &[("time", &local_hm(ring.fired_at))])
    };
    let snooze = i18n::tf("plugin.clock.ring.snooze", &[("n", &ring.snooze_min.to_string())]);
    let zero = (0.0, 0.0, 0.0, 0.0);
    RingItem { ring, title, sub, snooze, r: zero, snooze_r: None, stop_r: zero }
}

impl Clock {
    /// What the top bar's window menu offers: the views, then the view's Add.
    fn menu_list(&self) -> Vec<(Hit, MenuEntry)> {
        let shown = if self.page.is_none() { self.tab } else { usize::MAX };
        let mut v: Vec<(Hit, MenuEntry)> = pages().into_iter().zip(TABS).map(|((h, name, icon), t)| (h, MenuEntry::section(0, name, Some(icon), t == shown))).collect();
        if self.page.is_none() {
            v.push((Hit::Add, MenuEntry::action(0, i18n::t(self.add_key()), Some("ui/plus"))));
        }
        use chrome::{Spot, Title};
        chrome::arrange(v, |h| if *h == Hit::Add { Spot::new(Title::File).keys("N") } else { Spot::new(Title::View) })
    }
}

impl App for Clock {
    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        chrome::numbered(self.menu_list())
    }

    fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, action: u32) {
        if let Some(hit) = chrome::pick(self.menu_list(), action) {
            if matches!(hit, Hit::Tab(_)) {
                self.page = None;
            }
            self.press(cx, hit);
        }
    }

    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        for (r, ..) in &self.hits {
            out.one(*r, lite_ui::access::Role::Item);
        }
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        self.close_window(cx);
    }

    /// `show` or `show <tab>`: a second start of the app, or a press on a
    /// desktop widget. `refresh`: a widget changed the data.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg.starts_with("show") {
            self.open_window(cx);
            if let Some(tab) = tab_of(msg) {
                self.show_tab(cx, tab);
            }
        } else if let Some(d) = msg.strip_prefix("debug ") {
            self.debug(cx, d);
        } else if msg == "pins" {
            self.tags.reload();
            self.tags.know(&self.preset_groups);
            if self.shown {
                self.relayout(cx);
            }
        } else if msg == "refresh" {
            self.reload_data();
            if self.shown {
                self.fx.reset();
                cx.mark(self.id);
            }
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        self.w = w as f32;
        self.h = h as f32;
        self.menu = None;
        self.top.bar.close_menu();
        self.layout();
        self.tags.resize((self.w, self.h));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Pointer::Enter { x, y } | Pointer::Motion { x, y } = ev {
            self.pointer = (x, y);
        }
        if let Some((m, snooze)) = &mut self.menu {
            match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    if m.pointer(&self.text, x, y) {
                        let r = m.area();
                        cx.mark_area(id, r);
                    }
                }
                Pointer::Press { x, y, .. } => {
                    let (hit, snooze) = (m.click(&self.text, x, y), *snooze);
                    if hit != Click::Inside {
                        self.menu = None;
                        cx.mark(id);
                    }
                    if let Click::Item(i) = hit {
                        self.press(cx, if snooze { Hit::Snooze(i as u8) } else { Hit::Sound(i as u8) });
                    }
                }
                _ => {}
            }
            return;
        }
        if self.confirm.is_none() {
            let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (self.w, self.h));
            if self.tags_did(cx, took) {
                return;
            }
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit_at(x, y) {
                Some(h) => {
                    self.pointer = (x, y);
                    self.press(cx, h);
                }
                None if self.confirm.is_some() => {
                    self.confirm = None;
                    cx.mark(id);
                }
                // The header stands for a title bar: dragging it moves the window.
                None if self.top.bar.menu_open() => {
                    self.top.bar.close_menu();
                    cx.mark(id);
                }
                None if y < top::H => cx.begin_move(id),
                None => self.blur(cx),
            },
            Pointer::Scroll { dy } => {
                let (x, y) = self.pointer;
                if self.confirm.is_some() {
                    return;
                }
                if let Some(Hit::SpinUp(i) | Hit::SpinDown(i) | Hit::SpinValue(i)) = self.hit_at(x, y) {
                    self.spin_wheel(cx, i, dy);
                    return;
                }
                if self.scroller().by(dy) {
                    self.scrolled(cx);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(took) = self.tags.key(k) {
            self.tags_did(cx, took);
            return;
        }
        if self.menu.take().is_some() {
            cx.mark(self.id);
            return;
        }
        if self.top.bar.close_menu().is_some() {
            cx.mark(self.id);
            return;
        }
        if self.confirm.is_some() {
            match k.code {
                keys::code::ESC => self.press(cx, Hit::DialogCancel),
                keys::code::ENTER => self.press(cx, Hit::DialogOk),
                _ => {}
            }
            return;
        }
        if self.page.is_some() {
            self.page_key(cx, k);
            return;
        }
        if k.ctrl || k.alt {
            return;
        }
        match k.code {
            keys::code::LEFT | keys::code::RIGHT => {
                let at = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
                self.show_tab(cx, TABS[(at + if k.code == keys::code::LEFT { 2 } else { 1 }) % 3]);
            }
            _ => match (k.ch, self.tab) {
                (Some('n' | 'N' | '+'), _) => self.add(cx),
                (Some(' '), TIMERS) => self.press(cx, Hit::SwMain),
                (Some('l' | 'L'), TIMERS) if self.sw.sw.running() => self.press(cx, Hit::SwSecondary),
                _ => {}
            },
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        let now_ms = store::now_ms();
        if self.next_due.is_some_and(|d| now_ms >= d) {
            // Something rings or ends: everything is read again.
            self.reload();
            self.fx.reset();
            cx.mark(self.id);
        } else if now_ms / 60_000 != self.minute {
            self.refresh_minute();
            if self.page.is_none() {
                self.layout();
                // The timers have their own: only the bar tells the time there.
                cx.mark_area(self.id, if self.tab == TIMERS { self.top.area() } else { self.body() });
            }
        }
        if !self.shown {
            if std::mem::take(&mut self.new_ring) {
                self.open_window(cx);
            } else if self.next_due.is_none() && self.rings.is_empty() {
                cx.quit();
            }
        }
        self.new_ring = false;
        if self.page.is_none() {
            if self.tab == TIMERS {
                self.tick_timers(cx, now_ms);
                self.tick_stopwatch(cx, now_ms);
            }
        }
        if self.toast.expire(now) {
            if let Some(r) = self.toast.rect {
                cx.mark_area(self.id, inflate(r, 14.0));
            }
        }
        if let Some(r) = self.tags.tick(&self.text, (self.w, self.h)) {
            cx.mark_area(self.id, r);
        }
        self.ringer.poll(now);
        self.mark_fades(cx);
        self.scrolled(cx);
        self.plan_wake(now, now_ms);
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.tags.animating() || self.scroll[self.tab].running() || self.page_scroll.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        self.wake.map(|w| w.saturating_duration_since(Instant::now()))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        self.backs.iter().map(Backdrops::fd).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.backs.as_mut().is_some_and(Backdrops::take) {
            self.retint(cx);
            cx.mark(self.id);
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.refresh_face();
        self.relayout(cx);
    }
}

fn main() {
    // `lite-clock --mcp`: the MCP server on stdin/stdout, no window.
    if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
        std::process::exit(mcp::run());
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    let path = lite_core::paths::data_dir("clock").join("clock.db");
    let db = Db::open_file(&path).map_err(|e| eprintln!("{APP}: {}: {e}", path.display())).ok();
    if let Some(Err(e)) = db.as_ref().map(|db| db.migrate(MIGRATIONS)) {
        eprintln!("{APP}: migrations: {e}");
    }
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--widgets") {
        // The widgets say when the clock's data cannot be read.
        widget::run(db);
        return;
    }
    let Some(db) = db else { std::process::exit(1) };
    // `background` (the MCP server set an alarm or a timer and no app runs):
    // start without a window, only to ring; a running app just reads again.
    let background = arg.as_deref() == Some("background");
    // Already running (maybe without a window): show it there.
    let msg = if background { "refresh".to_string() } else { arg.filter(|a| a.starts_with("show")).unwrap_or_else(|| "show".to_string()) };
    if app::send(APP, &msg) {
        return;
    }
    let (saved_tab, sw) = load_state();
    let tab = tab_of(&msg).unwrap_or(saved_tab);
    app::run(APP, |cx: &mut Cx<Clock>| {
        // No window yet: an id no surface has; `open_window` makes the real one.
        let id = if background { Id::MAX } else { cx.open_window(window_spec()) };
        cx.set_window_controls(id, Some(top::CY));
        cx.set_tint(id, Some(OWN));
        let mut tags = Pinned::new(APP, false);
        tags.icon = icons::timer;
        tags.extras = vec![("preset:", 10, i18n::t("plugin.clock.action.delete"), "ui/trash")];
        let mut c = Clock {
            id,
            w: 980.0,
            h: 640.0,
            text: Text::new(),
            db,
            tab,
            page: None,
            confirm: None,
            toast: feedback::Toast::default(),
            rings: Vec::new(),
            alarms: Vec::new(),
            timers: Vec::new(),
            presets: Vec::new(),
            preset_groups: Vec::new(),
            tags,
            tags_y: 0.0,
            menu: None,
            cities: Vec::new(),
            sw: stopwatch::SwView::new(sw),
            top: Top::default(),
            head: Head::default(),
            face: face::Face::default(),
            backs: if background { None } else { Backdrops::new().ok() },
            barred: false,
            empty: feedback::Empty::default(),
            empty_r: None,
            scroll: Default::default(),
            page_scroll: Scroll::default(),
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            pointer: (0.0, 0.0),
            next_due: None,
            minute: 0,
            wake: None,
            ringer: sound::Ringer::default(),
            shown: !background,
            new_ring: false,
        };
        c.reload();
        c
    });
}
