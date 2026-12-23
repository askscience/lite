//! lite-overview: the windows of every workspace at a glance.
//!
//! A panel under the bar (Super+Tab, three fingers up): one area for each
//! workspace with a tile for each of its windows, a picture where the screen shows
//! the window ([`grab`]), else the app's icon. A click goes to the window or to
//! the workspace, a drag moves a window to another workspace or to a new one, the
//! cross closes it, typing searches titles and apps, the arrows and Enter do it all
//! from the keyboard.
//!
//! It asks sway for the windows when it opens and follows its events only while it
//! is open; hidden it does nothing. Not started with the session: the first
//! `lite-overview open` starts it.
//!
//! Messages: `open`, `close`, `toggle`, and the gesture's `down` (closes, or hands
//! the swipe to the launcher).

mod grab;
mod plan;

use std::collections::HashMap;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::apps::{self, App as DesktopApp};
use lite_core::overlay::Overlay;
use lite_core::sway::{Desk, Ipc, Win};
use lite_core::theme::{accent, app_icon, c, fg};
use lite_core::{bus, theme::BAR_H};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT, BTN_MIDDLE};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_ring, fill_rrect};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::i18n::{self, t};
use lite_ui::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use lite_ui::{feedback, glass, icon, inside, keys, overlaps, widgets, Canvas, Key, Text, Weight, R};

use plan::Plan;

const RADIUS: f32 = 10.0;
/// The line under a tile's picture.
const LABEL_H: f32 = 26.0;
/// How far the pointer moves before a press becomes a drag.
const SLOP: f32 = 6.0;
/// The last pictures kept for windows that no output shows.
const KEPT: usize = 16;
/// A copy of the screen that took longer than this is not worth its wait: this
/// machine shows icons from then on.
const SLOW: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Search,
    Clear,
    /// A window, by its place in `View::windows`.
    Tile(usize),
    Close(usize),
    Desk(usize),
    Plus,
}

/// A window with its workspace's place in the list.
#[derive(Clone)]
struct Item {
    desk: usize,
    win: Win,
    /// The app's name, for the search.
    app: String,
}

struct Drag {
    item: usize,
    from: (f32, f32),
    at: (f32, f32),
    moving: bool,
}

#[derive(Default)]
struct Pictures {
    list: Vec<(i64, Pixmap)>,
}

impl Pictures {
    fn get(&self, id: i64) -> Option<&Pixmap> {
        self.list.iter().rev().find(|p| p.0 == id).map(|p| &p.1)
    }

    fn put(&mut self, id: i64, p: Pixmap) {
        self.list.retain(|x| x.0 != id);
        self.list.push((id, p));
        if self.list.len() > KEPT {
            self.list.remove(0);
        }
    }
}

struct View {
    text: Text,
    size: (f32, f32),
    desks: Vec<Desk>,
    windows: Vec<Item>,
    plan: Plan,
    query: TextField,
    /// The chosen window, when the search or the arrows chose one.
    chosen: Option<usize>,
    apps: HashMap<String, Option<DesktopApp>>,
    pictures: Pictures,
    fx: Fades<Hit>,
    drag: Option<Drag>,
}

/// Whether window `i` of `all` is whole on the screen: visible and with no window
/// above it in the way.
fn uncovered(all: &[Win], i: usize) -> bool {
    let r = |w: &Win| (w.rect.0 as f32, w.rect.1 as f32, w.rect.2 as f32, w.rect.3 as f32);
    all[i].visible && !all[i + 1..].iter().any(|o| o.visible && overlaps(r(o), r(&all[i]))) && !all.iter().enumerate().any(|(j, o)| j != i && o.visible && o.fullscreen)
}

/// The lowest free workspace number, 1 to 9.
fn free_number(desks: &[Desk]) -> Option<i32> {
    (1..=9).find(|n| desks.iter().all(|d| d.num != *n))
}

