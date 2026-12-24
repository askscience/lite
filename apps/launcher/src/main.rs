//! lite-launcher: the app launcher, over the whole screen in the tone of the window in
//! use: the search in large words and the installed apps, the running ones first.
//!
//! Typing filters the apps and chooses the first; arrows move the choice, Enter opens it,
//! Esc or a click outside closes. A dot marks the running apps: opening one goes to its
//! window, a middle click or Shift+Enter opens another copy. A right click pins an app to
//! the dock or unpins it. Under the apps the search shows settings and files ([`find`]).
//!
//! It is laid out ([`grid`]) when what it shows changes; typing and moving the choice
//! paint only what they change.
//!
//! `lite-launcher open|close|toggle` controls the running launcher (or starts it open);
//! `up` and `down` are the three-finger swipes, shared with lite-overview.

mod find;
mod grid;

use std::os::fd::BorrowedFd;

use lite_core::apps::{self, App as DesktopApp};
use lite_core::overlay::Overlay;
use lite_core::sway::{self, Ipc, Win};
use lite_core::theme::{app_icon, BAR_H};
use lite_core::{bus, Settings};
use lite_ui::access::{self, Info, Role};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect, tone_body};
use lite_ui::color::{fade, mix};
use lite_ui::scroll::Scroll;
use lite_ui::text::{baseline, Metrics, Spaced};
use lite_ui::{geom, i18n, icon, inside, keys, parts, theme, Canvas, Key, Text, Weight, R};

use grid::{Counts, Grid, Heading, Look, Way};

/// The tone goes over to the page within this height.
const TONE: f32 = 420.0;
/// Between the letters of the search, in its size.
const SPACING: f32 = -0.035;
const LABEL: f32 = 13.0;
/// The icon under the pointer grows this much and goes up this far.
const GROWN: f32 = 1.07;
const LIFT: f32 = 2.0;
/// The keys of the fades: the tiles from 0 on, and the round button.
const BUTTON: usize = usize::MAX;

/// What the panel shows: the search, the grid and their state.
struct View {
    text: Text,
    apps: Vec<DesktopApp>,
    /// Each app's window to go to, the focused one first ([`running`]).
    windows: Vec<Option<i64>>,
    query: String,
    /// The apps shown, as places in `apps`: the running ones first while nothing is
    /// searched.
    list: Vec<usize>,
    /// Their names, as far as they fit.
    names: Vec<String>,
    /// Settings and files that match, after the apps.
    rows: Vec<find::Row>,
    /// Counts through the apps shown, then the rows. Nothing before something is typed
    /// or pointed at.
    chosen: Option<usize>,
    /// The pointer chose it: its icon rises.
    pointed: bool,
    /// The size of the surface, once it is known, and the places in it.
    size: (f32, f32),
    look: Look,
    grid: Grid,
    scroll: Scroll,
    scrolling: bool,
    fx: Fades<usize>,
}

/// The window of each app of `apps` in `list`: the focused one, else the first.
fn running(apps: &[DesktopApp], list: &[Win]) -> Vec<Option<i64>> {
    apps.iter()
        .map(|a| {
            let mut own = list.iter().filter(|w| a.owns(&w.app_id));
            let first = own.clone().next();
            own.find(|w| w.focused).or(first).map(|w| w.id)
        })
        .collect()
}

impl View {
    fn new() -> View {
        View {
            text: Text::new(),
            apps: Vec::new(),
            windows: Vec::new(),
            query: String::new(),
            list: Vec::new(),
            names: Vec::new(),
            rows: Vec::new(),
            chosen: None,
            pointed: false,
            size: (0.0, 0.0),
            look: Look::of(1024.0, 600.0, 0.0),
            grid: Grid::default(),
            scroll: Scroll::default(),
            scrolling: false,
            fx: Fades::default(),
        }
    }

