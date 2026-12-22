//! Painting: the header (tabs, search), the pages (home, lists, the app
//! page), the screenshot viewer, the confirmation and the toast. Hits are
//! recorded while painting, in window coordinates.

use lite_store_core::backend::{self, Kind, Stage};
use lite_store_core::index::{Entry, CATEGORIES};
use lite_store_core::tiers::Fit;
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::field::search_bar;
use lite_ui::media::{self, HeroItem};
use lite_ui::tiny_skia::Color;
use lite_ui::{card, chrome, feedback, i18n, icon, icons, imageview, overlay, panes, tabs, theme, widgets, Weight, R};

use crate::worker::OpKind;
use crate::{human_size, Hit, Page, Store, Target, HEADER, SEARCH_ROW, UPDATES};

const ROW_H: f32 = 68.0;
const CARD_H: f32 = 150.0;
const CAT_H: f32 = 52.0;
const TEXT: f32 = 13.5;

/// The glyph of each catalogue category (index::CATEGORIES order).
const CAT_ICONS: [&str; 10] = ["ui/video", "ui/keyboard", "ui/book", "ui/trophy", "ui/brush", "ui/globe", "ui/doc", "ui/scientific", "ui/settings", "ui/calculator"];

struct Th {
    fg: Color,
    muted: Color,
    accent: Color,
    warn: Color,
}

fn th() -> Th {
    let t = theme::current();
    Th { fg: t.color("palette.text"), muted: t.color("palette.muted"), accent: t.color("palette.accent"), warn: t.color("control.warn") }
}

/// What installs a package service, by the system's package manager.
fn backend_command(distro: &str) -> Option<&'static str> {
    Some(match distro {
        "apt" => "sudo apt install packagekit",
        "dnf" => "sudo dnf install PackageKit",
        "zypper" => "sudo zypper install PackageKit",
        "pacman" => "sudo pacman -S packagekit",
        "apk" => "doas apk add apk-polkit-rs polkit",
        _ => return None,
    })
}

/// What installs the AppStream catalogue, by the system's package manager.
fn catalog_command(distro: &str) -> Option<&'static str> {
    Some(match distro {
        "apt" => "sudo apt install appstream",
        "dnf" => "sudo dnf install appstream-data",
        "zypper" => "sudo zypper refresh",
        "pacman" => "sudo pacman -S archlinux-appstream-data",
        "apk" => "doas apk add alpine-appstream-downloader && doas alpine-appstream-downloader",
        _ => return None,
    })
}

impl Store {
    fn pad(&self) -> f32 {
        if self.compact {
            12.0
        } else {
            24.0
        }
    }

    /// The content column: centered, at most 1080 px wide.
    fn column(&self) -> (f32, f32) {
        let w = (self.w - 2.0 * self.pad()).min(1080.0);
        (((self.w - w) / 2.0).round(), w)
    }

    /// A hit inside the scrolled body (clipped to it).
    fn hit_body(&mut self, r: R, h: Hit) {
        let b = self.body();
        let top = r.1.max(b.1);
        let bottom = (r.1 + r.3).min(b.1 + b.3);
        if bottom > top {
            self.hits.push(((r.0, top, r.2, bottom - top), h));
        }
    }

    pub fn paint_all(&mut self, cv: &mut Canvas) {
        let t = theme::current();
        lite_ui::glass::fill_window(cv, t.color("palette.panel"));
        self.hits.clear();
        let body = self.body();
        let off = self.scroll.offset();
        let mut content = 0.0;
        clipped(cv, body, |cv| content = self.paint_page(cv, body.1 - off) + off - body.1);
        self.scroll.layout(content + 24.0, body.3);
        self.scroll.paint_bar(cv, body);
        self.paint_header(cv);
        if let Some((i, k)) = self.viewer {
            self.paint_viewer(cv, i, k);
        }
        if let Some((c, _)) = &self.confirm {
            let hover = [self.fx.get(Hit::ConfirmCancel), self.fx.get(Hit::ConfirmOk)];
            c.paint(cv, &mut self.text, (0.0, 0.0, self.w, self.h), hover);
        }
        if self.toast.shown() {
            self.toast.place(&self.text, self.w, self.h);
        }
        self.toast.paint(cv, &mut self.text);
    }

    // ---------- Header ----------

    fn paint_header(&mut self, cv: &mut Canvas) {
        let t = theme::current();
        let c = th();
        fill_rect(cv, 0.0, 0.0, self.w, HEADER, t.color("palette.panel"));
        let mut x = chrome::INSET;
        let cy = HEADER / 2.0;
        if !self.stacks[self.tab].is_empty() {
            panes::back_button(cv, x + panes::BACK / 2.0, cy, self.fx.get(Hit::Back));
            self.hits.push(((x, cy - panes::BACK / 2.0, panes::BACK, panes::BACK), Hit::Back));
            x += panes::BACK + 8.0;
        }
        let labels = [i18n::t("store.tabExplore"), i18n::t("store.tabInstalled"), i18n::t("store.tabUpdates")];
        let tl = [
            tabs::Tab { label: labels[0], icon: icons::home },
            tabs::Tab { label: labels[1], icon: icons::check },
            tabs::Tab { label: labels[2], icon: icons::download },
        ];
        let search_w = if self.compact { 40.0 } else { (self.w * 0.3).clamp(200.0, 300.0) };
        let room = (self.w - x - search_w - 24.0).max(120.0);
        let tw = if self.compact { room.min(3.0 * 46.0) } else { room.min(380.0) };
        let tr = (x, cy - 17.0, tw, 34.0);
        let shown = tabs::labels_shown(&self.text, tr, &tl, self.compact);
        let fx = &self.fx;
        tabs::paint(cv, &mut self.text, tr, &tl, self.tab, shown, |i| fx.get(Hit::Tab(i as u8)));
        for i in 0..3 {
            self.hits.push((tabs::rect(tr, 3, i), Hit::Tab(i as u8)));
        }
        // The number of updates on the Updates tab.
        if !self.updates.is_empty() {
            let r = tabs::rect(tr, 3, UPDATES);
            let n = self.updates.len().min(99).to_string();
            let bw = self.text.width(&n, 11.0, Weight::Medium) + 10.0;
            let (bx, by) = (r.0 + r.2 - bw - 2.0, r.1 - 4.0);
            fill_rrect(cv, bx, by, bw.max(16.0), 16.0, 8.0, c.accent);
            self.text.draw_center(cv, &n, bx + bw.max(16.0) / 2.0, by + 12.0, 11.0, Weight::Medium, t.color("palette.on_accent"));
        }
        let fg = c.fg;
        if self.compact {
            let (bx, by) = (self.w - 12.0 - 18.0, cy);
            let icon = if self.search_open { icons::close } else { icons::search };
            tool_button(cv, bx, by, 36.0, icon, fg, self.fx.get(Hit::SearchToggle));
            self.hits.push(((bx - 18.0, by - 18.0, 36.0, 36.0), Hit::SearchToggle));
            if self.search_open {
                let r = (12.0, HEADER + 4.0, self.w - 24.0, 34.0);
                fill_rect(cv, 0.0, HEADER, self.w, SEARCH_ROW, t.color("palette.panel"));
                self.paint_search(cv, r);
            }
        } else {
            let r = (self.w - 16.0 - search_w, cy - 17.0, search_w, 34.0);
            self.paint_search(cv, r);
        }
        let bottom = self.body().1;
        fill_rect(cv, 0.0, bottom - 1.0, self.w, 1.0, t.color("control.separator"));
    }

