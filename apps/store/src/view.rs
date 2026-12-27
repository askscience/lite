//! Painting: the top (its pages, the search), the pages (home with today's app as its
//! head, lists, the app page with its screenshot as its head), the screenshot viewer, the
//! confirmation and the toast. Hits are
//! recorded while painting, in window coordinates.

use lite_store_core::backend::{self, Kind, Stage};
use lite_store_core::index::{Entry, CATEGORIES};
use lite_store_core::tiers::Fit;
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::field::search_bar;
use lite_ui::compact::Action;
use lite_ui::head::{self, Content, HeadAction};
use lite_ui::media;
use lite_ui::tiny_skia::{Color, Pixmap, PixmapPaint};
use lite_ui::tint::Tint;
use lite_ui::top::{self, Fill, Mini};
use lite_ui::{data, feedback, i18n, icon, icons, imageview, overlay, parts, theme, widgets, Weight, R};

use crate::worker::OpKind;
use crate::{human_size, Hit, Page, Store, Target, UPDATES};

const ROW_H: f32 = 64.0;
const CARD_H: f32 = 150.0;
/// The least width of a row in a list, and the space between two.
const LIST_MIN: f32 = 330.0;
const LIST_GAP: f32 = 26.0;
/// The head of the featured app, of an app's page, and of the updates.
const HERO_H: f32 = 380.0;
const APP_H: f32 = 340.0;
const PLAIN_H: f32 = 190.0;
/// The icon over the texts of a head.
pub const HEAD_ICON: u32 = 72;
/// The app's own tint, where there is no picture.
pub const OWN: Tint = Tint::new(265.0, 0.05);
/// The facts stand beside the description from this width on.
const TWO_COLUMNS: f32 = 860.0;

pub type Pages<'a> = [(Hit, &'a str, &'a str); 3];

/// The strip of the top.
pub fn pages<'a>(names: &'a [&'static str; 3]) -> Pages<'a> {
    let icons = ["ui/home", "ui/check", "ui/download"];
    std::array::from_fn(|i| (Hit::Tab(i as u8), names[i], icons[i]))
}

/// The glyph of each catalogue category (index::CATEGORIES order).
pub const CAT_ICONS: [&str; 10] = ["ui/video", "ui/keyboard", "ui/book", "ui/trophy", "ui/brush", "ui/globe", "ui/doc", "ui/scientific", "ui/settings", "ui/calculator"];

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
        "apt" => "sudo apt install appstream apt-config-icons apt-config-icons-large",
        "dnf" => "sudo dnf install appstream-data",
        "zypper" => "sudo zypper refresh",
        "pacman" => "sudo pacman -S archlinux-appstream-data",
        "apk" => "doas apk add alpine-appstream-downloader && doas alpine-appstream-downloader",
        _ => return None,
    })
}

/// The stand-in for an app with no icon: a bare glyph, no box.
fn no_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32) {
    icon::draw(cv, "ui/puzzle", cx, cy, (s * 0.8).round(), theme::current().color("palette.muted"));
}

impl Store {
    /// The content's column.
    fn column(&self) -> (f32, f32) {
        let pad = parts::page_pad(self.w);
        (pad, (self.w - 2.0 * pad).max(1.0))
    }

    pub fn page_names(&self) -> [&'static str; 3] {
        [i18n::t("store.tabExplore"), i18n::t("store.tabInstalled"), i18n::t("store.tabUpdates")]
    }

    /// What the top of the window has now.
    pub fn fill<'a>(&self, pages: &'a Pages<'a>) -> Fill<'a, Hit> {
        let mut actions = Vec::new();
        if self.takes_tags() {
            actions.push(Action::named(Hit::Tags, "ui/filter", i18n::t("store.categories")).active(self.tags.is_open()));
        }
        if self.tab != UPDATES {
            actions.push(Action::named(Hit::CheckUpdates, "ui/refresh", i18n::t("store.checkUpdates")).disabled(self.busy()).in_menu());
        }
        Fill {
            pages,
            page: self.tab,
            back: (!self.stacks[self.tab].is_empty()).then(|| (Hit::Back, i18n::t("store.back"))),
            search: Some((Hit::Search, i18n::t("store.search"))),
            searching: self.searching(),
            actions,
            ..Fill::default()
        }
    }

    /// What is open, for the bar of a scrolled page.
    fn page_name(&self) -> String {
        match self.page() {
            Page::Home => self.about.entry.and_then(|i| self.index.as_ref().map(|ix| ix.entries[i].name.clone())).unwrap_or_default(),
            Page::InstalledList => i18n::t("store.tabInstalled").to_string(),
            Page::UpdatesList => i18n::t("store.tabUpdates").to_string(),
            Page::Category(c) => i18n::tn("store.cat", CATEGORIES[c as usize % CATEGORIES.len()].0).to_string(),
            Page::Lite => i18n::t("store.liteApps").to_string(),
            Page::Search => i18n::t("store.results").to_string(),
            Page::App(t) => self.display_name(&t),
        }
    }