    /// The apps for what is typed, the running ones first when nothing is; how many of
    /// those there are.
    fn filtered(&self) -> (Vec<usize>, usize) {
        let q = self.query.trim().to_lowercase();
        if !q.is_empty() {
            let has = |a: &DesktopApp| a.name.to_lowercase().contains(&q) || a.exec.to_lowercase().contains(&q);
            return ((0..self.apps.len()).filter(|&i| has(&self.apps[i])).collect(), 0);
        }
        let runs = |i: &usize| self.windows.get(*i).is_some_and(Option::is_some);
        let (mut list, rest): (Vec<usize>, Vec<usize>) = (0..self.apps.len()).partition(runs);
        let open = list.len();
        list.extend(rest);
        (list, open)
    }

    /// Lays out what there is to show now.
    fn lay_out(&mut self) {
        let (list, open) = self.filtered();
        let settings = self.rows.iter().filter(|r| r.is_setting()).count();
        let counts = Counts { searching: !self.query.trim().is_empty(), open, apps: list.len(), settings, files: self.rows.len() - settings };
        self.look = Look::of(self.size.0, self.size.1, BAR_H as f32);
        self.grid = grid::lay_out(&self.look, self.size, counts);
        self.scroll.layout(self.grid.height, self.grid.view.3);
        let room = self.grid.tiles.first().map_or(0.0, |t| t.2 - 12.0);
        self.names = list.iter().map(|&i| self.text.fit(&self.apps[i].name, LABEL, Weight::Regular, room)).collect();
        self.list = list;
        let n = self.grid.tiles.len();
        self.chosen = self.chosen.filter(|_| n > 0).map(|c| c.min(n - 1));
    }

    /// Where tile `i` is now.
    fn tile(&self, i: usize) -> Option<R> {
        self.grid.tiles.get(i).map(|t| (t.0, t.1 - self.scroll.offset(), t.2, t.3))
    }

    /// What tile `i` covers when it is lit.
    fn area(&self, i: usize) -> Option<R> {
        if i == BUTTON {
            return Some(geom::inflate(self.grid.button, 2.0));
        }
        // A row's light reaches past its words.
        let t = geom::inflate(self.tile(i)?, 13.0);
        let top = t.1.max(self.grid.view.1);
        Some((t.0, top, t.2, (t.1 + t.3 - top).max(0.0)))
    }

    fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        if inside(self.grid.button, x, y) {
            return Some(BUTTON);
        }
        if !inside(self.grid.view, x, y) {
            return None;
        }
        let y = y + self.scroll.offset();
        self.grid.tiles.iter().position(|t| inside(*t, x, y))
    }

    fn paint(&mut self, cv: &mut Canvas) {
        let size = (cv.width() as f32, cv.height() as f32);
        if self.size != size {
            self.size = size;
            self.lay_out();
        }
        let th = theme::current();
        let whole = (0.0, 0.0, size.0, size.1);
        tone_body(cv, whole, 0.0, TONE, th.color("palette.tone"), th.color("palette.panel"));
        self.paint_search(cv);
        let view = self.grid.view;
        if self.scroll.scrolls() {
            clipped(cv, view, |cv| self.paint_content(cv));
        } else {
            self.paint_content(cv);
        }
        self.scroll.paint_bar(cv, view);
    }

    fn paint_search(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let (r, b, px) = (self.grid.search, self.grid.button, self.look.words);
        access::add(cv, b, || Info::button(i18n::t("launcher.search")));
        {
            let _q = access::quiet(cv);
            IconButton::new("ui/search").soft().size(self.look.button_icon).paint(cv, b, self.fx.get(BUTTON));
        }
        let room = b.0 - 16.0 - r.0;
        if !cv.visible(r.0, r.1, room, r.3) {
            return;
        }
        let base = baseline(r.1, r.3, px);
        let caret = |cv: &mut Canvas, x: f32| {
            let h = (px * 1.17).round();
            fill_rect(cv, x.round(), (r.1 + (r.3 - h) / 2.0).round(), 2.0, h, th.color("palette.accent"));
        };
        if self.query.is_empty() {
            let hint = i18n::t("lite.launcher.search");
            let w = Spaced(&self.text, SPACING).width(hint, px, Weight::Light);
            // Words too long for a narrow screen are smaller.
            let size = if w > room { (px * room / w).floor() } else { px };
            self.text.draw_spaced(cv, hint, r.0, baseline(r.1, r.3, size), size, Weight::Light, SPACING, th.color("palette.muted"));
            return caret(cv, r.0);
        }
        // The end of what is typed stays in sight.
        let w = Spaced(&self.text, SPACING).width(&self.query, px, Weight::Light);
        let x = r.0 - (w + 4.0 - room).max(0.0);
        let (text, query) = (&mut self.text, &self.query);
        clipped(cv, (r.0 - 2.0, r.1 - 8.0, room + 2.0, r.3 + 16.0), |cv| {
            let end = text.draw_spaced(cv, query, x, base, px, Weight::Light, SPACING, th.color("palette.text"));
            caret(cv, end + 1.0);
        });
    }

    fn paint_content(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let off = self.scroll.offset();
        let muted = th.color("palette.muted");
        for (r, h) in &self.grid.headings {
            let words = i18n::t(match h {
                Heading::Open => "lite.launcher.open",
                Heading::All => "plugins.categoryAll",
                Heading::Settings => "hud.settings",
                Heading::Files => "chat.toolCard.family.files",
            });
            self.text.draw_fit(cv, words, r.0, baseline(r.1 - off, r.3, LABEL), LABEL, Weight::Bold, muted, r.2);
        }
        if self.grid.tiles.is_empty() && !self.query.trim().is_empty() {
            let v = self.grid.view;
            self.text.draw(cv, i18n::t("lite.launcher.nothing"), self.grid.search.0, baseline(v.1 + 14.0, 24.0, 14.0), 14.0, Weight::Regular, muted);
            return;
        }
        let ink = (th.color("palette.text"), th.accent_ink());
        for n in 0..self.grid.tiles.len() {
            let Some(r) = self.tile(n) else { break };
            if !cv.visible(r.0 - 12.0, r.1, r.2 + 24.0, r.3) {
                continue;
            }
            if n < self.list.len() {
                self.paint_app(cv, n, r, ink);
            } else {
                self.paint_row(cv, n, r);
            }
        }
    }

    fn paint_app(&mut self, cv: &mut Canvas, n: usize, r: R, (plain, accent): (lite_ui::tiny_skia::Color, lite_ui::tiny_skia::Color)) {
        let (i, look, lit) = (self.list[n], self.look, self.fx.get(n));
        let app = &self.apps[i];
        access::add(cv, r, || Info::new(Role::Item, &app.name).on(self.chosen == Some(n)));
        let _q = access::quiet(cv);
        if lit > 0.004 {
            let th = theme::current();
            fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(18.0), fade(th.color("palette.soft"), lit));
        }
        let ink = mix(plain, accent, lit);
        let up = if self.pointed { lit } else { 0.0 };
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + look.over + look.icon / 2.0 - LIFT * up);
        // In steps of a pixel of the screen, each made once.
        let k = cv.scale();
        let size = (look.icon * (1.0 + (GROWN - 1.0) * up) * k).round() / k;
        let glyph = app.lite_icon.as_deref().filter(|name| icon::exists(name));
        if !glyph.is_some_and(|name| icon::draw(cv, name, cx, cy, size, ink)) {
            // Another program's picture, made for one size.
            app_icon(cv, &mut self.text, Some(app), &app.name, (cx - look.icon / 2.0).round(), (cy - look.icon / 2.0).round(), look.icon);
        }
        let y = r.1 + look.over + look.icon + look.gap;
        self.text.draw_center(cv, &self.names[n], cx, baseline(y, theme::line(18.8), LABEL), LABEL, Weight::Regular, ink);
        if self.windows.get(i).is_some_and(Option::is_some) {
            fill_circle(cv, cx, r.1 + r.3 - look.dot, 2.0, accent);
        }
    }

    fn paint_row(&mut self, cv: &mut Canvas, n: usize, r: R) {
        let Some(row) = self.rows.get(n - self.list.len()) else { return };
        access::add(cv, r, || Info::new(Role::Row, &row.title).on(self.chosen == Some(n)));
        let _q = access::quiet(cv);
        let th = theme::current();
        let lit = self.fx.get(n);
        if lit > 0.004 {
            fill_rrect(cv, r.0 - 12.0, r.1, r.2 + 24.0, r.3, th.num("style.control_radius"), fade(th.color("palette.soft"), lit));
        }
        icon::draw(cv, row.icon(), r.0 + 11.0, r.1 + r.3 / 2.0, 22.0, th.color("palette.accent"));
        parts::row_text(cv, &mut self.text, r, r.0 + 36.0, r.2 - 36.0, &row.title, &row.sub, false);
    }
}

