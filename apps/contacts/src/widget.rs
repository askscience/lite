//! `lite-contacts --widgets`: the "Favourites" desktop widget (LiteAura's
//! `widget.js`).
//!
//! One process draws every placed `favorites` widget on its own bottom-layer
//! surface (see `lite_core::widgets::Host`). Sizes: 2x2 six round tiles (three by
//! two), 4x2 twelve (six by two), 4x4 sixteen larger ones (four by four). The
//! tiles are the favourite contacts in the address book's order; with no
//! favourites, the first contacts under the head "Contacts". A face is the photo
//! (decoded once at the face's size and kept) or two initials; a tap opens the
//! contact in the window (`open <id>`), the head opens the app. Data is read
//! again on `refresh` (the window sends it after every change it saves) and
//! every 10 minutes; `reload` re-reads the layout.

use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_contacts_core::store;
use lite_core::widgets::{self as lw, Host, Item};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::fill_circle;
use lite_ui::color::fade;
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{data, i18n, inside, theme, Canvas, Text, Weight, R};

use crate::model::{self, Row};
use crate::photos::Photos;
use crate::{icons, APP, USER};

const REFRESH: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Tile(usize),
    Empty,
}

/// One tile, laid out: the contact (index into `Widgets::rows`), the face's
/// center and size, the short name fitted.
struct Tile {
    row: usize,
    r: R,
    cx: f32,
    cy: f32,
    face: f32,
    name: String,
    name_w: f32,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    label: String,
    favorites: bool,
    tiles: Vec<Tile>,
    text_size: f32,
    empty: Option<(EmptyBox, String, Option<String>)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    db: Db,
    text: Text,
    rows: Vec<Row>,
    failed: bool,
    photos: Photos,
    surfs: Vec<Surf>,
    next_refresh: Instant,
}

/// Columns and lines of tiles for a widget of `w` x `h` cells.
fn grid(w: i32, h: i32) -> (usize, usize) {
    match (w, h) {
        (2, 2) => (3, 2),
        (4, 2) => (6, 2),
        (4, 4) => (4, 4),
        _ if w >= 4 && h >= 4 => (4, 4),
        _ if w >= 4 => (6, 2),
        _ => (3, 2),
    }
}

