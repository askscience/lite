//! lite-widgets: the desktop widget manager.
//!
//! - `lite-widgets` (or `start`): starts the widget process of every app with
//!   placed widgets (`<app> --widgets`) and quits. The session runs it once.
//! - `lite-widgets edit`: edit mode, over everything: the grid, each widget as a
//!   card to drag (move), resize from its corner handle (snapping to the sizes the
//!   widget allows) or remove; a bar with *Add widgets* and *Done* (Esc too).
//! - `lite-widgets add`: edit mode with the list of widgets open: a search, then
//!   every widget; a click (or the arrows and Enter) places one in the first free
//!   spot. The list is opaque, or glass where the compositor blurs.
//!
//! The desktop's own background stays behind the grid: blurred where the compositor
//! can (SwayFX, `style.blur`), only dimmed elsewhere. Nothing of the grid is painted
//! under the list, so nothing reads through it.
//!
//! Widgets never overlap; a drop that does not fit is refused. Every change is
//! saved to `~/.config/lite/widgets.json` and the apps concerned are told to
//! `reload` (see `lite_core::widgets`).

mod offers;

use lite_core::theme::{accent, c, dim, fg, n};
use lite_core::widgets::{self, cell_rect, cells_in, fits, first_free, Item, Layout, Manifest, CELL, GAP};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{clipped, fill_circle, fill_ring, fill_rrect, tone_body};
use lite_ui::parts::SMALL;
use lite_ui::color::fade;
use lite_ui::data;
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::glass;
use lite_ui::tiny_skia::Color;
use lite_ui::scroll::Scroll;
use lite_ui::theme::line;
use lite_ui::widgets::{button, ButtonKind};
use lite_ui::{i18n, icon, inside, keys, Canvas, Key, Text, Weight, R};

use offers::Offer;

const NAME: &str = "lite-widgets";
const BAR_W: f32 = 340.0;
const BAR_H: f32 = 56.0;
/// Space around the list's content, and the room of an app's icon.
const LIST_PAD: f32 = 12.0;
const PLATE: f32 = 40.0;
/// The list's title over its search.
const TITLE_H: f32 = 44.0;
/// Lines a description may take.
const DESC_LINES: usize = 3;
const HANDLE: f32 = 11.0;

/// What a point of the edit screen does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Item(usize),
    Remove(usize),
    Resize(usize),
    Add,
    Done,
    /// A row of the list.
    Offer(usize),
    Search,
    Clear,
    List,
}

/// A drag in progress.
#[derive(Clone, Copy, Debug)]
struct Drag {
    item: usize,
    resize: bool,
    /// Pointer at the start and the item's cells then.
    from: (f32, f32),
    start: (i32, i32, i32, i32),
    /// Where it would land.
    to: (i32, i32, i32, i32),
}

/// A row of the list, laid out.
struct Row {
    offer: usize,
    y: f32,
    h: f32,
    description: Vec<String>,
}

/// The list of widgets to add.
#[derive(Default)]
struct List {
    open: bool,
    query: TextField,
    offers: Vec<Offer>,
    rows: Vec<Row>,
    scroll: Scroll,
    /// The row the arrows chose.
    chosen: Option<usize>,
}

struct Editor {
    surface: Option<Id>,
    size: (f32, f32),
    layout: Layout,
    manifests: Vec<Manifest>,
    list: List,
    hover: Option<Hit>,
    drag: Option<Drag>,
    pointer: (f32, f32),
    text: Text,
    /// A short message (no room left), until the next change.
    notice: Option<&'static str>,
}

impl Editor {
    fn grid(&self) -> (i32, i32) {
        (cells_in(self.size.0 as i32), cells_in(self.size.1 as i32))
    }

    fn def(&self, it: &Item) -> Option<&widgets::WidgetDef> {
        self.manifests.iter().find(|m| m.app == it.app)?.widget(&it.widget)
    }

    fn name(&self, it: &Item) -> String {
        self.def(it).map(|d| d.text_in(i18n::language()).0.to_string()).unwrap_or_else(|| it.widget.clone())
    }

