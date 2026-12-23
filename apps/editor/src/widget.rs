//! `lite-editor --widgets`: the "Recent files" desktop widget (LiteAura's
//! `widget.js` on the shared `widgetRecent`).
//!
//! One process draws every placed `recent` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes:
//!
//! * 2x2: the files opened last, one row each (icon, name, when);
//! * 4x2: the same in two columns, with the folder (one on a narrow card);
//! * 4x4: the latest file's first lines big, the others under it.
//!
//! The files are the window's recent list (the database), without the ones
//! gone from disk; the 4x4 text is the first 24 lines of a file up to 256 KB.
//! A row opens its file in the window, the + in the head a new file, the head
//! or the empty state the window. Read again on `refresh` (the window and the
//! MCP tools send it), on `reload` (the layout changed) and every minute (the
//! times move on).

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, TimeZone};
use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_editor_core::{store, MIGRATIONS};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_rrect, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::widget::{self as wui, Art, EmptyBox};
use lite_ui::{i18n, icon, icons, inside, theme, Text, Weight, R};

use crate::{files, APP, USER};

const REFRESH: Duration = Duration::from_secs(60);
/// LiteAura's `RECENT_MAX`.
const RECENT_MAX: usize = 12;
const PREVIEW_MAX_BYTES: u64 = 256 * 1024;
const PREVIEW_LINES: usize = 24;
const NEW_BTN: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    New,
    Empty,
    File(usize),
}

#[derive(Clone, Debug)]
struct Doc {
    path: String,
    mtime: i64,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    /// Item index and rectangle of each row; the hero (4x4) is item 0.
    rows: Vec<(usize, R)>,
    hero: Option<R>,
    new_btn: R,
    empty: Option<EmptyBox>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    home: PathBuf,
    text: Text,
    db: Option<Db>,
    docs: Vec<Doc>,
    failed: bool,
    /// The latest file's first lines (path, mtime, lines) for the 4x4 size.
    preview: Option<(String, i64, Vec<String>)>,
    surfs: Vec<Surf>,
    next_refresh: Instant,
}

/// The app's icon from the catalog, as an `IconFn`.
fn app_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: lite_ui::tiny_skia::Color) {
    icon::draw(cv, "apps/editor", cx, cy, s, c);
}

/// "~/Documents" for a tab's name (LiteAura's `folderOf`).
fn folder_label(path: &str) -> String {
    match files::folder_of(path) {
        "" if path.starts_with('/') => "/".into(),
        "" => "~".into(),
        d if d.starts_with('/') => d.to_string(),
        d => format!("~/{d}"),
    }
}

/// When a file was changed, short (LiteAura's `editedLabel`): "now",
/// "5 min ago", "3 h ago", "yesterday", "4 days ago", "3 Dec".
pub fn edited_label(ms: i64, now_ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let secs = (now_ms - ms) / 1000;
    if secs < 60 {
        return i18n::t("plugin.editor.widget.when.now").to_string();
    }
    if secs < 3600 {
        return i18n::tf("plugin.editor.widget.when.minutes", &[("n", &(secs / 60).to_string())]);
    }
    let (Some(then), Some(now)) = (Local.timestamp_millis_opt(ms).single(), Local.timestamp_millis_opt(now_ms).single()) else { return String::new() };
    let days = (now.date_naive() - then.date_naive()).num_days();
    if days <= 0 {
        return i18n::tf("plugin.editor.widget.when.hours", &[("n", &((secs + 1800) / 3600).to_string())]);
    }
    if days == 1 {
        return i18n::t("plugin.editor.widget.when.yesterday").to_string();
    }
    if days < 7 {
        return i18n::tf("plugin.editor.widget.when.days", &[("n", &days.to_string())]);
    }
    let month = i18n::t("plugin.editor.widget.date.months").split(',').nth(then.month0() as usize).unwrap_or("").trim().to_string();
    let day = then.day().to_string();
    if then.year() == now.year() {
        i18n::tf("plugin.editor.widget.date.short", &[("day", &day), ("month", &month)])
    } else {
        i18n::tf("plugin.editor.widget.date.year", &[("day", &day), ("month", &month), ("year", &then.year().to_string())])
    }
}