impl View {
    /// Takes the windows as sway tells them.
    fn set(&mut self, desks: Vec<Desk>) {
        let was = self.chosen.and_then(|i| self.windows.get(i)).map(|w| w.win.id);
        self.windows.clear();
        for (d, desk) in desks.iter().enumerate() {
            for win in &desk.windows {
                let app = self.apps.entry(win.app_id.clone()).or_insert_with(|| apps::find(&win.app_id, i18n::language()));
                let name = app.as_ref().map_or_else(|| win.app_id.clone(), |a| a.name.clone());
                self.windows.push(Item { desk: d, win: win.clone(), app: name });
            }
        }
        self.desks = desks;
        self.chosen = was.and_then(|id| self.windows.iter().position(|w| w.win.id == id));
        self.lay();
    }

    fn lay(&mut self) {
        let counts: Vec<usize> = self.desks.iter().map(|d| d.windows.len()).collect();
        self.plan = plan::plan(&counts, self.size.0, self.size.1);
    }

    /// The tiles in the order of `windows`.
    fn tiles(&self) -> Vec<R> {
        self.plan.tiles.iter().flatten().copied().collect()
    }

    fn picture_area(r: R) -> R {
        (r.0, r.1, r.2, (r.3 - LABEL_H).max(8.0))
    }

    /// A window's picture inside `area`, in the window's own shape.
    fn fit(area: R, w: &Win) -> R {
        let (ww, wh) = (w.rect.2.max(1) as f32, w.rect.3.max(1) as f32);
        let k = ((area.2 - 12.0) / ww).min((area.3 - 12.0) / wh).max(0.0);
        let (pw, ph) = ((ww * k).round(), (wh * k).round());
        ((area.0 + (area.2 - pw) / 2.0).round(), (area.1 + (area.3 - ph) / 2.0).round(), pw, ph)
    }

    /// Whether window `i` fits the search.
    fn matches(&self, i: usize) -> bool {
        let q = self.query.text().trim().to_lowercase();
        let w = &self.windows[i];
        q.split_whitespace().all(|p| w.win.title.to_lowercase().contains(p) || w.app.to_lowercase().contains(p))
    }

    fn searched(&mut self) {
        self.chosen = if self.query.text().trim().is_empty() { None } else { (0..self.windows.len()).find(|&i| self.matches(i)) };
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if inside(self.plan.search, x, y) {
            let clear = field::search_parts(self.plan.search, !self.query.is_empty()).clear;
            return Some(if clear.is_some_and(|r| inside(r, x, y)) { Hit::Clear } else { Hit::Search });
        }
        if inside(self.plan.plus, x, y) {
            return Some(Hit::Plus);
        }
        if let Some(i) = self.tiles().iter().position(|r| inside(*r, x, y)).filter(|&i| self.matches(i)) {
            return Some(if inside(close_rect(self.tiles()[i]), x, y) { Hit::Close(i) } else { Hit::Tile(i) });
        }
        self.plan.desks.iter().position(|r| inside(*r, x, y)).map(Hit::Desk)
    }

    fn rect_of(&self, h: Hit) -> R {
        match h {
            Hit::Search | Hit::Clear => self.plan.search,
            Hit::Tile(i) | Hit::Close(i) => self.tiles().get(i).copied().unwrap_or_default(),
            Hit::Desk(i) => self.plan.desks.get(i).copied().unwrap_or_default(),
            Hit::Plus => self.plan.plus,
        }
    }