    fn item_rect(&self, i: usize) -> R {
        let it = &self.layout.items[i];
        let (x, y, w, h) = match self.drag {
            Some(d) if d.item == i => d.to,
            _ => (it.x, it.y, it.w, it.h),
        };
        let (px, py, pw, ph) = cell_rect(x, y, w, h);
        (px as f32, py as f32, pw as f32, ph as f32)
    }

    fn bar_rect(&self) -> R {
        let x = if self.list.open { (self.list_rect().0 - BAR_W) / 2.0 } else { (self.size.0 - BAR_W) / 2.0 };
        (x.max(12.0), self.size.1 - BAR_H - 18.0, BAR_W, BAR_H)
    }

    fn list_rect(&self) -> R {
        let w = (self.size.0 * 0.42).clamp(270.0, 360.0).round();
        (self.size.0 - w - 12.0, 12.0, w, self.size.1 - 24.0)
    }

    fn search_rect(&self) -> R {
        let l = self.list_rect();
        (l.0 + LIST_PAD, l.1 + TITLE_H + 4.0, l.2 - 2.0 * LIST_PAD, 36.0)
    }

    /// Where the rows scroll.
    fn rows_view(&self) -> R {
        let (l, s) = (self.list_rect(), self.search_rect());
        let top = s.1 + s.3 + 10.0;
        (l.0 + 1.0, top, l.2 - 2.0, (l.1 + l.3 - top - 8.0).max(0.0))
    }

    /// How far to the right widget `r` shows: a list over it hides the rest, and its
    /// name and marks stay on this side.
    fn shown_to(&self, r: R) -> f32 {
        let l = self.list_rect();
        if self.list.open && r.0 + r.2 > l.0 - 8.0 {
            l.0 - 8.0
        } else {
            r.0 + r.2
        }
    }

    /// The remove mark of widget `r`, unless the list leaves no room for it.
    fn remove_rect(&self, r: R) -> Option<R> {
        let to = self.shown_to(r);
        (to - r.0 >= 32.0).then_some((to - 28.0, r.1 + 4.0, 24.0, 24.0))
    }

    /// The center of the resize handle of widget `r`, unless the list covers it.
    fn handle_at(&self, r: R) -> Option<(f32, f32)> {
        (self.shown_to(r) >= r.0 + r.2).then_some((r.0 + r.2 - 4.0, r.1 + r.3 - 4.0))
    }

    fn add_rect(&self) -> R {
        let b = self.bar_rect();
        (b.0 + 10.0, b.1 + 10.0, 200.0, b.3 - 20.0)
    }

    fn done_rect(&self) -> R {
        let b = self.bar_rect();
        (b.0 + b.2 - 120.0, b.1 + 10.0, 110.0, b.3 - 20.0)
    }

    /// Finds the widgets that fit the search and lays their rows out.
    fn lay_list(&mut self) {
        let text_w = self.list_rect().2 - 2.0 * LIST_PAD - PLATE - 34.0;
        let mut y = 0.0;
        let mut spans = Vec::new();
        self.list.rows = offers::found(&self.list.offers, self.list.query.text())
            .into_iter()
            .map(|offer| {
                let d = &self.list.offers[offer].description;
                spans.clear();
                self.text.wrap(d, SMALL, Weight::Regular, text_w, &mut spans);
                let mut description: Vec<String> = spans.iter().take(DESC_LINES).map(|&(a, b)| d[a..b].trim().to_string()).collect();
                if let (Some(last), Some(&(from, _))) = (description.last_mut(), spans.get(DESC_LINES - 1)) {
                    if spans.len() > DESC_LINES {
                        *last = self.text.fit(d[from..].trim(), SMALL, Weight::Regular, text_w);
                    }
                }
                let h = (line(18.0) + line(16.0) * (description.len() + 1) as f32 + 26.0).round();
                let row = Row { offer, y, h, description };
                y += h + 2.0;
                row
            })
            .collect();
        let view = self.rows_view().3;
        self.list.scroll.layout(y, view);
        self.list.chosen = self.list.chosen.filter(|&k| k < self.list.rows.len());
    }