impl Widgets {
    fn db(&mut self) -> Option<&Db> {
        if self.db.is_none() {
            let path = lite_core::paths::data_dir("editor").join("editor.db");
            let _ = std::fs::create_dir_all(path.parent()?);
            let db = Db::open_file(&path).ok()?;
            let _ = db.migrate(MIGRATIONS);
            self.db = Some(db);
        }
        self.db.as_ref()
    }

    fn load(&mut self) {
        let home = self.home.clone();
        let rows = match self.db().map(|db| store::recent(db, USER, 30)) {
            Some(Ok(rows)) => rows,
            _ => {
                self.failed = self.docs.is_empty();
                return;
            }
        };
        self.failed = false;
        self.docs = rows
            .iter()
            .filter_map(|r| {
                let path = r["path"].as_str()?.to_string();
                let mtime = files::mtime(&files::abs_of(&home, &path))?;
                Some(Doc { path, mtime })
            })
            .take(RECENT_MAX)
            .collect();
        // The latest file's first lines, read again only when it changed.
        self.preview = match self.docs.first() {
            Some(d) if self.preview.as_ref().is_some_and(|p| p.0 == d.path && p.1 == d.mtime) => self.preview.take(),
            Some(d) => {
                let abs = files::abs_of(&home, &d.path);
                let small = std::fs::metadata(&abs).is_ok_and(|m| m.len() <= PREVIEW_MAX_BYTES);
                let lines = small
                    .then(|| files::read(&abs).ok())
                    .flatten()
                    .map(|f| f.decoded.content.lines().take(PREVIEW_LINES).map(|l| l.replace('\t', "  ").chars().take(160).collect()).collect::<Vec<String>>())
                    .filter(|l| l.iter().any(|s| !s.trim().is_empty()));
                lines.map(|l| (d.path.clone(), d.mtime, l))
            }
            None => None,
        };
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let n_docs = self.docs.len();
        let s = &mut self.surfs[i];
        s.rows.clear();
        s.hits.clear();
        s.empty = None;
        s.hero = None;
        if s.w <= 0.0 {
            return;
        }
        let f = lw::FRAME as f32;
        let b = wui::body((f, f, s.w - 2.0 * f, s.h - 2.0 * f));
        s.new_btn = (b.0 + b.2 - NEW_BTN + 4.0, b.1 + (wui::HEAD_H - NEW_BTN) / 2.0, NEW_BTN, NEW_BTN);
        s.hits.push(((b.0, b.1 - 4.0, b.2 - NEW_BTN, wui::HEAD_H + 8.0), Hit::Head));
        s.hits.push((s.new_btn, Hit::New));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
        if self.failed || n_docs == 0 {
            let e = wui::empty_layout(&self.text, area, None);
            if !self.failed {
                s.hits.push((area, Hit::Empty));
            }
            s.empty = Some(e);
            return;
        }
        let (wide, tall) = (s.item.w >= 4, s.item.h >= 4);
        let mut y = area.1;
        let mut first = 0;
        if wide && tall {
            let hh = (area.3 * 0.58).round();
            let r = (area.0, y, area.2, hh);
            s.hero = Some(r);
            s.hits.push((r, Hit::File(0)));
            y += hh + wui::GAP;
            first = 1;
        }
        // 4x2 and the list under the 4x4 preview: two columns, filled row by
        // row (LiteAura's grid); one on a narrow card.
        let cols = if wide && area.2 >= 300.0 { 2 } else { 1 };
        let gap = 10.0;
        let cw = ((area.2 - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        let room = area.1 + area.3 - y;
        let left = n_docs.saturating_sub(first);
        let rows = wui::fit_rows(std::iter::repeat_n(wui::ROW_H, left.div_ceil(cols)), wui::ROW_GAP, room);
        for k in 0..(rows * cols).min(left) {
            let (col, row) = (k % cols, k / cols);
            let r = (area.0 + col as f32 * (cw + gap), y + row as f32 * (wui::ROW_H + wui::ROW_GAP), cw, wui::ROW_H);
            s.hits.push((r, Hit::File(first + k)));
            s.rows.push((first + k, r));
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, rows: Vec::new(), hero: None, new_btn: (0.0, 0.0, 0.0, 0.0), empty: None, hits: Vec::new(), hover: None }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn subline(&self, k: usize, wide: bool, now: i64) -> String {
        let d = &self.docs[k];
        let when = edited_label(d.mtime, now);
        if wide {
            [folder_label(&d.path), when].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{00b7} ")
        } else {
            when
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let b = wui::body(card);
        let hover = self.surfs[i].hover;
        let label = String::from(i18n::t("plugin.editor.widget.label"));
        wui::head(cv, &mut self.text, b, Some(app_icon as IconFn), &label, "", hover == Some(Hit::Head));
        let nb = self.surfs[i].new_btn;
        icons::plus(cv, nb.0 + nb.2 / 2.0, nb.1 + nb.3 / 2.0, 15.0, if hover == Some(Hit::New) { fg } else { muted });
        if let Some(e) = self.surfs[i].empty {
            let msg = i18n::t(if self.failed { "plugin.editor.widget.unavailable" } else { "plugin.editor.widget.empty" });
            wui::empty(cv, &mut self.text, &e, app_icon, msg, None, false);
            return;
        }
        let now = store::now_ms();
        let wide = self.surfs[i].item.w >= 4;
        if let Some(r) = self.surfs[i].hero {
            self.paint_hero(cv, r, now, hover == Some(Hit::File(0)));
        }
        let rows = self.surfs[i].rows.clone();
        for (k, r) in rows {
            let d = &self.docs[k];
            let title = files::base_name(&d.path).to_string();
            let sub = self.subline(k, wide, now);
            let on = if hover == Some(Hit::File(k)) { 1.0 } else { 0.0 };
            wui::row(cv, &mut self.text, r, Some(Art::Icon(app_icon, None)), &title, &sub, 0.0, on);
        }
    }

    /// The latest file big: its first lines in a frame, its name and time under it.
    fn paint_hero(&mut self, cv: &mut Canvas, r: R, now: i64, hover: bool) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let cap = 38.0;
        let frame = (r.0, r.1, r.2, (r.3 - cap).max(0.0));
        if hover {
            lite_ui::widgets::highlight(cv, (r.0 - 4.0, r.1 - 2.0, r.2 + 8.0, r.3 + 4.0), 12.0, 0.06, 1.0);
        }
        fill_rrect(cv, frame.0, frame.1, frame.2, frame.3, 10.0, th.color("control.button_secondary"));
        match &self.preview {
            Some((_, _, lines)) => {
                let size = 10.5;
                let lh = 14.0;
                let mut y = frame.1 + 10.0 + size;
                lite_ui::canvas::clipped(cv, (frame.0 + 8.0, frame.1 + 6.0, frame.2 - 16.0, frame.3 - 12.0), |cv| {
                    for l in lines {
                        if y > frame.1 + frame.3 - 6.0 {
                            break;
                        }
                        self.text.draw(cv, l, frame.0 + 12.0, y.round(), size, Weight::Mono, lite_ui::color::fade(fg, 0.85));
                        y += lh;
                    }
                });
            }
            None => app_icon(cv, frame.0 + frame.2 / 2.0, frame.1 + frame.3 / 2.0, 44.0, muted),
        }
        let d = &self.docs[0];
        let title = files::base_name(&d.path).to_string();
        let sub = self.subline(0, true, now);
        let cy = frame.1 + frame.3 + 8.0;
        self.text.draw_fit(cv, &title, r.0 + 2.0, (cy + 13.0).round(), 13.5, Weight::Medium, fg, r.2 - 4.0);
        self.text.draw_fit(cv, &sub, r.0 + 2.0, (cy + 29.0).round(), 11.5, Weight::Regular, muted, r.2 - 4.0);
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
                Some(Hit::New) => lw::open_app(APP, Some("new")),
                Some(Hit::File(k)) => {
                    if let Some(d) = self.docs.get(k) {
                        lw::open_app(APP, Some(&format!("open {}", d.path)));
                    }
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
        Vec::new()
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    let home = files::home();
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), home, text: Text::new(), db: None, docs: Vec::new(), failed: false, preview: None, surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(folder_label("Documents/a.md"), "~/Documents");
        assert_eq!(folder_label("a.md"), "~");
        assert_eq!(folder_label("/etc/hosts"), "/etc");
        let now = Local::now().timestamp_millis();
        assert_eq!(edited_label(now - 10_000, now), i18n::t("plugin.editor.widget.when.now"));
        assert_eq!(edited_label(0, now), "");
    }
}
