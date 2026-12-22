//! lite-launcher: the app launcher, a full-screen panel with a search field and a
//! grid of the installed apps.
//!
//! Typing filters the grid; arrows move the selection, Enter opens it, Esc or a click
//! outside closes. A dot marks the running apps: opening one goes to its window, a
//! middle click opens another copy. A right click pins an app to the dock or unpins it.
//!
//! `lite-launcher open|close|toggle` controls the running launcher (or starts it open);
//! `up` and `down` are the three-finger swipes, shared with lite-overview.

use lite_core::apps::{self, App as DesktopApp};
use lite_core::overlay::Overlay;
use lite_core::sway::{Ipc, Win};
use lite_core::theme::{app_icon, c, n};
use lite_core::{bus, Settings};
use lite_ui::i18n;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::canvas::{fill_circle, fill_rect, fill_rrect};
use lite_ui::{icons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

const TILE_W: f32 = 112.0;
const TILE_H: f32 = 108.0;

/// What the panel shows: the search, the grid and their state.
struct View {
    text: Text,
    apps: Vec<DesktopApp>,
    /// Each app's window to go to, the focused one first ([`running`]).
    windows: Vec<Option<i64>>,
    query: String,
    selected: usize,
    /// The first row shown; it follows the chosen tile unless the wheel moved it.
    top: usize,
    follow: bool,
    wheel: f32,
    /// Tiles of the last frame (area, position in the filtered list).
    tiles: Vec<(R, usize)>,
    search_rect: R,
    sel_fx: Fades<usize>,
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
    fn filtered(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        (0..self.apps.len())
            .filter(|&i| q.is_empty() || self.apps[i].name.to_lowercase().contains(&q) || self.apps[i].exec.to_lowercase().contains(&q))
            .collect()
    }

    fn paint(&mut self, cv: &mut Canvas) {
        self.tiles.clear();
        let (w, h) = (cv.width() as f32, cv.height() as f32);

        // Search field.
        let sw = (w - 64.0).min(460.0);
        let (sx, sy, sh) = (((w - sw) / 2.0).round(), 14.0, 40.0);
        self.search_rect = (sx, sy, sw, sh);
        fill_rrect(cv, sx, sy, sw, sh, sh / 2.0, c("launcher.search"));
        icons::search(cv, sx + 24.0, sy + sh / 2.0, 18.0, c("launcher.search_icon"));
        let tx = sx + 42.0;
        if self.query.is_empty() {
            self.text.draw(cv, i18n::t("lite.launcher.search"), tx, sy + 26.0, 15.0, Weight::Regular, c("launcher.placeholder"));
            fill_rect(cv, tx - 2.0, sy + 11.0, 1.5, 18.0, c("control.cursor"));
        } else {
            let end = self.text.draw(cv, &self.query, tx, sy + 26.0, 15.0, Weight::Regular, c("palette.text"));
            fill_rect(cv, end + 1.0, sy + 11.0, 1.5, 18.0, c("control.cursor"));
        }

        // Grid of apps.
        let list = self.filtered();
        if self.selected >= list.len() {
            self.selected = list.len().saturating_sub(1);
        }
        if list.is_empty() {
            let msg = i18n::t("lite.launcher.nothing");
            let mw = self.text.width(msg, 15.0, Weight::Regular);
            self.text.draw(cv, msg, ((w - mw) / 2.0).round(), 120.0, 15.0, Weight::Regular, c("launcher.placeholder"));
            return;
        }
        let cols = (((w - 64.0) / TILE_W).floor() as usize).clamp(1, 7).min(list.len());
        let gw = cols as f32 * TILE_W;
        let x0 = ((w - gw) / 2.0).round();
        let y0 = 82.0;
        let icon = apps::ICON as f32;
        let (sel_strength, label_color, dot) = (n("launcher.selected"), c("launcher.label"), c("dock.dot"));
        // The rows that fit, from `top`; the chosen tile's row is always among them.
        let fit = (((h - y0) / TILE_H).floor() as usize).max(1);
        let rows = list.len().div_ceil(cols);
        if self.follow {
            let row = self.selected / cols;
            self.top = self.top.clamp((row + 1).saturating_sub(fit), row);
        }
        self.top = self.top.min(rows.saturating_sub(fit));
        for (n, &i) in list.iter().enumerate().skip(self.top * cols) {
            let (c, r) = (n % cols, n / cols - self.top);
            let (x, y) = (x0 + c as f32 * TILE_W, y0 + r as f32 * TILE_H);
            if r >= fit {
                break;
            }
            let rect = (x + 4.0, y + 2.0, TILE_W - 8.0, TILE_H - 4.0);
            widgets::highlight(cv, rect, 14.0, sel_strength, self.sel_fx.get(n));
            let name = self.apps[i].name.clone();
            app_icon(cv, &mut self.text, Some(&self.apps[i]), &name, x + (TILE_W - icon) / 2.0, y + 14.0, icon);
            let label = self.text.fit(&name, 13.0, Weight::Regular, TILE_W - 16.0);
            let lw = self.text.width(&label, 13.0, Weight::Regular);
            self.text.draw(cv, &label, (x + (TILE_W - lw) / 2.0).round(), y + 88.0, 13.0, Weight::Regular, label_color);
            if self.windows.get(i).is_some_and(Option::is_some) {
                fill_circle(cv, x + TILE_W / 2.0, y + 97.0, 2.0, dot);
            }
            self.tiles.push((rect, n));
        }
    }

    fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        self.tiles.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, n)| *n)
    }

    /// Tiles per row in the last frame.
    fn columns(&self) -> usize {
        let Some((first, _)) = self.tiles.first() else { return 1 };
        self.tiles.iter().filter(|(r, _)| (r.1 - first.1).abs() < 1.0).count().max(1)
    }
}