    fn open_list(&mut self, open: bool) {
        self.list.open = open;
        self.notice = None;
        if open {
            if self.list.offers.is_empty() {
                self.list.offers = offers::all(&self.manifests, ENGLISH);
            }
            self.list.query.set("");
            self.list.query.focused = true;
            self.searched();
        }
    }

    fn searched(&mut self) {
        self.list.chosen = None;
        self.list.scroll.reset();
        self.lay_list();
    }

    fn row_rect(&self, k: usize) -> R {
        let (v, row) = (self.rows_view(), &self.list.rows[k]);
        (v.0 + LIST_PAD - 5.0, v.1 + row.y - self.list.scroll.offset(), v.2 - 2.0 * LIST_PAD + 6.0, row.h)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if inside(self.add_rect(), x, y) {
            return Some(Hit::Add);
        }
        if inside(self.done_rect(), x, y) {
            return Some(Hit::Done);
        }
        if self.list.open && inside(self.list_rect(), x, y) {
            let search = self.search_rect();
            if inside(search, x, y) {
                let clear = field::search_parts(search, !self.list.query.is_empty()).clear;
                return Some(if clear.is_some_and(|r| inside(r, x, y)) { Hit::Clear } else { Hit::Search });
            }
            if inside(self.rows_view(), x, y) {
                if let Some(k) = (0..self.list.rows.len()).find(|&k| inside(self.row_rect(k), x, y)) {
                    return Some(Hit::Offer(k));
                }
            }
            return Some(Hit::List);
        }
        for i in (0..self.layout.items.len()).rev() {
            let r = self.item_rect(i);
            if self.remove_rect(r).is_some_and(|m| (x - m.0 - 12.0).powi(2) + (y - m.1 - 12.0).powi(2) <= 13.0f32.powi(2)) {
                return Some(Hit::Remove(i));
            }
            if self.handle_at(r).is_some_and(|(hx, hy)| (x - hx).powi(2) + (y - hy).powi(2) <= (HANDLE + 5.0).powi(2)) {
                return Some(Hit::Resize(i));
            }
            if inside(r, x, y) {
                return Some(Hit::Item(i));
            }
        }
        None
    }

    /// Saves the layout and tells the apps.
    fn commit(&mut self, previous: Layout) {
        if let Err(e) = self.layout.save() {
            eprintln!("{NAME}: {}: {e}", widgets::layout_path().display());
        }
        widgets::apply(&self.layout, &previous);
    }

    /// Places the widget of row `k`.
    fn add_row(&mut self, k: usize) {
        if let Some((m, w)) = self.list.rows.get(k).map(|r| self.list.offers[r.offer].at) {
            self.add(m, w);
        }
    }

    fn add(&mut self, m: usize, w: usize) {
        let man = &self.manifests[m];
        let def = &man.widgets[w];
        let (cols, rows) = self.grid();
        let size = def.default;
        let Some((x, y)) = first_free(&self.layout.items, size.w, size.h, cols, rows) else {
            self.notice = Some("lite.widgets.full");
            return;
        };
        let prev = self.layout.clone();
        let id = self.layout.new_id();
        self.layout.items.push(Item { id, app: man.app.clone(), widget: def.id.clone(), x, y, w: size.w, h: size.h, config: serde_json::json!({}) });
        self.notice = None;
        self.commit(prev);
    }

    fn remove(&mut self, i: usize) {
        let prev = self.layout.clone();
        self.layout.items.remove(i);
        self.notice = None;
        self.commit(prev);
    }

