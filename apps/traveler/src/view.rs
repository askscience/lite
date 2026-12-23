//! Traveler's layout and painting: the bar, the panel, the map and what lies
//! over it.

use lite_traveler_core::tiles::ATTRIBUTION;
use lite_ui::button::{Button, ButtonKind, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect, paint};
use lite_ui::color::fade;
use lite_ui::compact::{self, Action};
use lite_ui::field::{search_bar, SEARCH_H};
use lite_ui::panes::{self, Frame};
use lite_ui::tabs::{self, Tab};
use lite_ui::tiny_skia::{Color, FillRule, PathBuilder, Transform};
use lite_ui::{chrome, icon, inside, theme, widgets, Canvas, Weight, R};

use crate::panel::{maneuver_icon, step_text};
use crate::{fmt, icons, render, t, Ask2, Hit, Page, Pane, Traveler};

pub const BAR: f32 = 52.0;
/// The panel's own header, for a page or in a narrow window.
const HEAD: f32 = 46.0;
const CTRL: f32 = 38.0;
/// Narrower than this the search is a magnifier until used.
const SEARCH_ICON_BELOW: f32 = 620.0;

fn grow(r: R, d: f32) -> R {
    lite_ui::geom::inflate(r, d)
}

impl Traveler {
    pub fn compact(&self) -> bool {
        compact::is_compact(self.w)
    }

    pub fn shows(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    pub fn tabs(&self) -> [Tab<'static>; 4] {
        [
            Tab { label: t("section.explore"), icon: icons::compass },
            Tab { label: t("section.directions"), icon: icons::route },
            Tab { label: t("section.trips"), icon: icons::flag },
            Tab { label: t("section.saved"), icon: icons::star },
        ]
    }

    pub fn actions(&self) -> Vec<Action<'static, Hit>> {
        if self.nav.is_some() {
            let mut v = Vec::new();
            if lite_voice::client::installed() {
                v.push(Action::icon(Hit::Voice, icons::volume, t("nav.voice")).active(self.set.voice).keep());
            }
            v.push(Action::icon(Hit::Overview, icons::route, t("nav.overview")).keep());
            v.push(Action::button(Hit::End, t("nav.end"), ButtonKind::Danger).with_icon(icons::close).keep());
            return v;
        }
        vec![
            Action::icon(Hit::Style, icons::layers, t("action.mapStyle")).keep(),
            Action::icon(Hit::Settings, icons::settings, t("settings.title")).active(self.page == Page::Settings).keep(),
        ]
    }

    pub fn menu_list(&self) -> Vec<(Hit, chrome::MenuEntry)> {
        let mut v = Vec::new();
        if self.nav.is_none() {
            v = chrome::from_tabs(&self.tabs(), self.set.section, |i| Hit::Section(i as u8));
        }
        v.extend(chrome::from_actions(&self.actions()));
        use chrome::{Spot, Title};
        chrome::arrange(v, |h| match h {
            Hit::Settings => Spot::new(Title::App),
            Hit::Voice | Hit::Overview | Hit::End => Spot::new(Title::Go),
            Hit::Style => Spot::new(Title::View).line(),
            _ => Spot::new(Title::View),
        })
    }

    /// Whether the panel has a header: a page's title, a way back to the map.
    /// Whether the line of tags belongs to what shows: Explore's lists.
    fn takes_tags(&self) -> bool {
        self.nav.is_none() && self.page == Page::None && self.set.section == 0
    }

    fn has_head(&self) -> bool {
        self.panes.is_stacked() || (self.page != Page::None && self.nav.is_none())
    }

    pub fn panel_body(&self) -> R {
        let p = self.panel_r;
        let mut top = if self.has_head() { HEAD } else { 0.0 };
        if !self.panes.is_stacked() && self.takes_tags() && self.tags.row_h() > 0.0 {
            top += self.tags.row_h() + 6.0;
        }
        (p.0, p.1 + top, p.2, (p.3 - top).max(0.0))
    }