struct Launcher {
    ov: Overlay,
    v: View,
    /// Settings and files, from the first letter typed until it closes.
    finder: Option<find::Finder>,
    /// A selection fade is running.
    fx_running: bool,
}

impl Launcher {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if self.ov.is_open() {
            return;
        }
        // New installs show up; the dock learns about them too.
        self.v.apps = apps::load(i18n::language());
        bus::send(bus::DOCK, "reload");
        let tree = Ipc::connect_to("[]").and_then(|mut i| i.tree()).unwrap_or_default();
        self.v.windows = running(&self.v.apps, &sway::windows_in(&tree));
        self.v.query.clear();
        self.v.rows.clear();
        self.finder = None;
        self.v.chosen = None;
        self.v.scroll.reset();
        self.v.scrolling = false;
        self.v.fx.reset();
        if self.v.size.0 > 0.0 {
            self.v.lay_out();
        }
        self.ov.open(cx);
        self.ov.stand_over(cx, sway::window_in_use(&tree).as_deref());
    }

    /// Opens the chosen app, or goes to its window; `again` always opens a copy.
    fn launch_chosen(&mut self, cx: &mut Cx<Self>, again: bool) {
        let Some(at) = self.v.chosen else { return };
        if let Some(r) = at.checked_sub(self.v.list.len()).and_then(|k| self.v.rows.get(k)) {
            r.open();
            return self.close(cx);
        }
        if let Some(&i) = self.v.list.get(at) {
            match self.v.windows.get(i).copied().flatten().filter(|_| !again) {
                Some(id) => {
                    lite_core::sway::run_once(&format!("[con_id={id}] focus"));
                }
                None => apps::launch(&self.v.apps[i]),
            }
            self.close(cx);
        }
    }

    /// Closes; the names of the files go now, the rows with the picture.
    fn close(&mut self, cx: &mut Cx<Self>) {
        self.finder = None;
        self.ov.close(cx);
    }

    /// The rows for what is typed now.
    fn search(&mut self) {
        if self.finder.is_none() && !self.v.query.trim().is_empty() {
            self.finder = find::Finder::start();
        }
        self.v.rows = self.finder.as_ref().map(|f| f.rows(&self.v.query)).unwrap_or_default();
    }

    /// Chooses tile `n`, with the pointer or the keys: the light goes over to it.
    fn choose(&mut self, n: Option<usize>, pointed: bool) {
        self.v.chosen = n;
        self.v.pointed = pointed;
        self.v.fx.hover(n);
    }

    /// Something else is typed: the first of what it finds is chosen.
    fn typed(&mut self, cx: &mut Cx<Self>) {
        let (list, end) = (std::mem::take(&mut self.v.list), self.v.grid.height);
        let rows = std::mem::take(&mut self.v.rows);
        let was = (self.v.chosen, self.v.grid.headings.len(), self.v.scroll.offset());
        self.search();
        self.v.scroll.reset();
        self.v.chosen = Some(0).filter(|_| !self.v.query.trim().is_empty());
        self.v.lay_out();
        let Some(id) = self.ov.id else { return };
        let s = self.v.grid.search;
        cx.mark_area(id, (s.0 - 4.0, s.1 - 8.0, s.2 + 8.0, s.3 + 16.0));
        if list == self.v.list && rows == self.v.rows && was == (self.v.chosen, self.v.grid.headings.len(), 0.0) {
            return;
        }
        self.v.pointed = false;
        self.v.fx.light(self.v.chosen);
        self.mark_content(cx, 0.0, end);
    }

    /// Paints what scrolls again, from `from` on: as far as it reaches now, and reached
    /// before (`was` high).
    fn mark_content(&self, cx: &mut Cx<Self>, from: f32, was: f32) {
        let Some(id) = self.ov.id else { return };
        let v = self.v.grid.view;
        let top = v.1.max(from);
        // Without results a line says so.
        let end = v.1 + self.v.grid.height.max(was).max(60.0).min(v.3);
        cx.mark_area(id, (v.0, top, v.2, (end - top).max(0.0)));
    }
}

