//! `lite-editor --widgets`: the "Recent files" desktop widget (LiteAura's
//! `widget.js` on the shared `widgetRecent`).
//!
//! One process draws every placed `recent` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes:
//!
//! * 2x2: the latest file's name, and two more;
//! * 4x2: its first lines at the left, the others beside them;
//! * 4x4: its first lines big, the others under them ([`lite_ui::recents`]).
//!
//! The files are the window's recent list (the database), without the ones
//! gone from disk; the text is the first 24 lines of a file up to 256 KB.
//! A row opens its file in the window, the + a new file, the rest
//! of the card the window. Read again on `refresh` (the window and the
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
use lite_ui::canvas::Canvas;
use lite_ui::recents::{self, Hit, Recents};
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, theme, Text, Weight, R};

use crate::{files, APP, USER};

const REFRESH: Duration = Duration::from_secs(60);
/// LiteAura's `RECENT_MAX`.
const RECENT_MAX: usize = 12;
const PREVIEW_MAX_BYTES: u64 = 256 * 1024;
const PREVIEW_LINES: usize = 24;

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
    rec: Recents,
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
        let (card, n) = (self.card(i), if self.failed { 0 } else { self.docs.len() });
        let s = &mut self.surfs[i];
        s.rec = if s.w > 0.0 { Recents::layout(&self.text, card, (s.item.w, s.item.h), n, true, false) } else { Recents::default() };
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].rec.hit(self.card(i), x, y)
    }

    fn card(&self, i: usize) -> R {
        lw::card_rect(self.surfs[i].w, self.surfs[i].h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover != h {
            s.hover = h;
            cx.mark(s.id);
        }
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, rec: Recents::default(), hover: None }),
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
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        lw::paint_card(cv, self.surfs[i].w, self.surfs[i].h);
        let now = store::now_ms();
        let mut text = std::mem::take(&mut self.text);
        let s = &self.surfs[i];
        let wide = s.item.w >= 4;
        let msg = i18n::t(if self.failed { "plugin.editor.widget.unavailable" } else { "plugin.editor.widget.empty" });
        s.rec.paint(cv, &mut text, app_icon, msg, &|k| (files::base_name(&self.docs[k].path).to_string(), self.subline(k, wide && k == 0, now)), s.hover);
        if let Some(r) = s.rec.page {
            self.paint_text(cv, &mut text, r);
        }
        self.text = text;
    }

    /// The latest file's first lines on a sheet.
    fn paint_text(&self, cv: &mut Canvas, text: &mut Text, r: R) {
        recents::sheet(cv, r);
        let Some((_, _, lines)) = &self.preview else {
            return app_icon(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 40.0, wui::tint());
        };
        let th = theme::current();
        let (fg, tint) = (th.color("palette.text"), wui::tint());
        let (size, lh) = (10.5, theme::line(15.0));
        let gutter = text.width("00", size, Weight::Mono) + 12.0;
        lite_ui::canvas::clipped(cv, (r.0 + 4.0, r.1 + 4.0, r.2 - 8.0, r.3 - 4.0), |cv| {
            for (n, l) in lines.iter().enumerate() {
                let y = r.1 + 8.0 + size + n as f32 * lh;
                if y > r.1 + r.3 - 4.0 {
                    break;
                }
                // The numbers in the app's color, as the window has them.
                text.draw_right(cv, &(n + 1).to_string(), r.0 + gutter - 2.0, y.round(), size, Weight::Mono, lite_ui::color::fade(tint, 0.75));
                text.draw(cv, l, r.0 + gutter + 6.0, y.round(), size, Weight::Mono, lite_ui::color::fade(fg, 0.9));
            }
        });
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
                Some(Hit::Card) => lw::open_app(APP, None),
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
    wui::character(wui::Hue::Violet);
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