    pub fn relayout(&mut self, cx: &mut lite_ui::app::Cx<Self>) {
        self.layout();
        self.mark_all(cx);
    }

    pub fn layout(&mut self) {
        if self.w <= 0.0 || self.win.is_none() {
            return;
        }
        self.panes.resize(self.w);
        let compact = self.compact();
        let cy = BAR / 2.0;
        // The bar: sections, search, tools; the tools end it.
        (self.bar.gap, self.bar.icon_w, self.bar.icon_size) = (2.0, 34.0, 18.0);
        let acts = self.actions();
        let tools: f32 = if self.nav.is_some() { if compact { 114.0 } else { 260.0 } } else { 72.0 };
        self.bar.layout(&self.text, &acts, (self.w - tools - 10.0, cy - 16.0, tools, 32.0), compact);
        let end = self.w - tools - 16.0;
        let x = chrome::INSET;
        let searching = self.w < SEARCH_ICON_BELOW;
        (self.search_r, self.search_btn) = (None, None);
        self.tags.button = R::default();
        if self.nav.is_none() {
            let btn = if searching { 78.0 } else { 40.0 };
            let room = (end - x - btn).max(0.0);
            let tabs = self.tabs();
            let full: f32 = 4.0 * tabs.iter().map(|t| self.text.width(t.label, 13.0, Weight::Medium)).fold(0.0, f32::max) + 4.0 * 44.0;
            let labels = !compact && full + 200.0 <= room;
            let w = if labels { full } else { (4.0 * 40.0f32).min(room) };
            self.tabs_r = (x, cy - 16.0, w.round(), 32.0);
            self.tabs_labels = labels;
            if searching {
                if self.search_open {
                    self.search_r = Some((x, cy - SEARCH_H / 2.0, end - x - 36.0, SEARCH_H));
                    self.tags.button = (end - 34.0, cy - 17.0, 34.0, 34.0);
                } else {
                    self.search_btn = Some((x + w + 4.0, cy - 17.0, 34.0, 34.0));
                    self.tags.button = (x + w + 38.0, cy - 17.0, 34.0, 34.0);
                }
            } else {
                let sx = x + w + 12.0;
                let sw = (end - sx - 38.0).min(420.0);
                self.search_r = Some((sx, cy - SEARCH_H / 2.0, sw, SEARCH_H));
                self.tags.button = (sx + sw + 3.0, cy - 17.0, 34.0, 34.0);
            }
        }
        // The tags: over the panel's list, or under the bar for both panes.
        let tags = self.active_tags();
        self.tags.set_active(tags);
        let row = if self.takes_tags() { self.tags.row_h() } else { 0.0 };
        self.top = BAR + if self.panes.is_stacked() && row > 0.0 { row + 6.0 } else { 0.0 };
        // The body: the panel and the map, or one over the other.
        let body = (0.0, self.top, self.w, (self.h - self.top).max(0.0));
        if self.panes.is_stacked() {
            (self.panel_r, self.map_r) = (body, body);
        } else {
            let pw = self.set.panel.min(self.w - 320.0).max(260.0).round();
            self.panel_r = (0.0, BAR, pw, body.3);
            self.map_r = (pw + 1.0, BAR, self.w - pw - 1.0, body.3);
        }
        let pad = lite_ui::column::PAD;
        let w = if self.panes.is_stacked() { self.w } else { self.panel_r.2 } - 2.0 * pad;
        self.tags.place(&self.text, (pad, BAR + 8.0, if row > 0.0 { w } else { 0.0 }, row));
        self.view.layout(self.map_r);
        self.build_panel();
        self.place_hits();
        if let Some(p) = &mut self.prompt {
            p.layout(&self.text, self.w, self.h);
        }
        if let Some((c, _)) = &mut self.confirm {
            c.layout(&self.text, self.w, self.h);
        }
        self.place_ac();
    }