    fn paint_search(&mut self, cv: &mut Canvas, r: R) {
        let p = search_bar(cv, &mut self.text, r, &self.search, i18n::t("store.search"), self.fx.get(Hit::Search), self.fx.get(Hit::SearchClear));
        self.hits.push((r, Hit::Search));
        if let Some(c) = p.clear {
            self.hits.push((c, Hit::SearchClear));
        }
    }

    // ---------- Pages ----------

    /// Paints the page from `y`; returns the bottom of what it painted.
    fn paint_page(&mut self, cv: &mut Canvas, y: f32) -> f32 {
        match self.page() {
            Page::Home => self.paint_home(cv, y),
            Page::InstalledList => self.paint_installed(cv, y),
            Page::UpdatesList => self.paint_updates(cv, y),
            Page::Category(c) => {
                let list = self.index.as_ref().map(|ix| ix.in_category(c as usize)).unwrap_or_default();
                let title = i18n::tn("store.cat", CATEGORIES[c as usize % CATEGORIES.len()].0).to_string();
                self.paint_list_page(cv, y, &title, list)
            }
            Page::Lite => {
                let list = self.index.as_ref().map(|ix| ix.lite()).unwrap_or_default();
                self.paint_list_page(cv, y, i18n::t("store.liteApps").to_string().as_str(), list)
            }
            Page::Search => self.paint_search_page(cv, y),
            Page::App(t) => self.paint_app(cv, y, &t),
        }
    }

    fn title(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, title: &str, meta: &str) -> f32 {
        let c = th();
        self.text.draw_fit(cv, title, x, y + 26.0, 22.0, Weight::Medium, c.fg, w);
        if !meta.is_empty() {
            self.text.draw_fit(cv, meta, x, y + 48.0, 13.0, Weight::Regular, c.muted, w);
            return y + 62.0;
        }
        y + 42.0
    }

    /// A notice card: an icon, a title, a body, and a button.
    #[allow(clippy::too_many_arguments)]
    fn notice(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, glyph: &str, title: &str, body: &str, button: Option<(&str, Hit)>) -> f32 {
        let c = th();
        let mut lines = Vec::new();
        let bw = button.map(|(l, _)| Button::new(l, ButtonKind::Primary).width(&self.text) + 8.0).unwrap_or(0.0);
        let inner = w - 64.0 - if self.compact { 0.0 } else { bw };
        // A line break in `body` starts a new paragraph (wrap keeps it).
        self.text.wrap(body, 13.0, Weight::Regular, inner.max(80.0), &mut lines);
        let mut h = 22.0 + 20.0 + lines.len() as f32 * 18.0 + 16.0;
        if self.compact && button.is_some() {
            h += 44.0;
        }
        let r = (x, y, w, h);
        card::card(cv, r);
        icon::draw(cv, glyph, x + 28.0, y + 28.0, 20.0, if glyph == "ui/warning" { c.warn } else { c.accent });
        self.text.draw_fit(cv, title, x + 50.0, y + 33.0, 14.5, Weight::Medium, c.fg, inner);
        let mut ly = y + 54.0;
        for &(s, e) in &lines {
            if let Some(l) = body.get(s..e) {
                self.text.draw(cv, l, x + 50.0, ly, 13.0, Weight::Regular, c.muted);
            }
            ly += 18.0;
        }
        if let Some((label, hit)) = button {
            let b = if self.compact { (x + 50.0, y + h - 46.0, bw - 8.0, 34.0) } else { (x + w - bw - 8.0, y + (h - 34.0) / 2.0, bw - 8.0, 34.0) };
            let busy = self.busy();
            Button::new(label, ButtonKind::Primary).disabled(busy).paint(cv, &mut self.text, b, self.fx.get(hit));
            if !busy {
                self.hit_body(b, hit);
            }
        }
        y + h + 14.0
    }

    fn notices(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32) -> f32 {
        let root = crate::worker::root();
        let distro = backend::missing_hint(&root);
        if let Some((Kind::User, _, _)) = &self.backend {
            let mut body = match backend_command(distro) {
                Some(cmd) => i18n::tf("store.noBackend.body", &[("command", cmd)]),
                None => i18n::t("store.noBackend.other").to_string(),
            };
            body = format!("{body}\n{}", i18n::t("store.noBackend.home"));
            y = self.notice(cv, x, y, w, "ui/warning", i18n::t("store.noBackend.title"), &body, None);
        }
        if self.index.as_ref().is_some_and(|ix| !ix.has_catalog) {
            let body = match catalog_command(distro) {
                Some(cmd) => i18n::tf("store.noCatalog.body", &[("command", cmd)]),
                None => i18n::t("store.noCatalog.other").to_string(),
            };
            y = self.notice(cv, x, y, w, "ui/info", i18n::t("store.noCatalog.title"), &body, None);
        }
        if self.repo == Some(false) {
            y = self.notice(cv, x, y, w, "ui/shield", i18n::t("store.repo.title"), i18n::t("store.repo.body"), Some((i18n::t("store.repo.add"), Hit::AddRepo)));
        }
        y
    }