struct Launcher {
    ov: Overlay,
    v: View,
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
        let list = Ipc::connect_to("[]").map(|mut i| i.windows()).unwrap_or_default();
        self.v.windows = running(&self.v.apps, &list);
        self.v.query.clear();
        self.v.selected = 0;
        self.v.top = 0;
        self.v.follow = true;
        self.v.sel_fx.reset();
        self.v.sel_fx.hover(Some(0));
        self.ov.open(cx);
    }

    /// Opens the chosen app, or goes to its window; `again` always opens a copy.
    fn launch_selected(&mut self, cx: &mut Cx<Self>, again: bool) {
        if let Some(&i) = self.v.filtered().get(self.v.selected) {
            match self.v.windows.get(i).copied().flatten().filter(|_| !again) {
                Some(id) => {
                    lite_core::sway::run_once(&format!("[con_id={id}] focus"));
                }
                None => apps::launch(&self.v.apps[i]),
            }
            self.ov.close(cx);
        }
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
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
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some(n) = self.v.tile_at(x, y).filter(|&n| n != self.v.selected) {
                    self.v.selected = n;
                    self.v.sel_fx.hover(Some(n));
                }
            }
            Pointer::Press { button: b @ (BTN_LEFT | BTN_MIDDLE), x, y } => match self.v.tile_at(x, y) {
                Some(n) => {
                    self.v.selected = n;
                    self.launch_selected(cx, b == BTN_MIDDLE);
                }
                None if !inside(self.v.search_rect, x, y) => self.ov.close(cx),
                None => {}
            },
            Pointer::Scroll { dy } => {
                // A row for every notch of a wheel, or for as much of a touchpad's way.
                self.v.wheel += dy;
                if self.v.wheel.abs() < 15.0 {
                    return;
                }
                let down = std::mem::take(&mut self.v.wheel) > 0.0;
                self.v.follow = false;
                self.v.top = if down { self.v.top + 1 } else { self.v.top.saturating_sub(1) };
                self.v.sel_fx.reset();
                self.mark(cx);
            }
            Pointer::Press { button: BTN_RIGHT, x, y } => {
                // Right click on a tile pins or unpins the app.
                let list = self.v.filtered();
                if let Some(&i) = self.v.tile_at(x, y).and_then(|n| list.get(n)) {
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
        if k.code == keys::code::ESC {
            return self.ov.close(cx);
        }
        let cols = self.v.columns();
        let n = self.v.filtered().len();
        let v = &mut self.v;
        let before = v.selected;
        match k.code {
            keys::code::ENTER => return self.launch_selected(cx, k.shift),
            keys::code::BACKSPACE => {
                if v.query.pop().is_none() {
                    return;
                }
                v.selected = 0;
            }
            keys::code::LEFT => v.selected = v.selected.saturating_sub(1),
            keys::code::RIGHT => {
                if v.selected + 1 < n {
                    v.selected += 1;
                }
            }
            keys::code::UP => v.selected = v.selected.saturating_sub(cols),
            keys::code::DOWN => {
                if v.selected + cols < n {
                    v.selected += cols;
                }
            }
            _ => match k.text() {
                Some(c) if v.query.chars().count() < 40 => {
                    v.query.push(c);
                    v.selected = 0;
                }
                _ => return,
            },
        }
        if k.code == 0 || k.code == keys::code::BACKSPACE {
            // The query changed: the grid changes.
            v.follow = true;
            v.sel_fx.reset();
            v.sel_fx.hover(Some(v.selected));
            self.mark(cx);
        } else if v.selected != before {
            v.follow = true;
            v.sel_fx.hover(Some(v.selected)); // the highlight fades across
            if !v.tiles.iter().any(|t| t.1 == v.selected) {
                self.mark(cx); // its row comes in
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.open(cx),
            "close" => self.ov.close(cx),
            "toggle" if self.ov.is_open() => self.ov.close(cx),
            "toggle" => self.open(cx),
            // The three-finger swipes: up pulls the launcher back, else shows every
            // window; down pulls the overview back, else opens the launcher.
            "up" if self.ov.is_open() => self.ov.close(cx),
            "up" => bus::send_or_start(bus::OVERVIEW, "open"),
            "down" if bus::send(bus::OVERVIEW, "down") => {}
            "down" => self.open(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.v.sel_fx.running();
        self.fx_running = !running.is_empty();
        if let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) {
            for n in running {
                if let Some(&(r, _)) = self.v.tiles.iter().find(|(_, x)| *x == n) {
                    cx.mark_area(id, lite_ui::geom::inflate(r, 2.0));
                }
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running)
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
            ov: Overlay::new("lite-launcher", "launcher.backdrop"),
            v: View {
                text: Text::new(),
                apps: Vec::new(),
                windows: Vec::new(),
                query: String::new(),
                selected: 0,
                top: 0,
                follow: true,
                wheel: 0.0,
                tiles: Vec::new(),
                search_rect: (0.0, 0.0, 0.0, 0.0),
                sel_fx: Fades::default(),
            },
            fx_running: false,
        };
        if start_open {
            l.open(cx);
        }
        l
    });
}
