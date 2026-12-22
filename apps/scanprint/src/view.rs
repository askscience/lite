//! Scan & Print's layout and painting.

use lite_scanprint_core::sane::SourceKind;
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::color::fade;
use lite_ui::compact::{self, Action};
use lite_ui::feedback::{self, Empty};
use lite_ui::imageview::{paint_scaled, Quality};
use lite_ui::menu::select_button;
use lite_ui::panes::{self, Frame};
use lite_ui::tabs::{self, Tab};
use lite_ui::tiny_skia::Color;
use lite_ui::{chrome, i18n, icon, inside, theme, Canvas, Text, Weight, R};

use crate::panel::label_of;
use crate::{icons, t, Choose, Hit, Pane, ScanPrint};

pub const BAR: f32 = 52.0;
const HEAD: f32 = 46.0;
const STRIP: f32 = 112.0;

impl ScanPrint {
    pub fn compact(&self) -> bool {
        compact::is_compact(self.w)
    }

    pub fn tabs(&self) -> [Tab<'static>; 3] {
        [
            Tab { label: t("section.devices"), icon: icons::printer },
            Tab { label: t("section.queue"), icon: icons::queue },
            Tab { label: t("section.scan"), icon: icons::scanner },
        ]
    }

    pub fn actions(&self) -> Vec<Action<'static, Hit>> {
        let mut v = Vec::new();
        if self.section == 2 {
            if self.compact() {
                // Its button in the settings may be out of sight.
                v.push(Action::icon(Hit::Scan, icons::scanner, t("scan.scan")).disabled(self.scan.ready.is_none() || self.scan.busy.is_some()).keep());
            }
            let none = self.scan.pictures.pages.is_empty() || self.scan.busy.is_some() || self.scan.saving;
            v.push(Action::button(Hit::Save, t("scan.save"), ButtonKind::Primary).with_icon(icons::save).disabled(none).keep());
        }
        let label = match self.section {
            0 => t("action.lookAgain"),
            1 => t("action.refresh"),
            _ => t("scan.lookAgain"),
        };
        v.push(Action::icon(Hit::Refresh, icons::refresh, label).keep());
        v
    }

    pub fn menu_list(&self) -> Vec<(Hit, chrome::MenuEntry)> {
        let mut v = chrome::from_tabs(&self.tabs(), self.section, |i| Hit::Section(i as u8));
        v.extend(chrome::from_actions(&self.actions()));
        v
    }

    fn stacked(&self) -> bool {
        self.panes.is_stacked() && self.section == 0
    }

    pub fn shows(&self, p: Pane) -> bool {
        match self.section {
            0 => !self.stacked() || self.panes.top() == p,
            1 => p == Pane::List,
            _ => true,
        }
    }

    pub fn detail_body(&self) -> R {
        let d = self.detail_r;
        if self.stacked() {
            (d.0, d.1 + HEAD, d.2, (d.3 - HEAD).max(0.0))
        } else {
            d
        }
    }

    pub fn relayout(&mut self, cx: &mut lite_ui::app::Cx<Self>) {
        self.layout();
        cx.mark(self.win);
    }

    pub fn layout(&mut self) {
        if self.w <= 0.0 {
            return;
        }
        self.panes.resize(self.w);
        let compact = self.compact();
        let cy = BAR / 2.0;
        (self.bar.gap, self.bar.icon_w, self.bar.icon_size) = (4.0, 34.0, 18.0);
        let acts = self.actions();
        let tools = if self.section == 2 { if compact { 114.0 } else { 160.0 } } else { 40.0 };
        self.bar.layout(&self.text, &acts, (self.w - tools - 10.0, cy - 16.0, tools, 32.0), compact);
        let tabs = self.tabs();
        let full: f32 = 3.0 * (tabs.iter().map(|t| self.text.width(t.label, 13.0, Weight::Medium)).fold(0.0, f32::max) + 44.0);
        let room = self.w - tools - 20.0 - chrome::INSET;
        self.tabs_labels = !compact && full <= room;
        self.tabs_r = (chrome::INSET, cy - 16.0, if self.tabs_labels { full } else { 132.0f32.min(room) }.round(), 32.0);
        let body = (0.0, BAR, self.w, (self.h - BAR).max(0.0));
        let side = (self.w * 0.38).clamp(280.0, 360.0).round();
        (self.list_r, self.detail_r) = match self.section {
            0 if self.stacked() => (body, body),
            1 => {
                let w = self.w.min(760.0);
                ((((self.w - w) / 2.0).round(), BAR, w, body.3), body)
            }
            // The glass over the settings when narrow.
            2 if self.panes.is_stacked() => {
                let top = (body.3 * 0.46).round();
                ((0.0, BAR + top + 1.0, self.w, body.3 - top - 1.0), (0.0, BAR, self.w, top))
            }
            _ => ((0.0, BAR, side, body.3), (side + 1.0, BAR, self.w - side - 1.0, body.3)),
        };
        self.build();
        self.scan_layout();
        if let Some((c, _)) = &mut self.confirm {
            c.layout(&self.text, self.w, self.h);
        }
        if let Some((p, _)) = &mut self.prompt {
            p.layout(&self.text, self.w, self.h);
        }
    }

    /// The glass, the strip of pages and their buttons.
    fn scan_layout(&mut self) {
        self.hits.clear();
        if self.stacked() && self.shows(Pane::Detail) {
            self.hits.push(((self.detail_r.0 + 8.0, self.detail_r.1 + 6.0, 34.0, 34.0), Hit::Back));
        }
        if self.section != 2 {
            return;
        }
        let a = self.detail_r;
        let n = self.scan.pictures.pages.len();
        let strip = if n > 0 { STRIP } else { 0.0 };
        let s = &mut self.scan;
        let sizes = s.pictures.pages.iter().map(|(p, _)| (p.width as f32, p.height as f32)).collect();
        s.strip.thumb = 60.0;
        s.strip.set_view((a.0, a.1 + a.3 - 82.0, a.2, 82.0), true);
        s.strip.set_pages(sizes, Vec::new());
        s.strip.active = s.strip.active.min(n.saturating_sub(1));
        if n > 0 {
            let y = a.1 + a.3 - STRIP;
            let mut x = a.0 + a.2 - 12.0;
            for h in [Hit::PagesClear, Hit::PageDelete, Hit::PageForward, Hit::PageBack] {
                x -= 32.0;
                self.hits.push(((x, y, 30.0, 30.0), h));
            }
        }
        let room = (a.0 + 16.0, a.1 + 14.0, a.2 - 32.0, a.3 - strip - 28.0);
        let ratio = s.ratio();
        let w = room.2.min(room.3 * ratio).max(20.0);
        let h = w / ratio;
        s.glass = ((room.0 + (room.2 - w) / 2.0).round(), (room.1 + (room.3 - h) / 2.0).round(), w.round(), h.round());
        if s.busy.is_some() {
            let g = s.glass;
            let bw = Button::new(t("scan.cancel"), ButtonKind::Secondary).width(&self.text);
            self.hits.push(((g.0 + (g.2 - bw) / 2.0, g.1 + g.3 / 2.0 + 24.0, bw, 34.0), Hit::CancelScan));
        } else if s.area.is_some() && s.source == SourceKind::Flatbed {
            self.hits.push(((s.glass.0 + s.glass.2 - 36.0, s.glass.1 + 4.0, 32.0, 32.0), Hit::Whole));
        }
        if !s.saved.is_empty() && n == 0 && s.busy.is_none() {
            let bw = Button::new(t("scan.showInFiles"), ButtonKind::Secondary).icon(icons::folder).width(&self.text);
            self.hits.push(((a.0 + (a.2 - bw) / 2.0, a.1 + a.3 - 46.0, bw, 34.0), Hit::ShowFiles));
        }
    }

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let modal = self.prompt.as_ref().map(|p| (p.0.ok_r, p.0.cancel_r)).or(self.confirm.as_ref().map(|c| (c.0.ok_r, c.0.cancel_r)));
        if let Some((ok, cancel)) = modal {
            return if inside(ok, x, y) {
                Some(Hit::DlgOk)
            } else if inside(cancel, x, y) {
                Some(Hit::DlgCancel)
            } else {
                None
            };
        }
        if let Some(p) = &self.print {
            let m = p.modal?;
            if inside(m.close, x, y) {
                return Some(Hit::CloseDialog);
            }
            if let Some(r) = p.picture_r.filter(|_| p.pages > 1) {
                for (b, h) in [((r.0, r.1 + r.3 + 6.0, 34.0, 34.0), Hit::PrevPage), ((r.0 + r.2 - 34.0, r.1 + r.3 + 6.0, 34.0, 34.0), Hit::NextPage)] {
                    if inside(b, x, y) {
                        return Some(h);
                    }
                }
            }
            return p.foot.hit(x, y).or_else(|| p.col.hit(x, y));
        }
        if y < BAR {
            if let Some((_, k)) = self.bar.hits().find(|(r, _)| inside(*r, x, y)) {
                return Some(k.unwrap_or(Hit::More));
            }
            return (0..3).find(|&i| inside(tabs::rect(self.tabs_r, 3, i), x, y)).map(|i| Hit::Section(i as u8));
        }
        if let Some((_, h)) = self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)) {
            return Some(*h);
        }
        if self.shows(Pane::List) && !(self.stacked() && self.panes.top() == Pane::Detail) {
            if let Some(h) = self.list.hit(x, y) {
                return Some(h);
            }
        }
        if self.section == 0 && self.shows(Pane::Detail) {
            return self.detail.hit(x, y);
        }
        if self.section == 2 {
            if let Some(i) = self.scan.strip.at(x, y) {
                return Some(Hit::Page(i as u16));
            }
            let g = lite_ui::geom::inflate(self.scan.glass, 8.0);
            if inside(g, x, y) && self.scan.busy.is_none() && self.scan.ready.is_some() && self.scan.source == SourceKind::Flatbed {
                return Some(Hit::Glass);
            }
        }
        None
    }

    pub fn rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Section(i) => Some(tabs::rect(self.tabs_r, 3, i as usize)),
            Hit::DlgOk => self.prompt.as_ref().map(|p| p.0.ok_r).or(self.confirm.as_ref().map(|c| c.0.ok_r)),
            Hit::DlgCancel => self.prompt.as_ref().map(|p| p.0.cancel_r).or(self.confirm.as_ref().map(|c| c.0.cancel_r)),
            Hit::CloseDialog => self.print.as_ref().and_then(|p| p.modal).map(|m| m.close),
            Hit::Glass => None,
            Hit::Page(i) => self.scan.strip.slot(i as usize),
            Hit::PrevPage | Hit::NextPage => self.print.as_ref().and_then(|p| p.picture_r).map(|r| (r.0, r.1 + r.3, r.2, 44.0)),
            _ => {
                let own = self.print.as_ref().and_then(|p| p.col.rect_of(h).or_else(|| p.foot.rect_of(h)));
                own.or_else(|| self.hits.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)).or_else(|| self.bar.rect_of(h)).or_else(|| self.list.rect_of(h)).or_else(|| self.detail.rect_of(h))
            }
        }
    }

    pub fn mark_hit(&self, cx: &mut lite_ui::app::Cx<Self>, h: Hit) {
        if let Some(r) = self.rect_of(h) {
            cx.mark_area(self.win, lite_ui::geom::inflate(r, 6.0));
        }
    }

    /// The areas where something turns now.
    pub fn spinning(&self) -> Vec<R> {
        let mut v = Vec::new();
        if let Some(p) = &self.print {
            v.extend(p.col.spinner_rect());
            if p.picture.is_none() && p.error.is_none() {
                v.extend(p.picture_r);
            }
            return v;
        }
        if self.shows(Pane::List) {
            v.extend(self.list.spinner_rect());
        }
        if self.section == 2 && self.scan.busy.is_some() {
            let g = self.scan.glass;
            v.push((g.0 + g.2 / 2.0 - 20.0, g.1 + g.3 / 2.0 - 40.0, 40.0, 40.0));
        }
        v
    }

    // ---------- painting ----------

    pub fn paint_all(&mut self, cv: &mut Canvas) {
        let th = theme::current();
        lite_ui::glass::fill_window(cv, th.color("palette.panel"));
        let acts = self.actions();
        let (tabs, sep) = (self.tabs(), th.color("control.separator"));
        {
            let fx = &self.fx;
            self.bar.paint(cv, &mut self.text, &acts, |k| fx.get(k), fx.get(Hit::More));
            tabs::paint(cv, &mut self.text, self.tabs_r, &tabs, self.section, self.tabs_labels, |i| fx.get(Hit::Section(i as u8)));
        }
        fill_rect(cv, 0.0, BAR - 1.0, self.w, 1.0, sep);
        let body = (0.0, BAR, self.w, (self.h - BAR).max(0.0));
        match self.section {
            0 if self.stacked() => match self.panes.frame(self.w) {
                Frame::Still(p) => self.paint_pane(cv, p),
                Frame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under);
                    panes::edge(cv, body, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, body.0, body.1, body.2, body.3, fade(th.color("palette.panel"), 1.0));
                        self.paint_pane(cv, over)
                    });
                }
            },
            0 => {
                self.paint_pane(cv, Pane::List);
                fill_rect(cv, self.detail_r.0 - 1.0, BAR, 1.0, body.3, sep);
                self.paint_pane(cv, Pane::Detail);
            }
            1 => self.paint_pane(cv, Pane::List),
            _ => {
                self.paint_pane(cv, Pane::List);
                if self.panes.is_stacked() {
                    fill_rect(cv, 0.0, self.list_r.1 - 1.0, self.w, 1.0, sep);
                } else {
                    fill_rect(cv, self.detail_r.0 - 1.0, BAR, 1.0, body.3, sep);
                }
                self.paint_glass(cv);
            }
        }
        if self.bar.menu_open() {
            let fx = &self.fx;
            self.bar.paint_menu(cv, &mut self.text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
        }
        if self.print.is_some() {
            self.paint_dialog(cv);
        }
        if let Some((m, _)) = &self.menu {
            let fx = &self.fx;
            m.paint(cv, &mut self.text, |i| fx.get(Hit::MenuRow(i as u16)), |cv, x, y| lite_ui::icons::check(cv, x, y, 16.0, th.color("palette.accent")));
        }
        let win = (0.0, 0.0, self.w, self.h);
        let hover = [self.fx.get(Hit::DlgCancel), self.fx.get(Hit::DlgOk)];
        if let Some((c, _)) = &self.confirm {
            c.paint(cv, &mut self.text, win, hover);
        }
        if let Some((p, _)) = &self.prompt {
            p.paint(cv, &mut self.text, win, hover);
        }
        let tr = self.toast.place(&self.text, self.w, self.h);
        if cv.visible(tr.0, tr.1, tr.2, tr.3) {
            self.toast.paint(cv, &mut self.text);
        }
    }

    fn paint_pane(&mut self, cv: &mut Canvas, p: Pane) {
        let fx = &self.fx;
        if p == Pane::Detail {
            if self.panes.is_stacked() {
                let r = self.detail_r;
                panes::back_button(cv, r.0 + 25.0, r.1 + 23.0, fx.get(Hit::Back));
                let title = label_of(self.current());
                self.text.draw_fit(cv, &title, r.0 + 48.0, r.1 + 29.0, 16.0, Weight::Medium, theme::current().color("palette.text"), r.2 - 64.0);
            }
            return self.detail.paint(cv, &mut self.text, |k| fx.get(k), |_, _, _, _| {});
        }
        let scanner = self.scan.name().unwrap_or("").to_string();
        let dpi = i18n::tf("plugin.scanprint.scan.dpi", &[("dpi", &self.scan.dpi.to_string())]);
        let open = self.menu.as_ref().map(|m| m.1);
        self.list.paint(cv, &mut self.text, |k| fx.get(k), |cv, text, k, r| match k {
            Hit::PickScanner => select(cv, text, r, &scanner, fx.get(k), open == Some(Choose::Scanner)),
            Hit::Dpi => select(cv, text, r, &dpi, fx.get(k), open == Some(Choose::Dpi)),
            _ => {}
        });
    }

    fn paint_glass(&mut self, cv: &mut Canvas) {
        let a = self.detail_r;
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let s = &self.scan;
        let g = s.glass;
        let feeder = s.source != SourceKind::Flatbed;
        fill_rrect(cv, g.0 - 1.0, g.1 - 1.0, g.2 + 2.0, g.3 + 2.0, 6.0, th.color("control.separator"));
        match &s.pictures.preview {
            Some(p) if !feeder => paint_scaled(cv, p.as_ref(), g, g, Quality::Best),
            _ => {
                fill_rrect(cv, g.0, g.1, g.2, g.3, 5.0, th.color("control.field"));
                if s.busy.is_none() {
                    let (icon, title, body): (lite_ui::icons::IconFn, _, _) = if feeder { (icons::scanner, t("scan.source.feeder"), t("scan.feederHint")) } else { (icons::scanner, t("scan.emptyTitle"), t("scan.emptyBody")) };
                    let mut e = Empty::default();
                    let h = e.layout(&self.text, body, g.2 - 16.0);
                    if h < g.3 {
                        e.paint(cv, &mut self.text, (g.0 + 8.0, g.1 + (g.3 - h) / 2.0, g.2 - 16.0, h), icon, title, body);
                    }
                }
            }
        }
        if let (Some([x, y, w, h]), false) = (s.area, feeder) {
            let r = (g.0 + x * g.2, g.1 + y * g.3, w * g.2, h * g.3);
            let veil = Color::from_rgba8(0, 0, 0, 110);
            // What is left out, dimmed.
            fill_rect(cv, g.0, g.1, g.2, r.1 - g.1, veil);
            fill_rect(cv, g.0, r.1 + r.3, g.2, g.1 + g.3 - r.1 - r.3, veil);
            fill_rect(cv, g.0, r.1, r.0 - g.0, r.3, veil);
            fill_rect(cv, r.0 + r.2, r.1, g.0 + g.2 - r.0 - r.2, r.3, veil);
            for e in [(r.0, r.1, r.2, 1.5), (r.0, r.1 + r.3 - 1.5, r.2, 1.5), (r.0, r.1, 1.5, r.3), (r.0 + r.2 - 1.5, r.1, 1.5, r.3)] {
                fill_rect(cv, e.0, e.1, e.2, e.3, accent);
            }
            for (cx, cy) in [(r.0, r.1), (r.0 + r.2, r.1), (r.0, r.1 + r.3), (r.0 + r.2, r.1 + r.3)] {
                fill_circle(cv, cx, cy, 6.0, Color::WHITE);
                fill_circle(cv, cx, cy, 4.5, accent);
            }
        }
        if let Some(preview) = s.busy {
            fill_rrect(cv, g.0, g.1, g.2, g.3, 5.0, fade(th.color("palette.panel"), 0.82));
            let (cx, cy) = (g.0 + g.2 / 2.0, g.1 + g.3 / 2.0);
            feedback::spinner(cv, cx, cy - 20.0, 26.0, feedback::spinner_angle(self.born.elapsed()), muted);
            self.text.draw_center(cv, if preview { t("scan.previewing") } else { t("scan.scanning") }, cx, cy + 14.0, 14.0, Weight::Medium, fg);
        }
        for (r, h) in &self.hits {
            let k = self.fx.get(*h);
            match h {
                Hit::CancelScan => Button::new(t("scan.cancel"), ButtonKind::Secondary).paint(cv, &mut self.text, *r, k),
                Hit::ShowFiles => Button::new(t("scan.showInFiles"), ButtonKind::Secondary).icon(icons::folder).paint(cv, &mut self.text, *r, k),
                Hit::Whole => {
                    fill_circle(cv, r.0 + 16.0, r.1 + 16.0, 16.0, fade(th.color("palette.panel"), 0.9));
                    lite_ui::button::tool_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, icons::expand, fg, k);
                }
                Hit::PageBack | Hit::PageForward | Hit::PageDelete | Hit::PagesClear => {
                    let name = match h {
                        Hit::PageBack => "ui/chevron-left",
                        Hit::PageForward => "ui/chevron-right",
                        Hit::PageDelete => "ui/close",
                        _ => "ui/trash",
                    };
                    lite_ui::button::icon_button(cv, r.0 + 15.0, r.1 + 15.0, 30.0, k);
                    icon::draw(cv, name, r.0 + 15.0, r.1 + 15.0, 17.0, muted);
                }
                _ => {}
            }
        }
        let n = s.pictures.pages.len();
        if n > 0 {
            let y = a.1 + a.3 - STRIP;
            fill_rect(cv, a.0, y - 4.0, a.2, 1.0, th.color("control.separator"));
            let label = i18n::tf("plugin.scanprint.scan.pagesCount", &[("count", &n.to_string())]);
            self.text.draw(cv, &label, a.0 + 14.0, y + 20.0, 12.5, Weight::Medium, muted);
            let (pages, fx) = (&s.pictures.pages, &self.fx);
            s.strip.paint(cv, &mut self.text, |i| fx.get(Hit::Page(i as u16)), |cv, i, r| {
                if let Some((_, Some(pm))) = pages.get(i) {
                    paint_scaled(cv, pm.as_ref(), r, r, Quality::Best);
                }
            });
        }
    }

    fn paint_dialog(&mut self, cv: &mut Canvas) {
        let Some(p) = &self.print else { return };
        let Some(m) = p.modal else { return };
        let th = theme::current();
        let title = format!("{} \u{b7} {}", i18n::t("print.title"), p.title);
        m.paint(cv, &mut self.text, (self.w, self.h), &title, self.fx.get(Hit::CloseDialog));
        if let Some(r) = p.picture_r {
            let pic = p.picture.as_ref().map(|(_, pm)| {
                let k = (r.2 / pm.width() as f32).min(r.3 / pm.height() as f32);
                let (w, h) = (pm.width() as f32 * k, pm.height() as f32 * k);
                ((r.0 + (r.2 - w) / 2.0, r.1, w, h), pm)
            });
            match pic {
                Some((d, pm)) => {
                    fill_rect(cv, d.0 - 1.0, d.1 - 1.0, d.2 + 2.0, d.3 + 2.0, th.color("control.separator"));
                    clipped(cv, d, |cv| paint_scaled(cv, pm.as_ref(), d, d, Quality::Best));
                }
                None => {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, th.color("control.field"));
                    feedback::spinner(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 22.0, feedback::spinner_angle(self.born.elapsed()), th.color("palette.muted"));
                }
            }
            if p.pages > 1 {
                let y = r.1 + r.3 + 23.0;
                for (x, name, h, on) in [(r.0 + 17.0, "ui/chevron-left", Hit::PrevPage, p.page > 0), (r.0 + r.2 - 17.0, "ui/chevron-right", Hit::NextPage, p.page + 1 < p.pages)] {
                    lite_ui::button::icon_button(cv, x, y, 34.0, if on { self.fx.get(h) } else { 0.0 });
                    icon::draw(cv, name, x, y, 18.0, th.color(if on { "palette.text" } else { "palette.faint" }));
                }
                let of = i18n::tf("print.pageOf", &[("page", &(p.page + 1).to_string()), ("total", &p.pages.to_string())]);
                self.text.draw_center(cv, &of, r.0 + r.2 / 2.0, y + 5.0, 12.5, Weight::Regular, th.color("palette.muted"));
            }
        }
        let device = label_of(self.dialog_device());
        let paper = self.dialog_paper().map(|p| p.1).unwrap_or_default();
        let open = self.menu.as_ref().map(|m| m.1);
        let fx = &self.fx;
        p.col.paint(cv, &mut self.text, |k| fx.get(k), |cv, text, k, r| match k {
            Hit::Destination => select(cv, text, r, &device, fx.get(k), open == Some(Choose::Destination)),
            Hit::Paper => select(cv, text, r, &paper, fx.get(k), open == Some(Choose::Paper)),
            Hit::PagesField => p.range.paint(cv, text, r, 13.5, "1-3, 5"),
            _ => {}
        });
        p.foot.paint(cv, &mut self.text, |k| fx.get(k), |_, _, _, _| {});
    }
}

fn select(cv: &mut Canvas, text: &mut Text, r: R, label: &str, hover: f32, open: bool) {
    let (x, y) = select_button(cv, text, r, label, hover, open);
    lite_ui::icons::chevron_down(cv, x, y, 16.0, theme::current().color("palette.muted"));
}