    /// The room the peek card takes at the bottom of the map.
    fn peek_r(&self) -> Option<R> {
        let m = self.map_r;
        (self.panes.is_stacked() && self.place.is_some() && self.nav.is_none()).then_some((m.0 + 10.0, m.1 + m.3 - 74.0, m.2 - 20.0, 64.0))
    }

    /// The buttons over the map.
    fn place_hits(&mut self) {
        self.hits.clear();
        let m = self.map_r;
        let bottom = self.peek_r().map_or(m.1 + m.3 - 26.0, |r| r.1 - 8.0);
        let mut list = vec![Hit::ZoomOut, Hit::ZoomIn];
        match &self.nav {
            Some(n) if !n.follow => list.push(Hit::Recenter),
            Some(_) => {}
            None => list.push(Hit::Locate),
        }
        if self.view.camera().bearing != 0.0 && self.nav.as_ref().is_none_or(|n| !n.follow) {
            list.push(Hit::North);
        }
        for (i, h) in list.into_iter().enumerate() {
            let y = bottom - (i + 1) as f32 * (CTRL + 6.0);
            if y > m.1 + 4.0 {
                self.hits.push(((m.0 + m.2 - CTRL - 10.0, y, CTRL, CTRL), h));
            }
        }
        if let Some(r) = self.peek_r() {
            self.hits.push((r, Hit::Peek));
            let w = Button::new(t("action.directions"), ButtonKind::Primary).icon(icons::route).width(&self.text).min(r.2 * 0.5);
            self.hits.push(((r.0 + r.2 - w - 12.0, r.1 + 15.0, w, 34.0), Hit::PeekGo));
        }
        if self.has_head() && self.shows(Pane::Panel) {
            self.hits.push((self.back_r(), Hit::Back));
        }
    }

    fn back_r(&self) -> R {
        (self.panel_r.0 + 8.0, self.panel_r.1 + 6.0, 34.0, 34.0)
    }

    /// Where the open suggestions hang from.
    pub fn ac_anchor(&self) -> Option<R> {
        match self.focus? {
            Hit::Search => self.search_r,
            k => self.col.rect_of(k),
        }
    }

