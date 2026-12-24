//! `lite-files --widgets`: the "Recent" desktop widget (LiteAura's `widget.js`).
//!
//! One process draws every placed `recent` widget on its own bottom-layer
//! surface (see `lite_core::widgets::Host`). Sizes:
//!
//! * 2x2: the latest files, one row each (thumbnail or icon, name, folder);
//! * 4x2: a strip of tall thumbnails with the names, and the disk as a ring;
//! * 4x4: the folders those files are in, then the files with their folder and time.
//!
//! What is not a picture has a plate in the color of its kind. The free space on the
//! home's disk is a line at the bottom (a ring on the 4x2 card), red under 10 %. The files are the window's Recent place (`fs_util::recent`,
//! the classic folders' newest files), read again on `refresh` (the window
//! sends it after every change), every two minutes, and on `reload` (the
//! layout changed). Thumbnails come from the window's worker and disk cache, so
//! a picture the window already made costs one small JPEG read. A file opens in
//! the app its type belongs to, else in the window's quick look; a folder or
//! the head opens the window there.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_files_core::fs_util;
use std::os::fd::BorrowedFd;

use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::tiny_skia::{Pixmap, PixmapPaint};
use lite_ui::widget::{self as wui, EmptyBox};
use lite_ui::{i18n, icons, inside, theme, widgets, Text, Weight, R};

use crate::model::{self, Class, Entry};
use crate::thumbs::{Req, Source, Thumbs};
use crate::{ops, view, APP};

const REFRESH: Duration = Duration::from_secs(120);
const LIMIT: usize = 24;
/// Free space under this share of the disk shows as low.
const LOW_FREE: f64 = 0.1;
const DISK_H: f32 = 30.0;
/// A folder's plate and its name under it.
const FOLDER: (f32, f32) = (42.0, 18.0);
const TILE_NAME: f32 = 20.0;
/// The disk's part of the 4x2 card.
const RING_W: f32 = 96.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Empty,
    File(usize),
    Folder(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Rows,
    Strip,
    Tall,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    label: String,
    shape: Shape,
    /// Entry index and its rectangle.
    files: Vec<(usize, R)>,
    /// Folder (home-relative), its label, its rectangle.
    folders: Vec<(String, String, R)>,
    disk: Option<R>,
    empty: Option<(EmptyBox, String, Option<String>)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    home: PathBuf,
    text: Text,
    entries: Vec<Entry>,
    space: Option<(u64, u64)>,
    failed: bool,
    thumbs: Option<Thumbs>,
    surfs: Vec<Surf>,
    next_refresh: Instant,
}

fn shape_of(w: i32, h: i32) -> Shape {
    if h >= 4 {
        Shape::Tall
    } else if w >= 4 {
        Shape::Strip
    } else {
        Shape::Rows
    }
}

/// A folder's name as the sidebar shows it (the classic ones translated).
fn folder_label(dir: &str) -> String {
    if dir.is_empty() {
        return i18n::t("plugin.files.place.home").to_string();
    }
    let name = model::base_name(dir);
    if !dir.contains('/') {
        let key = match name.to_lowercase().as_str() {
            "desktop" => Some("plugin.files.place.desktop"),
            "documents" => Some("plugin.files.place.documents"),
            "downloads" => Some("plugin.files.place.downloads"),
            "music" => Some("plugin.files.place.music"),
            "pictures" => Some("plugin.files.place.pictures"),
            "public" => Some("plugin.files.place.public"),
            "templates" => Some("plugin.files.place.templates"),
            "videos" => Some("plugin.files.place.videos"),
            _ => None,
        };
        if let Some(k) = key {
            return i18n::t(k).to_string();
        }
    }
    name.to_string()
}

fn folder_icon(dir: &str) -> &'static str {
    if dir.is_empty() {
        "ui/home"
    } else {
        // A colourful set keeps its own drawing of a special folder on the desktop.
        match view::folder_icon(model::base_name(dir)) {
            name if lite_ui::icon::exists(name) => name,
            name => view::place_icon(name),
        }
    }
}

