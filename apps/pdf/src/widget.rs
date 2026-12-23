//! `lite-pdf --widgets`: the "Recent PDFs" desktop widget (LiteAura's
//! `widget.js` on the shared `widgetRecent`).
//!
//! One process draws every placed `recent` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes:
//!
//! * 2x2: the PDFs opened last, one row each (icon, name, pages);
//! * 4x2: the same in two columns, with the folder (one on a narrow card);
//! * 4x4: the latest PDF's first page big, the others under it.
//!
//! The PDFs are the window's recent list ([`store::recent`]); the 4x4 page is
//! drawn once by PdfCraft's renderer (about 480 px wide) and kept until that
//! file changes. A row opens its PDF in the window, the head or the empty
//! state the window. Read again on `refresh` (the window and the MCP tools
//! send it), on `reload` (the layout changed) and every minute.

use std::os::fd::BorrowedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use lite_core::widgets::{self as lw, Host, Item};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_rrect, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::widget::{self as wui, Art, EmptyBox};
use lite_ui::{i18n, icon, inside, pages, theme, Text, Weight, R};

use crate::{render, store, APP};

const REFRESH: Duration = Duration::from_secs(60);
const RECENT_MAX: usize = 12;
/// LiteAura's `PREVIEW_WIDTH`.
const PREVIEW_W: f32 = 480.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Head,
    Empty,
    File(usize),
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    rows: Vec<(usize, R)>,
    hero: Option<R>,
    empty: Option<EmptyBox>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    text: Text,
    docs: Vec<store::Recent>,
    /// The latest PDF's first page: its path, when it changed, the picture.
    preview: Option<(PathBuf, Option<SystemTime>, Option<Pixmap>)>,
    surfs: Vec<Surf>,
    next_refresh: Instant,
}

fn app_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: lite_ui::tiny_skia::Color) {
    icon::draw(cv, "apps/pdf", cx, cy, s, c);
}

/// "~/Documents" for a file's folder.
fn folder_label(path: &std::path::Path) -> String {
    let Some(dir) = path.parent() else { return String::new() };
    lite_ui::filechooser::tilde(dir, &store::home())
}

/// The first page of `path`, `PREVIEW_W` wide.
fn first_page(path: &std::path::Path) -> Option<Pixmap> {
    let bytes = Arc::new(std::fs::read(path).ok()?);
    let pages = crate::doc::scan(&bytes).ok()?;
    let p = pages.first()?;
    let mut r = pdfcraft_render::PageRenderer::new(bytes, pdfcraft_render::RenderConfig::default().on_screen());
    let out = r.render(pdfcraft_render::RenderRequest { page: 0, scale: PREVIEW_W / p.width.max(1.0), ..Default::default() });
    render::to_pixmap(out.width, out.height, &out.rgba)
}

