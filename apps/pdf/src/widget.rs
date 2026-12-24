//! `lite-pdf --widgets`: the "Recent PDFs" desktop widget (LiteAura's
//! `widget.js` on the shared `widgetRecent`).
//!
//! One process draws every placed `recent` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes:
//!
//! * 2x2: the latest PDF's name, and two more;
//! * 4x2: its first page at the left, the others beside it;
//! * 4x4: its first page big, the others under it.
//!
//! The PDFs are the window's recent list ([`store::recent`]); the page is drawn once
//! by PdfCraft's renderer (about 480 px wide), off the UI thread, and kept at the
//! card's size until that file changes. A name or the page opens its PDF in the
//! window, the rest of the card the window ([`lite_ui::recents`]). Read again on `refresh` (the window and the MCP tools
//! send it), on `reload` (the layout changed) and every minute.

use std::os::fd::BorrowedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::backdrop::{self, Backdrops, Fade, Load, Look, Spec};
use lite_ui::canvas::Canvas;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::recents::{self, Hit, Recents};
use lite_ui::widget as wui;
use lite_ui::{i18n, icon, Text, R};

use crate::{render, store, APP};

const REFRESH: Duration = Duration::from_secs(60);
const RECENT_MAX: usize = 12;
/// LiteAura's `PREVIEW_WIDTH`.
const PREVIEW_W: f32 = 480.0;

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
    text: Text,
    docs: Vec<store::Recent>,
    /// The first page of the latest one, for each card that shows it: drawn off the
    /// UI thread, once per file, change and size.
    pages: Option<Backdrops>,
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
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    fn layout(&mut self, i: usize) {
        let (card, n) = (self.card(i), self.docs.len());
        let s = &mut self.surfs[i];
        s.rec = if s.w > 0.0 { Recents::layout(&self.text, card, (s.item.w, s.item.h), n, false, false) } else { Recents::default() };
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
        if let Some(b) = &mut self.pages {
            for s in self.surfs.iter().filter(|s| self.host.item(s.id).is_none()) {
                b.forget(s.id as u64);
            }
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
        lw::paint_card(cv, self.surfs[i].w, self.surfs[i].h);
        let mut text = std::mem::take(&mut self.text);
        let s = &self.surfs[i];
        let tall = s.item.w >= 4;
        s.rec.paint(cv, &mut text, app_icon, i18n::t("plugin.pdf.widget.empty"), &|k| (self.docs[k].title.clone(), self.subline(k, tall && k == 0)), s.hover);
        self.text = text;
        if let Some(r) = s.rec.page {
            let slot = s.id as u64;
            self.paint_page(cv, slot, r);
        }
    }

    /// The latest document's first page on its sheet, from the top.
    fn paint_page(&mut self, cv: &mut Canvas, slot: u64, r: R) {
        recents::sheet(cv, r);
        let (Some(d), Some(pages)) = (self.docs.first(), &mut self.pages) else { return };
        let spec = Spec { w: r.2, h: r.3, scale: cv.scale(), radius: recents::SHEET_R, fade: Fade::None, look: Look { dark: false, veil: 1.0, grey: None } };
        let (path, draw) = (d.path.clone(), first_page as fn(&std::path::Path) -> Option<Pixmap>);
        let id = format!("{} {:?}", path.display(), crate::doc::mtime(&path));
        match pages.get(slot, &id, &spec, || Box::new(move |w, h| draw(&path).and_then(|pm| backdrop::cover_at(&pm, w, h, 0.0))) as Load) {
            Some(page) => page.paint(cv, r),
            None => (app_icon)(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 40.0, wui::tint()),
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
                Some(Hit::Card) => lw::open_app(APP, None),
                Some(Hit::File(k)) => {
                    if let Some(d) = self.docs.get(k) {
                        lw::open_app(APP, Some(&format!("open {}", d.path.display())));
                    }
                }
                Some(Hit::New) | None => {}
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
        self.pages.iter().map(Backdrops::fd).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.pages.as_mut().is_some_and(Backdrops::take) {
            for s in self.surfs.iter().filter(|s| s.rec.page.is_some()) {
                cx.mark(s.id);
            }
        }
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    wui::character(wui::Hue::Red);
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), docs: Vec::new(), pages: Backdrops::new().ok(), surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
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