    fn paint_home(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x, w) = self.column();
        let mut y = y0 + 16.0;
        y = self.notices(cv, x, y, w);
        let Some(ix) = self.index.clone() else {
            return self.loading(cv, y);
        };
        let m = self.machine;
        let fits = |e: &Entry| m.is_none_or(|m| m.fit(e) != Fit::TooWeak);
        // Today's featured app.
        if let Some(i) = self.hero_entry() {
            let e = ix.entries[i].clone();
            let full = (x, y, w, media::hero_height(w));
            // On a wide window the first screenshot fills the hero's right side.
            let shot = if w >= 720.0 && e.shots > 0 { ix.detail(i).and_then(|d| d.shots.into_iter().next()) } else { None };
            let shot = shot.filter(|s| !self.images.as_ref().is_some_and(|im| im.failed(if s.thumb.is_empty() { &s.url } else { &s.thumb })));
            let (sw, sh) = (((full.3 - 36.0) * 1.6).round().min(w * 0.42), full.3 - 36.0);
            let r = if shot.is_some() {
                fill_rrect(cv, full.0, full.1, full.2, full.3, theme::current().num("style.radius").max(10.0), lite_ui::color::mix(theme::current().color("palette.panel"), theme::current().color("palette.accent"), 0.14));
                (x, y, w - sw - 18.0, full.3)
            } else {
                full
            };
            if let Some(s) = &shot {
                let sr = (x + w - sw - 18.0, y + 18.0, sw, sh);
                let src = if s.thumb.is_empty() { s.url.clone() } else { s.thumb.clone() };
                match self.images.as_mut().and_then(|im| im.get((src, sw as u32, sh as u32, 10))) {
                    Some(pm) => {
                        let (pw, ph) = (pm.width() as f32, pm.height() as f32);
                        lite_ui::canvas::blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), (sr.0 + (sw - pw) / 2.0).round() as i32, (sr.1 + (sh - ph) / 2.0).round() as i32);
                    }
                    None => fill_rrect(cv, sr.0, sr.1, sr.2, sr.3, 10.0, theme::current().color("control.button_secondary")),
                }
            }
            let action = self.action_label(&e.pkgname, &e.launchable);
            let parts = media::hero_parts(&self.text, r, &[action], 1);
            let item = HeroItem { kicker: i18n::t("store.featured").to_string(), kicker_icon: "ui/star", title: e.name.clone(), meta: e.summary.clone() };
            let fx = &self.fx;
            media::hero(cv, &mut self.text, r, &parts, None, "", &item, &[action], 0, |_| fx.get(Hit::HeroAction));
            let a = parts.art;
            self.app_icon(cv, &e, a.0 + a.2 / 2.0, a.1 + a.3 / 2.0, (a.2 * 0.6).round());
            self.hit_body(full, Hit::HeroOpen);
            if let Some(b) = parts.actions.first() {
                if !self.busy() {
                    self.hit_body(*b, Hit::HeroAction);
                }
            }
            y += r.3 + 24.0;
        }
        // Lite's apps first.
        let lite: Vec<usize> = ix.lite();
        if !lite.is_empty() {
            let (cols, cw) = media::grid(w, if self.compact { 120.0 } else { 150.0 }, 14.0);
            y = self.shelf_head(cv, x, y, w, i18n::t("store.liteApps"), Some((i18n::tf("store.seeAllCount", &[("count", &lite.len().to_string())]), Hit::SeeLite)));
            for (k, &i) in lite.iter().take(cols).enumerate() {
                let r = (x + k as f32 * (cw + 14.0), y, cw, CARD_H);
                self.app_card(cv, r, &ix.entries[i], i);
            }
            y += CARD_H + 28.0;
        }
        // Categories.
        let counts = ix.category_counts();
        if counts.iter().any(|&n| n > 0) {
            y = self.shelf_head(cv, x, y, w, i18n::t("store.categories"), None);
            let (cols, cw) = media::grid(w, if self.compact { 150.0 } else { 190.0 }, 10.0);
            let mut k = 0;
            for (c, &n) in counts.iter().enumerate() {
                if n == 0 {
                    continue;
                }
                let r = (x + (k % cols) as f32 * (cw + 10.0), y + (k / cols) as f32 * (CAT_H + 10.0), cw, CAT_H);
                self.category_chip(cv, r, c, n);
                k += 1;
            }
            y += k.div_ceil(cols) as f32 * (CAT_H + 10.0) + 18.0;
        }
        // Picked for you: two rows, apps this machine runs.
        let (cols, cw) = media::grid(w, if self.compact { 120.0 } else { 150.0 }, 14.0);
        let day = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0);
        let hero = self.hero_entry();
        let picks: Vec<usize> = ix.featured(day + 1, cols * 2 + 1, |e| !fits(e) || e.is_lite()).into_iter().filter(|i| Some(*i) != hero).take(cols * 2).collect();
        if !picks.is_empty() {
            y = self.shelf_head(cv, x, y, w, i18n::t("store.pickedForYou"), None);
            for (k, &i) in picks.iter().enumerate() {
                let r = (x + (k % cols) as f32 * (cw + 14.0), y + (k / cols) as f32 * (CARD_H + 14.0), cw, CARD_H);
                self.app_card(cv, r, &ix.entries[i], i);
            }
            y += picks.len().div_ceil(cols) as f32 * (CARD_H + 14.0);
        }
        if ix.entries.is_empty() && self.backend.is_some() {
            y = self.empty_state(cv, y + 24.0, icons::puzzle, i18n::t("store.emptyCatalog"), i18n::t("store.emptyCatalogBody"));
        }
        y
    }

    fn loading(&mut self, cv: &mut Canvas, y: f32) -> f32 {
        let c = th();
        let cx = self.w / 2.0;
        let a = feedback::spinner_angle(self.spin_from.elapsed());
        feedback::spinner(cv, cx, y + 60.0, 22.0, a, c.accent);
        self.text.draw_center(cv, i18n::t("store.loading"), cx, y + 100.0, 13.0, Weight::Regular, c.muted);
        y + 120.0
    }

    fn empty_state(&mut self, cv: &mut Canvas, y: f32, glyph: icons::IconFn, title: &str, body: &str) -> f32 {
        let (x, w) = self.column();
        let mut e = std::mem::take(&mut self.empty);
        let h = e.layout(&self.text, body, w);
        e.paint(cv, &mut self.text, (x, y + 30.0, w, h), glyph, title, body);
        self.empty = e;
        y + 30.0 + h + 20.0
    }

    fn shelf_head(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, title: &str, link: Option<(String, Hit)>) -> f32 {
        let c = th();
        self.text.draw_fit(cv, title, x, y + 22.0, 16.0, Weight::Medium, c.fg, w - 120.0);
        if let Some((label, hit)) = link {
            let lw = self.text.width(&label, 13.0, Weight::Medium);
            let r = (x + w - lw - 12.0, y + 4.0, lw + 12.0, 26.0);
            widgets::highlight(cv, r, 8.0, 0.08, self.fx.get(hit));
            self.text.draw(cv, &label, r.0 + 6.0, y + 22.0, 13.0, Weight::Medium, c.accent);
            self.hit_body(r, hit);
        }
        y + 38.0
    }

    /// An app's icon centered at (cx, cy): Lite's from the icon library, any
    /// other from the catalogue's icon (a file or a URL), else a puzzle piece.
    fn app_icon(&mut self, cv: &mut Canvas, e: &Entry, cx: f32, cy: f32, s: f32) {
        if !cv.visible(cx - s / 2.0, cy - s / 2.0, s, s) {
            return;
        }
        if !e.lite_icon.is_empty() && icon::draw(cv, &e.lite_icon, cx, cy, s, th().fg) {
            return;
        }
        let px = s.round() as u32;
        if let Some(pm) = self.images.as_mut().and_then(|im| im.get((e.icon.clone(), px, px, 0))) {
            let (w, h) = (pm.width() as f32, pm.height() as f32);
            lite_ui::canvas::blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), (cx - w / 2.0).round() as i32, (cy - h / 2.0).round() as i32);
            return;
        }
        let t = theme::current();
        fill_rrect(cv, cx - s / 2.0, cy - s / 2.0, s, s, (s * 0.22).round(), t.color("control.button_secondary"));
        icon::draw(cv, "ui/puzzle", cx, cy, (s * 0.5).round(), th().muted);
    }

    /// What the main button of an app says.
    fn action_label(&self, pkg: &str, launchable: &str) -> &'static str {
        if self.updates.iter().any(|u| u.name == pkg) {
            i18n::t("store.update")
        } else if self.installed.contains_key(pkg) {
            // Installed with nothing to open (a library, a console tool).
            if self.launch_id(pkg, launchable).is_some() { i18n::t("store.open") } else { i18n::t("store.remove") }
        } else {
            i18n::t("store.install")
        }
    }

    fn fit_of(&self, e: &Entry) -> Fit {
        self.machine.map(|m| m.fit(e)).unwrap_or(Fit::Fine)
    }

    /// Why `e` does not run here.
    fn weak_text(&self, e: &Entry) -> &'static str {
        i18n::tn("store.fit", if self.machine.is_some_and(|m| m.needs_gpu(e)) { "gpu" } else { "weak" })
    }

    fn app_card(&mut self, cv: &mut Canvas, r: R, e: &Entry, i: usize) {
        if !cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0) {
            self.hit_body(r, Hit::Entry(i as u32));
            return;
        }
        let c = th();
        card::card(cv, r);
        widgets::highlight(cv, r, 12.0, 0.06, self.fx.get(Hit::Entry(i as u32)));
        self.app_icon(cv, e, r.0 + r.2 / 2.0, r.1 + 46.0, 56.0);
        let name = self.text.fit(&e.name, TEXT, Weight::Medium, r.2 - 16.0);
        self.text.draw_center(cv, &name, r.0 + r.2 / 2.0, r.1 + 100.0, TEXT, Weight::Medium, c.fg);
        let (sub, col) = match (self.fit_of(e), self.installed.contains_key(&e.pkgname)) {
            (_, true) => (i18n::t("store.installedLabel").to_string(), c.accent),
            (Fit::TooWeak, _) => (self.weak_text(e).to_string(), c.warn),
            _ => (e.summary.clone(), c.muted),
        };
        let sub = self.text.fit(&sub, 12.0, Weight::Regular, r.2 - 16.0);
        self.text.draw_center(cv, &sub, r.0 + r.2 / 2.0, r.1 + 122.0, 12.0, Weight::Regular, col);
        self.hit_body(r, Hit::Entry(i as u32));
    }

    fn category_chip(&mut self, cv: &mut Canvas, r: R, c: usize, n: usize) {
        let col = th();
        let hit = Hit::Category(c as u8);
        card::card(cv, r);
        widgets::highlight(cv, r, 10.0, 0.06, self.fx.get(hit));
        icon::draw(cv, CAT_ICONS[c], r.0 + 26.0, r.1 + r.3 / 2.0, 20.0, col.accent);
        let label = i18n::tn("store.cat", CATEGORIES[c].0);
        self.text.draw_fit(cv, label, r.0 + 48.0, r.1 + 24.0, TEXT, Weight::Medium, col.fg, r.2 - 56.0);
        let count = i18n::tp("store.countApps", n as i64, &[]);
        self.text.draw_fit(cv, &count, r.0 + 48.0, r.1 + 41.0, 12.0, Weight::Regular, col.muted, r.2 - 56.0);
        self.hit_body(r, hit);
    }

    /// A row of a list: icon, name, summary, and a button at the right.
    fn app_row(&mut self, cv: &mut Canvas, r: R, e: &Entry, i: usize) {
        let hit = Hit::Entry(i as u32);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            self.hit_body(r, hit);
            return;
        }
        let c = th();
        widgets::highlight(cv, r, 10.0, 0.06, self.fx.get(hit));
        self.app_icon(cv, e, r.0 + 30.0, r.1 + r.3 / 2.0, 44.0);
        let label = self.action_label(&e.pkgname, &e.launchable);
        let kind = if self.installed.contains_key(&e.pkgname) && !self.updates.iter().any(|u| u.name == e.pkgname) { ButtonKind::Secondary } else { ButtonKind::Primary };
        let b = Button::new(label, kind).size(13.0).disabled(self.busy());
        let bw = b.width(&self.text).max(84.0);
        let br = (r.0 + r.2 - bw - 8.0, r.1 + (r.3 - 32.0) / 2.0, bw, 32.0);
        let tw = br.0 - (r.0 + 64.0) - 10.0;
        self.text.draw_fit(cv, &e.name, r.0 + 64.0, r.1 + 29.0, 14.0, Weight::Medium, c.fg, tw);
        let (sub, col) = match self.fit_of(e) {
            Fit::TooWeak => (self.weak_text(e).to_string(), c.warn),
            Fit::Slow => (format!("{} · {}", e.summary, i18n::t("store.fit.slow")), c.muted),
            Fit::Fine => (e.summary.clone(), c.muted),
        };
        self.text.draw_fit(cv, &sub, r.0 + 64.0, r.1 + 49.0, 12.5, Weight::Regular, col, tw);
        b.paint(cv, &mut self.text, br, self.fx.get(Hit::RowAction(i as u32)));
        self.hit_body(r, hit);
        if !self.busy() {
            self.hit_body(br, Hit::RowAction(i as u32));
        }
    }

    fn paint_list_page(&mut self, cv: &mut Canvas, y0: f32, title: &str, list: Vec<usize>) -> f32 {
        let (x, w) = self.column();
        let meta = i18n::tp("store.countApps", list.len() as i64, &[]);
        let mut y = self.title(cv, x, y0 + 8.0, w, title, &meta) + 6.0;
        let Some(ix) = self.index.clone() else { return y };
        let (cols, cw) = media::grid(w, 330.0, 12.0);
        for (k, &i) in list.iter().enumerate() {
            let r = (x + (k % cols) as f32 * (cw + 12.0), y + (k / cols) as f32 * ROW_H, cw, ROW_H);
            self.app_row(cv, r, &ix.entries[i], i);
        }
        y += list.len().div_ceil(cols) as f32 * ROW_H;
        y
    }

    fn paint_search_page(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x, w) = self.column();
        let q = self.search.text().trim().to_string();
        let catalog = self.index.as_ref().is_some_and(|ix| ix.has_catalog);
        let found: Vec<usize> = if catalog || self.found.0 != q { Vec::new() } else { (0..self.found.1.len()).collect() };
        let n = self.results.len() + found.len();
        let meta = i18n::tf("store.searchCount", &[("count", &n.to_string())]);
        let mut y = self.title(cv, x, y0 + 8.0, w, i18n::t("store.results"), &meta) + 6.0;
        if n == 0 {
            return self.empty_state(cv, y, icons::search, i18n::t("store.noMatch"), i18n::t("store.noMatchBody"));
        }
        let (cols, cw) = media::grid(w, 330.0, 12.0);
        let results = self.results.clone();
        if let Some(ix) = self.index.clone() {
            for (k, &i) in results.iter().enumerate() {
                let r = (x + (k % cols) as f32 * (cw + 12.0), y + (k / cols) as f32 * ROW_H, cw, ROW_H);
                self.app_row(cv, r, &ix.entries[i], i);
            }
        }
        y += results.len().div_ceil(cols) as f32 * ROW_H;
        // Packages without catalogue data (the package service's search).
        let c = th();
        for (k, &i) in found.iter().enumerate() {
            let r = (x + (k % cols) as f32 * (cw + 12.0), y + (k / cols) as f32 * ROW_H, cw, ROW_H);
            let p = self.found.1[i].clone();
            let hit = Hit::Pkg(i as u32);
            widgets::highlight(cv, r, 10.0, 0.06, self.fx.get(hit));
            fill_rrect(cv, r.0 + 8.0, r.1 + 12.0, 44.0, 44.0, 10.0, theme::current().color("control.button_secondary"));
            icon::draw(cv, "ui/puzzle", r.0 + 30.0, r.1 + 34.0, 22.0, c.muted);
            let label = if !(p.installed || self.installed.contains_key(&p.name)) {
                i18n::t("store.install")
            } else if self.launch_id(&p.name, "").is_some() {
                i18n::t("store.open")
            } else {
                i18n::t("store.remove")
            };
            let b = Button::new(label, ButtonKind::Secondary).size(13.0).disabled(self.busy());
            let bw = b.width(&self.text).max(84.0);
            let br = (r.0 + r.2 - bw - 8.0, r.1 + (r.3 - 32.0) / 2.0, bw, 32.0);
            let tw = br.0 - (r.0 + 64.0) - 10.0;
            self.text.draw_fit(cv, &p.name, r.0 + 64.0, r.1 + 29.0, 14.0, Weight::Medium, c.fg, tw);
            self.text.draw_fit(cv, &p.summary, r.0 + 64.0, r.1 + 49.0, 12.5, Weight::Regular, c.muted, tw);
            b.paint(cv, &mut self.text, br, self.fx.get(Hit::PkgAction(i as u32)));
            self.hit_body(r, hit);
            if !self.busy() {
                self.hit_body(br, Hit::PkgAction(i as u32));
            }
        }
        y += found.len().div_ceil(cols) as f32 * ROW_H;
        y
    }

    fn paint_installed(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x, w) = self.column();
        let Some(ix) = self.index.clone() else { return self.loading(cv, y0 + 16.0) };
        // Apps of the catalogue that are installed, Lite's first.
        let mut list: Vec<usize> = (0..ix.entries.len()).filter(|&i| self.installed.contains_key(&ix.entries[i].pkgname)).collect();
        list.sort_by_key(|&i| (!ix.entries[i].is_lite(), ix.entries[i].name.to_lowercase()));
        let mut meta = i18n::tp("store.countApps", list.len() as i64, &[]);
        if let Some((_, d, _)) = &self.backend {
            meta = format!("{meta} · {d}");
        }
        let y = self.title(cv, x, y0 + 8.0, w, i18n::t("store.tabInstalled"), &meta) + 6.0;
        if list.is_empty() {
            return self.empty_state(cv, y, icons::check, i18n::t("store.installedEmpty"), i18n::t("store.installedEmptyBody"));
        }
        let (cols, cw) = media::grid(w, 330.0, 12.0);
        for (k, &i) in list.iter().enumerate() {
            let r = (x + (k % cols) as f32 * (cw + 12.0), y + (k / cols) as f32 * ROW_H, cw, ROW_H);
            self.app_row(cv, r, &ix.entries[i], i);
        }
        y + list.len().div_ceil(cols) as f32 * ROW_H
    }

    fn paint_updates(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x, w) = self.column();
        let c = th();
        let n = self.updates.len();
        let meta = if n == 0 { String::new() } else { i18n::tp("store.updatesCount", n as i64, &[]) };
        let mut y = self.title(cv, x, y0 + 8.0, w, i18n::t("store.tabUpdates"), &meta);
        // Check for updates, and Update all.
        let busy = self.busy();
        let check = Button::new(i18n::t("store.checkUpdates"), ButtonKind::Secondary).icon(icons::refresh).size(13.0).disabled(busy);
        let cw = check.width(&self.text);
        let mut bx = x + w - cw;
        let by = y0 + 16.0;
        if n > 0 {
            let all = Button::new(i18n::t("store.updateAll"), ButtonKind::Primary).icon(icons::download).size(13.0).disabled(busy);
            let aw = all.width(&self.text);
            let ar = (x + w - aw, by, aw, 34.0);
            all.paint(cv, &mut self.text, ar, self.fx.get(Hit::UpdateAll));
            if !busy {
                self.hit_body(ar, Hit::UpdateAll);
            }
            bx = ar.0 - 8.0 - cw;
        }
        if !self.compact || n == 0 {
            let cr = (bx, by, cw, 34.0);
            check.paint(cv, &mut self.text, cr, self.fx.get(Hit::CheckUpdates));
            if !busy {
                self.hit_body(cr, Hit::CheckUpdates);
            }
        }
        y += 8.0;
        if let Some(op) = self.op.as_ref().filter(|o| matches!(o.kind, OpKind::Update | OpKind::Refresh)) {
            let label = self.stage_label(op.kind, &op.progress.stage);
            let frac = op.progress.percent.map(|p| p as f32 / 100.0);
            y = self.progress_block(cv, x, y, w, &label, frac, op.progress.can_cancel && !op.cancelling) + 8.0;
        }
        if n == 0 {
            return self.empty_state(cv, y, icons::check, i18n::t("store.upToDate"), i18n::t("store.upToDateBody"));
        }
        let ix = self.index.clone();
        let ups = self.updates.clone();
        for (k, u) in ups.iter().enumerate() {
            let r = (x, y, w, ROW_H);
            let e = ix.as_ref().and_then(|ix| ix.by_pkg(&u.name).map(|i| (i, ix.entries[i].clone())));
            match &e {
                Some((i, e)) => {
                    self.app_icon(cv, e, r.0 + 30.0, r.1 + r.3 / 2.0, 44.0);
                    self.hit_body((r.0, r.1, r.2 - 120.0, r.3), Hit::Entry(*i as u32));
                }
                None => {
                    fill_rrect(cv, r.0 + 8.0, r.1 + 12.0, 44.0, 44.0, 10.0, theme::current().color("control.button_secondary"));
                    icon::draw(cv, "ui/puzzle", r.0 + 30.0, r.1 + 34.0, 22.0, c.muted);
                }
            }
            let name = e.as_ref().map(|(_, e)| e.name.clone()).unwrap_or_else(|| u.name.clone());
            let b = Button::new(i18n::t("store.update"), ButtonKind::Secondary).size(13.0).disabled(busy);
            let bw = b.width(&self.text).max(84.0);
            let br = (r.0 + r.2 - bw - 8.0, r.1 + (r.3 - 32.0) / 2.0, bw, 32.0);
            let tw = br.0 - (r.0 + 64.0) - 10.0;
            self.text.draw_fit(cv, &name, r.0 + 64.0, r.1 + 29.0, 14.0, Weight::Medium, c.fg, tw);
            let mut sub = if u.from.is_empty() { u.to.clone() } else { format!("{} → {}", u.from, u.to) };
            if u.size > 0 {
                sub = format!("{sub} · {}", human_size(u.size));
            }
            self.text.draw_fit(cv, &sub, r.0 + 64.0, r.1 + 49.0, 12.5, Weight::Regular, c.muted, tw);
            b.paint(cv, &mut self.text, br, self.fx.get(Hit::UpdateOne(k as u32)));
            if !busy {
                self.hit_body(br, Hit::UpdateOne(k as u32));
            }
            y += ROW_H;
        }
        y
    }

    fn stage_label(&self, kind: OpKind, stage: &Stage) -> String {
        let key = match (kind, stage) {
            (_, Stage::Authorizing) => "authorizing",
            (_, Stage::Downloading) => "downloading",
            (OpKind::Remove, _) => "removing",
            (OpKind::Update, _) => "updating",
            (OpKind::Refresh, _) => "refreshing",
            (_, Stage::Starting | Stage::Waiting | Stage::Resolving) => "starting",
            (_, Stage::Finishing) => "finishing",
            _ => "installing",
        };
        i18n::tn("store.stage", key).to_string()
    }

    /// A progress bar with its label and Cancel; returns the bottom.
    #[allow(clippy::too_many_arguments)]
    fn progress_block(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, label: &str, frac: Option<f32>, can_cancel: bool) -> f32 {
        let c = th();
        let cancel = Button::new(i18n::t("store.cancel"), ButtonKind::Secondary).size(13.0).disabled(!can_cancel);
        let cw = cancel.width(&self.text).max(84.0);
        let bar_w = (w - cw - 16.0).max(60.0);
        let text = match frac {
            Some(f) => format!("{label} {}%", (f * 100.0).round() as u32),
            None => label.to_string(),
        };
        self.text.draw_fit(cv, &text, x, y + 16.0, 13.0, Weight::Medium, c.fg, bar_w);
        match frac {
            Some(f) => feedback::progress(cv, (x, y + 26.0, bar_w, 6.0), f, false),
            None => {
                // Unknown: a spinner beside the label, an empty bar.
                feedback::progress(cv, (x, y + 26.0, bar_w, 6.0), 0.0, true);
                let tw = self.text.width(&text, 13.0, Weight::Medium);
                feedback::spinner(cv, x + tw + 14.0, y + 11.0, 12.0, feedback::spinner_angle(self.spin_from.elapsed()), c.accent);
            }
        }
        let cr = (x + w - cw, y + 4.0, cw, 32.0);
        cancel.paint(cv, &mut self.text, cr, self.fx.get(Hit::Cancel));
        self.hits.push((cr, Hit::Cancel));
        y + 44.0
    }

    // ---------- The app page ----------

    fn paint_app(&mut self, cv: &mut Canvas, y0: f32, t: &Target) -> f32 {
        let (x, w) = self.column();
        let c = th();
        let ix = self.index.clone();
        let entry: Option<Entry> = match t {
            Target::Entry(i) => ix.as_ref().map(|ix| ix.entries[*i].clone()),
            Target::Pkg(_) => None,
        };
        let detail = match t {
            Target::Entry(i) => ix.as_ref().and_then(|ix| ix.detail(*i)),
            Target::Pkg(_) => None,
        };
        let (pkg, launchable) = self.target_pkg(t);
        let pk = self.details.get(&pkg).cloned().flatten();
        let name = entry.as_ref().map(|e| e.name.clone()).unwrap_or_else(|| pkg.clone());
        let summary = entry.as_ref().map(|e| e.summary.clone()).or_else(|| pk.as_ref().map(|p| p.summary.clone())).unwrap_or_default();
        let developer = detail.as_ref().map(|d| d.developer.clone()).unwrap_or_default();
        let installed = self.installed.get(&pkg).cloned();
        let update = self.updates.iter().find(|u| u.name == pkg).cloned();
        let fit = entry.as_ref().map(|e| self.fit_of(e)).unwrap_or(Fit::Fine);
        let mut y = y0 + 20.0;
        // Head: icon, name, summary, developer, buttons.
        let icon_s = if self.compact { 64.0 } else { 96.0 };
        match &entry {
            Some(e) => self.app_icon(cv, e, x + icon_s / 2.0, y + icon_s / 2.0, icon_s),
            None => {
                fill_rrect(cv, x, y, icon_s, icon_s, 18.0, theme::current().color("control.button_secondary"));
                icon::draw(cv, "ui/puzzle", x + icon_s / 2.0, y + icon_s / 2.0, icon_s * 0.45, c.muted);
            }
        }
        let tx = x + icon_s + 20.0;
        let tw = w - icon_s - 20.0;
        let big = if self.compact { 20.0 } else { 26.0 };
        self.text.draw_fit(cv, &name, tx, y + big + 4.0, big, Weight::Medium, c.fg, tw);
        let mut ty = y + big + 26.0;
        if !summary.is_empty() {
            self.text.draw_fit(cv, &summary, tx, ty, 14.0, Weight::Regular, c.muted, tw);
            ty += 20.0;
        }
        if !developer.is_empty() {
            self.text.draw_fit(cv, &developer, tx, ty, 12.5, Weight::Regular, c.muted, tw);
            ty += 18.0;
        }
        match fit {
            Fit::TooWeak => {
                icon::draw(cv, "ui/warning", tx + 8.0, ty - 4.0, 14.0, c.warn);
                let why = entry.as_ref().map(|e| self.weak_text(e)).unwrap_or_default();
                self.text.draw_fit(cv, why, tx + 22.0, ty, 12.5, Weight::Medium, c.warn, tw - 22.0);
                ty += 18.0;
            }
            Fit::Slow => {
                icon::draw(cv, "ui/info", tx + 8.0, ty - 4.0, 14.0, c.muted);
                self.text.draw_fit(cv, i18n::t("store.fit.slow"), tx + 22.0, ty, 12.5, Weight::Regular, c.muted, tw - 22.0);
                ty += 18.0;
            }
            Fit::Fine => {}
        }
        y = (y + icon_s).max(ty) + 16.0;
        // The operation on this app, or its buttons.
        let mine = self.op.as_ref().is_some_and(|o| o.names.contains(&pkg) || (o.kind == OpKind::Update && o.names.is_empty() && update.is_some()));
        if mine {
            let op = self.op.as_ref().expect("op");
            let label = self.stage_label(op.kind, &op.progress.stage);
            let frac = op.progress.percent.map(|p| p as f32 / 100.0);
            let can = op.progress.can_cancel && !op.cancelling;
            y = self.progress_block(cv, x, y, w.min(560.0), &label, frac, can) + 10.0;
        } else {
            let busy = self.busy();
            let mut bx = x;
            let mut buttons: Vec<(Button, Hit)> = Vec::new();
            match (&installed, &update) {
                (Some(_), Some(u)) => {
                    let _ = u;
                    buttons.push((Button::new(i18n::t("store.update"), ButtonKind::Primary).icon(icons::download), Hit::Update));
                }
                (Some(_), None) => {}
                (None, _) => buttons.push((Button::new(i18n::t("store.install"), ButtonKind::Primary).icon(icons::download), Hit::Install)),
            }
            let launch = installed.as_ref().and_then(|_| self.launch_id(&pkg, &launchable));
            if launch.is_some() {
                let kind = if update.is_some() { ButtonKind::Secondary } else { ButtonKind::Primary };
                buttons.push((Button::new(i18n::t("store.open"), kind).icon(icons::play), Hit::Open));
            }
            if installed.is_some() {
                buttons.push((Button::new(i18n::t("store.remove"), ButtonKind::Secondary).icon(icons::trash), Hit::Remove));
            }
            for (b, hit) in buttons {
                let disabled = busy && hit != Hit::Open;
                let b = b.disabled(disabled);
                let bw = b.width(&self.text).max(110.0);
                let r = (bx, y, bw, 36.0);
                b.paint(cv, &mut self.text, r, self.fx.get(hit));
                if !disabled {
                    self.hit_body(r, hit);
                }
                bx += bw + 10.0;
            }
            // Keep in the dock: a switch, once the app has a launcher entry.
            if let Some(id) = launch {
                let on = self.pinned.contains(&id);
                let label = i18n::t("store.keepInDock");
                let lw = self.text.width(label, 13.0, Weight::Regular);
                let (rx, rw) = if self.compact || bx + lw + 70.0 > x + w { (x, lw + 64.0) } else { (x + w - lw - 64.0, lw + 64.0) };
                let ry = if self.compact || bx + lw + 70.0 > x + w { y + 46.0 } else { y };
                let r = (rx, ry, rw, 36.0);
                widgets::highlight(cv, r, 10.0, 0.06, self.fx.get(Hit::Pin));
                widgets::switch(cv, r.0 + 8.0, r.1 + 8.0, if on { 1.0 } else { 0.0 });
                self.text.draw(cv, label, r.0 + 54.0, r.1 + 23.0, 13.0, Weight::Regular, c.fg);
                self.hit_body(r, Hit::Pin);
                if ry > y {
                    y += 46.0;
                }
            }
            y += 52.0;
        }
        // Screenshots.
        if let (Some(d), Some(Target::Entry(i))) = (&detail, Some(t)) {
            if !d.shots.is_empty() {
                y = self.shelf_head(cv, x, y, w, i18n::t("store.screenshots"), None);
                let sh = if self.compact { 150.0 } else { 220.0 };
                let mut sx = x;
                for (k, s) in d.shots.iter().enumerate() {
                    let ratio = if s.w > 0 && s.h > 0 { s.w as f32 / s.h as f32 } else { 16.0 / 9.0 };
                    let sw = (sh * ratio).round().min(w);
                    if sx + sw > x + w + 1.0 && k > 0 {
                        break;
                    }
                    let r = (sx, y, sw, sh);
                    let src = if s.thumb.is_empty() { s.url.clone() } else { s.thumb.clone() };
                    let got = self.images.as_mut().and_then(|im| im.get((src, sw as u32, sh as u32, 10)));
                    match got {
                        Some(pm) => {
                            let (pw, ph) = (pm.width() as f32, pm.height() as f32);
                            lite_ui::canvas::blend_pixmap_px(cv, pm.as_ref().as_ref(), 0, 0, pm.width(), pm.height(), (r.0 + (sw - pw) / 2.0).round() as i32, (r.1 + (sh - ph) / 2.0).round() as i32);
                        }
                        None => {
                            fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, theme::current().color("control.button_secondary"));
                            icon::draw(cv, "ui/image", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 28.0, c.muted);
                        }
                    }
                    widgets::highlight(cv, r, 10.0, 0.08, self.fx.get(Hit::Shot(k as u8)));
                    self.hit_body(r, Hit::Shot(k as u8));
                    let _ = i;
                    sx += sw + 12.0;
                }
                y += sh + 24.0;
            }
        }
        // The description.
        let description = detail.as_ref().map(|d| d.description.clone()).filter(|d| !d.is_empty()).or_else(|| pk.as_ref().map(|p| p.description.clone())).unwrap_or_default();
        if !description.is_empty() {
            y = self.paragraphs(cv, x, y, w.min(760.0), &description) + 12.0;
        }
        // What's new.
        if let Some(r) = detail.as_ref().and_then(|d| d.releases.first().cloned()) {
            if !r.notes.is_empty() {
                y = self.shelf_head(cv, x, y, w, &i18n::tf("store.whatsNew", &[("version", &r.version)]), None);
                y = self.paragraphs(cv, x, y - 8.0, w.min(760.0), &r.notes) + 12.0;
            }
        }
        // Facts.
        y = self.shelf_head(cv, x, y, w, i18n::t("store.about"), None);
        let mut facts: Vec<(&str, String)> = Vec::new();
        let version = pk.as_ref().map(|p| p.version.clone()).filter(|v| !v.is_empty()).or_else(|| entry.as_ref().map(|e| e.version.clone())).unwrap_or_default();
        if !version.is_empty() {
            facts.push(("store.infoVersion", version));
        }
        if let Some(v) = &installed {
            if !v.is_empty() {
                facts.push(("store.infoInstalled", v.clone()));
            }
        }
        if let Some(p) = &pk {
            if p.size > 0 {
                facts.push(("store.infoDownload", human_size(p.size)));
            }
            if p.installed_size > 0 {
                facts.push(("store.infoSize", human_size(p.installed_size)));
            }
        }
        let license = detail.as_ref().map(|d| d.license.clone()).filter(|l| !l.is_empty()).or_else(|| pk.as_ref().map(|p| p.license.clone())).unwrap_or_default();
        if !license.is_empty() {
            facts.push(("store.infoLicense", license));
        }
        if let Some(e) = &entry {
            let cats: Vec<&str> = CATEGORIES.iter().enumerate().filter(|(k, _)| e.cats & (1 << k) != 0).map(|(_, (id, _))| i18n::tn("store.cat", id)).collect();
            if !cats.is_empty() {
                facts.push(("store.infoCategory", cats.join(", ")));
            }
        }
        facts.push(("store.infoPackage", pkg.clone()));
        if let Some((_, d, _)) = &self.backend {
            facts.push(("store.infoSource", d.clone()));
        }
        let (cols, cw) = media::grid(w, 220.0, 16.0);
        for (k, (label, value)) in facts.iter().enumerate() {
            let fx = x + (k % cols) as f32 * (cw + 16.0);
            let fy = y + (k / cols) as f32 * 48.0;
            self.text.draw_fit(cv, i18n::t(label), fx, fy + 14.0, 12.0, Weight::Regular, c.muted, cw);
            self.text.draw_fit(cv, value, fx, fy + 34.0, 13.5, Weight::Medium, c.fg, cw);
        }
        y += facts.len().div_ceil(cols) as f32 * 48.0 + 8.0;
        let homepage = detail.as_ref().map(|d| d.homepage.clone()).filter(|h| !h.is_empty()).or_else(|| pk.as_ref().map(|p| p.url.clone())).unwrap_or_default();
        if homepage.starts_with("http") {
            let b = Button::new(i18n::t("store.website"), ButtonKind::Ghost).icon(icons::link).size(13.0);
            let bw = b.width(&self.text);
            let r = (x - 6.0, y, bw, 32.0);
            b.paint(cv, &mut self.text, r, self.fx.get(Hit::Website));
            self.hit_body(r, Hit::Website);
            y += 40.0;
        }
        y
    }

    /// Plain text with blank lines between paragraphs and "• " items.
    fn paragraphs(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32, s: &str) -> f32 {
        let c = th();
        let mut lines = std::mem::take(&mut self.desc_lines);
        for para in s.split("\n\n") {
            for item in para.split('\n') {
                let (indent, body) = match item.strip_prefix("• ") {
                    Some(b) => (18.0, b),
                    None => (0.0, item),
                };
                self.text.wrap(body, 14.0, Weight::Regular, w - indent, &mut lines);
                if indent > 0.0 {
                    self.text.draw(cv, "•", x + 4.0, y + 15.0, 14.0, Weight::Regular, c.muted);
                }
                for &(a, b) in &lines {
                    if let Some(l) = body.get(a..b) {
                        self.text.draw(cv, l, x + indent, y + 15.0, 14.0, Weight::Regular, c.fg);
                    }
                    y += 21.0;
                }
            }
            y += 10.0;
        }
        self.desc_lines = lines;
        y
    }

    // ---------- The screenshot viewer ----------

    fn paint_viewer(&mut self, cv: &mut Canvas, i: usize, k: usize) {
        let Some(d) = self.index.as_ref().and_then(|ix| ix.detail(i)) else { return };
        let Some(s) = d.shots.get(k) else { return };
        overlay::veil(cv, (0.0, 0.0, self.w, self.h));
        fill_rect(cv, 0.0, 0.0, self.w, self.h, fade(Color::BLACK, 0.55));
        let pad = if self.compact { 12.0 } else { 56.0 };
        let (bw, bh) = (self.w - 2.0 * pad, self.h - 2.0 * pad - 30.0);
        // The full picture, at most 640 px wide on disk: drawn scaled.
        let got = self.images.as_mut().and_then(|im| im.get((s.url.clone(), 640, 640, 0)));
        let white = Color::WHITE;
        match got {
            Some(pm) => {
                let (pw, ph) = (pm.width() as f32, pm.height() as f32);
                let kf = (bw / pw).min(bh / ph);
                let dest = ((self.w - pw * kf) / 2.0, pad + (bh - ph * kf) / 2.0, pw * kf, ph * kf);
                imageview::paint_scaled(cv, pm.as_ref().as_ref(), dest, (0.0, 0.0, self.w, self.h), imageview::Quality::Best);
            }
            None => {
                let a = feedback::spinner_angle(self.spin_from.elapsed());
                feedback::spinner(cv, self.w / 2.0, self.h / 2.0, 22.0, a, white);
            }
        }
        if !s.caption.is_empty() {
            let cap = self.text.fit(&s.caption, 13.0, Weight::Regular, self.w - 40.0);
            self.text.draw_center(cv, &cap, self.w / 2.0, self.h - pad / 2.0 - 4.0, 13.0, Weight::Regular, white);
        }
        tool_button(cv, self.w - 28.0, 28.0, 36.0, icons::close, white, self.fx.get(Hit::ViewerClose));
        self.hits.push(((self.w - 46.0, 10.0, 36.0, 36.0), Hit::ViewerClose));
        if d.shots.len() > 1 {
            tool_button(cv, 28.0, self.h / 2.0, 40.0, icons::chevron_left, white, self.fx.get(Hit::ViewerPrev));
            tool_button(cv, self.w - 28.0, self.h / 2.0, 40.0, icons::chevron_right, white, self.fx.get(Hit::ViewerNext));
            self.hits.push(((8.0, self.h / 2.0 - 20.0, 40.0, 40.0), Hit::ViewerPrev));
            self.hits.push(((self.w - 48.0, self.h / 2.0 - 20.0, 40.0, 40.0), Hit::ViewerNext));
        }
        // The rest of the window does not answer while the viewer shows.
        let keep: Vec<(R, Hit)> = self.hits.iter().filter(|(_, h)| matches!(h, Hit::ViewerClose | Hit::ViewerPrev | Hit::ViewerNext)).cloned().collect();
        self.hits = keep;
    }
}