impl Widgets {
    fn load(&mut self) {
        let order = store::settings(&self.db, USER).map(|s| s.sort_order).unwrap_or_else(|_| "family".into());
        match store::list(&self.db, USER) {
            Ok(list) => {
                self.rows = model::rows(list, &order);
                self.failed = false;
            }
            Err(e) => {
                eprintln!("{APP} widgets: {e}");
                self.failed = self.rows.is_empty();
            }
        }
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let s = &mut self.surfs[i];
        s.tiles.clear();
        s.hits.clear();
        s.empty = None;
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let card = (f, f, s.w - 2.0 * f, s.h - 2.0 * f);
        let b = wui::body(card);
        let favs: Vec<usize> = (0..self.rows.len()).filter(|&k| self.rows[k].favorite).collect();
        s.favorites = !favs.is_empty() || self.rows.is_empty();
        let label = if s.favorites { i18n::t("plugin.contacts.widget.favorites.name") } else { i18n::t("plugin.contacts.widget.contacts") };
        s.label = wui::upper(label);
        s.hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, b.1 + b.3 - top);
        if self.failed || self.rows.is_empty() {
            let (msg, action) = if self.failed {
                (i18n::t("plugin.contacts.widget.unavailable").to_string(), None)
            } else {
                (i18n::t("plugin.contacts.widget.empty").to_string(), Some(i18n::t("plugin.contacts.widget.openContacts").to_string()))
            };
            let e = wui::empty_layout(&self.text, area, action.as_deref());
            if let Some(btn) = e.button {
                s.hits.push((btn, Hit::Empty));
            }
            s.empty = Some((e, msg, action));
            return;
        }
        let shown: Vec<usize> = if favs.is_empty() { (0..self.rows.len()).collect() } else { favs };
        let (cols, lines) = grid(s.item.w, s.item.h);
        let large = cols == 4 && lines == 4;
        let mut face = if large { (s.w * 0.16).clamp(44.0, 60.0) } else { wui::TILE };
        s.text_size = if large { 12.5 } else { 11.5 };
        // A short card keeps two lines of smaller faces (LiteAura: 40 px under 180 px).
        if !large && area.3 < 2.0 * (face + 20.0) + 8.0 {
            face = 40.0;
        }
        let tile_h = face + 5.0 + 15.0;
        let fit = (((area.3 + 6.0) / (tile_h + 6.0)).floor() as usize).clamp(1, lines);
        let gap_y = ((area.3 - fit as f32 * tile_h) / (fit as f32 + 1.0)).max(0.0);
        let gap_x = 6.0;
        let cw = (area.2 - gap_x * (cols - 1) as f32) / cols as f32;
        for (n, &row) in shown.iter().take(cols * fit).enumerate() {
            let (c, l) = (n % cols, n / cols);
            let x = area.0 + c as f32 * (cw + gap_x);
            let y = area.1 + gap_y + l as f32 * (tile_h + gap_y);
            let r = &self.rows[row];
            let name = model::short_name(&r.given, &r.name, &r.company);
            let name = self.text.fit(&name, s.text_size, Weight::Regular, cw);
            let name_w = self.text.width(&name, s.text_size, Weight::Regular);
            let t = Tile { row, r: (x, y, cw, tile_h), cx: (x + cw / 2.0).round(), cy: (y + face / 2.0).round(), face, name, name_w };
            s.hits.push((t.r, Hit::Tile(s.tiles.len())));
            s.tiles.push(t);
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover == h {
            return;
        }
        for old in [s.hover, h].into_iter().flatten() {
            if let Some((r, _)) = s.hits.iter().find(|(_, x)| *x == old) {
                cx.mark_area(s.id, (r.0 - 6.0, r.1 - 6.0, r.2 + 12.0, r.3 + 12.0));
            }
        }
        s.hover = h;
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf {
                    id: *id,
                    item: item.clone(),
                    w: 0.0,
                    h: 0.0,
                    label: String::new(),
                    favorites: true,
                    tiles: Vec::new(),
                    text_size: 11.5,
                    empty: None,
                    hits: Vec::new(),
                    hover: None,
                }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let fg = th.color("palette.text");
        let s = &self.surfs[i];
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let card = lw::paint_card(cv, s.w, s.h);
        let b = wui::body(card);
        let icon: lite_ui::icons::IconFn = if s.favorites { icons::star } else { icons::user };
        wui::head(cv, &mut self.text, b, Some(icon), &s.label, "", s.hover == Some(Hit::Head));
        if let Some((e, msg, action)) = &s.empty {
            wui::empty(cv, &mut self.text, e, icons::user, msg, action.as_deref(), s.hover == Some(Hit::Empty));
            return;
        }
        let face_bg = th.color("control.chip_active");
        let name_col = fade(fg, 0.85);
        for (n, t) in s.tiles.iter().enumerate() {
            if !cv.visible(t.r.0 - 4.0, t.r.1 - 4.0, t.r.2 + 8.0, t.r.3 + 8.0) {
                continue;
            }
            let hover = s.hover == Some(Hit::Tile(n));
            let row = &self.rows[t.row];
            let pm = if row.has_photo { self.photos.get(&self.db, &row.id, row.photo_rev, t.face as u32) } else { None };
            match pm {
                Some(pm) => {
                    if hover {
                        fill_circle(cv, t.cx, t.cy, t.face / 2.0 + 2.0, fade(fg, 0.5));
                    }
                    data::avatar(cv, &mut self.text, t.cx, t.cy, t.face, &row.name, &row.initials, Some(pm));
                }
                None => {
                    let rad = t.face / 2.0 * if hover { 1.06 } else { 1.0 };
                    fill_circle(cv, t.cx, t.cy, rad, face_bg);
                    let size = if t.face > 48.0 { 18.0 } else if t.face < 44.0 { 14.0 } else { 15.0 };
                    self.text.draw_center(cv, &row.initials, t.cx, (t.cy + size * 0.36).round(), size, Weight::Medium, fg);
                }
            }
            let base = (t.r.1 + t.face + 5.0 + 11.0).round();
            self.text.draw(cv, &t.name, (t.cx - t.name_w / 2.0).round(), base, s.text_size, Weight::Regular, name_col);
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        self.layout(i);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                self.set_hover(cx, i, h);
            }
            Pointer::Leave => self.set_hover(cx, i, None),
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Head) | Some(Hit::Empty) => lw::open_app(APP, None),
                Some(Hit::Tile(n)) => {
                    let row = self.surfs[i].tiles[n].row;
                    lw::open_app(APP, Some(&format!("open {}", self.rows[row].id)));
                }
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => self.sync(cx),
            "refresh" => {
                self.load();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            self.load();
            self.layout_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        Some(self.next_refresh.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        icons::clear();
        self.photos.clear();
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `favorites` widget is placed.
pub fn run(db: Db) {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), db, text: Text::new(), rows: Vec::new(), failed: false, photos: Photos::default(), surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::grid;

    #[test]
    fn grids_match_liteaura() {
        assert_eq!(grid(2, 2), (3, 2));
        assert_eq!(grid(4, 2), (6, 2));
        assert_eq!(grid(4, 4), (4, 4));
    }
}