impl App for Launcher {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let v = &mut self.v;
        self.ov.paint(cv, |cv| v.paint(cv));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => match self.v.tile_at(x, y) {
                Some(BUTTON) => {
                    self.v.fx.hover(Some(BUTTON));
                }
                // What is chosen stays while something is typed: Enter opens it.
                None if self.v.query.is_empty() => self.choose(None, true),
                None if self.v.fx.current() == Some(BUTTON) => self.choose(self.v.chosen, true),
                None => {}
                n if n != self.v.chosen || self.v.fx.current() != n => self.choose(n, true),
                _ => {}
            },
            Pointer::Press { button: b @ (BTN_LEFT | BTN_MIDDLE), x, y } => match self.v.tile_at(x, y) {
                // As Enter does.
                Some(BUTTON) => self.launch_chosen(cx, b == BTN_MIDDLE),
                Some(n) => {
                    self.v.chosen = Some(n);
                    self.launch_chosen(cx, b == BTN_MIDDLE);
                }
                None if !inside(self.v.grid.search, x, y) => self.close(cx),
                None => {}
            },
            Pointer::Scroll { dy } => self.v.scrolling |= self.v.scroll.by(dy),
            Pointer::Press { button: BTN_RIGHT, x, y } => {
                // Right click on a tile pins or unpins the app.
                if let Some(&i) = self.v.tile_at(x, y).and_then(|n| self.v.list.get(n)) {
                    let mut s = Settings::load();
                    s.toggle_pin(&self.v.apps[i].id);
                    s.save();
                    bus::settings_changed();
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.ov.is_open() {
            return;
        }
        let way = match k.code {
            keys::code::ESC => return self.close(cx),
            keys::code::ENTER => return self.launch_chosen(cx, k.shift),
            keys::code::BACKSPACE => {
                if !self.v.query.is_empty() {
                    let cut = lite_ui::emoji::prev(&self.v.query, self.v.query.len());
                    self.v.query.truncate(cut);
                    self.typed(cx);
                }
                return;
            }
            keys::code::LEFT => Way::Left,
            keys::code::RIGHT => Way::Right,
            keys::code::UP => Way::Up,
            keys::code::DOWN => Way::Down,
            _ => {
                if let Some(c) = k.text().filter(|_| self.v.query.chars().count() < 40) {
                    self.v.query.push(c);
                    self.typed(cx);
                }
                return;
            }
        };
        if self.v.grid.tiles.is_empty() {
            return;
        }
        // The first arrow chooses the first app.
        let to = self.v.chosen.map_or(0, |at| grid::step(&self.v.grid.tiles, at, way));
        if self.v.chosen != Some(to) {
            self.choose(Some(to), false);
            let (t, top) = (self.v.grid.tiles[to], self.v.grid.view.1);
            // With its heading, when it is in the first line under one.
            self.v.scrolling |= self.v.scroll.reveal_page(t.1 - top - 32.0, t.1 + t.3 - top + 6.0);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if self.ov.message(cx, msg) {
            return;
        }
        match msg {
            "open" => self.open(cx),
            "close" => self.close(cx),
            "toggle" if self.ov.is_open() => self.close(cx),
            "toggle" => self.open(cx),
            // The three-finger swipes: up pulls the launcher back, else shows every
            // window; down pulls the overview back, else opens the launcher.
            "up" if self.ov.is_open() => self.close(cx),
            "up" => bus::send_or_start(bus::OVERVIEW, "open"),
            "down" if bus::send(bus::OVERVIEW, "down") => {}
            "down" => self.open(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.v.fx.running();
        self.fx_running = !running.is_empty();
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) else { return };
        for r in running.into_iter().filter_map(|n| self.v.area(n)) {
            cx.mark_area(id, r);
        }
        if self.v.scrolling {
            self.v.scrolling = self.v.scroll.running();
            cx.mark_area(id, self.v.grid.view);
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.finder.iter().filter_map(find::Finder::bell).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.finder.as_mut().is_some_and(find::Finder::take) {
            let (rows, end, from) = (std::mem::take(&mut self.v.rows), self.v.grid.height, self.v.grid.found);
            self.search();
            if rows != self.v.rows {
                self.v.lay_out();
                if self.v.chosen.is_none() && !self.v.query.trim().is_empty() && !self.v.grid.tiles.is_empty() {
                    self.choose(Some(0), false);
                }
                let off = self.v.scroll.offset();
                self.mark_content(cx, from - off - 30.0, end);
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running || self.v.scrolling)
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        // Larger text needs more room.
        self.v.lay_out();
        cx.mark_all();
    }
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-launcher", include_str!("../i18n/en.json"));
    // The swipes' words; with no launcher running they mean their first half.
    if let Some(m) = std::env::args().nth(1).filter(|a| a == "up" || a == "down") {
        if !bus::send(bus::LAUNCHER, &m) {
            bus::send_or_start(if m == "up" { bus::OVERVIEW } else { bus::LAUNCHER }, "open");
        }
        return;
    }
    let start_open = bus::panel_command_line(bus::LAUNCHER);
    app::run(bus::LAUNCHER, |cx: &mut Cx<Launcher>| {
        let mut l = Launcher {
            ov: Overlay::new("lite-launcher", "panel.menu_backdrop"),
            v: View::new(),
            finder: None,
            fx_running: false,
        };
        if start_open {
            l.open(cx);
        }
        l
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> DesktopApp {
        apps::read(id, &format!("[Desktop Entry]\nName={id}\nExec={id}\n"), "").unwrap()
    }

    #[test]
    fn the_running_apps_come_first_until_something_is_typed() {
        let mut v = View::new();
        v.apps = ["books", "mail", "music"].map(app).into();
        v.windows = vec![None, None, Some(4)];
        assert_eq!(v.filtered(), (vec![2, 0, 1], 1));
        v.query = " M".into();
        assert_eq!(v.filtered(), (vec![1, 2], 0));
        v.query = "none".into();
        assert_eq!(v.filtered(), (vec![], 0));
    }

    #[test]
    fn the_choice_stays_on_what_there_is() {
        let mut v = View::new();
        v.apps = ["books", "mail", "music"].map(app).into();
        v.size = (1024.0, 570.0);
        v.chosen = Some(2);
        v.query = "b".into();
        v.lay_out();
        assert_eq!((v.chosen, v.grid.tiles.len()), (Some(0), 1));
        let t = v.grid.tiles[0];
        assert_eq!(v.tile_at(t.0 + 5.0, t.1 + 5.0), Some(0));
        assert_eq!(v.tile_at(v.grid.button.0 + 5.0, v.grid.button.1 + 5.0), Some(BUTTON));
        v.query = "none".into();
        v.lay_out();
        assert_eq!(v.chosen, None);
    }
}