    pub fn place_ac(&mut self) {
        if let Some(r) = self.ac_anchor() {
            self.ac.place(&self.text, r, (self.w, self.h));
        }
    }

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let modal = self.prompt.as_ref().map(|p| (p.ok_r, p.cancel_r)).or_else(|| self.confirm.as_ref().map(|c| (c.0.ok_r, c.0.cancel_r)));
        if let Some((ok, cancel)) = modal {
            return if inside(ok, x, y) {
                Some(Hit::DlgOk)
            } else if inside(cancel, x, y) {
                Some(Hit::DlgCancel)
            } else {
                None
            };
        }
        if y < BAR {
            if let Some((_, k)) = self.bar.hits().find(|(r, _)| inside(*r, x, y)) {
                return Some(k.unwrap_or(Hit::More));
            }
            if self.nav.is_some() {
                return None;
            }
            if let Some(r) = self.search_r.filter(|r| inside(*r, x, y)) {
                let parts = lite_ui::field::search_parts(r, !self.search.is_empty() || self.search_open);
                return Some(if parts.clear.is_some_and(|c| inside(c, x, y)) { Hit::SearchClear } else { Hit::Search });
            }
            if self.search_btn.is_some_and(|r| inside(r, x, y)) {
                return Some(Hit::SearchOpen);
            }
            if inside(self.tabs_r, x, y) && !self.search_open {
                return (0..4).find(|&i| inside(tabs::rect(self.tabs_r, 4, i), x, y)).map(|i| Hit::Section(i as u8));
            }
            return None;
        }
        if !self.panes.is_stacked() && (x - self.panel_r.2).abs() < 5.0 {
            return Some(Hit::Edge);
        }
        if let Some((_, h)) = self.hits.iter().rev().find(|(r, h)| inside(*r, x, y) && (*h == Hit::Back || self.shows(Pane::Map))) {
            return Some(*h);
        }
        if self.shows(Pane::Panel) && inside(self.panel_r, x, y) {
            return self.col.hit(x, y);
        }
        (self.shows(Pane::Map) && inside(self.map_r, x, y)).then_some(Hit::Map)
    }

    pub fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Section(i) => Some(tabs::rect(self.tabs_r, 4, i as usize)),
            Hit::Search | Hit::SearchClear => self.search_r,
            Hit::SearchOpen => self.search_btn,
            Hit::DlgOk => self.prompt.as_ref().map(|p| p.ok_r).or(self.confirm.as_ref().map(|c| c.0.ok_r)),
            Hit::DlgCancel => self.prompt.as_ref().map(|p| p.cancel_r).or(self.confirm.as_ref().map(|c| c.0.cancel_r)),
            Hit::More => self.bar.area(),
            Hit::MoreRow(i) => self.bar.menu_rows().find(|(_, j)| *j == i as usize).map(|(r, _)| r),
            Hit::Edge => Some((self.panel_r.2 - 3.0, BAR, 6.0, self.panel_r.3)),
            Hit::Map => None,
            k => self.hits.iter().find(|(_, x)| *x == k).map(|(r, _)| *r).or_else(|| self.bar.rect_of(k)).or_else(|| self.col.rect_of(k)),
        }
    }

    // ---------- painting ----------

    pub fn paint_all(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let map_only = {
            // A frame of a moving map needs nothing from under it.
            let (c, m) = (cv.clip(), self.map_r);
            c.0 >= m.0 && c.1 >= m.1 && c.0 + c.2 <= m.0 + m.2 && c.1 + c.3 <= m.1 + m.3 && !self.panes.is_stacked()
        };
        if !map_only {
            lite_ui::glass::fill_window(cv, th.color("palette.panel"));
            self.paint_bar(cv);
        }
        self.tags.paint_row(cv, &mut self.text);
        let body = (0.0, self.top, self.w, (self.h - self.top).max(0.0));
        if self.panes.is_stacked() {
            match self.panes.frame(self.w) {
                Frame::Still(p) => self.paint_pane(cv, p),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under);
                    panes::edge(cv, body, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, body.0, body.1, body.2, body.3, lite_ui::color::fade(th.color("palette.panel"), 1.0));
                        self.paint_pane(cv, over)
                    });
                }
            }
        } else {
            self.paint_pane(cv, Pane::Panel);
            let edge = self.fx.get(Hit::Edge);
            fill_rect(cv, self.panel_r.2, BAR, 1.0, body.3, lite_ui::color::mix(th.color("control.separator"), th.color("palette.accent"), edge));
            self.paint_pane(cv, Pane::Map);
        }
        if self.bar.menu_open() {
            let (fx, acts) = (&self.fx, self.actions());
            self.bar.paint_menu(cv, &mut self.text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        self.ac.paint(cv, &mut self.text);
        self.tags.paint_menu(cv, &mut self.text);
        if let Some(m) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        let win = (0.0, 0.0, self.w, self.h);
        let hover = [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)];
        if let Some(p) = &self.prompt {
            p.paint(cv, &mut self.text, win, hover);
        }
        if let Some((c, _)) = &self.confirm {
            c.paint(cv, &mut self.text, win, hover);
        }
        let tr = self.toast.place(&self.text, self.w, self.h);
        if cv.visible(tr.0, tr.1, tr.2, tr.3) {
            self.toast.paint(cv, &mut self.text);
        }
    }

    fn paint_bar(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        if !cv.visible(0.0, 0.0, self.w, BAR) {
            return;
        }
        let acts = self.actions();
        let (tabs, fx) = (self.tabs(), &self.fx);
        self.bar.paint(cv, &mut self.text, &acts, |k| fx.get(k), fx.get(Hit::More));
        if let Some(n) = &self.nav {
            let x = chrome::INSET + 4.0;
            let room = self.bar.hits().map(|(r, _)| r.0).fold(self.w, f32::min) - x - 12.0;
            self.text.draw_fit(cv, &n.session.destination.name, x, BAR / 2.0 + 5.0, 14.0, Weight::Medium, th.color("palette.text"), room);
        } else {
            if !(self.search_open && self.search_btn.is_none() && self.search_r.is_some_and(|r| r.0 < self.tabs_r.0 + self.tabs_r.2)) {
                tabs::paint(cv, &mut self.text, self.tabs_r, &tabs, if self.page == Page::Settings { usize::MAX } else { self.set.section }, self.tabs_labels, |i| fx.get(Hit::Section(i as u8)));
            }
            if let Some(r) = self.search_r {
                search_bar(cv, &mut self.text, r, &self.search, t("search.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
            }
            if let Some(r) = self.search_btn {
                lite_ui::button::tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2, icons::search, th.color("palette.muted"), fx.get(Hit::SearchOpen));
            }
        }
        self.tags.paint_button(cv);
        fill_rect(cv, 0.0, BAR - 1.0, self.w, 1.0, th.color("control.separator"));
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane) {
        match p {
            Pane::Map => {
                self.paint_map(cv);
                self.paint_over(cv);
            }
            Pane::Panel => self.paint_panel(cv),
        }
    }

    fn paint_panel(&mut self, cv: &mut Canvas) {
        let p = self.panel_r;
        if !cv.visible(p.0, p.1, p.2, p.3) {
            return;
        }
        let th = theme::current();
        if self.has_head() {
            let b = self.back_r();
            panes::back_button(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, self.fx.get(Hit::Back));
            let title = self.page_title();
            let title = if title.is_empty() { self.tabs()[self.set.section].label.to_string() } else { title.to_string() };
            self.text.draw_fit(cv, &title, b.0 + b.2 + 6.0, p.1 + 29.0, 16.0, Weight::Medium, th.color("palette.text"), p.2 - 64.0);
        }
        let (fx, from, to) = (&self.fx, &self.from, &self.to);
        self.col.paint(
            cv,
            &mut self.text,
            |k| fx.get(k),
            |cv, text, k, r| match k {
                Hit::From => from.paint(cv, text, r, 13.5, t("dir.myPosition")),
                Hit::To => to.paint(cv, text, r, 13.5, t("dir.to")),
                _ => {}
            },
        );
    }

    /// Runs `draw` for something about `r` on the map: at once when it is all
    /// inside, cut at the map's edge else.
    fn on_map(cv: &mut Canvas, m: R, r: R, draw: impl FnOnce(&mut Canvas)) {
        if !lite_ui::overlaps(m, r) || !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        if lite_ui::geom::contains(m, r) {
            return draw(cv);
        }
        let x0 = r.0.max(m.0);
        let y0 = r.1.max(m.1);
        clipped(cv, (x0, y0, (r.0 + r.2).min(m.0 + m.2) - x0, (r.1 + r.3).min(m.1 + m.3) - y0), draw);
    }

    fn paint_map(&mut self, cv: &mut Canvas) {
        let m = self.map_r;
        if !cv.visible(m.0, m.1, m.2, m.3) {
            return;
        }
        let look = self.look();
        self.view.paint(cv, render::ground(look));
        let ink = self.route_ink();
        // The places found, small; the chosen one, a pin.
        if let (Some(r), None, true) = (&self.results, &self.nav, self.set.section == 0) {
            for p in &r.items {
                let (x, y) = self.view.to_screen(p.lon, p.lat);
                Self::on_map(cv, m, (x - 8.0, y - 8.0, 16.0, 16.0), |cv| {
                    fill_circle(cv, x, y, 7.0, Color::WHITE);
                    fill_circle(cv, x, y, 5.0, ink);
                });
            }
        }
        let red = Color::from_rgba8(229, 72, 77, 255);
        let mut pins: Vec<(f64, f64, Color)> = Vec::new();
        if let Some(n) = &self.nav {
            pins.push((n.session.destination.lon, n.session.destination.lat, red));
        } else {
            if let Some(p) = &self.place {
                pins.push((p.lon, p.lat, red));
            }
            if self.set.section == 1 {
                pins.extend(self.plan.from.iter().map(|p| (p.lon, p.lat, ink)));
                pins.extend(self.plan.to.iter().map(|p| (p.lon, p.lat, red)));
            }
            if let Page::Card(a) = &self.page {
                pins.extend(a.coordinates.iter().map(|c| (c.lon, c.lat, red)));
            }
        }
        for (lon, lat, c) in pins {
            let (x, y) = self.view.to_screen(lon, lat);
            Self::on_map(cv, m, (x - 14.0, y - 34.0, 28.0, 38.0), |cv| pin(cv, x, y, c));
        }
        if let Some(p) = self.puck {
            let (x, y) = self.view.to_screen(p.lon, p.lat);
            let up = p.heading.map(|h| (h - self.view.camera().bearing) as f32);
            let nav = self.nav.is_some();
            // The halo of the error, when it says something.
            let halo = self.accuracy.filter(|_| !nav).map_or(0.0, |a| (a / 40_075_016.7 / p.lat.to_radians().cos().max(0.01) * self.view.camera().world()) as f32).min(200.0);
            let d = halo.max(24.0);
            Self::on_map(cv, m, (x - d, y - d, 2.0 * d, 2.0 * d), |cv| {
                if halo > 12.0 {
                    fill_circle(cv, x, y, halo, fade(ink, 0.14));
                }
                puck(cv, x, y, up, nav, ink);
            });
        }
    }

    /// The controls, the banner and the cards over the map.
    fn paint_over(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        let m = self.map_r;
        if !cv.visible(m.0, m.1, m.2, m.3) {
            return;
        }
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let body = fade(th.color("palette.panel"), 1.0);
        let plate = |cv: &mut Canvas, r: R, radius: f32| {
            fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, radius + 1.0, Color::from_rgba8(0, 0, 0, 60));
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, body);
        };
        // The data's credit, always there.
        let dark = self.look() == render::Look::Dark;
        let cw = self.text.width(ATTRIBUTION, 10.0, Weight::Regular);
        let ay = self.peek_r().map_or(m.1 + m.3, |r| r.1 - 4.0);
        let a = (m.0 + m.2 - cw - 14.0, ay - 18.0, cw + 8.0, 15.0);
        fill_rrect(cv, a.0, a.1, a.2, a.3, 4.0, if dark { Color::from_rgba8(16, 18, 22, 170) } else { Color::from_rgba8(255, 255, 255, 180) });
        self.text.draw(cv, ATTRIBUTION, a.0 + 4.0, a.1 + 11.0, 10.0, Weight::Regular, if dark { Color::from_rgba8(170, 176, 186, 255) } else { Color::from_rgba8(80, 84, 92, 255) });
        for (r, h) in &self.hits {
            let name = match h {
                Hit::ZoomIn => "ui/plus",
                Hit::ZoomOut => "ui/minus",
                Hit::Locate => "ui/locate",
                Hit::Recenter => "ui/location-arrow",
                Hit::North => "ui/compass",
                _ => continue,
            };
            if !cv.visible(r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0) {
                continue;
            }
            plate(cv, *r, CTRL / 2.0);
            IconButton::new(name).size(20.0).active(*h == Hit::Recenter).paint(cv, *r, self.fx.get(*h));
        }
        if let (Some(r), Some(p)) = (self.peek_r(), self.place.clone()) {
            plate(cv, r, 14.0);
            widgets::highlight(cv, r, 14.0, 0.04, self.fx.get(Hit::Peek));
            let go = self.hits.iter().find(|(_, h)| *h == Hit::PeekGo).map_or(r, |(r, _)| *r);
            let room = go.0 - r.0 - 26.0;
            self.text.draw_fit(cv, &p.name, r.0 + 16.0, r.1 + 28.0, 15.0, Weight::Medium, fg, room);
            let away = self.away(&p);
            let sub = if p.address.is_empty() { away } else if away.is_empty() { p.address.clone() } else { format!("{away} \u{b7} {}", p.address) };
            self.text.draw_fit(cv, &sub, r.0 + 16.0, r.1 + 47.0, 12.0, Weight::Regular, muted, room);
            Button::new(t("action.directions"), ButtonKind::Primary).icon(icons::route).paint(cv, &mut self.text, go, self.fx.get(Hit::PeekGo));
        }
        if self.nav.is_some() {
            self.paint_nav(cv, plate);
        }
    }

    /// The banner with the next maneuver and the card with what is left.
    fn paint_nav(&mut self, cv: &mut Canvas, plate: impl Fn(&mut Canvas, R, f32)) {
        let th = theme::current();
        let (fg, muted, ink) = (th.color("palette.text"), th.color("palette.muted"), self.route_ink());
        let m = self.map_r;
        let Some(n) = &self.nav else { return };
        let miles = self.set.miles();
        let (route, p) = (n.session.route(), n.session.progress.as_ref());
        let at = p.map_or(1, |p| p.step_index).min(route.steps.len().saturating_sub(1));
        let step = route.steps.get(at);
        let (icon_name, big, small) = if n.arrived.is_some() {
            ("ui/flag", t("nav.arrived").to_string(), n.session.destination.name.clone())
        } else if n.session.rerouting {
            ("ui/refresh", t("nav.rerouting").to_string(), String::new())
        } else if let Some(s) = step {
            (maneuver_icon(s), fmt::distance(p.map_or(s.distance_m, |p| p.to_maneuver_m), miles), step_text(s))
        } else {
            return;
        };
        let w = (m.2 - 20.0).min(460.0);
        let mut lines = Vec::new();
        self.text.wrap(&small, 14.0, Weight::Regular, w - 88.0, &mut lines);
        lines.truncate(2);
        let then = route.steps.get(at + 1).filter(|x| n.arrived.is_none() && !n.session.rerouting && x.kind != "arrive" && step.is_some_and(|s| s.distance_m < 250.0));
        let h = 46.0 + lines.len() as f32 * lite_ui::theme::line(19.0) + if then.is_some() { 24.0 } else { 0.0 };
        let r = (m.0 + 10.0, m.1 + 10.0, w, h.max(64.0));
        plate(cv, r, 14.0);
        icon::draw(cv, icon_name, r.0 + 38.0, r.1 + 34.0, 38.0, ink);
        let x = r.0 + 74.0;
        self.text.draw_fit(cv, &big, x, r.1 + 30.0, 22.0, Weight::Medium, fg, w - 88.0);
        let mut y = r.1 + 51.0;
        for &(a, b) in &lines {
            self.text.draw(cv, small.get(a..b).unwrap_or(""), x, y, 14.0, Weight::Regular, fg);
            y += lite_ui::theme::line(19.0);
        }
        if let Some(s) = then {
            let e = self.text.draw(cv, t("nav.then"), x, y + 4.0, 13.0, Weight::Medium, muted);
            icon::draw(cv, maneuver_icon(s), e + 16.0, y, 16.0, fg);
        }
        // Time, distance and arrival.
        let left = p.map_or(route.duration_s, |p| p.remaining_s);
        let stats: Vec<(String, &str)> = match n.arrived {
            Some((_, at)) => vec![(fmt::clock(at), t("nav.arrival"))],
            None => vec![
                (fmt::duration(left), t("nav.left")),
                (fmt::distance(p.map_or(route.distance_m, |p| p.remaining_m), miles), ""),
                (fmt::clock(chrono::Local::now() + chrono::Duration::seconds(left as i64)), t("nav.arrival")),
            ],
        };
        let widths: Vec<f32> = stats.iter().map(|(v, l)| self.text.width(v, 18.0, Weight::Medium).max(self.text.width(l, 11.5, Weight::Regular)) + 22.0).collect();
        let w = (widths.iter().sum::<f32>() + 14.0).min(m.2 - CTRL - 30.0);
        let r = (m.0 + 10.0, m.1 + m.3 - 68.0, w, 58.0);
        plate(cv, r, 14.0);
        let mut x = r.0 + 16.0;
        for ((v, l), w) in stats.iter().zip(widths) {
            let y = if l.is_empty() { r.1 + 35.0 } else { r.1 + 28.0 };
            self.text.draw_fit(cv, v, x, y, 18.0, Weight::Medium, fg, (r.0 + r.2 - x - 6.0).max(0.0));
            self.text.draw(cv, l, x, r.1 + 46.0, 11.5, Weight::Regular, muted);
            x += w;
        }
    }

    pub fn ask_confirm(&mut self, msg: String, ok: &str, what: Ask2) {
        let mut c = lite_ui::dialog::Confirm::new(msg, ok, t("action.close"), true);
        c.layout(&self.text, self.w, self.h);
        self.confirm = Some((c, what));
    }

    /// The map area and a little around it, for damage.
    pub fn around(r: R) -> R {
        grow(r, 4.0)
    }
}