    /// A hit inside the scrolled body (clipped to it).
    fn hit_body(&mut self, r: R, h: Hit) {
        let b = self.body();
        // Under the bar of a scrolled page there is nothing to press.
        let top = r.1.max(if self.barred { top::H } else { b.1 });
        let bottom = (r.1 + r.3).min(b.1 + b.3);
        if bottom > top {
            self.hits.push(((r.0, top, r.2, bottom - top), h));
        }
    }

    pub fn paint_all(&mut self, cv: &mut Canvas) {
        let t = theme::current();
        lite_ui::glass::fill_window(cv, t.color("palette.panel"));
        self.hits.clear();
        self.look_up();
        self.barred = top::scrolled(self.scroll.offset());
        let body = self.body();
        let off = self.scroll.offset();
        let mut content = 0.0;
        // Over Explore's pages, a line with the pinned categories (see `tags_row`); the page
        // says which one is open.
        let active = self.active_tags().into_iter().filter(|t| self.tags.pins.has(&t.id)).collect();
        self.tags.set_active(active);
        self.tags.place(&self.text, (0.0, 0.0, 0.0, 0.0));
        self.tags.view = if self.barred { (0.0, top::H, self.w, (self.h - top::H).max(0.0)) } else { body };
        self.scroll.pane(cv, body);
        clipped(cv, body, |cv| {
            if !matches!(self.page(), Page::Home | Page::App(_) | Page::UpdatesList) {
                head::tone_down(cv, (0.0, -off, self.w, 280.0));
            }
            content = self.paint_page(cv, -off) + off;
        });
        self.scroll.layout(content + if self.compact { 24.0 } else { 30.0 }, body.3);
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, (0.0, top::H, self.w, (self.h - top::H).max(0.0)));
        }
        self.paint_top(cv);
        self.tags.paint_menu(cv, &mut self.text);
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

    // ---------- The top ----------

    fn paint_top(&mut self, cv: &mut Canvas) {
        let names = self.page_names();
        let pages = pages(&names);
        let mut top = std::mem::take(&mut self.top);
        let fill = self.fill(&pages);
        top.layout(&self.text, self.w, &fill);
        self.hits.extend(top.hits().map(|(r, k)| (r, k.unwrap_or(Hit::More))));
        let bar = self.barred;
        let title = if bar { self.page_name() } else { String::new() };
        let icon = self.about.entry.filter(|_| bar).and_then(|i| self.index.as_ref().map(|ix| ix.entries[i].icon.clone()));
        let side = (top::MINI_PX * cv.scale()).round() as u32;
        let picture = icon.and_then(|src| self.images.as_mut().and_then(|im| im.get((src, side, side, 0))));
        let mini = (!title.is_empty()).then_some(Mini { picture: picture.as_deref(), title: &title });
        let fx = &self.fx;
        top.paint(cv, &mut self.text, &fill, mini, bar, |h| fx.get(h), fx.get(Hit::More));
        // The number of updates, on their page of the strip.
        if let (Some(r), false) = (top.rect_of(Hit::Tab(UPDATES as u8)), self.updates.is_empty()) {
            let t = theme::current();
            let n = self.updates.len().min(99).to_string();
            let bw = (self.text.width(&n, 11.0, Weight::Bold) + 9.0).max(16.0);
            let (bx, by) = ((r.0 + r.2 - bw + 4.0).round(), (r.1 - 5.0).round());
            fill_rrect(cv, bx, by, bw, 16.0, 8.0, t.color("palette.accent"));
            self.text.draw_center(cv, &n, bx + bw / 2.0, by + 12.0, 11.0, Weight::Bold, t.color("palette.on_accent"));
        }
        if let Some(r) = top.field {
            let hint = if r.2 < 90.0 { "" } else { i18n::t("store.search") };
            let p = search_bar(cv, &mut self.text, r, &self.search, hint, self.fx.get(Hit::Search), self.fx.get(Hit::SearchClear));
            self.hits.push((r, Hit::Search));
            if let Some(c) = p.clear {
                self.hits.push((c, Hit::SearchClear));
            }
        }
        if top.bar.menu_open() {
            top.paint_menu(cv, &mut self.text, &fill, |_| 0.0);
        }
        self.top = top;
    }

    /// The pinned categories, in a line at `y`; returns where the page goes on.
    fn tags_row(&mut self, cv: &mut Canvas, y: f32) -> f32 {
        let row = if self.takes_tags() { self.tags.row_h() } else { 0.0 };
        if row <= 0.0 {
            return y;
        }
        let (x, w) = self.column();
        self.tags.place(&self.text, (x, y, w, row));
        self.tags.paint_row(cv, &mut self.text);
        y + row + 4.0
    }

    /// The head of a page about an app, from `y`: its screenshot melting into the page, or
    /// the page's tone, and its icon over the texts. Returns its bottom.
    fn app_head(&mut self, cv: &mut Canvas, y: f32, entry: Option<&Entry>, c: &Content, hits: &[Hit]) -> f32 {
        let mut head = std::mem::take(&mut self.head);
        head.layout(&self.text, self.w, c);
        let shot = self.shot().filter(|_| c.kind != head::Kind::Plain).cloned();
        let made = match (&mut self.backs, shot) {
            (Some(b), Some((src, small))) => {
                let spec = head.spec(cv.scale());
                b.head(0, &src.clone(), &spec, || Box::new(move || crate::images::whole(&src, &small, spec.picture())))
            }
            _ => None,
        };
        let fx = &self.fx;
        head.paint(cv, &mut self.text, y, made.as_deref(), |i| hits.get(i).map_or(0.0, |h| fx.get(*h)));
        let s = HEAD_ICON as f32;
        let at = head.texts() - s - 14.0;
        if at >= top::H {
            let cx = head.text.0 + s / 2.0;
            match entry {
                // Only its own: no stand-in at this size.
                Some(e) => _ = self.own_icon(cv, e, cx, y + at + s / 2.0, s),
                None => {}
            }
        }
        for (r, h) in head.actions.iter().zip(hits) {
            if !self.busy() || matches!(h, Hit::Open | Hit::HeroOpen | Hit::Website | Hit::Pin) {
                self.hit_body((r.0, r.1 + y, r.2, r.3), *h);
            }
        }
        let bottom = y + head.h;
        self.head = head;
        bottom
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
                let list = self.index.as_ref().map(|ix| ix.lite().to_vec()).unwrap_or_default();
                self.paint_list_page(cv, y, i18n::t("store.liteApps").to_string().as_str(), list)
            }
            Page::Search => self.paint_search_page(cv, y),
            Page::App(t) => self.paint_app(cv, y, &t),
        }
    }

    /// The title of a page with no head, `y0` its top; returns where the page goes on.
    fn title(&mut self, cv: &mut Canvas, y0: f32, title: &str, meta: &str) -> f32 {
        let (x, w) = self.column();
        let mut p = std::mem::take(&mut self.page_title);
        p.layout(&self.text, (x, top::H + 14.0, w), parts::title_size(self.w), title, meta, 0);
        p.paint(cv, &mut self.text, y0);
        let y = y0 + top::H + 14.0 + p.h + 18.0;
        self.page_title = p;
        self.tags_row(cv, y)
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
        let mut h = 22.0 + 20.0 + lines.len() as f32 * lite_ui::theme::line(18.0) + 16.0;
        if self.compact && button.is_some() {
            h += 44.0;
        }
        let r = (x, y, w, h);
        parts::tile(cv, r);
        icon::draw(cv, glyph, x + 28.0, y + 28.0, 20.0, if glyph == "ui/warning" { c.warn } else { c.accent });
        self.text.draw_fit(cv, title, x + 50.0, y + 33.0, 14.5, Weight::Medium, c.fg, inner);
        let mut ly = y + 54.0;
        for &(s, e) in &lines {
            if let Some(l) = body.get(s..e) {
                self.text.draw(cv, l, x + 50.0, ly, 13.0, Weight::Regular, c.muted);
            }
            ly += lite_ui::theme::line(18.0);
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
        let Some(ix) = self.index.clone() else {
            let y = self.notices(cv, x, y0 + top::H + 16.0, w);
            return self.loading(cv, y);
        };
        let m = self.machine;
        let fits = |e: &Entry| m.is_none_or(|m| m.fit(e) != Fit::TooWeak);
        // Today's featured app is the head.
        let mut y = y0 + top::H + 16.0;
        if let Some(i) = self.about.entry {
            let e = ix.entries[i].clone();
            let action = self.action_label(&e.pkgname, &e.launchable);
            let kind = if self.shot().is_some() { head::Kind::Full } else { head::Kind::Plain };
            let actions = vec![HeadAction::Pill(self.action_icon(&e.pkgname, &e.launchable), action.into()), HeadAction::Round("ui/info", i18n::t("store.about").into(), false)];
            let c = Content { kind, eyebrow: i18n::t("store.featured"), title: &e.name, sub: &e.summary, actions, min_height: if self.h < 620.0 { APP_H } else { HERO_H }, ..Content::default() };
            y = self.app_head(cv, y0, Some(&e), &c, &[Hit::HeroAction, Hit::HeroOpen]) + 14.0;
        }
        y = self.tags_row(cv, y);
        y = self.notices(cv, x, y, w);
        // Lite's apps first.
        let lite = ix.lite();
        if !lite.is_empty() {
            let (cols, cw) = media::grid(w, if self.compact { 120.0 } else { 150.0 }, 14.0);
            y = self.shelf_head(cv, x, y, w, i18n::t("store.liteApps"), Some((i18n::tf("store.seeAllCount", &[("count", &lite.len().to_string())]), Hit::SeeLite)));
            for (k, &i) in lite.iter().take(cols).enumerate() {
                let r = (x + k as f32 * (cw + 14.0), y, cw, CARD_H);
                self.app_card(cv, r, &ix.entries[i], i);
            }
            y += CARD_H + 28.0;
        }
        // Picked for you: two rows, apps this machine runs.
        let (cols, cw) = media::grid(w, if self.compact { 120.0 } else { 150.0 }, 14.0);
        let day = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0);
        let hero = self.about.entry;
        // The whole catalogue is gone through for them: again only for another day or width.
        if self.picks.as_ref().is_none_or(|p| (p.0, p.1) != (day, cols)) {
            self.picks = Some((day, cols, ix.featured(day + 1, cols * 2 + 1, |e| !fits(e) || e.is_lite())));
        }
        let picks: Vec<usize> = self.picks.iter().flat_map(|p| &p.2).copied().filter(|i| Some(*i) != hero).take(cols * 2).collect();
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
        media::heading(cv, &mut self.text, x, y + 23.0, title, w - 120.0);
        if let Some((label, hit)) = link {
            let lw = self.text.width(&label, 13.0, Weight::Medium);
            let r = (x + w - lw - 12.0, y + 4.0, lw + 12.0, 26.0);
            widgets::highlight(cv, r, 8.0, 0.08, self.fx.get(hit));
            self.text.draw(cv, &label, r.0 + 6.0, y + 22.0, 13.0, Weight::Medium, theme::current().accent_ink());
            self.hit_body(r, hit);
        }
        y + media::SHELF_HEAD_H - 4.0
    }

    /// An app's icon centered at (cx, cy), else a puzzle piece.
    fn app_icon(&mut self, cv: &mut Canvas, e: &Entry, cx: f32, cy: f32, s: f32) {
        if cv.visible(cx - s / 2.0, cy - s / 2.0, s, s) && !self.own_icon(cv, e, cx, cy, s) {
            no_icon(cv, cx, cy, s);
        }
    }

    /// The app's own icon: Lite's from the icon library, any other from the catalogue's
    /// (a file or a URL). `false` while there is none.
    fn own_icon(&mut self, cv: &mut Canvas, e: &Entry, cx: f32, cy: f32, s: f32) -> bool {
        if !e.lite_icon.is_empty() && icon::draw(cv, &e.lite_icon, cx, cy, s, th().fg) {
            return true;
        }
        let k = cv.scale();
        let px = (s * k).round() as u32;
        let Some(pm) = self.images.as_mut().and_then(|im| im.get((e.icon.clone(), px, px, 0))) else { return false };
        draw_centered(cv, &pm, cx, cy);
        true
    }

    /// The icon of what [`Store::action_label`] says.
    fn action_icon(&self, pkg: &str, launchable: &str) -> &'static str {
        if self.updates.iter().any(|u| u.name == pkg) || !self.installed.contains_key(pkg) {
            "ui/download"
        } else if self.launch_id(pkg, launchable).is_some() {
            "ui/play"
        } else {
            "ui/trash"
        }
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
        let hover = self.fx.get(Hit::Entry(i as u32));
        let r = (r.0, r.1 - (media::LIFT * hover).round(), r.2, r.3);
        parts::tile(cv, r);
        widgets::highlight(cv, r, theme::current().round(16.0), 0.06, hover);
        self.app_icon(cv, e, r.0 + r.2 / 2.0, r.1 + 48.0, 60.0);
        let name = self.text.fit(&e.name, 14.0, Weight::Bold, r.2 - 20.0);
        self.text.draw_center(cv, &name, r.0 + r.2 / 2.0, r.1 + 102.0, 14.0, Weight::Bold, c.fg);
        let (sub, col) = match (self.fit_of(e), self.installed.contains_key(&e.pkgname)) {
            (_, true) => (i18n::t("store.installedLabel").to_string(), theme::current().accent_ink()),
            (Fit::TooWeak, _) => (self.weak_text(e).to_string(), c.warn),
            _ => (e.summary.clone(), c.muted),
        };
        let sub = self.text.fit(&sub, parts::SMALL, Weight::Regular, r.2 - 20.0);
        self.text.draw_center(cv, &sub, r.0 + r.2 / 2.0, r.1 + 123.0, parts::SMALL, Weight::Regular, col);
        self.hit_body(r, Hit::Entry(i as u32));
    }

    /// A row of a list: icon, name, a line, and a button at the right. `icon` is the entry
    /// it has in the catalogue; `line` in `ink`.
    #[allow(clippy::too_many_arguments)]
    fn row(&mut self, cv: &mut Canvas, r: R, icon: Option<&Entry>, name: &str, line: &str, ink: Option<Color>, open: Option<Hit>, button: (&str, ButtonKind, Hit)) {
        let ground = (r.0 - parts::ROW_PAD, r.1, r.2 + 2.0 * parts::ROW_PAD, r.3);
        if let Some(h) = open {
            self.hit_body(ground, h);
        }
        let (label, kind, act) = button;
        let busy = self.busy();
        let b = Button::new(label, kind).size(13.0).disabled(busy);
        let bw = b.width(&self.text).max(84.0);
        let br = (r.0 + r.2 - bw, (r.1 + (r.3 - 34.0) / 2.0).round(), bw, 34.0);
        if !busy {
            self.hit_body(br, act);
        }
        if !cv.visible(ground.0, r.1, ground.2, r.3) {
            return;
        }
        data::row_ground(cv, ground, false, open.map_or(0.0, |h| self.fx.get(h)).max(self.fx.get(act) * 0.5));
        let s = 44.0;
        match icon {
            Some(e) => self.app_icon(cv, e, r.0 + s / 2.0, r.1 + r.3 / 2.0, s),
            None => no_icon(cv, r.0 + s / 2.0, r.1 + r.3 / 2.0, s),
        }
        let x = r.0 + s + 14.0;
        let room = br.0 - x - 12.0;
        match ink {
            None => parts::row_text(cv, &mut self.text, r, x, room, name, line, false),
            Some(ink) => {
                let c = th();
                let y = r.1 + r.3 / 2.0;
                self.text.draw_fit(cv, name, x, (y - 5.0).round(), 14.0, Weight::Medium, c.fg, room);
                self.text.draw_fit(cv, line, x, (y + 15.0).round(), parts::SMALL, Weight::Regular, ink, room);
            }
        }
        b.paint(cv, &mut self.text, br, self.fx.get(act));
    }

    /// The row of an app of the catalogue.
    fn app_row(&mut self, cv: &mut Canvas, r: R, e: &Entry, i: usize) {
        let label = self.action_label(&e.pkgname, &e.launchable);
        // Soft on every row: the page has one key button, in its head.
        let kind = ButtonKind::Secondary;
        let (line, ink) = match self.fit_of(e) {
            Fit::TooWeak => (self.weak_text(e).to_string(), Some(th().warn)),
            Fit::Slow => (format!("{} · {}", e.summary, i18n::t("store.fit.slow")), None),
            Fit::Fine => (e.summary.clone(), None),
        };
        self.row(cv, r, Some(e), &e.name, &line, ink, Some(Hit::Entry(i as u32)), (label, kind, Hit::RowAction(i as u32)));
    }

    /// Rows in as many columns as there is room for, from `y`; returns their bottom.
    fn rows(&mut self, cv: &mut Canvas, y: f32, list: &[usize]) -> f32 {
        let (x, w) = self.column();
        let Some(ix) = self.index.clone() else { return y };
        let (cols, cw) = media::grid(w, LIST_MIN, LIST_GAP);
        for (k, &i) in list.iter().enumerate() {
            let r = (x + (k % cols) as f32 * (cw + LIST_GAP), y + (k / cols) as f32 * ROW_H, cw, ROW_H);
            // A long list is measured, not looked at.
            if r.1 > self.h || r.1 + r.3 < 0.0 {
                continue;
            }
            self.app_row(cv, r, &ix.entries[i], i);
        }
        y + list.len().div_ceil(cols) as f32 * ROW_H
    }

    fn paint_list_page(&mut self, cv: &mut Canvas, y0: f32, title: &str, list: Vec<usize>) -> f32 {
        let meta = i18n::tp("store.countApps", list.len() as i64, &[]);
        let y = self.title(cv, y0, title, &meta);
        self.rows(cv, y, &list)
    }

    fn paint_search_page(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x, w) = self.column();
        let q = self.search.text().trim().to_string();
        let catalog = self.index.as_ref().is_some_and(|ix| ix.has_catalog);
        let found = if catalog || self.found.0 != q { 0 } else { self.found.1.len() };
        let n = self.results.len() + found;
        let meta = i18n::tf("store.searchCount", &[("count", &n.to_string())]);
        let y = self.title(cv, y0, i18n::t("store.results"), &meta);
        if n == 0 {
            return self.empty_state(cv, y, icons::search, i18n::t("store.noMatch"), i18n::t("store.noMatchBody"));
        }
        let results = std::mem::take(&mut self.results);
        let y = self.rows(cv, y, &results);
        self.results = results;
        // Packages without catalogue data (the package service's search).
        let (cols, cw) = media::grid(w, LIST_MIN, LIST_GAP);
        for i in 0..found {
            let r = (x + (i % cols) as f32 * (cw + LIST_GAP), y + (i / cols) as f32 * ROW_H, cw, ROW_H);
            if r.1 > self.h || r.1 + r.3 < 0.0 {
                continue;
            }
            let p = self.found.1[i].clone();
            let label = if !(p.installed || self.installed.contains_key(&p.name)) {
                i18n::t("store.install")
            } else if self.launch_id(&p.name, "").is_some() {
                i18n::t("store.open")
            } else {
                i18n::t("store.remove")
            };
            self.row(cv, r, None, &p.name, &p.summary, None, Some(Hit::Pkg(i as u32)), (label, ButtonKind::Secondary, Hit::PkgAction(i as u32)));
        }
        y + found.div_ceil(cols) as f32 * ROW_H
    }

    fn paint_installed(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let Some(ix) = self.index.clone() else { return self.loading(cv, y0 + top::H + 16.0) };
        // Apps of the catalogue that are installed, Lite's first.
        let mut list: Vec<usize> = (0..ix.entries.len()).filter(|&i| self.installed.contains_key(&ix.entries[i].pkgname)).collect();
        list.sort_by_key(|&i| (!ix.entries[i].is_lite(), ix.entries[i].name.to_lowercase()));
        let mut meta = i18n::tp("store.countApps", list.len() as i64, &[]);
        if let Some((_, d, _)) = &self.backend {
            meta = format!("{meta} · {d}");
        }
        let y = self.title(cv, y0, i18n::t("store.tabInstalled"), &meta);
        if list.is_empty() {
            return self.empty_state(cv, y, icons::check, i18n::t("store.installedEmpty"), i18n::t("store.installedEmptyBody"));
        }
        self.rows(cv, y, &list)
    }

    fn paint_updates(&mut self, cv: &mut Canvas, y0: f32) -> f32 {
        let (x, w) = self.column();
        let n = self.updates.len();
        // The head: how many there are, Update all and Check again.
        let title = if n == 0 { i18n::t("store.upToDate").to_string() } else { i18n::tp("store.updatesCount", n as i64, &[]) };
        let size: u64 = self.updates.iter().map(|u| u.size).sum();
        let mut sub = if n == 0 { i18n::t("store.upToDateBody").to_string() } else { self.backend.as_ref().map(|b| b.1.clone()).unwrap_or_default() };
        if size > 0 {
            sub = [sub, human_size(size)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        }
        let check = i18n::t("store.checkUpdates");
        let (actions, hits): (Vec<HeadAction>, &[Hit]) = if n > 0 {
            (vec![HeadAction::Pill("ui/download", i18n::t("store.updateAll").into()), HeadAction::Round("ui/refresh", check.into(), false)], &[Hit::UpdateAll, Hit::CheckUpdates])
        } else {
            (vec![HeadAction::Pill("ui/refresh", check.into())], &[Hit::CheckUpdates])
        };
        let c = Content { kind: head::Kind::Plain, eyebrow: i18n::t("store.tabUpdates"), title: &title, sub: &sub, actions, min_height: PLAIN_H, ..Content::default() };
        let mut y = self.app_head(cv, y0, None, &c, hits) + 8.0;
        if let Some(op) = self.op.as_ref().filter(|o| matches!(o.kind, OpKind::Update | OpKind::Refresh)) {
            let label = self.stage_label(op.kind, &op.progress.stage);
            let frac = op.progress.percent.map(|p| p as f32 / 100.0);
            y = self.progress_block(cv, x, y, w, &label, frac, op.progress.can_cancel && !op.cancelling) + 8.0;
        }
        let ix = self.index.clone();
        let ups = std::mem::take(&mut self.updates);
        for (k, u) in ups.iter().enumerate() {
            let e = ix.as_ref().and_then(|ix| ix.by_pkg(&u.name).map(|i| (i, &ix.entries[i])));
            let name = e.as_ref().map(|(_, e)| e.name.as_str()).unwrap_or(&u.name);
            let mut sub = if u.from.is_empty() { u.to.clone() } else { format!("{} → {}", u.from, u.to) };
            if u.size > 0 {
                sub = format!("{sub} · {}", human_size(u.size));
            }
            self.row(cv, (x, y, w, ROW_H), e.as_ref().map(|(_, e)| *e), name, &sub, None, e.as_ref().map(|(i, _)| Hit::Entry(*i as u32)), (i18n::t("store.update"), ButtonKind::Secondary, Hit::UpdateOne(k as u32)));
            y += ROW_H;
        }
        self.updates = ups;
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
        let cr = (x + w - cw, y + 4.0, cw, 34.0);
        cancel.paint(cv, &mut self.text, cr, self.fx.get(Hit::Cancel));
        self.hit_body(cr, Hit::Cancel);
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
        let mine = self.op.as_ref().is_some_and(|o| o.names.contains(&pkg) || (o.kind == OpKind::Update && o.names.is_empty() && update.is_some()));
        let launch = installed.as_ref().and_then(|_| self.launch_id(&pkg, &launchable));
        // The head: the first screenshot, the app's texts, what can be done with it.
        let mut actions = Vec::new();
        let mut hits = Vec::new();
        if !mine {
            let mut act = |icon: &'static str, key: &'static str, h: Hit| {
                let name = i18n::t(key).to_string();
                actions.push(if hits.is_empty() { HeadAction::Pill(icon, name) } else { HeadAction::Round(icon, name, false) });
                hits.push(h);
            };
            match (&installed, &update) {
                (None, _) => act("ui/download", "store.install", Hit::Install),
                (Some(_), Some(_)) => act("ui/download", "store.update", Hit::Update),
                _ => {}
            }
            if launch.is_some() {
                act("ui/play", "store.open", Hit::Open);
            }
            if installed.is_some() {
                act("ui/trash", "store.remove", Hit::Remove);
            }
        }
        if let Some(id) = &launch {
            actions.push(HeadAction::Round("ui/pin", i18n::t("store.keepInDock").into(), self.pinned.contains(id)));
            hits.push(Hit::Pin);
        }
        let homepage = detail.as_ref().map(|d| d.homepage.clone()).filter(|h| !h.is_empty()).or_else(|| pk.as_ref().map(|p| p.url.clone())).unwrap_or_default();
        if homepage.starts_with("http") {
            actions.push(HeadAction::Round("ui/globe", i18n::t("store.website").into(), false));
            hits.push(Hit::Website);
        }
        let warning = match fit {
            Fit::TooWeak => entry.as_ref().map(|e| self.weak_text(e)).unwrap_or_default(),
            Fit::Slow => i18n::t("store.fit.slow"),
            Fit::Fine => "",
        };
        let sub = [summary.as_str(), warning].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let category = entry.as_ref().and_then(|e| CATEGORIES.iter().enumerate().find(|(k, _)| e.cats & (1 << k) != 0)).map(|(_, (id, _))| i18n::tn("store.cat", id).to_string());
        let eyebrow = category.into_iter().chain((!developer.is_empty()).then(|| developer.clone())).collect::<Vec<_>>().join(" · ");
        let kind = if self.shot().is_some() { head::Kind::Right } else { head::Kind::Plain };
        let content = Content { kind, eyebrow: &eyebrow, title: &name, sub: &sub, actions, min_height: APP_H, ..Content::default() };
        let mut y = self.app_head(cv, y0, entry.as_ref(), &content, &hits) + 14.0;
        if mine {
            let op = self.op.as_ref().expect("op");
            let label = self.stage_label(op.kind, &op.progress.stage);
            let frac = op.progress.percent.map(|p| p as f32 / 100.0);
            let can = op.progress.can_cancel && !op.cancelling;
            y = self.progress_block(cv, x, y, w.min(560.0), &label, frac, can) + 14.0;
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
                    let dev = |v: f32| (v * cv.scale()).round() as u32;
                    let src = if s.thumb.is_empty() || dev(sw) > THUMB_W { s.url.clone() } else { s.thumb.clone() };
                    let got = self.images.as_mut().and_then(|im| im.get((src, dev(sw), dev(sh), dev(15.0))));
                    match got {
                        Some(pm) => draw_centered(cv, &pm, r.0 + sw / 2.0, r.1 + sh / 2.0),
                        None => {
                            fill_rrect(cv, r.0, r.1, r.2, r.3, 15.0, theme::current().color("palette.soft"));
                            icon::draw(cv, "ui/image", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 28.0, c.muted);
                        }
                    }
                    widgets::highlight(cv, r, 15.0, 0.08, self.fx.get(Hit::Shot(k as u8)));
                    self.hit_body(r, Hit::Shot(k as u8));
                    let _ = i;
                    sx += sw + 12.0;
                }
                y += sh + 24.0;
            }
        }
        // The description, and the facts beside it where there is room.
        let two = w >= TWO_COLUMNS;
        let facts_w = if two { 300.0 } else { w };
        let text_w = if two { (w - facts_w - 40.0).min(760.0) } else { w };
        let below = y;
        let description = detail.as_ref().map(|d| d.description.clone()).filter(|d| !d.is_empty()).or_else(|| pk.as_ref().map(|p| p.description.clone())).unwrap_or_default();
        if !description.is_empty() {
            y = self.paragraphs(cv, x, y, text_w, &description) + 12.0;
        }
        // What's new.
        if let Some(r) = detail.as_ref().and_then(|d| d.releases.first().cloned()) {
            if !r.notes.is_empty() {
                y = self.shelf_head(cv, x, y, text_w, &i18n::tf("store.whatsNew", &[("version", &r.version)]), None);
                y = self.paragraphs(cv, x, y, text_w, &r.notes) + 12.0;
            }
        }
        // Facts.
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
        let list: Vec<(&str, &str)> = facts.iter().map(|(k, v)| (i18n::t(k), v.as_str())).collect();
        let row = 29.3;
        let r = (if two { x + w - facts_w } else { x }, if two { below } else { y }, facts_w, parts::TILE_TITLED + list.len() as f32 * theme::line(row) + 8.0);
        parts::tile(cv, r);
        parts::tile_title(cv, &mut self.text, r, i18n::t("store.about"));
        parts::pairs(cv, &mut self.text, r.0 + parts::TILE_X, r.1 + parts::TILE_TITLED, r.2 - 2.0 * parts::TILE_X, row, &list);
        y.max(r.1 + r.3)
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
                    y += lite_ui::theme::line(21.0);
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
        lite_ui::slide::fixed(cv, (0.0, 0.0, self.w, self.h), false);
        fill_rect(cv, 0.0, 0.0, self.w, self.h, fade(Color::BLACK, 0.55));
        let pad = if self.compact { 12.0 } else { 56.0 };
        let (bw, bh) = (self.w - 2.0 * pad, self.h - 2.0 * pad - 30.0);
        // Made from the full picture for this window's device pixels. The small one of the
        // catalogue only when that does not come.
        let k = cv.scale();
        let got = self.images.as_mut().and_then(|im| {
            let src = if im.failed(&s.url) && !s.thumb.is_empty() { &s.thumb } else { &s.url };
            im.large((src.clone(), (bw * k).max(1.0) as u32, (bh * k).max(1.0) as u32, 0))
        });
        let white = Color::WHITE;
        match got {
            Some(pm) => {
                let size = viewer_size((pm.width(), pm.height()), (bw, bh), k);
                if ((size.0 * k).round() as u32, (size.1 * k).round() as u32) == (pm.width(), pm.height()) {
                    draw_centered(cv, &pm, self.w / 2.0, pad + bh / 2.0);
                } else {
                    let dest = ((self.w - size.0) / 2.0, pad + (bh - size.1) / 2.0, size.0, size.1);
                    imageview::paint_scaled(cv, pm.as_ref().as_ref(), dest, (0.0, 0.0, self.w, self.h), imageview::Quality::Best);
                }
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

/// A catalogue's small pictures are at least this wide where the store takes them; a shelf
/// that needs more device pixels takes the full one.
const THUMB_W: u32 = 600;

/// Draws `pm`, made of device pixels, with its middle at (cx, cy).
fn draw_centered(cv: &mut Canvas, pm: &Pixmap, cx: f32, cy: f32) {
    let k = cv.scale();
    cv.draw_device_pixmap(cx - pm.width() as f32 / k / 2.0, cy - pm.height() as f32 / k / 2.0, pm.as_ref(), &PixmapPaint::default());
}

/// The logical size the viewer shows a picture of `pm` device pixels at, in a room of `room`
/// at scale `k`: all of the room, but no pixel of it larger than one logical pixel.
fn viewer_size(pm: (u32, u32), room: (f32, f32), k: f32) -> (f32, f32) {
    let (pw, ph) = (pm.0 as f32, pm.1 as f32);
    // Made for this room: each of its pixels is one of the screen's.
    if (room.0 * k - pw).abs() <= 1.0 && ph <= room.1 * k + 1.0 || (room.1 * k - ph).abs() <= 1.0 && pw <= room.0 * k + 1.0 {
        return (pw / k, ph / k);
    }
    let f = (room.0 / pw).min(room.1 / ph).min(1.0);
    (pw * f, ph * f)
}

#[cfg(test)]
mod tests {
    use super::viewer_size;

    #[test]
    fn the_viewer_fills_its_room_and_enlarges_no_further_than_the_scale() {
        // Made for the room, at three scales: pixel for pixel.
        assert_eq!(viewer_size((1440, 900), (1488.0, 900.0), 1.0), (1440.0, 900.0));
        assert_eq!(viewer_size((2816, 1760), (1488.0, 880.0), 2.0), (1408.0, 880.0));
        assert_eq!(viewer_size((1200, 750), (800.0, 600.0), 1.5), (800.0, 500.0));
        // A small one: its own size at scale 1, up to that many logical pixels at scale 2.
        assert_eq!(viewer_size((420, 760), (1488.0, 900.0), 1.0), (420.0, 760.0));
        assert_eq!(viewer_size((420, 760), (1488.0, 900.0), 2.0), (420.0, 760.0));
        assert_eq!(viewer_size((1280, 800), (1000.0, 900.0), 2.0), (1000.0, 625.0));
    }
}