    fn tile(&mut self, cv: &mut Canvas, r: R, i: usize, hover: f32, over: Option<f32>) {
        if !cv.visible(r.0 - 3.0, r.1 - 3.0, r.2 + 6.0, r.3 + 6.0) {
            return;
        }
        let on = self.matches(i);
        let chosen = self.chosen == Some(i);
        let w = self.windows[i].win.clone();
        if chosen || w.focused {
            let ring = if chosen { accent() } else { lite_ui::color::fade(accent(), 0.55) };
            fill_ring(cv, (r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, RADIUS + 2.0), (r.0, r.1, r.2, r.3, RADIUS), ring);
        }
        fill_rrect(cv, r.0, r.1, r.2, r.3, RADIUS, c("overview.tile"));
        widgets::highlight(cv, r, RADIUS, 0.08, hover);
        let area = Self::picture_area(r);
        let name = self.windows[i].app.clone();
        let app = self.apps.get(&w.app_id).and_then(Option::as_ref);
        let small = 16.0;
        if let Some(p) = self.pictures.get(w.id) {
            let f = Self::fit(area, &w);
            let s = cv.scale();
            let (kx, ky) = (f.2 * s / p.width() as f32, f.3 * s / p.height() as f32);
            if (kx - 1.0).abs() < 0.02 && (ky - 1.0).abs() < 0.02 {
                cv.draw_device_pixmap(f.0, f.1, p.as_ref(), &PixmapPaint::default());
            } else {
                let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
                cv.draw_pixmap(0, 0, p.as_ref(), &paint, Transform::from_row(kx / s, 0.0, 0.0, ky / s, f.0, f.1), None);
            }
            app_icon(cv, &mut self.text, app, &name, r.0 + 8.0, r.1 + r.3 - LABEL_H + 5.0, small);
        } else {
            let big = (area.3 * 0.62).clamp(18.0, 56.0).round();
            app_icon(cv, &mut self.text, app, &name, r.0 + (r.2 - big) / 2.0, area.1 + (area.3 - big) / 2.0 + 3.0, big);
        }
        let title = if w.title.is_empty() { name } else { w.title.clone() };
        let picture = self.pictures.get(w.id).is_some();
        let tx = r.0 + if picture { 30.0 } else { 10.0 };
        let base = r.1 + r.3 - 9.0;
        let room = r.0 + r.2 - 8.0 - tx;
        if picture {
            self.text.draw_fit(cv, &title, tx, base, 12.5, Weight::Regular, fg(), room);
        } else {
            let title = self.text.fit(&title, 12.5, Weight::Regular, room);
            self.text.draw_center(cv, &title, r.0 + r.2 / 2.0, base, 12.5, Weight::Regular, fg());
        }
        if !on {
            // Not what is searched for: it steps back.
            fill_rrect(cv, r.0, r.1, r.2, r.3, RADIUS, c("overview.faded"));
        }
        if let Some(h) = over {
            IconButton::new("ui/close").over_picture().paint(cv, close_rect(r), h);
        }
    }

    fn paint(&mut self, cv: &mut Canvas) {
        self.query.focused = true;
        let (sh, ch) = (self.fx.get(Hit::Search), self.fx.get(Hit::Clear));
        field::search_bar(cv, &mut self.text, self.plan.search, &self.query, t("lite.overview.search"), sh, ch);
        let target = self.drag.as_ref().filter(|d| d.moving).and_then(|d| self.drop_at(d.at));
        for i in 0..self.desks.len() {
            let r = self.plan.desks[i];
            if !cv.visible(r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0) {
                continue;
            }
            if target == Some(Hit::Desk(i)) {
                fill_ring(cv, (r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, 18.0), (r.0, r.1, r.2, r.3, 16.0), accent());
            }
            glass::fill(cv, glass::Kind::Panel, r, 16.0, c("overview.desk"));
            widgets::highlight(cv, r, 16.0, 0.05, self.fx.get(Hit::Desk(i)));
            let d = &self.desks[i];
            let label = if d.num > 0 && d.name == d.num.to_string() { i18n::tf("lite.overview.workspace", &[("number", &d.name)]) } else { d.name.clone() };
            let color = if d.focused { accent() } else { c("palette.muted") };
            self.text.draw_fit(cv, &label, r.0 + 14.0, r.1 + 20.0, 13.0, Weight::Medium, color, r.2 - 28.0);
            if d.windows.is_empty() {
                let msg = self.text.fit(t("lite.overview.empty"), 13.0, Weight::Regular, r.2 - 20.0);
                self.text.draw_center(cv, &msg, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0 + 5.0, 13.0, Weight::Regular, c("palette.faint"));
            }
        }
        if free_number(&self.desks).is_some() {
            let r = self.plan.plus;
            if target == Some(Hit::Plus) {
                fill_ring(cv, (r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, 18.0), (r.0, r.1, r.2, r.3, 16.0), accent());
            }
            glass::fill(cv, glass::Kind::Panel, r, 16.0, c("overview.desk"));
            widgets::highlight(cv, r, 16.0, 0.08, self.fx.get(Hit::Plus));
            icon::draw(cv, "ui/plus", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 24.0, c("palette.muted"));
        }
        let held = self.drag.as_ref().filter(|d| d.moving).map(|d| d.item);
        for (i, r) in self.tiles().into_iter().enumerate() {
            if held == Some(i) {
                continue;
            }
            let hover = self.fx.get(Hit::Tile(i)).max(self.fx.get(Hit::Close(i)));
            let over = (hover > 0.02 && self.matches(i)).then(|| self.fx.get(Hit::Close(i)));
            self.tile(cv, r, i, hover, over);
        }
        if !self.windows.is_empty() && !(0..self.windows.len()).any(|i| self.matches(i)) {
            let s = self.plan.search;
            let msg = t("lite.overview.nothing");
            let w = feedback::badge_width(&self.text, msg);
            feedback::badge(cv, &mut self.text, s.0 + s.2 + 12.0 + w, s.1 + s.3 / 2.0, msg, feedback::Tone::Neutral);
        }
        if let Some((i, r)) = held.map(|i| (i, self.held_rect())) {
            self.tile(cv, r, i, 1.0, None);
        }
    }