    /// Cells a drag lands on, from the pointer.
    fn drag_target(&self, d: &Drag, x: f32, y: f32) -> (i32, i32, i32, i32) {
        let step = (CELL + GAP) as f32;
        let dx = ((x - d.from.0) / step).round() as i32;
        let dy = ((y - d.from.1) / step).round() as i32;
        let (sx, sy, sw, sh) = d.start;
        if d.resize {
            let it = &self.layout.items[d.item];
            let (w, h) = match self.def(it) {
                Some(def) => {
                    let s = def.nearest_size(sw + dx, sh + dy);
                    (s.w, s.h)
                }
                None => (sw, sh),
            };
            (sx, sy, w, h)
        } else {
            (sx + dx, sy + dy, sw, sh)
        }
    }

    fn drop_fits(&self, d: &Drag) -> bool {
        let (cols, rows) = self.grid();
        let id = self.layout.items[d.item].id.clone();
        fits(&self.layout.items, d.to, cols, rows, Some(&id))
    }
}

impl App for Editor {
    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if Some(id) == self.surface {
            self.size = (w as f32, h as f32);
            if self.list.open {
                self.lay_list();
            }
            cx.mark(id);
        }
    }

    fn closed(&mut self, cx: &mut Cx<Self>, _id: Id) {
        cx.quit();
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_ground(cv);
        // What the list covers needs no painting: it is opaque.
        let edge = if self.list.open { self.list_rect().0 } else { f32::INFINITY };
        for i in 0..self.layout.items.len() {
            let r = self.item_rect(i);
            if r.0 >= edge || !cv.visible(r.0 - 16.0, r.1 - 16.0, r.2 + 32.0, r.3 + 32.0) {
                continue;
            }
            let it = &self.layout.items[i];
            let w = self.shown_to(r) - r.0;
            let name = self.name(it);
            let label = self.text.fit(&name, 14.0, Weight::Medium, w - 24.0);
            // A sliver beside the list has no room for a name.
            if w >= 64.0 {
                let lw = self.text.width(&label, 14.0, Weight::Medium);
                self.text.draw(cv, &label, r.0 + (w - lw) / 2.0, r.1 + r.3 / 2.0 - 2.0, 14.0, Weight::Medium, fg());
            }
            let size = format!("{}×{}", it.w, it.h);
            let sw = self.text.width(&size, 12.0, Weight::Regular);
            if sw < w && w >= 64.0 {
                self.text.draw(cv, &size, r.0 + (w - sw) / 2.0, r.1 + r.3 / 2.0 + 16.0, 12.0, Weight::Regular, dim());
            }
            // Remove, top right; resize handle, bottom right.
            let hot = |h: Hit| self.hover == Some(h);
            if let Some(m) = self.remove_rect(r) {
                let ground = if hot(Hit::Remove(i)) { c("palette.danger") } else { c("palette.field") };
                IconButton::new("ui/close").fill(ground).size(14.0).paint(cv, m, 0.0);
            }
            if let Some((hx, hy)) = self.handle_at(r) {
                fill_circle(cv, hx, hy, HANDLE, if hot(Hit::Resize(i)) { accent() } else { c("palette.field") });
                fill_circle(cv, hx, hy, 4.0, fg());
            }
        }
        // The bar.
        let b = self.bar_rect();
        if cv.visible(b.0 - 60.0, b.1 - 60.0, b.2 + 120.0, b.3 + 130.0) {
            sheet(cv, b, lite_ui::theme::current().round(22.0));
            let add = i18n::t("lite.widgets.add");
            let done = i18n::t("lite.widgets.done");
            let hover = self.hover;
            let h = |k: Hit| if hover == Some(k) { 1.0 } else { 0.0 };
            let (ar, dr) = (self.add_rect(), self.done_rect());
            button(cv, &mut self.text, ar, add, ButtonKind::Secondary, h(Hit::Add));
            button(cv, &mut self.text, dr, done, ButtonKind::Primary, h(Hit::Done));
        }
        if let Some(key) = self.notice {
            let msg = i18n::t(key);
            let w = self.text.width(msg, 14.0, Weight::Regular) + 32.0;
            let r = (b.0 + (b.2 - w) / 2.0, b.1 - 48.0, w, 36.0);
            sheet(cv, r, 18.0);
            self.text.draw(cv, msg, r.0 + 16.0, r.1 + 23.0, 14.0, Weight::Regular, fg());
        }
        if self.list.open {
            self.paint_list(cv);
        }
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                if let Some(mut d) = self.drag {
                    let to = self.drag_target(&d, x, y);
                    if to != d.to {
                        d.to = to;
                        self.drag = Some(d);
                        cx.mark(id);
                    }
                    return;
                }
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                if self.hover.take().is_some() {
                    cx.mark(id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit(x, y) {
                Some(Hit::Done) => cx.quit(),
                Some(Hit::Add) => {
                    self.open_list(!self.list.open);
                    cx.mark(id);
                }
                Some(Hit::Offer(k)) => {
                    self.add_row(k);
                    cx.mark(id);
                }
                Some(Hit::Clear) => {
                    self.list.query.set("");
                    self.searched();
                    cx.mark(id);
                }
                Some(Hit::Search) => {
                    let f = field::search_parts(self.search_rect(), !self.list.query.is_empty()).field;
                    self.list.query.click(&self.text, f, x, 13.5);
                    cx.mark_area(id, self.search_rect());
                }
                Some(Hit::Remove(i)) => {
                    self.remove(i);
                    self.hover = None;
                    cx.mark(id);
                }
                Some(Hit::Item(i)) | Some(Hit::Resize(i)) => {
                    let it = &self.layout.items[i];
                    let start = (it.x, it.y, it.w, it.h);
                    let resize = matches!(self.hit(x, y), Some(Hit::Resize(_)));
                    self.drag = Some(Drag { item: i, resize, from: (x, y), start, to: start });
                    self.notice = None;
                    cx.mark(id);
                }
                Some(Hit::List) => {}
                None => {
                    if self.list.open {
                        self.open_list(false);
                        cx.mark(id);
                    }
                }
            },
            Pointer::Release { button: BTN_LEFT, .. } => {
                if let Some(d) = self.drag.take() {
                    if d.to != d.start && self.drop_fits(&d) {
                        let prev = self.layout.clone();
                        let it = &mut self.layout.items[d.item];
                        (it.x, it.y, it.w, it.h) = d.to;
                        self.commit(prev);
                    }
                    cx.mark(id);
                }
            }
            Pointer::Scroll { dy } => {
                if self.list.open && inside(self.list_rect(), self.pointer.0, self.pointer.1) && self.list.scroll.by(dy) {
                    cx.mark_area(id, self.rows_view());
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        let Some(id) = self.surface else { return };
        if key.code == keys::code::ESC {
            // A drag, then the search, then the list, then the editor.
            if self.drag.take().is_some() {
            } else if self.list.open && !self.list.query.is_empty() {
                self.list.query.set("");
                self.searched();
            } else if self.list.open {
                self.open_list(false);
            } else {
                return cx.quit();
            }
            return cx.mark(id);
        }
        if !self.list.open {
            return;
        }
        let n = self.list.rows.len();
        match key.code {
            keys::code::DOWN | keys::code::UP if n > 0 => {
                let k = match (self.list.chosen, key.code == keys::code::DOWN) {
                    (None, _) => 0,
                    (Some(k), true) => (k + 1).min(n - 1),
                    (Some(k), false) => k.saturating_sub(1),
                };
                self.list.chosen = Some(k);
                let (top, h) = (self.list.rows[k].y, self.list.rows[k].h);
                self.list.scroll.reveal(top, top + h);
                cx.mark_area(id, self.list_rect());
            }
            keys::code::ENTER => {
                // The chosen one, or the best of what was searched for.
                let first = (!self.list.query.is_empty() && n > 0).then_some(0);
                if let Some(k) = self.list.chosen.or(first) {
                    self.add_row(k);
                    cx.mark(id);
                }
            }
            _ => match self.list.query.key(key) {
                FieldEvent::Changed => {
                    self.searched();
                    cx.mark_area(id, self.list_rect());
                }
                FieldEvent::Moved => cx.mark_area(id, self.search_rect()),
                _ => {}
            },
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.list.open && self.list.scroll.running()
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if let (Some(id), true) = (self.surface, self.list.open && self.list.scroll.running()) {
            cx.mark_area(id, self.rows_view());
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        if self.list.open {
            self.lay_list();
        }
        if let Some(id) = self.surface {
            cx.mark(id);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "done" => cx.quit(),
            "add" => {
                self.open_list(true);
                if let Some(id) = self.surface {
                    cx.mark(id);
                }
            }
            _ => {}
        }
    }
}

/// A card over the desktop: glass where there is any, else opaque, so that the real
/// widgets under the editor are never read through it.
fn sheet(cv: &mut Canvas, r: R, radius: f32) {
    if !cv.visible(r.0 - 60.0, r.1 - 60.0, r.2 + 120.0, r.3 + 130.0) {
        return;
    }
    lite_ui::hudmenu::shadow(cv, r, radius);
    let mut color = c("panel.card");
    if glass::mode() == glass::Mode::Off {
        // In the tone at the top, as the menus of the bar.
        color.set_alpha(1.0);
        tone_body(cv, r, radius, 230.0, c("palette.tone"), color);
    } else {
        glass::fill(cv, glass::Kind::Panel, r, radius, color);
    }
}

impl Editor {
    /// The grid, the drop spot and the widgets' cards, without their names and marks.
    fn paint_ground(&self, cv: &mut Canvas) {
        let t = lite_ui::theme::current();
        // The desktop behind, blurred by the compositor or else a little darker.
        cv.fill(Color::TRANSPARENT);
        cv.fill(fade(t.color("palette.shade"), if glass::compositor_blur() { 0.3 } else { 0.5 }));
        let edge = if self.list.open { self.list_rect().0 - 8.0 } else { f32::INFINITY };
        let (cols, rows) = self.grid();
        // The outline of each spot, light in every theme: the desktop is darkened.
        let cell = fade(Color::WHITE, t.color("widget.edit_grid").alpha());
        for y in 0..rows {
            for x in 0..cols {
                let (px, py, pw, ph) = cell_rect(x, y, 1, 1);
                let r = (px as f32, py as f32, pw as f32, ph as f32);
                if r.0 + r.2 <= edge && cv.visible(r.0, r.1, r.2, r.3) {
                    fill_ring(cv, (r.0, r.1, r.2, r.3, 14.0), (r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, 13.0), cell);
                }
            }
        }
        let radius = n("widget.radius");
        // The drop spot of a drag.
        if let Some(d) = self.drag {
            let (px, py, pw, ph) = cell_rect(d.to.0, d.to.1, d.to.2, d.to.3);
            let color = if self.drop_fits(&d) { c("widget.edit_drop") } else { c("widget.edit_refused") };
            fill_rrect(cv, px as f32 - 4.0, py as f32 - 4.0, pw as f32 + 8.0, ph as f32 + 8.0, radius + 4.0, color);
        }
        for i in 0..self.layout.items.len() {
            let r = self.item_rect(i);
            // Under the list only as far as its corners: it covers the rest.
            let w = if self.list.open { r.2.min(self.list_rect().0 + 30.0 - r.0) } else { r.2 };
            if w > 30.0 && cv.visible(r.0 - 16.0, r.1 - 16.0, r.2 + 32.0, r.3 + 32.0) {
                sheet(cv, (r.0, r.1, w, r.3), radius.min(w / 2.0));
            }
        }
    }

    fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.list_rect();
        if !cv.visible(l.0 - 16.0, l.1 - 16.0, l.2 + 32.0, l.3 + 32.0) {
            return;
        }
        sheet(cv, l, lite_ui::theme::current().round(22.0));
        lite_ui::media::heading(cv, &mut self.text, l.0 + LIST_PAD + 4.0, l.1 + 31.0, i18n::t("lite.widgets.add"), l.2 - 2.0 * LIST_PAD);
        let hot = |h: Hit| if self.hover == Some(h) { 1.0 } else { 0.0 };
        let (over, over_clear) = (hot(Hit::Search), hot(Hit::Clear));
        let search = self.search_rect();
        field::search_bar(cv, &mut self.text, search, &self.list.query, i18n::t("lite.widgets.search"), over, over_clear);
        let v = self.rows_view();
        if self.list.rows.is_empty() {
            let msg = i18n::t(if self.list.offers.is_empty() { "lite.widgets.none" } else { "lite.widgets.nothing" });
            let (cx, cy) = (v.0 + v.2 / 2.0, v.1 + (v.3 * 0.4).min(130.0));
            let side = 76.0;
            fill_rrect(cv, cx - side / 2.0, cy - side / 2.0, side, side, lite_ui::theme::current().round(24.0), c("palette.soft2"));
            icon::draw(cv, if self.list.offers.is_empty() { "ui/grid" } else { "ui/search" }, cx, cy, 26.0, dim());
            let msg = self.text.fit(msg, 14.0, Weight::Medium, v.2 - 32.0);
            self.text.draw_center(cv, &msg, cx, cy + 54.0, 14.0, Weight::Medium, fg());
            return;
        }
        let rects: Vec<R> = (0..self.list.rows.len()).map(|k| self.row_rect(k)).collect();
        let Editor { text, list, hover, .. } = self;
        clipped(cv, v, |cv| {
            for (k, (row, r)) in list.rows.iter().zip(rects).enumerate() {
                if r.1 + r.3 < v.1 || r.1 > v.1 + v.3 || !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let o = &list.offers[row.offer];
                let lit = if list.chosen == Some(k) || *hover == Some(Hit::Offer(k)) { 1.0 } else { 0.0 };
                data::row_ground(cv, r, list.chosen == Some(k), lit);
                // The app's identity glyph (LiteAura's widget gallery shows the plugin's).
                let (px, py) = (r.0 + 9.0, r.1 + 12.0);
                icon::draw(cv, &o.icon, px + PLATE / 2.0, py + PLATE / 2.0, 30.0, fg());
                let (tx, right) = (px + PLATE + 12.0, r.0 + r.2 - 10.0);
                let mut y = r.1 + 12.0 + line(14.0);
                text.draw_fit(cv, &o.name, tx, y.round(), 14.0, Weight::Medium, fg(), right - tx);
                y += 2.0;
                for l in &row.description {
                    y += line(16.0);
                    text.draw(cv, l, tx, y.round(), SMALL, Weight::Regular, dim());
                }
                y += line(16.0) + 2.0;
                text.draw_fit(cv, &o.sizes, tx, y.round(), SMALL, Weight::Medium, dim(), right - tx);
            }
        });
        list.scroll.paint_bar(cv, v);
    }
}

const ENGLISH: &str = include_str!("../i18n/en.json");

fn main() {
    lite_core::theme::init();
    i18n::load(NAME, ENGLISH);
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "start".into());
    match cmd.as_str() {
        "start" => {
            widgets::apply(&Layout::load(), &Layout::default());
            return;
        }
        "edit" | "add" => {
            // A running editor takes the command instead.
            if app::send(NAME, &cmd) {
                return;
            }
        }
        "done" => {
            app::send(NAME, "done");
            return;
        }
        _ => {
            eprintln!("usage: {NAME} [start|edit|add|done]");
            std::process::exit(2);
        }
    }
    let list_open = cmd == "add";
    app::run(NAME, |cx: &mut Cx<Editor>| {
        let surface = cx.create(LayerSpec {
            layer: Layer::Top,
            namespace: NAME,
            anchor: Anchor::all(),
            size: (0, 0),
            exclusive: 0,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::Exclusive,
        });
        let mut e = Editor {
            surface: Some(surface),
            size: (1024.0, 570.0),
            layout: Layout::load(),
            manifests: widgets::manifests(),
            list: List::default(),
            hover: None,
            drag: None,
            pointer: (0.0, 0.0),
            text: Text::new(),
            notice: None,
        };
        if list_open {
            e.open_list(true);
        }
        e
    });
}



