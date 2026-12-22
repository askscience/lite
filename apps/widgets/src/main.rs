//! lite-widgets: the desktop widget manager.
//!
//! - `lite-widgets` (or `start`): starts the widget process of every app with
//!   placed widgets (`<app> --widgets`) and quits. The session runs it once.
//! - `lite-widgets edit`: edit mode, over everything: the grid, each widget as a
//!   card to drag (move), resize from its corner handle (snapping to the sizes the
//!   widget allows) or remove; a bar with *Add widgets* and *Done* (Esc too).
//! - `lite-widgets add`: edit mode with the list of widgets open; a click places
//!   one in the first free spot.
//!
//! Widgets never overlap; a drop that does not fit is refused. Every change is
//! saved to `~/.config/lite/widgets.json` and the apps concerned are told to
//! `reload` (see `lite_core::widgets`).

use lite_core::theme::{accent, c, card, dim, fg, n};
use lite_core::widgets::{self, cell_rect, cells_in, fits, first_free, Item, Layout, Manifest, CELL, GAP};
use lite_ui::app::{self, Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_circle, fill_rrect};
use lite_ui::widgets::{button, ButtonKind};
use lite_ui::{i18n, icon, inside, keys, Canvas, Key, Text, Weight, R};

const NAME: &str = "lite-widgets";
const BAR_W: f32 = 340.0;
const BAR_H: f32 = 56.0;
const LIST_W: f32 = 320.0;
const ROW_H: f32 = 64.0;
const HANDLE: f32 = 11.0;

/// What a point of the edit screen does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Item(usize),
    Remove(usize),
    Resize(usize),
    Add,
    Done,
    /// A widget of the list: manifest, widget.
    Offer(usize, usize),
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