    /// The dragged tile, under the pointer.
    fn held_rect(&self) -> R {
        let Some(d) = &self.drag else { return R::default() };
        let r = self.tiles().get(d.item).copied().unwrap_or_default();
        (r.0 + d.at.0 - d.from.0, r.1 + d.at.1 - d.from.1, r.2, r.3)
    }

    /// Where a window let go at `at` goes; `None` where it already is.
    fn drop_at(&self, at: (f32, f32)) -> Option<Hit> {
        let d = self.drag.as_ref()?;
        if inside(self.plan.plus, at.0, at.1) {
            return free_number(&self.desks).map(|_| Hit::Plus);
        }
        let i = self.plan.desks.iter().position(|r| inside(*r, at.0, at.1))?;
        (self.windows[d.item].desk != i).then_some(Hit::Desk(i))
    }
}

/// The cross in a tile's corner.
fn close_rect(r: R) -> R {
    (r.0 + r.2 - 32.0, r.1 + 6.0, 26.0, 26.0)
}

struct Overview {
    ov: Overlay,
    v: View,
    ipc: Option<Ipc>,
    fx_running: bool,
    /// The screen is copied for pictures ([`SLOW`]).
    copies: bool,
}

impl Overview {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if self.ov.is_open() {
            return;
        }
        let Some(mut ipc) = Ipc::connect() else {
            eprintln!("lite-overview: sway does not answer");
            return;
        };
        let size = ipc.output_size().unwrap_or((1024, 600));
        self.v.size = (size.0 as f32, size.1.saturating_sub(BAR_H) as f32);
        self.v.apps.clear();
        self.v.query.set("");
        self.v.chosen = None;
        self.v.drag = None;
        self.v.fx.reset();
        self.v.set(ipc.desks());
        self.take_pictures(cx);
        self.ipc = Some(ipc);
        self.ov.open(cx);
    }

    /// Copies what the screen shows now, before the panel covers it.
    fn take_pictures(&mut self, cx: &mut Cx<Self>) {
        let ids: Vec<i64> = self.v.windows.iter().map(|w| w.win.id).collect();
        self.v.pictures.list.retain(|p| ids.contains(&p.0));
        if !self.copies {
            return;
        }
        let scale = self.ov.id.and_then(|id| cx.win(id)).map(|w| w.ui.scale()).filter(|s| *s >= 1.0).unwrap_or(1.0);
        let mut wants = Vec::new();
        let tiles = self.v.tiles();
        let mut i = 0;
        for d in &self.v.desks {
            for k in 0..d.windows.len() {
                if uncovered(&d.windows, k) {
                    let f = View::fit(View::picture_area(tiles[i]), &d.windows[k]);
                    if f.2 >= 24.0 && f.3 >= 16.0 {
                        wants.push(grab::Want { id: d.windows[k].id, rect: d.windows[k].rect, size: ((f.2 * scale) as u32, (f.3 * scale) as u32) });
                    }
                }
                i += 1;
            }
        }
        if wants.is_empty() {
            return;
        }
        let t0 = Instant::now();
        for (id, p) in grab::windows(&wants) {
            self.v.pictures.put(id, p);
        }
        let took = t0.elapsed();
        lite_ui::app::trace_input(format_args!("pictures {} in {took:?}", wants.len()));
        self.copies = took < SLOW;
    }

    fn close(&mut self, cx: &mut Cx<Self>) {
        self.ipc = None;
        self.v.drag = None;
        self.ov.close(cx);
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn command(&mut self, c: &str) {
        if let Some(i) = self.ipc.as_mut() {
            i.command(c);
        }
    }

    fn go(&mut self, cx: &mut Cx<Self>, i: usize) {
        if let Some(w) = self.v.windows.get(i) {
            let id = w.win.id;
            self.close_first(cx, &format!("[con_id={id}] focus"));
        }
    }

    /// Runs `c`, then closes: sway gives the focus back to what it names.
    fn close_first(&mut self, cx: &mut Cx<Self>, c: &str) {
        self.command(c);
        self.close(cx);
    }

    fn close_window(&mut self, i: usize) {
        if let Some(w) = self.v.windows.get(i) {
            let id = w.win.id;
            self.command(&format!("[con_id={id}] kill"));
        }
    }

    fn go_to(&mut self, cx: &mut Cx<Self>, h: Hit) {
        let c = match h {
            Hit::Desk(i) => workspace_command(&self.v.desks[i]),
            _ => match free_number(&self.v.desks) {
                Some(n) => format!("workspace number {n}"),
                None => return,
            },
        };
        self.close_first(cx, &c);
    }

    /// Moves window `i` to the workspace at `h`.
    fn send(&mut self, i: usize, h: Hit) {
        let id = self.v.windows[i].win.id;
        let to = match h {
            Hit::Desk(d) => workspace_command(&self.v.desks[d]),
            Hit::Plus => match free_number(&self.v.desks) {
                Some(n) => format!("workspace number {n}"),
                None => return,
            },
            _ => return,
        };
        self.command(&format!("[con_id={id}] move container to {to}"));
        self.refresh();
    }

    fn refresh(&mut self) {
        if let Some(i) = self.ipc.as_mut() {
            let d = i.desks();
            self.v.set(d);
        }
    }

    fn choose(&mut self, cx: &mut Cx<Self>, to: Option<usize>) {
        let (Some(id), Some(to)) = (self.ov.id, to) else { return };
        let old = self.v.chosen.replace(to);
        for i in [old, Some(to)].into_iter().flatten() {
            cx.mark_area(id, inflate(self.v.rect_of(Hit::Tile(i)), 3.0));
        }
    }
}