/// The newest folders of the recent files, each once.
fn recent_folders(entries: &[Entry], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in entries {
        let d = model::parent_of(&e.rel);
        if !out.contains(&d) {
            out.push(d);
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

/// LiteAura's widget `formatBytes` (1024 steps, one decimal under 10).
pub fn bytes(n: u64) -> String {
    model::format_size(n)
}

/// The color of a kind of file.
fn hue(c: Class) -> wui::Hue {
    use wui::Hue;
    match c {
        Class::Image => Hue::Teal,
        Class::Video => Hue::Red,
        Class::Audio => Hue::Violet,
        Class::Archive => Hue::Amber,
        Class::Pdf => Hue::Orange,
        _ => Hue::Blue,
    }
}

/// The plate of a file with no picture.
fn plate(cv: &mut Canvas, e: &Entry, r: R, radius: f32, on: bool) {
    let c = hue(e.class).color(&theme::current());
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(c, if on { 0.3 } else { 0.18 }));
    view::draw_icon(cv, view::entry_icon(e), r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, (r.2.min(r.3) * 0.44).clamp(16.0, 34.0).round(), c);
}

impl Widgets {
    fn load(&mut self) {
        match lite_files_core::actions::block_on(fs_util::recent(&self.home, LIMIT)) {
            Ok(list) => {
                self.entries = list.iter().filter_map(|v| Entry::from_json(&self.home, v)).filter(|e| !e.dir).collect();
                self.failed = false;
            }
            Err(e) => {
                eprintln!("{APP} widgets: {e}");
                self.failed = self.entries.is_empty();
            }
        }
        // (free, total), as the widget shows them.
        self.space = fs_util::disk_space(&self.home).filter(|(total, _)| *total > 0).map(|(total, free)| (free, total));
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let s = &mut self.surfs[i];
        s.files.clear();
        s.folders.clear();
        s.hits.clear();
        s.empty = None;
        s.disk = None;
        if s.w <= 0.0 {
            return;
        }
        s.shape = shape_of(s.item.w, s.item.h);
        let f = lw::FRAME as f32;
        let b = wui::body((f, f, s.w - 2.0 * f, s.h - 2.0 * f));
        s.label = String::from(i18n::t("plugin.files.widget.recent.name"));
        s.hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let mut bottom = b.1 + b.3;
        let mut width = b.2;
        if self.space.is_some() && !self.failed {
            if s.shape == Shape::Strip {
                s.disk = Some((b.0 + b.2 - RING_W, b.1, RING_W, b.3));
                width -= RING_W + 18.0;
            } else {
                s.disk = Some((b.0, bottom - DISK_H + 6.0, b.2, DISK_H - 6.0));
                bottom -= DISK_H + 4.0;
            }
        }
        let area = (b.0, top, width, (bottom - top).max(0.0));
        if self.failed || self.entries.is_empty() {
            let (msg, action) = if self.failed {
                (i18n::t("plugin.files.widget.unavailable").to_string(), None)
            } else {
                (i18n::t("plugin.files.widget.empty").to_string(), Some(i18n::t("plugin.files.widget.openFiles").to_string()))
            };
            let e = wui::empty_layout(&self.text, area, action.as_deref());
            if let Some(btn) = e.button {
                s.hits.push((btn, Hit::Empty));
            }
            s.empty = Some((e, msg, action));
            return;
        }
        match s.shape {
            Shape::Strip => {
                // Tall tiles, as many as fit across at 76 px or more.
                let gap = 10.0;
                let n = (((area.2 + gap) / (76.0 + gap)).floor() as usize).clamp(1, 8);
                let side = ((area.2 + gap) / n as f32 - gap).floor();
                for k in 0..n.min(self.entries.len()) {
                    let r = (area.0 + k as f32 * (side + gap), area.1, side, area.3);
                    s.hits.push((r, Hit::File(s.files.len())));
                    s.files.push((k, r));
                }
            }
            Shape::Rows | Shape::Tall => {
                let mut y = area.1;
                if s.shape == Shape::Tall {
                    let gap = 10.0;
                    let w = (area.2 - 3.0 * gap) / 4.0;
                    for (n, dir) in recent_folders(&self.entries, 4).into_iter().enumerate() {
                        let r = (area.0 + n as f32 * (w + gap), y, w, FOLDER.0 + FOLDER.1);
                        s.hits.push((r, Hit::Folder(n)));
                        s.folders.push((folder_label(&dir), dir, r));
                    }
                    if !s.folders.is_empty() {
                        y += FOLDER.0 + FOLDER.1 + 12.0;
                    }
                }
                let row_h = if s.shape == Shape::Rows { 34.0 } else { wui::ROW_H };
                let n = wui::fit_rows(std::iter::repeat_n(row_h, self.entries.len()), wui::ROW_GAP, area.1 + area.3 - y);
                for k in 0..n {
                    let r = (area.0, y, area.2, row_h);
                    if r.1 + r.3 > area.1 + area.3 + 0.5 {
                        break;
                    }
                    s.hits.push((r, Hit::File(s.files.len())));
                    s.files.push((k, r));
                    y += row_h + wui::ROW_GAP;
                }
            }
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
                    shape: Shape::Rows,
                    files: Vec::new(),
                    folders: Vec::new(),
                    disk: None,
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

    /// The thumbnail of a picture or video at `w` by `h` device pixels, asking for it
    /// when missing.
    fn thumb(&mut self, k: usize, (w, h): (u32, u32), round: f32, want: &mut Vec<Req>) -> Option<Rc<Pixmap>> {
        let e = &self.entries[k];
        let src = match e.class {
            Class::Image => Source::Image,
            Class::Video => Source::Video,
            _ => return None,
        };
        let th = self.thumbs.as_mut()?;
        if let Some(pm) = th.get(&e.rel, w, h) {
            return Some(pm);
        }
        if !th.failed(&e.rel, e.modified) {
            if let Some(path) = model::abs(&self.home, &e.rel) {
                want.push(Req { rel: e.rel.clone(), path, len: e.size, mtime: e.modified, w, h, src, round });
            }
        }
        None
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let b = wui::body(card);
        let label = self.surfs[i].label.clone();
        let hover = self.surfs[i].hover;
        wui::head(cv, &mut self.text, b, Some(icons::history), &label, "", hover == Some(Hit::Head));
        if let Some(d) = self.surfs[i].disk {
            if self.surfs[i].shape == Shape::Strip {
                self.paint_ring(cv, d);
            } else {
                self.paint_disk(cv, d, self.surfs[i].item.w >= 4);
            }
        }
        if let Some((e, msg, action)) = &self.surfs[i].empty {
            let icon: icons::IconFn = if self.failed { icons::info } else { icons::history };
            wui::empty(cv, &mut self.text, e, icon, msg, action.as_deref(), hover == Some(Hit::Empty));
            return;
        }
        let shape = self.surfs[i].shape;
        let mut want = Vec::new();
        for (n, (label, dir, r)) in self.surfs[i].folders.iter().enumerate() {
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let on = hover == Some(Hit::Folder(n));
            fill_rrect(cv, r.0, r.1, r.2, FOLDER.0, 12.0, fade(wui::tint(), if on { 0.3 } else { 0.18 }));
            view::draw_icon(cv, folder_icon(dir), r.0 + r.2 / 2.0, r.1 + FOLDER.0 / 2.0, 20.0, wui::tint());
            let label = self.text.fit(label, 12.0, Weight::Regular, r.2);
            self.text.draw_center(cv, &label, r.0 + r.2 / 2.0, (r.1 + FOLDER.0 + 15.0).round(), 12.0, Weight::Regular, muted);
        }
        let k_dev = cv.scale();
        let dev = move |v: f32| (v * k_dev).round() as u32;
        let files = self.surfs[i].files.clone();
        let today = crate::gallery::today();
        for (n, &(k, r)) in files.iter().enumerate() {
            if !cv.visible(r.0 - 6.0, r.1 - 6.0, r.2 + 12.0, r.3 + 12.0) {
                continue;
            }
            let on = hover == Some(Hit::File(n));
            match shape {
                Shape::Strip => {
                    let (side, tall) = (r.2, r.3 - TILE_NAME);
                    let pm = self.thumb(k, (dev(side), dev(tall)), 12.0 * k_dev, &mut want);
                    let e = &self.entries[k];
                    match pm {
                        Some(pm) => {
                            cv.draw_device_pixmap(r.0, r.1, (*pm).as_ref(), &PixmapPaint::default());
                            if on {
                                widgets::highlight(cv, (r.0, r.1, side, tall), 12.0, 0.12, 1.0);
                            }
                            if e.class == Class::Video {
                                let (bx, by) = (r.0 + side - 15.0, r.1 + tall - 15.0);
                                lite_ui::canvas::fill_circle(cv, bx, by, 8.0, fade(lite_ui::tiny_skia::Color::BLACK, 0.55));
                                icons::play(cv, bx + 0.5, by, 9.0, lite_ui::tiny_skia::Color::WHITE);
                            }
                        }
                        None => plate(cv, e, (r.0, r.1, side, tall), 12.0, on),
                    }
                    self.text.draw_fit(cv, &self.entries[k].name, r.0 + 1.0, (r.1 + r.3 - 4.0).round(), 12.0, Weight::Regular, fg, side - 1.0);
                }
                Shape::Rows | Shape::Tall => {
                    if on {
                        widgets::highlight(cv, (r.0 - 4.0, r.1 - 2.0, r.2 + 8.0, r.3 + 4.0), 10.0, 0.06, 1.0);
                    }
                    let art = wui::ART.min(r.3);
                    let ar = (r.0, r.1 + (r.3 - art) / 2.0, art, art);
                    match self.thumb(k, (dev(art), dev(art)), wui::ART_RADIUS * k_dev, &mut want) {
                        Some(pm) => cv.draw_device_pixmap(ar.0, ar.1, (*pm).as_ref(), &PixmapPaint::default()),
                        None => plate(cv, &self.entries[k], ar, wui::ART_RADIUS, on),
                    }
                    let e = &self.entries[k];
                    let dir = folder_label(&model::parent_of(&e.rel));
                    let sub = if shape == Shape::Tall { format!("{dir} · {}", ops::when_label(e.modified, today)) } else { dir };
                    let name = e.name.clone();
                    let tr = (r.0 + art + 10.0, r.1, r.2 - art - 10.0, r.3);
                    wui::row(cv, &mut self.text, tr, None, &name, &sub, 0.0, 0.0);
                }
            }
        }
        if let Some(th) = &mut self.thumbs {
            if !want.is_empty() {
                th.add(want);
            }
        }
    }

    /// The disk as a ring, with what is free under it.
    fn paint_ring(&mut self, cv: &mut Canvas, r: R) {
        let Some((free, total)) = self.space else { return };
        let th = theme::current();
        let low = (free as f64) < total as f64 * LOW_FREE;
        let col = if low { th.color("palette.danger") } else { wui::tint() };
        let cx = r.0 + r.2 / 2.0;
        let line = 9.0;
        let rad = 42.0;
        let cy = r.1 + (r.3 - 2.0 * rad - 44.0) / 2.0 + rad;
        wui::ring(cv, cx, cy, rad - line / 2.0, line, 1.0 - free as f32 / total as f32, col, fade(col, 0.2));
        lite_ui::icon::draw(cv, "ui/drive", cx, cy, 26.0, col);
        let s = self.text.fit(&i18n::tf("plugin.files.widget.free", &[("size", &bytes(free))]), 13.0, Weight::Medium, r.2 + 12.0);
        self.text.draw_center(cv, &s, cx, (cy + rad + 22.0).round(), 13.0, Weight::Medium, if low { col } else { th.color("palette.text") });
        let t = self.text.fit(&i18n::tf("plugin.files.widget.ofTotal", &[("size", &bytes(total))]), 12.0, Weight::Regular, r.2 + 12.0);
        self.text.draw_center(cv, &t, cx, (cy + rad + 39.0).round(), 12.0, Weight::Regular, th.color("palette.muted"));
    }

    fn paint_disk(&mut self, cv: &mut Canvas, r: R, wide: bool) {
        let Some((free, total)) = self.space else { return };
        let th = theme::current();
        let low = (free as f64) < total as f64 * LOW_FREE;
        let muted = th.color("palette.muted");
        let col = if low { th.color("palette.danger") } else { muted };
        let base = (r.1 + 10.0).round();
        lite_ui::icon::draw(cv, "ui/drive", r.0 + 6.5, r.1 + 6.0, 13.0, col);
        let s = i18n::tf("plugin.files.widget.free", &[("size", &bytes(free))]);
        let end = self.text.draw(cv, &s, r.0 + 19.0, base, 12.0, Weight::Medium, if low { col } else { th.color("palette.text") });
        if wide {
            let t = i18n::tf("plugin.files.widget.ofTotal", &[("size", &bytes(total))]);
            self.text.draw(cv, &t, end + 5.0, base, 12.0, Weight::Regular, muted);
        }
        let used = 1.0 - free as f32 / total as f32;
        let mr = (r.0, r.1 + r.3 - 5.0, r.2, 4.0);
        wui::meter(cv, mr, used);
        if low {
            fill_rrect(cv, mr.0, mr.1, (mr.2 * used).max(4.0), 4.0, 2.0, col);
        }
    }

    fn open_file(&self, k: usize) {
        let e = &self.entries[k];
        let Some(path) = model::abs(&self.home, &e.rel) else { return };
        let mut apps = crate::open::Apps::default();
        let has = !apps.for_mime(&crate::open::mime_of(&path)).is_empty();
        if !has || !crate::open::open(&mut apps, &path, None) {
            lw::open_app(APP, Some(&format!("look {}", e.rel)));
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
                Some(Hit::File(n)) => {
                    let k = self.surfs[i].files[n].0;
                    self.open_file(k);
                }
                Some(Hit::Folder(n)) => {
                    let dir = self.surfs[i].folders[n].1.clone();
                    lw::open_app(APP, Some(&format!("open {dir}")));
                }
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                self.load();
                self.sync(cx);
                self.layout_all(cx);
            }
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

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.thumbs.iter().map(|t| t.fd()).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let index: std::collections::HashMap<&str, i64> = self.entries.iter().map(|e| (e.rel.as_str(), e.modified)).collect();
        let arrived = self.thumbs.as_mut().map(|t| t.take(|rel| index.get(rel).copied())).unwrap_or(false);
        if arrived {
            for s in &self.surfs {
                cx.mark(s.id);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

/// Runs the widget process until no `recent` widget is placed.
pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    let home = crate::home_dir();
    wui::character(wui::Hue::Blue);
    app::run(&lw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), home, text: Text::new(), entries: Vec::new(), space: None, failed: false, thumbs: Thumbs::start(), surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_match_liteaura() {
        assert!(shape_of(2, 2) == Shape::Rows);
        assert!(shape_of(4, 2) == Shape::Strip);
        assert!(shape_of(4, 4) == Shape::Tall);
    }

    #[test]
    fn folder_labels() {
        assert_eq!(folder_label("Pictures/Trip"), "Trip");
        assert_eq!(folder_label("Projects"), "Projects");
    }
}