struct Editor {
    surface: Option<Id>,
    size: (f32, f32),
    layout: Layout,
    manifests: Vec<Manifest>,
    /// Each app's icon library name, read from its desktop entry once.
    app_icons: std::collections::HashMap<String, String>,
    list_open: bool,
    list_scroll: f32,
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
        let x = if self.list_open { (self.size.0 - LIST_W - BAR_W) / 2.0 } else { (self.size.0 - BAR_W) / 2.0 };
        (x.max(12.0), self.size.1 - BAR_H - 18.0, BAR_W, BAR_H)
    }

    fn list_rect(&self) -> R {
        (self.size.0 - LIST_W - 12.0, 12.0, LIST_W, self.size.1 - 24.0)
    }

    fn add_rect(&self) -> R {
        let b = self.bar_rect();
        (b.0 + 10.0, b.1 + 10.0, 200.0, b.3 - 20.0)
    }

    fn done_rect(&self) -> R {
        let b = self.bar_rect();
        (b.0 + b.2 - 120.0, b.1 + 10.0, 110.0, b.3 - 20.0)
    }

    fn offers(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.manifests.iter().enumerate().flat_map(|(m, man)| (0..man.widgets.len()).map(move |w| (m, w)))
    }

    fn offer_rect(&self, k: usize) -> R {
        let l = self.list_rect();
        (l.0 + 10.0, l.1 + 52.0 + k as f32 * ROW_H - self.list_scroll, l.2 - 20.0, ROW_H - 6.0)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if inside(self.add_rect(), x, y) {
            return Some(Hit::Add);
        }
        if inside(self.done_rect(), x, y) {
            return Some(Hit::Done);
        }
        if self.list_open {
            let l = self.list_rect();
            if inside(l, x, y) {
                for (k, (m, w)) in self.offers().enumerate() {
                    let r = self.offer_rect(k);
                    if r.1 + r.3 > l.1 + 48.0 && r.1 < l.1 + l.3 && inside(r, x, y) {
                        return Some(Hit::Offer(m, w));
                    }
                }
                return Some(Hit::List);
            }
        }
        for i in (0..self.layout.items.len()).rev() {
            let r = self.item_rect(i);
            let (rx, ry) = (r.0 + r.2 - 16.0, r.1 + 16.0);
            if (x - rx).powi(2) + (y - ry).powi(2) <= 13.0f32.powi(2) {
                return Some(Hit::Remove(i));
            }
            let (hx, hy) = (r.0 + r.2 - 4.0, r.1 + r.3 - 4.0);
            if (x - hx).powi(2) + (y - hy).powi(2) <= (HANDLE + 5.0).powi(2) {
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
            cx.mark(id);
        }
    }

    fn closed(&mut self, cx: &mut Cx<Self>, _id: Id) {
        cx.quit();
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let t = lite_ui::theme::current();
        cv.fill(t.color("palette.shade"));
        let (cols, rows) = self.grid();
        // The grid: one faint cell per spot.
        let cell = t.color("widget.edit_grid");
        for y in 0..rows {
            for x in 0..cols {
                let (px, py, pw, ph) = cell_rect(x, y, 1, 1);
                if cv.visible(px as f32, py as f32, pw as f32, ph as f32) {
                    fill_rrect(cv, px as f32, py as f32, pw as f32, ph as f32, 12.0, cell);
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
            if !cv.visible(r.0 - 16.0, r.1 - 16.0, r.2 + 32.0, r.3 + 32.0) {
                continue;
            }
            let it = &self.layout.items[i];
            card(cv, r);
            let name = self.name(it);
            let label = self.text.fit(&name, 14.0, Weight::Medium, r.2 - 24.0);
            let lw = self.text.width(&label, 14.0, Weight::Medium);
            self.text.draw(cv, &label, r.0 + (r.2 - lw) / 2.0, r.1 + r.3 / 2.0 - 2.0, 14.0, Weight::Medium, fg());
            let size = format!("{}×{}", it.w, it.h);
            let sw = self.text.width(&size, 12.0, Weight::Regular);
            self.text.draw(cv, &size, r.0 + (r.2 - sw) / 2.0, r.1 + r.3 / 2.0 + 16.0, 12.0, Weight::Regular, dim());
            // Remove, top right; resize handle, bottom right.
            let hot = |h: Hit| self.hover == Some(h);
            let ground = if hot(Hit::Remove(i)) { c("palette.danger") } else { c("palette.field") };
            IconButton::new("ui/close").fill(ground).size(14.0).paint(cv, (r.0 + r.2 - 28.0, r.1 + 4.0, 24.0, 24.0), 0.0);
            let (hx, hy) = (r.0 + r.2 - 4.0, r.1 + r.3 - 4.0);
            fill_circle(cv, hx, hy, HANDLE, if hot(Hit::Resize(i)) { accent() } else { c("palette.field") });
            fill_circle(cv, hx, hy, 4.0, fg());
        }
        // The bar.
        let b = self.bar_rect();
        if cv.visible(b.0 - 16.0, b.1 - 16.0, b.2 + 32.0, b.3 + 32.0) {
            card(cv, b);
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
            let w = self.text.width(msg, 13.0, Weight::Regular) + 28.0;
            let r = (b.0 + (b.2 - w) / 2.0, b.1 - 46.0, w, 34.0);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 17.0, c("palette.panel"));
            self.text.draw(cv, msg, r.0 + 14.0, r.1 + 22.0, 13.0, Weight::Regular, fg());
        }
        if self.list_open {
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
                    self.list_open = !self.list_open;
                    cx.mark(id);
                }
                Some(Hit::Offer(m, w)) => {
                    self.add(m, w);
                    cx.mark(id);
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
                    if self.list_open {
                        self.list_open = false;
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
                if self.list_open && inside(self.list_rect(), self.pointer.0, self.pointer.1) {
                    let total = self.offers().count() as f32 * ROW_H;
                    let room = self.list_rect().3 - 60.0;
                    self.list_scroll = (self.list_scroll + dy).clamp(0.0, (total - room).max(0.0));
                    let l = self.list_rect();
                    cx.mark_area(id, l);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {
        if key.code == keys::code::ESC {
            if self.drag.take().is_some() || self.list_open {
                self.list_open = false;
                if let Some(id) = self.surface {
                    cx.mark(id);
                }
            } else {
                cx.quit();
            }
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "done" => cx.quit(),
            "add" => {
                self.list_open = true;
                if let Some(id) = self.surface {
                    cx.mark(id);
                }
            }
            _ => {}
        }
    }
}

impl Editor {
    fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.list_rect();
        card(cv, l);
        self.text.draw(cv, i18n::t("lite.widgets.title"), l.0 + 18.0, l.1 + 32.0, 16.0, Weight::Medium, fg());
        let offers: Vec<(usize, usize)> = self.offers().collect();
        if offers.is_empty() {
            self.text.draw(cv, i18n::t("lite.widgets.none"), l.0 + 18.0, l.1 + 70.0, 13.0, Weight::Regular, dim());
            return;
        }
        let lang = i18n::language();
        for (k, (m, w)) in offers.into_iter().enumerate() {
            let r = self.offer_rect(k);
            if r.1 + r.3 < l.1 + 48.0 || r.1 > l.1 + l.3 - 6.0 || !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let def = &self.manifests[m].widgets[w];
            if self.hover == Some(Hit::Offer(m, w)) {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 12.0, c("palette.field"));
            }
            let (name, desc) = def.text_in(lang);
            // The app's identity glyph (LiteAura's widget gallery shows the plugin's).
            let glyph = self.app_icons.entry(self.manifests[m].app.clone()).or_insert_with_key(|a| lite_core::apps::library_icon(a));
            icon::draw(cv, glyph, r.0 + 26.0, r.1 + r.3 / 2.0, 28.0, fg());
            let tx = r.0 + 52.0;
            let sizes = def.sizes.iter().map(|s| format!("{}×{}", s.w, s.h)).collect::<Vec<_>>().join(" ");
            let title = self.text.fit(name, 14.0, Weight::Medium, r.0 + r.2 - 24.0 - tx - self.text.width(&sizes, 11.0, Weight::Regular));
            self.text.draw(cv, &title, tx, r.1 + 22.0, 14.0, Weight::Medium, fg());
            let sw = self.text.width(&sizes, 11.0, Weight::Regular);
            self.text.draw(cv, &sizes, r.0 + r.2 - 12.0 - sw, r.1 + 22.0, 11.0, Weight::Regular, dim());
            let desc = self.text.fit(desc, 12.0, Weight::Regular, r.0 + r.2 - 12.0 - tx);
            self.text.draw(cv, &desc, tx, r.1 + 43.0, 12.0, Weight::Regular, dim());
        }
    }
}

fn main() {
    lite_core::theme::init();
    i18n::load(NAME, include_str!("../i18n/en.json"));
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
        Editor {
            surface: Some(surface),
            size: (1024.0, 570.0),
            layout: Layout::load(),
            manifests: widgets::manifests(),
            app_icons: Default::default(),
            list_open,
            list_scroll: 0.0,
            hover: None,
            drag: None,
            pointer: (0.0, 0.0),
            text: Text::new(),
            notice: None,
        }
    });
}