/// A pin with its tip at (`x`, `y`).
fn pin(cv: &mut Canvas, x: f32, y: f32, c: Color) {
    let drop = |r: f32, tip: f32| {
        let mut pb = PathBuilder::new();
        let (cy, k) = (y - 21.0, 0.5523 * r);
        pb.move_to(x, y + tip);
        pb.cubic_to(x - 3.0, y - 6.0, x - r, cy + r * 0.75, x - r, cy);
        pb.cubic_to(x - r, cy - k, x - k, cy - r, x, cy - r);
        pb.cubic_to(x + k, cy - r, x + r, cy - k, x + r, cy);
        pb.cubic_to(x + r, cy + r * 0.75, x + 3.0, y - 6.0, x, y + tip);
        pb.close();
        pb.finish()
    };
    for (r, tip, color) in [(12.5, 1.5, Color::WHITE), (11.0, 0.0, c)] {
        if let Some(p) = drop(r, tip) {
            cv.fill_path(&p, &paint(color), FillRule::Winding, Transform::identity(), None);
        }
    }
    fill_circle(cv, x, y - 21.0, 4.2, Color::WHITE);
}

/// The traveller: a dot with the way it faces, an arrow while navigating.
fn puck(cv: &mut Canvas, x: f32, y: f32, up: Option<f32>, nav: bool, c: Color) {
    let shape = |pts: &[(f32, f32)]| {
        let mut pb = PathBuilder::new();
        for (i, p) in pts.iter().enumerate() {
            if i == 0 { pb.move_to(p.0, p.1) } else { pb.line_to(p.0, p.1) }
        }
        pb.close();
        pb.finish()
    };
    let turn = Transform::from_rotate(up.unwrap_or(0.0)).post_translate(x, y);
    if nav {
        fill_circle(cv, x, y, 18.0, Color::WHITE);
        if let Some(p) = shape(&[(0.0, -12.0), (9.0, 9.0), (0.0, 4.5), (-9.0, 9.0)]) {
            cv.fill_path(&p, &paint(c), FillRule::Winding, turn, None);
        }
        return;
    }
    if up.is_some() {
        if let Some(p) = shape(&[(0.0, -20.0), (7.0, -8.0), (-7.0, -8.0)]) {
            cv.fill_path(&p, &paint(fade(c, 0.7)), FillRule::Winding, turn, None);
        }
    }
    fill_circle(cv, x, y, 9.5, Color::WHITE);
    fill_circle(cv, x, y, 7.0, c);
}