impl Widgets {
    fn load(&mut self) {
        self.docs = store::recent();
        self.docs.truncate(RECENT_MAX);
        let wants_hero = self.surfs.iter().any(|s| s.item.w >= 4 && s.item.h >= 4);
        self.preview = match self.docs.first() {
            Some(d) if wants_hero => {
                let mtime = crate::doc::mtime(&d.path);
                match self.preview.take() {
                    Some(p) if p.0 == d.path && p.1 == mtime => Some(p),
                    _ => Some((d.path.clone(), mtime, first_page(&d.path))),
                }
            }
            _ => None,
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
        s.hits.push(((b.0, b.1 - 4.0, b.2, wui::HEAD_H + 8.0), Hit::Head));
        let top = b.1 + wui::HEAD_H + wui::GAP;
        let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
        if n_docs == 0 {
            s.empty = Some(wui::empty_layout(&self.text, area, None));
            s.hits.push((area, Hit::Empty));
            return;
        }
        let (wide, tall) = (s.item.w >= 4, s.item.h >= 4);
        let mut y = area.1;
        let mut first = 0;
        if wide && tall {
            let hh = (area.3 * 0.6).round();
            let r = (area.0, y, area.2, hh);
            s.hero = Some(r);
            s.hits.push((r, Hit::File(0)));
            y += hh + wui::GAP;
            first = 1;
        }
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
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, rows: Vec::new(), hero: None, empty: None, hits: Vec::new(), hover: None }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn subline(&self, k: usize, wide: bool) -> String {
        let d = &self.docs[k];
        let pages = if d.pages > 0 { i18n::tp("plugin.pdf.composer.pages", d.pages as i64, &[("count", &d.pages.to_string())]) } else { String::new() };
        if wide {
            [folder_label(&d.path), pages].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{00b7} ")
        } else {
            pages
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        let card = lw::paint_card(cv, w, h);
        let b = wui::body(card);
        let hover = self.surfs[i].hover;
        let label = String::from(i18n::t("plugin.pdf.widget.label"));
        wui::head(cv, &mut self.text, b, Some(app_icon as IconFn), &label, "", hover == Some(Hit::Head));
        if let Some(e) = self.surfs[i].empty {
            wui::empty(cv, &mut self.text, &e, app_icon, i18n::t("plugin.pdf.widget.empty"), None, false);
            return;
        }
        let wide = self.surfs[i].item.w >= 4;
        if let Some(r) = self.surfs[i].hero {
            self.paint_hero(cv, r, hover == Some(Hit::File(0)));
        }
        let rows = self.surfs[i].rows.clone();
        for (k, r) in rows {
            let title = self.docs[k].title.clone();
            let sub = self.subline(k, wide);
            let on = if hover == Some(Hit::File(k)) { 1.0 } else { 0.0 };
            wui::row(cv, &mut self.text, r, Some(Art::Icon(app_icon, None)), &title, &sub, 0.0, on);
        }
    }

    /// The latest PDF big: its first page in a frame, its name and pages under it.
    fn paint_hero(&mut self, cv: &mut Canvas, r: R, hover: bool) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let cap = 38.0;
        let frame = (r.0, r.1, r.2, (r.3 - cap).max(0.0));
        if hover {
            lite_ui::widgets::highlight(cv, (r.0 - 4.0, r.1 - 2.0, r.2 + 8.0, r.3 + 4.0), 12.0, 0.06, 1.0);
        }
        fill_rrect(cv, frame.0, frame.1, frame.2, frame.3, 10.0, th.color("control.button_secondary"));
        match self.preview.as_ref().and_then(|p| p.2.as_ref()) {
            Some(pm) => {
                // The top of the page, as wide as the frame allows.
                let inner = (frame.0 + 10.0, frame.1 + 10.0, frame.2 - 20.0, frame.3 - 10.0);
                let k = (inner.2 / pm.width() as f32).min(1.0);
                let (pw, ph) = (pm.width() as f32 * k, pm.height() as f32 * k);
                let dst = ((inner.0 + (inner.2 - pw) / 2.0).round(), inner.1, pw.round(), ph.round());
                pages::blit_scaled(cv, pm.as_ref(), dst, inner);
            }
            None => app_icon(cv, frame.0 + frame.2 / 2.0, frame.1 + frame.3 / 2.0, 44.0, muted),
        }
        let title = self.docs[0].title.clone();
        let sub = self.subline(0, true);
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
        if s.item.w >= 4 && s.item.h >= 4 && self.preview.is_none() {
            self.load();
        }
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
                Some(Hit::File(k)) => {
                    if let Some(d) = self.docs.get(k) {
                        lw::open_app(APP, Some(&format!("open {}", d.path.display())));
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
                self.sync(cx);
                self.load();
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
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), docs: Vec::new(), preview: None, surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
        w.sync(cx);
        w.load();
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_read_short() {
        let home = store::home();
        assert_eq!(folder_label(&home.join("Documents/a.pdf")), "~/Documents");
        assert_eq!(folder_label(std::path::Path::new("/tmp/a.pdf")), "/tmp");
    }
}