/// `workspace ...` for sway, by number or by name.
fn workspace_command(d: &Desk) -> String {
    if d.num > 0 {
        format!("workspace number {}", d.num)
    } else {
        format!("workspace \"{}\"", d.name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

impl App for Overview {
    /// Tab goes from window to window.
    fn own_key(&self, _id: Id, k: &Key) -> bool {
        k.code == lite_ui::keys::code::TAB
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let size = (cv.width() as f32, cv.height() as f32);
        if size != self.v.size {
            self.v.size = size;
            self.v.lay();
        }
        let v = &mut self.v;
        self.ov.paint(cv, |cv| v.paint(cv));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.v.drag.is_some() {
                    let old = self.v.held_rect();
                    let was = self.v.drag.as_ref().and_then(|d| d.moving.then(|| self.v.drop_at(d.at)).flatten());
                    let Some(d) = self.v.drag.as_mut() else { return };
                    d.at = (x, y);
                    if !d.moving && (x - d.from.0).hypot(y - d.from.1) < SLOP {
                        return;
                    }
                    d.moving = true;
                    let now = self.v.drop_at((x, y));
                    for r in [old, self.v.held_rect()] {
                        cx.mark_area(id, inflate(r, 4.0));
                    }
                    if was != now {
                        for h in [was, now].into_iter().flatten() {
                            cx.mark_area(id, inflate(self.v.rect_of(h), 4.0));
                        }
                    }
                    return;
                }
                let h = self.v.hit_at(x, y);
                self.v.fx.hover(h);
            }
            Pointer::Leave => {
                self.v.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.v.hit_at(x, y) {
                Some(Hit::Tile(i)) => self.v.drag = Some(Drag { item: i, from: (x, y), at: (x, y), moving: false }),
                Some(Hit::Close(i)) => self.close_window(i),
                Some(Hit::Clear) => {
                    self.v.query.set("");
                    self.v.searched();
                    self.mark(cx);
                }
                Some(Hit::Search) => {
                    let r = field::search_parts(self.v.plan.search, !self.v.query.is_empty()).field;
                    self.v.query.click(&self.v.text, r, x, 14.0);
                    cx.mark_area(id, self.v.plan.search);
                }
                Some(h @ (Hit::Desk(_) | Hit::Plus)) => self.go_to(cx, h),
                None => self.close(cx),
            },
            Pointer::Press { button: BTN_MIDDLE, x, y } => {
                if let Some(Hit::Tile(i)) = self.v.hit_at(x, y) {
                    self.close_window(i);
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => {
                let Some(d) = self.v.drag.as_mut() else { return };
                d.at = (x, y);
                let (item, moving) = (d.item, d.moving);
                let to = moving.then(|| self.v.drop_at((x, y))).flatten();
                self.v.drag = None;
                self.mark(cx);
                match to {
                    Some(h) => self.send(item, h),
                    None if !moving => self.go(cx, item),
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn key_repeat(&self) -> bool {
        true
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.ov.is_open() {
            return;
        }
        let tiles = self.v.tiles();
        let from = self.v.chosen.or_else(|| self.v.windows.iter().position(|w| w.win.focused));
        // Ctrl and a number: the chosen window goes to that workspace.
        if let (true, Some(n), Some(i)) = (k.ctrl, k.letter.and_then(|l| l.to_digit(10)).filter(|n| *n > 0), from) {
            let id = self.v.windows[i].win.id;
            self.command(&format!("[con_id={id}] move container to workspace number {n}"));
            self.refresh();
            return self.mark(cx);
        }
        let step = |dx, dy| match from {
            Some(f) => plan::step(&tiles, f, dx, dy),
            None => (!tiles.is_empty()).then_some(0),
        };
        match k.code {
            keys::code::ESC if self.v.drag.is_some() => {
                self.v.drag = None;
                self.mark(cx);
            }
            keys::code::ESC if self.v.query.is_empty() => self.close(cx),
            keys::code::ESC => {
                self.v.query.set("");
                self.v.searched();
                self.mark(cx);
            }
            keys::code::ENTER => match from {
                Some(i) => self.go(cx, i),
                None => self.close(cx),
            },
            keys::code::TAB if !tiles.is_empty() => {
                let n = tiles.len();
                let to = from.map_or(0, |f| if k.shift { (f + n - 1) % n } else { (f + 1) % n });
                self.choose(cx, Some(to));
            }
            keys::code::UP => self.choose(cx, step(0, -1)),
            keys::code::DOWN => self.choose(cx, step(0, 1)),
            // Left and right move in the text while there is some.
            keys::code::LEFT if self.v.query.is_empty() => self.choose(cx, step(-1, 0)),
            keys::code::RIGHT if self.v.query.is_empty() => self.choose(cx, step(1, 0)),
            keys::code::DELETE if self.v.query.is_empty() => {
                if let Some(i) = from {
                    self.close_window(i);
                }
            }
            _ => match self.v.query.key(k) {
                FieldEvent::Changed => {
                    self.v.searched();
                    self.mark(cx);
                }
                FieldEvent::Moved => {
                    if let Some(id) = self.ov.id {
                        cx.mark_area(id, self.v.plan.search);
                    }
                }
                _ => {}
            },
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.open(cx),
            "close" => self.close(cx),
            "toggle" if self.ov.is_open() => self.close(cx),
            "toggle" => self.open(cx),
            // The swipe down pulls the overview back, else opens the launcher.
            "down" if self.ov.is_open() => self.close(cx),
            "down" => bus::send_or_start(bus::LAUNCHER, "open"),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.v.fx.running();
        self.fx_running = !running.is_empty();
        if let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) {
            for h in running {
                cx.mark_area(id, inflate(self.v.rect_of(h), 3.0));
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running)
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.ipc.iter().map(|i| i.events.as_fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let Some(i) = self.ipc.as_mut() else { return };
        let (any, alive) = i.drain_events();
        if !alive {
            self.ipc = None;
        } else if any {
            // A window closed, opened, moved or took another title. A drag goes on
            // only when its window is still there.
            let held = self.v.drag.as_ref().and_then(|d| self.v.windows.get(d.item)).map(|w| w.win.id);
            self.refresh();
            let at = held.and_then(|id| self.v.windows.iter().position(|w| w.win.id == id));
            match (self.v.drag.as_mut(), at) {
                (Some(d), Some(i)) => d.item = i,
                _ => self.v.drag = None,
            }
            self.mark(cx);
        }
    }
}

fn main() {
    lite_core::theme::init();
    i18n::load(bus::OVERVIEW, include_str!("../i18n/en.json"));
    if std::env::args().nth(1).as_deref() == Some("down") {
        if !bus::send(bus::OVERVIEW, "down") {
            bus::send_or_start(bus::LAUNCHER, "open");
        }
        return;
    }
    // Alt+Tab: the next window at once, with no panel.
    if let Some(dir) = std::env::args().nth(1).filter(|a| a == "next" || a == "prev") {
        return lite_core::sway::cycle_focus(dir == "prev");
    }
    let start_open = bus::panel_command_line(bus::OVERVIEW);
    app::run(bus::OVERVIEW, |cx: &mut Cx<Overview>| {
        let mut o = Overview {
            ov: Overlay::new(bus::OVERVIEW, "overview.backdrop"),
            v: View {
                text: Text::new(),
                size: (0.0, 0.0),
                desks: Vec::new(),
                windows: Vec::new(),
                plan: Plan::default(),
                query: TextField::new(""),
                chosen: None,
                apps: HashMap::new(),
                pictures: Pictures::default(),
                fx: Fades::default(),
                drag: None,
            },
            ipc: None,
            fx_running: false,
            copies: true,
        };
        if start_open {
            o.open(cx);
        }
        o
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: i64, x: i32, y: i32, visible: bool) -> Win {
        Win { id, app_id: "a".into(), title: "t".into(), rect: (x, y, 100, 100), focused: false, visible, fullscreen: false, floating: true }
    }

    #[test]
    fn only_whole_windows_are_pictured() {
        let all = [win(1, 0, 0, true), win(2, 200, 0, true), win(3, 50, 50, true), win(4, 500, 0, false)];
        assert_eq!((0..4).map(|i| uncovered(&all, i)).collect::<Vec<_>>(), [false, true, true, false]);
        let mut full = [win(1, 0, 0, true), win(2, 200, 0, true)];
        full[0].fullscreen = true;
        assert!(uncovered(&full, 0) && !uncovered(&full, 1));
    }

    #[test]
    fn new_workspaces_take_the_lowest_free_number() {
        let d = |num| Desk { num, name: num.to_string(), output: String::new(), focused: false, visible: false, windows: Vec::new() };
        assert_eq!(free_number(&[d(1), d(3)]), Some(2));
        assert_eq!(free_number(&(1..=9).map(d).collect::<Vec<_>>()), None);
        assert_eq!(workspace_command(&d(4)), "workspace number 4");
        assert_eq!(workspace_command(&Desk { name: "a\"b".into(), ..d(-1) }), "workspace \"a\\\"b\"");
    }
}
