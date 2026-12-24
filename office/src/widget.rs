//! The "Recent documents" desktop widget of an office app (LiteAura's
//! `widgetRecent`): `lite-<app> --widgets`.
//!
//! The latest one large, with its first page from 4x2 up, and the ones before it
//! ([`lite_ui::recents`]). A name or the page opens its document, the + a new one, the
//! card the app. The list is the app's recent list; the page is drawn once and kept
//! until its file changes. Read
//! again on `refresh` (the window and the assistant's tools send it), on `reload`
//! (the layout changed) and every minute.

use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use lite_core::widgets::{self as lw, Host, Item};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::backdrop::{self, Backdrops, Fade, Load, Look, Spec};
use lite_ui::canvas::Canvas;
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::Pixmap;
use lite_ui::media::Shape;
use lite_ui::recents::{self, Hit, Recents};
use lite_ui::tint::Tint;
use lite_ui::widget as wui;
use lite_ui::{i18n, Text, R};

use crate::files::{self, Recent, Store};

const REFRESH: Duration = Duration::from_secs(60);
const RECENT_MAX: usize = 12;
/// The big page is drawn this wide (LiteAura's `PREVIEW_WIDTH`).
pub const PREVIEW_W: f32 = 480.0;

/// What differs from one office app to the next, for its widget and its start page.
#[derive(Clone, Copy)]
pub struct Kind {
    pub app: &'static str,
    pub store: Store,
    pub icon: IconFn,
    /// The same icon by its catalog name.
    pub glyph: &'static str,
    /// The color of its widgets.
    pub hue: wui::Hue,
    /// The tones of its start page and of its strip.
    pub tint: Tint,
    /// Its pages are slides (16:9).
    pub slide: bool,
    /// The shape of its cards on the start page.
    pub shape: Shape,
    /// Translation keys: the start page's title, and what an empty list says.
    pub title: &'static str,
    pub empty: &'static str,
    /// The first page of a document, about [`PREVIEW_W`] wide.
    pub first_page: fn(&std::path::Path) -> Option<Pixmap>,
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
    kind: Kind,
    host: Host,
    text: Text,
    docs: Vec<Recent>,
    /// The first page of the latest one, for each card that shows it: drawn off the
    /// UI thread, once per file, change and size.
    pages: Option<Backdrops>,
    surfs: Vec<Surf>,
    next_refresh: Instant,
}

/// "~/Documents" for a file's folder.
fn folder_label(path: &std::path::Path) -> String {
    let Some(dir) = path.parent() else { return String::new() };
    lite_ui::filechooser::tilde(dir, &files::home())
}

impl Widgets {
    fn load(&mut self) {
        self.docs = self.kind.store.recent();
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
        s.rec = if s.w > 0.0 { Recents::layout(&self.text, card, (s.item.w, s.item.h), n, true, self.kind.slide) } else { Recents::default() };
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
        let fresh = self.host.sync(cx, self.kind.app);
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
        let day = |at| files::local_time(at, "%F") == files::local_time(files::now(), "%F");
        let when = files::local_time(d.at, if day(d.at) { "%H:%M" } else { "%x" });
        if wide {
            format!("{} \u{00b7} {when}", folder_label(&d.path))
        } else {
            when
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(lite_ui::tiny_skia::Color::TRANSPARENT);
        lw::paint_card(cv, self.surfs[i].w, self.surfs[i].h);
        let mut text = std::mem::take(&mut self.text);
        let s = &self.surfs[i];
        let tall = s.item.w >= 4;
        s.rec.paint(cv, &mut text, self.kind.icon, i18n::t(self.kind.empty), &|k| (self.docs[k].title.clone(), self.subline(k, tall && k == 0)), s.hover);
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
        let (path, store, draw) = (d.path.clone(), self.kind.store, self.kind.first_page);
        let id = format!("{} {:?}", path.display(), files::mtime(&path));
        match pages.get(slot, &id, &spec, || Box::new(move |w, h| store.page_picture(&path, draw).and_then(|pm| backdrop::cover_at(&pm, w, h, 0.0))) as Load) {
            Some(page) => page.paint(cv, r),
            None => (self.kind.icon)(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 40.0, wui::tint()),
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
                Some(Hit::Card) => lw::open_app(self.kind.app, None),
                Some(Hit::New) => lw::open_app(self.kind.app, Some("new")),
                Some(Hit::File(k)) => {
                    if let Some(d) = self.docs.get(k) {
                        lw::open_app(self.kind.app, Some(&format!("open {}", d.path.display())));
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

/// Draws the placed widgets until none is left.
pub fn run(kind: Kind) {
    if app::send(&lw::bus_name(kind.app), "reload") {
        return;
    }
    wui::character(kind.hue);
    app::run(&lw::bus_name(kind.app), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { kind, host: Host::default(), text: Text::new(), docs: Vec::new(), pages: Backdrops::new().ok(), surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
        w.sync(cx);
        w.load();
        w
    });
}
