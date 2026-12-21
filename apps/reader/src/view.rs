//! Layout and painting: the library (filters, search, the bar, the cover
//! grid), the reading view (the bar, the reflow note, the pages or the
//! scrolling column with highlights, search hits and the selection under the
//! text, the footer), the side panel, then the popovers, menus, dialogs, the
//! file chooser and the toast. Every part is placed in [`Reader::relayout`];
//! a paint draws only what the damaged area holds.

use lite_reader_core::store::BookRow;
use lite_ui::app::Cx;
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect, Canvas};
use lite_ui::color::{fade, rgba};
use lite_ui::compact::{self, Action};
use lite_ui::icons::IconFn;
use lite_ui::panes::{self, Frame};
use lite_ui::richtext::{self, Colors};
use lite_ui::tabs::{self, Tab as UiTab};
use lite_ui::text::Weight;
use lite_ui::tiny_skia::{Color, GradientStop, LinearGradient, Paint, PixmapPaint, Point, SpreadMode, Transform};
use lite_ui::{data as ldata, feedback, field, i18n, inside, theme, widgets, Text, R};

use crate::data::{Font, Margins, Settings, Theme};
use crate::pictures::{CoverKey, ImageKey};
use crate::reading::{Geo, Open, VPAD};
use crate::{icons, t, Act, Dialog, Footnote, Hit, Look, Pane, Reader, Tab, COLORS, SORTS, TABS};

pub const HEADER: f32 = 48.0;
const BTN: f32 = 32.0;
pub const FOOTER: f32 = 44.0;
const NOTE_H: f32 = 36.0;
pub const PANEL_W: f32 = 320.0;
pub const TABS_H: f32 = 48.0;
const FIND_H: f32 = 48.0;
const GRID_PAD: f32 = 16.0;
const GRID_GAP_X: f32 = 16.0;
const GRID_GAP_Y: f32 = 20.0;
const META_H: f32 = 66.0;
const LOOK_W: f32 = 300.0;

/// A row of the side panel.
#[derive(Clone, Debug)]
pub enum Row {
    /// A contents entry: its title, chapter, element, level.
    Toc(String, usize, Option<String>, u32),
    Bookmark(usize, Vec<String>),
    /// A highlight: its index, the quote's lines, the note's lines.
    Highlight(usize, Vec<String>, Vec<String>),
    Hit(usize, Vec<String>),
    Info(String),
    Empty(String, Vec<String>),
}

/// Where everything is.
#[derive(Default)]
pub struct Lay {
    pub compact: bool,
    pub header: R,
    pub back: R,
    pub title: R,
    pub tabs: R,
    pub labels: bool,
    pub search: R,
    pub body: R,
    /// The library: the grid's view, the cards (content coordinates), the cover size.
    pub grid: R,
    pub cards: Vec<R>,
    pub cover: (f32, f32),
    pub empty: R,
    /// The reading view.
    pub note: R,
    pub page: Geo,
    pub footer: R,
    pub track: R,
    pub panel: R,
    pub panel_list: R,
    pub find: R,
    pub rows: Vec<(f32, f32, Row)>,
    pub parts: Vec<(R, Hit)>,
    pub look_card: R,
    pub look: Vec<(R, Look)>,
    pub sel_bar: Option<R>,
}

pub fn c(key: &str) -> Color {
    theme::current().color(key)
}

/// The body text size, px (LiteAura: 1.0625rem at 100 %).
pub fn base_size(s: &Settings) -> f32 {
    (17.0 * s.size as f32 / 100.0).round()
}

pub fn row_title(b: &BookRow) -> String {
    if b.title.trim().is_empty() {
        b.file_name()
    } else {
        b.title.trim().to_string()
    }
}

/// The book's colors (LiteAura's reading themes; Auto follows the desktop).
#[derive(Clone, Copy)]
pub struct BookLook {
    pub bg: Color,
    pub fg: Color,
    pub muted: Color,
    pub link: Color,
}

pub fn book_look(theme_: Theme) -> BookLook {
    let hex = |r: u8, g: u8, b: u8| rgba(r, g, b, 1.0);
    match theme_ {
        Theme::Light => BookLook { bg: hex(0xfb, 0xfa, 0xf7), fg: hex(0x1f, 0x1f, 0x1f), muted: hex(0x6b, 0x6b, 0x6b), link: hex(0x2a, 0x5d, 0xb0) },
        Theme::Sepia => BookLook { bg: hex(0xf4, 0xec, 0xd8), fg: hex(0x5b, 0x46, 0x36), muted: hex(0x8a, 0x74, 0x60), link: hex(0x8a, 0x4b, 0x1c) },
        Theme::Dark => BookLook { bg: hex(0x15, 0x15, 0x15), fg: hex(0xd9, 0xd5, 0xcd), muted: hex(0x8d, 0x8a, 0x84), link: hex(0x8f, 0xb4, 0xff) },
        Theme::Auto => BookLook { bg: c("palette.panel"), fg: c("palette.text"), muted: c("palette.muted"), link: c("palette.accent") },
    }
}

fn with_alpha(c: Color, a: f32) -> Color {
    Color::from_rgba(c.red(), c.green(), c.blue(), a).unwrap_or(c)
}

pub fn mark_color(name: &str) -> Color {
    let (_, rgb, a) = COLORS.iter().find(|(n, _, _)| *n == name).copied().unwrap_or(COLORS[0]);
    rgba(rgb[0], rgb[1], rgb[2], a)
}

/// The library bar's actions.
pub fn lib_actions(me: &Reader) -> Vec<Action<'static, Act>> {
    vec![
        Action::button(Act::Import, t("plugin.reader.action.import"), ButtonKind::Primary).with_icon(icons::upload as IconFn).keep(),
        Action::icon(Act::Rescan, icons::refresh, t("plugin.reader.action.rescan")).disabled(me.scanning),
        Action::button(Act::Sort, t(SORTS[me.sort].1), ButtonKind::Ghost).with_icon(icons::chevron_down as IconFn),
    ]
}

/// The reading bar's actions (LiteAura's order; read aloud is not in Lite).
pub fn book_actions(me: &Reader) -> Vec<Action<'static, Act>> {
    let has = me.open.as_ref().is_some_and(|o| o.info.is_some());
    let marked = me.open.as_ref().is_some_and(|o| o.bookmark_here(&me.lay.page).is_some());
    let panel = |tab: Tab| me.panel == Some(tab);
    let mut v = vec![
        Action::icon(Act::Contents, icons::list, t("plugin.reader.action.contents")).active(panel(Tab::Contents)).disabled(!has),
        Action::icon(Act::Search, icons::search, t("plugin.reader.action.search")).active(panel(Tab::Search)).disabled(!has),
        Action::icon(Act::Bookmark, icons::pin, t("plugin.reader.action.bookmark")).active(marked).disabled(!has).keep(),
        Action::icon(Act::Highlights, icons::highlight, t("plugin.reader.action.highlights")).active(panel(Tab::Highlights)).disabled(!has),
        Action::icon(Act::Appearance, icons::type_, t("plugin.reader.action.appearance")).active(me.appearance).keep(),
        Action::icon(Act::Assistant, icons::assistant, t("plugin.reader.action.assistant")).disabled(!has),
    ];
    if me.open.as_ref().is_some_and(|o| o.info.as_ref().is_some_and(|i| i.reflowed)) {
        v.push(Action::icon(Act::Original, icons::file, t("plugin.reader.pdf.original")));
    }
    v
}

pub fn actions(me: &Reader) -> Vec<Action<'static, Act>> {
    if me.open.is_some() {
        book_actions(me)
    } else {
        lib_actions(me)
    }
}

pub fn filter_tabs(me: &Reader) -> Vec<UiTab<'static>> {
    let mut v = vec![
        UiTab { label: t("plugin.reader.filter.all"), icon: icons::grid },
        UiTab { label: t("plugin.reader.filter.reading"), icon: icons::eye },
        UiTab { label: t("plugin.reader.filter.finished"), icon: icons::check },
    ];
    if me.has_papers {
        v.push(UiTab { label: t("plugin.reader.filter.papers"), icon: icons::scientific });
    }
    v
}

fn panel_tabs() -> [UiTab<'static>; 4] {
    [
        UiTab { label: t("plugin.reader.tab.contents"), icon: icons::list },
        UiTab { label: t("plugin.reader.tab.bookmarks"), icon: icons::pin },
        UiTab { label: t("plugin.reader.tab.highlights"), icon: icons::highlight },
        UiTab { label: t("plugin.reader.tab.search"), icon: icons::search },
    ]
}

/// Where hit `h` is on screen (to repaint its hover).
pub fn rect_of(me: &Reader, h: Hit) -> Option<R> {
    match h {
        Hit::Act(a) => me.bar.rect_of(a),
        Hit::More => me.bar.more,
        Hit::Card(_) => Some(me.lay.grid),
        Hit::Row(_) | Hit::RowDelete(_) => Some(me.lay.panel_list),
        Hit::Look(_) => Some(me.lay.look_card),
        Hit::SelColor(_) | Hit::SelNote | Hit::SelCopy | Hit::SelAsk => me.lay.sel_bar,
        Hit::FootGo => me.footnote.as_ref().map(|f| f.card),
        _ => me.lay.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r),
    }
}

impl Reader {
    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        let (w, h) = (self.w, self.h);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let compact = compact::is_compact(w);
        let l = &mut self.lay;
        l.compact = compact;
        l.parts.clear();
        l.header = (0.0, 0.0, w, HEADER);
        let by = ((HEADER - BTN) / 2.0).round();
        let acts = actions(self);
        let l = &mut self.lay;
        if self.open.is_some() {
            // After the window controls (lite-ui's chrome).
            l.back = (lite_ui::chrome::INSET - 4.0, by, BTN, BTN);
            l.parts.push((l.back, Hit::Back));
            let title_min = if compact { 60.0 } else { 160.0 };
            let bar_x = l.back.0 + BTN + 8.0 + title_min;
            self.bar.layout(&self.text, &acts, (bar_x, by, (w - 8.0 - bar_x).max(BTN), BTN), compact);
            let bar_left = self.bar.area().map_or(w - 8.0, |r| r.0);
            let l = &mut self.lay;
            l.title = (l.back.0 + BTN + 8.0, 0.0, (bar_left - 8.0 - l.back.0 - BTN - 8.0).max(0.0), HEADER);
            l.tabs = (0.0, 0.0, 0.0, 0.0);
            l.search = (0.0, 0.0, 0.0, 0.0);
        } else {
            let ftabs = filter_tabs(self);
            let n = ftabs.len();
            let want = if compact { n as f32 * 40.0 } else { n as f32 * 104.0 };
            let l = &mut self.lay;
            l.tabs = (lite_ui::chrome::INSET, by, want.min(w * 0.45), BTN);
            l.labels = tabs::labels_shown(&self.text, l.tabs, &ftabs, compact);
            for i in 0..n {
                l.parts.push((tabs::rect(l.tabs, n, i), Hit::Filter(i as u8)));
            }
            let search_min = if compact { 110.0 } else { 180.0 };
            let bar_x = l.tabs.0 + l.tabs.2 + 8.0 + search_min;
            self.bar.layout(&self.text, &acts, (bar_x, by, (w - 8.0 - bar_x).max(BTN), BTN), compact);
            let bar_left = self.bar.area().map_or(w - 8.0, |r| r.0);
            let l = &mut self.lay;
            let sx = l.tabs.0 + l.tabs.2 + 8.0;
            l.search = (sx, by, (bar_left - 8.0 - sx).clamp(60.0, 340.0), BTN);
            l.parts.push((l.search, Hit::LibSearch));
            if let Some(cl) = field::search_parts(l.search, !self.query.is_empty()).clear {
                l.parts.push((cl, Hit::LibSearchClear));
            }
        }
        let l = &mut self.lay;
        l.body = (0.0, HEADER, w, (h - HEADER).max(0.0));
        if self.open.is_some() {
            self.layout_book();
        } else {
            self.layout_library();
        }
        if self.appearance {
            self.layout_look();
        }
        self.toast.place(&self.text, w, h);
        self.want();
        self.relayout_panel();
        cx.mark(self.id);
    }

    fn layout_library(&mut self) {
        let l = &mut self.lay;
        let body = l.body;
        l.grid = body;
        l.cards.clear();
        let min = if l.compact { 108.0 } else { 136.0 };
        let inner = body.2 - 2.0 * GRID_PAD;
        let cols = (((inner + GRID_GAP_X) / (min + GRID_GAP_X)).floor() as usize).max(1);
        let cw = ((inner - (cols - 1) as f32 * GRID_GAP_X) / cols as f32).floor();
        let ch = (cw * 1.5).round();
        l.cover = (cw, ch);
        for i in 0..self.books.len() {
            let (r, k) = (i / cols, i % cols);
            l.cards.push((GRID_PAD + k as f32 * (cw + GRID_GAP_X), GRID_PAD + r as f32 * (ch + META_H + GRID_GAP_Y), cw, ch + META_H));
        }
        let rows = self.books.len().div_ceil(cols);
        let content = 2.0 * GRID_PAD + rows as f32 * (ch + META_H + GRID_GAP_Y);
        self.lib_scroll.layout(content, body.3);
        if self.books.is_empty() {
            let searching = !self.query.is_empty() || self.filter != 0;
            let bw = body.2.min(460.0);
            let body_text = if searching { t("plugin.reader.empty.noMatchBody") } else { t("plugin.reader.empty.body") };
            let eh = self.empty.layout(&self.text, body_text, bw);
            let top = (body.1 + (body.3 - eh - 56.0) / 2.0).max(body.1 + 16.0).round();
            l.empty = ((body.2 - bw) / 2.0, top, bw, eh);
            if !searching {
                let b = Button::new(t("plugin.reader.action.import"), ButtonKind::Primary).icon(icons::upload);
                let w = b.width(&self.text);
                l.parts.push((((body.2 - w) / 2.0, top + eh + 12.0, w, 36.0), Hit::EmptyImport));
            }
        }
    }

    fn layout_book(&mut self) {
        let s = self.settings;
        let stacked = self.nav.is_stacked();
        let l = &mut self.lay;
        let body = l.body;
        let mut y = body.1;
        let reflowed = self.open.as_ref().is_some_and(|o| o.info.as_ref().is_some_and(|i| i.reflowed) && !o.note_closed);
        l.note = (0.0, y, body.2, if reflowed { NOTE_H } else { 0.0 });
        if reflowed {
            l.parts.push(((body.2 - 8.0 - BTN, y + 2.0, BTN, BTN), Hit::NoteClose));
        }
        y += l.note.3;
        let panel_w = if self.panel.is_some() && !stacked { PANEL_W.min(body.2 * 0.5) } else { 0.0 };
        l.panel = if stacked { body } else { (body.2 - panel_w, body.1, panel_w, body.3) };
        let main_w = body.2 - panel_w;
        l.footer = (0.0, body.1 + body.3 - FOOTER, main_w, FOOTER);
        l.track = (16.0, l.footer.1 + 4.0, (main_w - 32.0).max(10.0), 16.0);
        l.parts.push((l.track, Hit::Track));
        let area = (0.0, y, main_w, (l.footer.1 - y).max(0.0));
        let base = base_size(&s);
        let frac = match s.margins {
            Margins::Narrow => 0.04,
            Margins::Normal => 0.08,
            Margins::Wide => 0.14,
        };
        let pad = (area.2 * frac).clamp(16.0, 160.0).round();
        let content = (area.2 - 2.0 * pad).max(40.0);
        let page_h = (area.3 - 2.0 * VPAD).max(40.0).floor();
        let g = if s.paged {
            let gap = 2.0 * pad;
            let spread = content >= 860.0 && content / area.3.max(1.0) > 1.25;
            let col_w = if spread { ((content - gap) / 2.0).floor() } else { content.floor() };
            Geo { area, paged: true, cols: if spread { 2 } else { 1 }, col_w, gap, x0: area.0 + pad, top: area.1 + VPAD, page_h }
        } else {
            let col_w = content.min(44.0 * base).floor();
            Geo { area, paged: false, cols: 1, col_w, gap: 0.0, x0: (area.0 + (area.2 - col_w) / 2.0).round(), top: area.1 + VPAD, page_h }
        };
        let old = l.page;
        l.page = g;
        if old != g {
            if let Some(o) = self.open.as_mut() {
                o.settle(&g);
            }
        }
        // The panel: its tabs, the find field, the list.
        if self.panel.is_some() {
            let l = &mut self.lay;
            let p = l.panel;
            let lead = if stacked { 8.0 + BTN + 4.0 } else { 12.0 };
            let close_w = if stacked { 0.0 } else { BTN + 4.0 };
            let tabs_r = (p.0 + lead, p.1 + 8.0, (p.2 - lead - 12.0 - close_w).max(60.0), BTN);
            for i in 0..4 {
                l.parts.push((tabs::rect(tabs_r, 4, i), Hit::PanelTab(i as u8)));
            }
            let close = if stacked { (p.0 + 8.0, p.1 + 8.0, BTN, BTN) } else { (tabs_r.0 + tabs_r.2 + 4.0, p.1 + 8.0, BTN, BTN) };
            l.parts.push((close, Hit::PanelClose));
            let mut top = p.1 + TABS_H;
            l.find = (0.0, 0.0, 0.0, 0.0);
            if self.panel == Some(Tab::Search) {
                l.find = (p.0 + 12.0, top + 4.0, p.2 - 24.0, BTN + 2.0);
                l.parts.push((l.find, Hit::FindField));
                if let Some(cl) = field::search_parts(l.find, !self.find.is_empty()).clear {
                    l.parts.push((cl, Hit::FindClear));
                }
                top += FIND_H;
            }
            if self.panel == Some(Tab::Highlights) && self.open.as_ref().is_some_and(|o| !o.highlights.is_empty()) {
                l.parts.push(((p.0 + p.2 - 12.0 - BTN, top + 2.0, BTN, BTN), Hit::Export));
                top += 40.0;
            }
            l.panel_list = (p.0, top, p.2, (p.1 + p.3 - top).max(0.0));
        }
    }

    /// The side panel's rows for its width (wrapped once here, painted from here).
    pub fn relayout_panel(&mut self) {
        let Some(tab) = self.panel else {
            self.lay.rows.clear();
            return;
        };
        let Some(o) = &self.open else { return };
        let w = self.lay.panel_list.2 - 24.0;
        if w <= 40.0 {
            return;
        }
        let text = &self.text;
        let wrap = |s: &str, size: f32, weight: Weight, max_w: f32, lines: usize| -> Vec<String> {
            let mut r = Vec::new();
            text.wrap(s, size, weight, max_w, &mut r);
            let mut v: Vec<String> = r.iter().filter_map(|&(a, b)| s.get(a..b)).map(|l| l.trim().to_string()).collect();
            if v.len() > lines {
                v.truncate(lines);
                if let Some(l) = v.last_mut() {
                    l.push('…');
                }
            }
            v
        };
        let mut rows: Vec<(f32, f32, Row)> = Vec::new();
        let mut y = 4.0;
        let mut push = |h: f32, r: Row, y: &mut f32| {
            rows.push((*y, h, r));
            *y += h;
        };
        let empty = |title: &'static str, body: &'static str, y: &mut f32, push: &mut dyn FnMut(f32, Row, &mut f32)| {
            let lines = wrap(t(body), 13.0, Weight::Regular, w - 16.0, 6);
            push(56.0 + lines.len() as f32 * 18.0, Row::Empty(t(title).to_string(), lines), y);
        };
        match tab {
            Tab::Contents => {
                let Some(info) = &o.info else { return };
                if info.toc.is_empty() {
                    for (i, _) in info.chapters.iter().enumerate() {
                        push(36.0, Row::Toc(o.chapter_title(i), i, None, 0), &mut y);
                    }
                } else {
                    for e in &info.toc {
                        push(36.0, Row::Toc(e.title.trim().to_string(), e.chapter, e.anchor.clone(), e.level.min(4)), &mut y);
                    }
                }
            }
            Tab::Bookmarks => {
                if o.bookmarks.is_empty() {
                    empty("plugin.reader.empty.bookmarks", "plugin.reader.empty.bookmarksBody", &mut y, &mut push);
                }
                for (i, b) in o.bookmarks.iter().enumerate() {
                    let ex = wrap(b["excerpt"].as_str().unwrap_or(""), 12.5, Weight::Regular, w - BTN - 12.0, 2);
                    push(34.0 + ex.len() as f32 * 17.0 + 10.0, Row::Bookmark(i, ex), &mut y);
                }
            }
            Tab::Highlights => {
                if o.highlights.is_empty() {
                    empty("plugin.reader.empty.highlights", "plugin.reader.empty.highlightsBody", &mut y, &mut push);
                }
                for (i, hl) in o.highlights.iter().enumerate() {
                    let q = wrap(hl["quote"].as_str().unwrap_or(""), 13.0, Weight::Regular, w - BTN - 20.0, 4);
                    let n = wrap(hl["note"].as_str().unwrap_or(""), 12.5, Weight::Regular, w - BTN - 20.0, 4);
                    push(30.0 + q.len() as f32 * 18.0 + n.len() as f32 * 17.0 + if n.is_empty() { 8.0 } else { 14.0 }, Row::Highlight(i, q, n), &mut y);
                }
            }
            Tab::Search => {
                if o.searching {
                    push(40.0, Row::Info(t("plugin.reader.steps.search").to_string()), &mut y);
                } else if !o.searched.is_empty() {
                    let n = o.hits.len();
                    if n == 0 {
                        let lines = wrap(t("plugin.reader.empty.noMatchBody"), 13.0, Weight::Regular, w - 16.0, 4);
                        push(56.0 + lines.len() as f32 * 18.0, Row::Empty(t("plugin.reader.empty.noMatch").to_string(), lines), &mut y);
                    } else {
                        push(28.0, Row::Info(i18n::tp("plugin.reader.count.matches", n as i64, &[("count", &n.to_string())])), &mut y);
                    }
                    for (i, h) in o.hits.iter().enumerate() {
                        let s = format!("{}{}{}", h.before, h.text, h.after);
                        let lines = wrap(&s, 13.0, Weight::Regular, w - 8.0, 3);
                        push(28.0 + lines.len() as f32 * 18.0 + 8.0, Row::Hit(i, lines), &mut y);
                    }
                }
            }
        }
        self.lay.rows = rows;
        self.panel_scroll.layout(y + 12.0, self.lay.panel_list.3);
    }

    /// Scrolls the contents so the current chapter's entry shows.
    pub fn reveal_current_toc(&mut self) {
        let Some(o) = &self.open else { return };
        let cur = current_toc(o, &self.lay.rows);
        if let Some(i) = cur {
            let (y, h, _) = &self.lay.rows[i];
            let (y, h) = (*y, *h);
            self.panel_scroll.reveal(y - 40.0, y + h + 40.0);
        }
    }

    fn layout_look(&mut self) {
        let anchor = self.bar.rect_of(Act::Appearance).or(self.bar.more).unwrap_or((self.w - 40.0, 8.0, 32.0, 32.0));
        let w = LOOK_W.min(self.w - 16.0);
        let rows: [f32; 8] = [BTN, BTN, BTN, BTN, BTN, BTN, 40.0, 40.0];
        let h = 12.0 + rows.iter().sum::<f32>() + 7.0 * 8.0 + 12.0;
        let card = lite_ui::overlay::popover(anchor, w, h, (self.w, self.h));
        let l = &mut self.lay;
        l.look_card = card;
        l.look.clear();
        let (x, iw) = (card.0 + 12.0, card.2 - 24.0);
        let mut y = card.1 + 12.0;
        let seg = |n: usize, y: f32, out: &mut Vec<(R, Look)>, f: &dyn Fn(u8) -> Look| {
            for i in 0..n {
                out.push((tabs::rect((x, y, iw, BTN), n, i), f(i as u8)));
            }
        };
        seg(4, y, &mut l.look, &Look::Theme);
        y += BTN + 8.0;
        seg(4, y, &mut l.look, &Look::Font);
        y += BTN + 8.0;
        l.look.push(((x + 28.0, y, BTN, BTN), Look::Smaller));
        l.look.push(((x + iw - BTN, y, BTN, BTN), Look::Larger));
        y += BTN + 8.0;
        l.look.push(((x + 28.0, y, BTN, BTN), Look::Tighter));
        l.look.push(((x + iw - BTN, y, BTN, BTN), Look::Looser));
        y += BTN + 8.0;
        seg(3, y, &mut l.look, &Look::Margins);
        y += BTN + 8.0;
        seg(2, y, &mut l.look, &Look::Layout);
        y += BTN + 8.0;
        l.look.push(((x, y, iw, 40.0), Look::Justify));
        y += 40.0 + 8.0;
        l.look.push(((x, y, iw, 40.0), Look::BookStyles));
    }

    /// The selection bar: where it goes and its buttons.
    pub fn sel_bar(&self) -> Option<(R, Vec<(R, Hit)>)> {
        let o = self.open.as_ref()?;
        let s = o.sel?;
        let (a, b) = s.range();
        if s.dragging || a == b || s.chapter != o.chapter {
            return None;
        }
        let l = o.cur()?;
        let g = &self.lay.page;
        let rects = l.layout.range_rects(a, b, &self.text);
        let first = rects.iter().find_map(|r| to_screen(o, g, &l.pages, r.0, r.1))?;
        let n = COLORS.len();
        let bw = n as f32 * 28.0 + 3.0 * (BTN + 2.0) + 24.0;
        let a_ = g.area;
        let x = (first.0 - 12.0).clamp(a_.0 + 4.0, (a_.0 + a_.2 - bw - 4.0).max(a_.0));
        let above = first.1 - BTN - 18.0;
        let y = if above >= a_.1 + 2.0 { above } else { (first.1 + 30.0).min(a_.1 + a_.3 - BTN - 10.0) };
        let bar = (x.round(), y.round(), bw, BTN + 8.0);
        let mut parts = Vec::new();
        let mut px = bar.0 + 8.0;
        for i in 0..n {
            parts.push(((px, bar.1 + 8.0, 24.0, 24.0), Hit::SelColor(i as u8)));
            px += 28.0;
        }
        px += 6.0;
        for h in [Hit::SelNote, Hit::SelCopy, Hit::SelAsk] {
            parts.push(((px, bar.1 + 4.0, BTN, BTN), h));
            px += BTN + 2.0;
        }
        Some((bar, parts))
    }
}

/// The contents row of the chapter being read (the last entry at or before it).
pub fn current_toc(o: &Open, rows: &[(f32, f32, Row)]) -> Option<usize> {
    let mut best = None;
    for (i, (_, _, r)) in rows.iter().enumerate() {
        if let Row::Toc(_, ch, anchor, _) = r {
            let at = match (anchor, o.cur()) {
                (Some(a), Some(l)) if *ch == o.chapter => l.chapter.anchor(a).unwrap_or(0) <= o.offset,
                _ => *ch <= o.chapter,
            };
            if at {
                best = Some(i);
            }
        }
    }
    best
}

/// A point of the current chapter's layout on screen, when it is shown.
pub fn to_screen(o: &Open, g: &Geo, pages: &[f32], x: f32, y: f32) -> Option<(f32, f32)> {
    if g.paged {
        let p = pages.partition_point(|py| *py <= y).saturating_sub(1);
        let k = p.checked_sub(o.page)?;
        (k < g.cols).then(|| (g.col_x(k) + x, g.top + y - pages[p]))
    } else {
        Some((g.x0 + x, g.top - o.scroll + y))
    }
}

/// A footnote's card near the link that was pressed.
pub fn footnote(me: &Reader, text: &str, chapter: usize, anchor: String, from: (f32, f32)) -> Footnote {
    let w = 360.0f32.min(me.w - 16.0);
    let mut r = Vec::new();
    me.text.wrap(text, 13.5, Weight::Regular, w - 28.0, &mut r);
    let mut lines: Vec<String> = r.iter().filter_map(|&(a, b)| text.get(a..b)).map(|l| l.trim().to_string()).collect();
    if lines.len() > 10 {
        lines.truncate(10);
        if let Some(l) = lines.last_mut() {
            l.push('…');
        }
    }
    let go = Button::new(t("plugin.reader.action.goToNote"), ButtonKind::Ghost).icon(icons::arrow_left).size(13.0);
    let gw = go.width(&me.text);
    let h = 16.0 + lines.len() as f32 * 20.0 + 8.0 + 34.0 + 10.0;
    let card = lite_ui::overlay::popover((from.0 - 20.0, from.1 - 10.0, 40.0, 20.0), w, h, (me.w, me.h));
    let go_r = (card.0 + card.2 - 10.0 - gw, card.1 + card.3 - 10.0 - 34.0, gw, 34.0);
    Footnote { lines, chapter, anchor, card, go: go_r }
}

// ---------- painting ----------

pub fn paint(me: &mut Reader, cv: &mut Canvas) {
    let th = theme::current();
    let (w, h) = (me.w, me.h);
    lite_ui::glass::fill_window(cv, th.color("palette.panel"));
    paint_header(me, cv);
    let body = me.lay.body;
    if me.open.is_none() {
        if me.reflowing.is_some() {
            paint_reflowing(me, cv);
        } else {
            paint_library(me, cv);
        }
    } else if me.nav.is_stacked() && me.panel.is_some() {
        match me.nav.frame(body.2) {
            Frame::Still(Pane::Panel) => paint_panel(me, cv),
            Frame::Still(Pane::Book) => paint_book(me, cv),
            Frame::Slide { under, over, dx } => {
                pane(me, cv, under);
                panes::edge(cv, body, dx);
                cv.shifted(dx, 0.0, |cv| {
                    fill_rect(cv, body.0, body.1, body.2, body.3, th.color("palette.panel"));
                    pane(me, cv, over);
                });
            }
        }
    } else {
        paint_book(me, cv);
        if me.panel.is_some() {
            paint_panel(me, cv);
        }
    }
    // Popovers, menus and dialogs, last.
    if me.appearance {
        paint_look(me, cv);
    }
    if let Some(f) = &me.footnote {
        paint_footnote(me, cv, f.card, f.go);
    }
    if me.bar.menu_open() {
        let acts = actions(me);
        let fx = &me.fx;
        me.bar.paint_menu(cv, &mut me.text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
    }
    if let Some((m, _)) = &me.menu {
        m.paint(cv, &mut me.text);
    }
    match &me.dialog {
        Some(Dialog::Confirm(c, _)) => c.paint(cv, &mut me.text, (0.0, 0.0, w, h), [0.0, 0.0]),
        Some(Dialog::Prompt(p, _)) => p.paint(cv, &mut me.text, (0.0, 0.0, w, h), [0.0, 0.0]),
        None => {}
    }
    if let Some(fc) = &mut me.chooser {
        fc.paint(cv, &mut me.text);
    }
    me.toast.paint(cv, &mut me.text);
}

fn pane(me: &mut Reader, cv: &mut Canvas, p: Pane) {
    match p {
        Pane::Book => paint_book(me, cv),
        Pane::Panel => paint_panel(me, cv),
    }
}

fn paint_header(me: &mut Reader, cv: &mut Canvas) {
    let r = me.lay.header;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let fg = th.color("palette.text");
    if me.open.is_some() {
        let b = me.lay.back;
        tool_button(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, BTN, icons::arrow_left, fg, me.fx.get(Hit::Back));
        let tr = me.lay.title;
        let title = me.open.as_ref().map(|o| row_title(&o.row)).unwrap_or_default();
        let base = (tr.1 + tr.3 / 2.0 + 5.0).round();
        me.text.draw_fit(cv, &title, tr.0, base, 14.0, Weight::Medium, fg, tr.2);
    } else {
        let ftabs = filter_tabs(me);
        let fx = &me.fx;
        tabs::paint(cv, &mut me.text, me.lay.tabs, &ftabs, me.filter.min(ftabs.len() - 1), me.lay.labels, |i| fx.get(Hit::Filter(i as u8)));
        field::search_bar(cv, &mut me.text, me.lay.search, &me.query, t("plugin.reader.search"), fx.get(Hit::LibSearch), fx.get(Hit::LibSearchClear));
        if me.scanning || me.importing {
            let tr = me.lay.search;
            feedback::spinner(cv, tr.0 + tr.2 + 14.0, tr.1 + tr.3 / 2.0, 16.0, feedback::spinner_angle(me.started.elapsed()), th.color("palette.accent"));
        }
    }
    let acts = actions(me);
    let fx = &me.fx;
    me.bar.paint(cv, &mut me.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More));
    fill_rect(cv, 0.0, HEADER - 1.0, me.w, 1.0, th.color("control.separator"));
}

// ---------- the library ----------

fn paint_library(me: &mut Reader, cv: &mut Canvas) {
    let body = me.lay.body;
    if !cv.visible(body.0, body.1, body.2, body.3) {
        return;
    }
    if me.books.is_empty() {
        let searching = !me.query.is_empty() || me.filter != 0;
        let (title, text) = if searching { (t("plugin.reader.empty.noMatch"), t("plugin.reader.empty.noMatchBody")) } else { (t("plugin.reader.empty.title"), t("plugin.reader.empty.body")) };
        me.empty.paint(cv, &mut me.text, me.lay.empty, icons::app, title, text);
        if let Some((r, hit)) = me.lay.parts.iter().find(|(_, h)| *h == Hit::EmptyImport).copied() {
            Button::new(t("plugin.reader.action.import"), ButtonKind::Primary).icon(icons::upload).paint(cv, &mut me.text, r, me.fx.get(hit));
        }
        return;
    }
    let off = me.lib_scroll.offset();
    let (cw, ch) = me.lay.cover;
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let mut wanted = std::collections::HashSet::new();
    let cards = std::mem::take(&mut me.lay.cards);
    clipped(cv, body, |cv| {
        let clip = cv.clip();
        for (i, card) in cards.iter().enumerate() {
            let r = (body.0 + card.0, body.1 + card.1 - off, card.2, card.3);
            if r.1 > clip.1 + clip.3 || r.1 + r.3 < clip.1 {
                continue;
            }
            let Some(b) = me.books.get(i) else { continue };
            let hover = me.fx.get(Hit::Card(i));
            let cover = (r.0, (r.1 - 2.0 * hover).round(), cw, ch);
            lite_ui::canvas::shadow(cv, cover.0, cover.1, cover.2, cover.3, 6.0, 3, 0.10, 3.0);
            let key = CoverKey { id: b.id.clone(), stamp: b.mtime, w: cw as u32, h: ch as u32 };
            let pm = if b.has_cover { me.pictures.cover(&key, std::path::Path::new(&b.path)) } else { None };
            if b.has_cover {
                wanted.insert(key);
            }
            match pm {
                Some(pm) => cv.draw_pixmap(cover.0 as i32, cover.1 as i32, (*pm).as_ref(), &PixmapPaint::default(), Transform::identity(), None),
                None => placeholder(cv, &mut me.text, cover, &row_title(b), &b.authors.join(", ")),
            }
            let fmt = match b.format.as_str() {
                "epub" | "" => None,
                f => Some(f.to_uppercase()),
            };
            if let Some(f) = fmt {
                let fw = me.text.width(&f, 10.0, Weight::Medium) + 10.0;
                let fr = (cover.0 + cover.2 - 6.0 - fw, cover.1 + 6.0, fw, 16.0);
                fill_rrect(cv, fr.0, fr.1, fr.2, fr.3, 4.0, rgba(0, 0, 0, 0.55));
                me.text.draw(cv, &f, fr.0 + 5.0, fr.1 + 12.0, 10.0, Weight::Medium, rgba(255, 255, 255, 1.0));
            }
            // Title (two lines), author, progress.
            let mut lines = Vec::new();
            let title = row_title(b);
            me.text.wrap(&title, 13.0, Weight::Medium, r.2, &mut lines);
            let mut y = r.1 + ch + 8.0 + 13.0;
            let shown = lines.len().min(2);
            for (k, &(a, z)) in lines.iter().take(2).enumerate() {
                let mut s = title.get(a..z).unwrap_or("").trim().to_string();
                if k == 1 && lines.len() > 2 {
                    s = me.text.fit(&format!("{s}…"), 13.0, Weight::Medium, r.2);
                }
                me.text.draw(cv, &s, r.0, y.round(), 13.0, Weight::Medium, fg);
                y += 17.0;
            }
            y = r.1 + ch + 8.0 + 13.0 + 17.0 * shown.max(1) as f32;
            let sub = if b.finished { t("plugin.reader.finished").to_string() } else { b.authors.join(", ") };
            me.text.draw_fit(cv, &sub, r.0, y.round(), 12.0, Weight::Regular, muted, r.2);
            if b.progress > 0.0 && !b.finished {
                let pct = format!("{}%", (b.progress * 100.0).round() as u32);
                let pw = me.text.width(&pct, 11.5, Weight::Regular);
                feedback::progress(cv, (r.0, y + 7.0, (r.2 - pw - 8.0).max(10.0), 3.0), b.progress as f32, false);
                me.text.draw_right(cv, &pct, r.0 + r.2, y + 11.0, 11.5, Weight::Regular, muted);
            }
        }
    });
    me.lay.cards = cards;
    me.pictures.keep_covers(&wanted);
    me.lib_scroll.paint_bar(cv, body);
}

/// LiteAura's placeholder cover: a gradient from the title's hue, the initials and the title.
pub fn placeholder(cv: &mut Canvas, text: &mut Text, r: R, title: &str, _authors: &str) {
    let hue = crate::widget::hue_for(title) as f32;
    let (a, b) = (crate::widget::hsl(hue, 0.42, 0.46), crate::widget::hsl(hue + 35.0, 0.48, 0.28));
    let (dx, dy) = (-(20f32.to_radians().sin()), 20f32.to_radians().cos());
    let half = (r.2 * dx.abs() + r.3 * dy.abs()) / 2.0;
    let (cx_, cy_) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let shader = LinearGradient::new(
        Point::from_xy(cx_ - dx * half, cy_ - dy * half),
        Point::from_xy(cx_ + dx * half, cy_ + dy * half),
        vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)],
        SpreadMode::Pad,
        Transform::identity(),
    );
    match (shader, lite_ui::canvas::rrect_path(r.0, r.1, r.2, r.3, 6.0)) {
        (Some(sh), Some(path)) => {
            let paint = Paint { shader: sh, anti_alias: true, ..Paint::default() };
            cv.fill_path(&path, &paint, lite_ui::tiny_skia::FillRule::Winding, Transform::identity(), None);
        }
        _ => fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, a),
    }
    let white = rgba(255, 255, 255, 1.0);
    let ini = crate::widget::initials(title);
    let size = (r.2 * 0.22).clamp(18.0, 30.0).round();
    text.draw(cv, &ini, r.0 + 10.0, r.1 + 12.0 + size * 0.8, size, Weight::Medium, fade(white, 0.9));
    let mut lines = Vec::new();
    text.wrap(title, 12.0, Weight::Medium, r.2 - 20.0, &mut lines);
    let n = lines.len().min(4);
    let mut y = r.1 + r.3 - 12.0 - (n as f32 - 1.0) * 15.6;
    for &(a, z) in lines.iter().take(4) {
        text.draw(cv, title.get(a..z).unwrap_or("").trim(), r.0 + 10.0, y.round(), 12.0, Weight::Medium, white);
        y += 15.6;
    }
}

fn paint_reflowing(me: &mut Reader, cv: &mut Canvas) {
    let body = me.lay.body;
    let th = theme::current();
    let Some((row, done, total, since)) = &me.reflowing else { return };
    let (cx_, cy_) = (body.0 + body.2 / 2.0, body.1 + body.3 / 2.0);
    feedback::spinner(cv, cx_, cy_ - 30.0, 26.0, feedback::spinner_angle(since.elapsed()), th.color("palette.accent"));
    me.text.draw_center(cv, &row_title(row), cx_, cy_ + 10.0, 14.0, Weight::Medium, th.color("palette.text"));
    let label = if *total > 0 { format!("{} {done} / {total}", t("plugin.reader.pdf.reflowing")) } else { t("plugin.reader.pdf.reflowing").to_string() };
    me.text.draw_center(cv, &label, cx_, cy_ + 32.0, 12.5, Weight::Regular, th.color("palette.muted"));
    if *total > 0 {
        let w = body.2.min(280.0);
        feedback::progress(cv, (cx_ - w / 2.0, cy_ + 46.0, w, 4.0), *done as f32 / *total as f32, false);
    }
}

// ---------- the book ----------

fn book_colors(look: &BookLook) -> Colors {
    Colors { text: look.fg, dim: look.muted, link: look.link, tint: with_alpha(look.fg, 0.07), rule: with_alpha(look.fg, 0.18), quote: with_alpha(look.fg, 0.22) }
}

fn paint_book(me: &mut Reader, cv: &mut Canvas) {
    let look = book_look(me.settings.theme);
    let th = theme::current();
    let g = me.lay.page;
    let area = g.area;
    // The reflow note.
    let note = me.lay.note;
    if note.3 > 0.0 && cv.visible(note.0, note.1, note.2, note.3) {
        fill_rect(cv, note.0, note.1, note.2, note.3, th.color("control.search"));
        let partial = me.open.as_ref().and_then(|o| o.info.as_ref().and_then(|i| i.partial));
        let msg = match partial {
            Some((done, total)) => i18n::tf("plugin.reader.pdf.partial", &[("done", &done.to_string()), ("total", &total.to_string())]),
            None => t("plugin.reader.pdf.note").to_string(),
        };
        me.text.draw_fit(cv, &msg, 16.0, note.1 + note.3 / 2.0 + 4.5, 12.5, Weight::Regular, th.color("palette.muted"), note.2 - 60.0);
        if let Some((r, hit)) = me.lay.parts.iter().find(|(_, h)| *h == Hit::NoteClose).copied() {
            tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icons::close, th.color("palette.muted"), me.fx.get(hit));
        }
    }
    let footer = me.lay.footer;
    let page_on = cv.visible(area.0, area.1, area.2, area.3);
    if page_on || cv.visible(footer.0, footer.1, footer.2, footer.3) {
        fill_rect(cv, area.0, area.1, area.2, area.3 + footer.3, look.bg);
    }
    let Some(o) = me.open.as_ref() else { return };
    if page_on {
        if let Some(err) = &o.error {
            let msg = t("plugin.reader.toast.openFailed");
            me.text.draw_center(cv, msg, area.0 + area.2 / 2.0, area.1 + area.3 / 2.0, 15.0, Weight::Medium, look.fg);
            me.text.draw_center(cv, &me.text.fit(err, 12.0, Weight::Regular, area.2 - 32.0), area.0 + area.2 / 2.0, area.1 + area.3 / 2.0 + 22.0, 12.0, Weight::Regular, look.muted);
        } else if let Some(l) = o.cur().cloned() {
            let colors = book_colors(&look);
            // The marks: highlights, the search hit, the selection.
            let mut marks: Vec<(u32, u32, Color)> = o
                .highlights
                .iter()
                .filter(|h| h["chapter"].as_u64() == Some(o.chapter as u64))
                .map(|h| (h["start"].as_u64().unwrap_or(0) as u32, h["end"].as_u64().unwrap_or(0) as u32, mark_color(h["color"].as_str().unwrap_or("yellow"))))
                .collect();
            if let Some((ch, a, b)) = o.flash {
                if ch == o.chapter {
                    marks.push((a, b, with_alpha(look.link, 0.40)));
                }
            }
            if let Some(s) = o.sel.filter(|s| s.chapter == o.chapter) {
                let (a, b) = s.range();
                marks.push((a, b, with_alpha(look.link, 0.32)));
            }
            let book_path = o.info.as_ref().map(|i| i.path.clone()).unwrap_or_default();
            let text = &mut me.text;
            let pics = &mut me.pictures;
            let mut draw = |cv: &mut Canvas, origin: (f32, f32), clip: R| {
                clipped(cv, clip, |cv| {
                    richtext::paint_marks(cv, text, &l.layout, origin, &marks);
                    richtext::paint(cv, text, &l.layout, origin, &colors, |cv, index, r| {
                        let Some(path) = l.chapter.images.get(index as usize) else { return false };
                        let key = ImageKey { book: book_path.clone(), path: path.clone(), w: r.2.round().max(1.0) as u32, h: r.3.round().max(1.0) as u32 };
                        match pics.image(&key) {
                            Some(pm) => {
                                cv.draw_pixmap(r.0 as i32, r.1 as i32, (*pm).as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                                true
                            }
                            None => false,
                        }
                    });
                });
            };
            if g.paged {
                for k in 0..g.cols {
                    let p = o.page + k;
                    if p >= l.pages.len() {
                        break;
                    }
                    let (y0, y1) = l.page_range(p);
                    let x = g.col_x(k);
                    let clip = (x - 4.0, g.top - 2.0, g.col_w + 8.0, (y1 - y0) + 2.0);
                    draw(cv, (x, g.top - y0), clip);
                }
            } else {
                draw(cv, (g.x0, g.top - o.scroll), area);
            }
        } else {
            feedback::spinner(cv, area.0 + area.2 / 2.0, area.1 + area.3 / 2.0, 24.0, feedback::spinner_angle(o.started.elapsed()), look.muted);
        }
    }
    paint_footer(me, cv, &look);
    if let Some((bar, parts)) = me.sel_bar() {
        me.lay.sel_bar = Some(bar);
        widgets::card(cv, bar, 10.0, th.color("palette.panel"));
        let fg = th.color("palette.text");
        for (r, h) in parts {
            match h {
                Hit::SelColor(i) => {
                    let (_, rgb, _) = COLORS[i as usize];
                    let hv = me.fx.get(h);
                    fill_circle(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 9.0 + hv, rgba(rgb[0], rgb[1], rgb[2], 1.0));
                }
                Hit::SelNote => tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icons::pencil, fg, me.fx.get(h)),
                Hit::SelCopy => tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icons::copy, fg, me.fx.get(h)),
                _ => tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icons::assistant, fg, me.fx.get(h)),
            }
        }
    } else {
        me.lay.sel_bar = None;
    }
}

fn paint_footer(me: &mut Reader, cv: &mut Canvas, look: &BookLook) {
    let f = me.lay.footer;
    if !cv.visible(f.0, f.1, f.2, f.3) {
        return;
    }
    let g = me.lay.page;
    let Some(o) = me.open.as_ref() else { return };
    let progress = o.progress(&g) as f32;
    let tr = me.lay.track;
    let line = (tr.0, tr.1 + 6.0, tr.2, 3.0);
    fill_rrect(cv, line.0, line.1, line.2, line.3, 1.5, with_alpha(look.fg, 0.12));
    let fw = (line.2 * progress).round();
    if fw >= 1.0 {
        fill_rrect(cv, line.0, line.1, fw.max(3.0), line.3, 1.5, with_alpha(look.link, 0.85));
    }
    let base = f.1 + f.3 - 12.0;
    let chapter = o.chapter_title(o.chapter);
    let pct = format!("{}%", (progress * 100.0).round() as u32);
    let page = o.cur().filter(|_| g.paged).map(|l| {
        let n = l.pages.len().max(1);
        i18n::tf("plugin.reader.pageOf", &[("page", &(o.page + 1).min(n).to_string()), ("pages", &n.to_string())])
    });
    let pw = me.text.width(&pct, 12.0, Weight::Regular);
    me.text.draw_right(cv, &pct, f.0 + f.2 - 16.0, base, 12.0, Weight::Regular, look.muted);
    let mut right = f.0 + f.2 - 16.0 - pw - 16.0;
    if let Some(p) = page {
        let w = me.text.width(&p, 12.0, Weight::Regular);
        if w < f.2 * 0.4 {
            me.text.draw_right(cv, &p, right, base, 12.0, Weight::Regular, look.muted);
            right -= w + 16.0;
        }
    }
    me.text.draw_fit(cv, &chapter, f.0 + 16.0, base, 12.0, Weight::Regular, look.muted, (right - 16.0).max(0.0));
}

// ---------- the panel ----------

fn paint_panel(me: &mut Reader, cv: &mut Canvas) {
    let p = me.lay.panel;
    if !cv.visible(p.0, p.1, p.2, p.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    fill_rect(cv, p.0, p.1, p.2, p.3, th.color("palette.panel"));
    if !me.nav.is_stacked() {
        fill_rect(cv, p.0, p.1, 1.0, p.3, th.color("control.separator"));
    } else {
        panes::back_button(cv, p.0 + 8.0 + BTN / 2.0, p.1 + 8.0 + BTN / 2.0, me.fx.get(Hit::PanelClose));
    }
    let Some(tab) = me.panel else { return };
    let ptabs = panel_tabs();
    let sel = TABS.iter().position(|x| *x == tab).unwrap_or(0);
    let tr = me.lay.parts.iter().filter(|(_, h)| matches!(h, Hit::PanelTab(_))).map(|(r, _)| *r).reduce(lite_ui::geom::union).unwrap_or_default();
    let labels = tabs::labels_fit(&me.text, tr, &ptabs);
    let fx = &me.fx;
    tabs::paint(cv, &mut me.text, tr, &ptabs, sel, labels, |i| fx.get(Hit::PanelTab(i as u8)));
    if !me.nav.is_stacked() {
        if let Some((r, h)) = me.lay.parts.iter().find(|(_, h)| *h == Hit::PanelClose).copied() {
            tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icons::close, muted, me.fx.get(h));
        }
    }
    if tab == Tab::Search {
        field::search_bar(cv, &mut me.text, me.lay.find, &me.find, t("plugin.reader.searchBook"), fx.get(Hit::FindField), fx.get(Hit::FindClear));
    }
    if let Some((r, h)) = me.lay.parts.iter().find(|(_, h)| *h == Hit::Export).copied() {
        let n = me.open.as_ref().map_or(0, |o| o.highlights.len());
        let label = i18n::tp("plugin.reader.count.highlights", n as i64, &[("count", &n.to_string())]);
        me.text.draw(cv, &label, p.0 + 16.0, r.1 + 21.0, 12.5, Weight::Regular, muted);
        tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icons::download, fg, me.fx.get(h));
    }
    let area = me.lay.panel_list;
    let off = me.panel_scroll.offset();
    let Some(o) = me.open.as_ref() else { return };
    let cur = if tab == Tab::Contents { current_toc(o, &me.lay.rows) } else { None };
    let rows = &me.lay.rows;
    let text = &mut me.text;
    let fx = &me.fx;
    clipped(cv, area, |cv| {
        for (i, (y, h, row)) in rows.iter().enumerate() {
            let r = (area.0 + 8.0, area.1 + y - off, area.2 - 16.0, *h);
            if r.1 > area.1 + area.3 || r.1 + r.3 < area.1 {
                continue;
            }
            match row {
                Row::Toc(title, _, _, level) => {
                    if cur == Some(i) {
                        fill_rrect(cv, r.0, r.1 + 2.0, r.2, r.3 - 4.0, 8.0, ldata::selected_fill());
                    }
                    ldata::row_hover(cv, (r.0, r.1 + 2.0, r.2, r.3 - 4.0), fx.get(Hit::Row(i)));
                    let x = r.0 + 10.0 + *level as f32 * 14.0;
                    let weight = if *level == 0 { Weight::Medium } else { Weight::Regular };
                    text.draw_fit(cv, title, x, r.1 + 23.0, 13.0, weight, if cur == Some(i) { th.color("palette.accent") } else { fg }, r.0 + r.2 - x - 8.0);
                }
                Row::Bookmark(k, lines) => {
                    let Some(b) = o.bookmarks.get(*k) else { continue };
                    ldata::row_hover(cv, r, fx.get(Hit::Row(i)));
                    let label = b["label"].as_str().unwrap_or("");
                    let pct = format!("{}%", (b["progress"].as_f64().unwrap_or(0.0) * 100.0).round() as u32);
                    let pw = text.width(&pct, 12.0, Weight::Regular);
                    text.draw_fit(cv, label, r.0 + 10.0, r.1 + 22.0, 13.0, Weight::Medium, fg, r.2 - BTN - pw - 28.0);
                    text.draw_right(cv, &pct, r.0 + r.2 - BTN - 10.0, r.1 + 22.0, 12.0, Weight::Regular, muted);
                    for (k, l) in lines.iter().enumerate() {
                        text.draw(cv, l, r.0 + 10.0, r.1 + 40.0 + k as f32 * 17.0, 12.5, Weight::Regular, muted);
                    }
                    tool_button(cv, r.0 + r.2 - BTN / 2.0 - 2.0, r.1 + 6.0 + BTN / 2.0, BTN, icons::trash, muted, fx.get(Hit::RowDelete(i)));
                }
                Row::Highlight(k, quote, note) => {
                    let Some(hl) = o.highlights.get(*k) else { continue };
                    ldata::row_hover(cv, r, fx.get(Hit::Row(i)));
                    let (_, rgb, _) = COLORS.iter().find(|(n, _, _)| Some(*n) == hl["color"].as_str()).copied().unwrap_or(COLORS[0]);
                    fill_rrect(cv, r.0 + 4.0, r.1 + 8.0, 4.0, r.3 - 16.0, 2.0, rgba(rgb[0], rgb[1], rgb[2], 1.0));
                    let ch = hl["chapter"].as_u64().unwrap_or(0) as usize;
                    text.draw_fit(cv, &o.chapter_title(ch), r.0 + 16.0, r.1 + 19.0, 11.5, Weight::Regular, muted, r.2 - BTN - 24.0);
                    let mut y = r.1 + 38.0;
                    for l in quote {
                        text.draw(cv, l, r.0 + 16.0, y, 13.0, Weight::Regular, fg);
                        y += 18.0;
                    }
                    y += 4.0;
                    for l in note {
                        text.draw(cv, l, r.0 + 16.0, y, 12.5, Weight::Medium, th.color("palette.accent"));
                        y += 17.0;
                    }
                    tool_button(cv, r.0 + r.2 - BTN / 2.0 - 2.0, r.1 + 4.0 + BTN / 2.0, BTN, icons::trash, muted, fx.get(Hit::RowDelete(i)));
                }
                Row::Hit(k, lines) => {
                    let Some(hit) = o.hits.get(*k) else { continue };
                    ldata::row_hover(cv, r, fx.get(Hit::Row(i)));
                    text.draw_fit(cv, &o.chapter_title(hit.chapter), r.0 + 8.0, r.1 + 19.0, 11.5, Weight::Regular, muted, r.2 - 16.0);
                    for (k, l) in lines.iter().enumerate() {
                        text.draw(cv, l, r.0 + 8.0, r.1 + 38.0 + k as f32 * 18.0, 13.0, Weight::Regular, fg);
                    }
                }
                Row::Info(s) => {
                    text.draw(cv, s, r.0 + 8.0, r.1 + 20.0, 12.5, Weight::Regular, muted);
                }
                Row::Empty(title, lines) => {
                    text.draw_center(cv, title, r.0 + r.2 / 2.0, r.1 + 30.0, 14.0, Weight::Medium, fg);
                    for (k, l) in lines.iter().enumerate() {
                        text.draw_center(cv, l, r.0 + r.2 / 2.0, r.1 + 52.0 + k as f32 * 18.0, 13.0, Weight::Regular, muted);
                    }
                }
            }
        }
    });
    me.panel_scroll.paint_bar(cv, area);
}

// ---------- popovers ----------

fn paint_look(me: &mut Reader, cv: &mut Canvas) {
    let card = me.lay.look_card;
    let th = theme::current();
    widgets::card(cv, card, 12.0, th.color("palette.panel"));
    let s = me.settings;
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let group = |me: &Reader, f: &dyn Fn(Look) -> bool| -> R { me.lay.look.iter().filter(|(_, l)| f(*l)).map(|(r, _)| *r).reduce(lite_ui::geom::union).unwrap_or_default() };
    let fx = &me.fx;
    let theme_tabs = [
        UiTab { label: t("plugin.reader.theme.auto"), icon: icons::monitor },
        UiTab { label: t("plugin.reader.theme.light"), icon: icons::brightness },
        UiTab { label: t("plugin.reader.theme.sepia"), icon: icons::sepia },
        UiTab { label: t("plugin.reader.theme.dark"), icon: icons::contrast },
    ];
    let r = group(me, &|l| matches!(l, Look::Theme(_)));
    let sel = match s.theme {
        Theme::Auto => 0,
        Theme::Light => 1,
        Theme::Sepia => 2,
        Theme::Dark => 3,
    };
    let labels = tabs::labels_fit(&me.text, r, &theme_tabs);
    tabs::paint(cv, &mut me.text, r, &theme_tabs, sel, labels, |i| fx.get(Hit::Look(Look::Theme(i as u8))));
    let r = group(me, &|l| matches!(l, Look::Font(_)));
    let sel = match s.font {
        Font::Book => 0,
        Font::Serif => 1,
        Font::Sans => 2,
        Font::Mono => 3,
    };
    widgets::segmented(cv, &mut me.text, r, &[t("plugin.reader.font.book"), t("plugin.reader.font.serif"), t("plugin.reader.font.sans"), t("plugin.reader.font.mono")], sel, |i| fx.get(Hit::Look(Look::Font(i as u8))));
    // The steppers.
    for (minus, plus, icon, value) in [(Look::Smaller, Look::Larger, icons::type_ as IconFn, format!("{}%", s.size)), (Look::Tighter, Look::Looser, icons::align_left as IconFn, format!("{:.1}", s.line_height))] {
        let Some(m) = me.lay.look.iter().find(|(_, l)| *l == minus).map(|(r, _)| *r) else { continue };
        let Some(p) = me.lay.look.iter().find(|(_, l)| *l == plus).map(|(r, _)| *r) else { continue };
        icon(cv, card.0 + 12.0 + 10.0, m.1 + m.3 / 2.0, 16.0, muted);
        tool_button(cv, m.0 + m.2 / 2.0, m.1 + m.3 / 2.0, BTN, icons::minus, fg, fx.get(Hit::Look(minus)));
        tool_button(cv, p.0 + p.2 / 2.0, p.1 + p.3 / 2.0, BTN, icons::plus, fg, fx.get(Hit::Look(plus)));
        me.text.draw_center(cv, &value, (m.0 + m.2 + p.0) / 2.0, m.1 + m.3 / 2.0 + 5.0, 13.5, Weight::Medium, fg);
    }
    let r = group(me, &|l| matches!(l, Look::Margins(_)));
    let sel = match s.margins {
        Margins::Narrow => 0,
        Margins::Normal => 1,
        Margins::Wide => 2,
    };
    widgets::segmented(cv, &mut me.text, r, &[t("plugin.reader.margins.narrow"), t("plugin.reader.margins.normal"), t("plugin.reader.margins.wide")], sel, |i| fx.get(Hit::Look(Look::Margins(i as u8))));
    let r = group(me, &|l| matches!(l, Look::Layout(_)));
    let lay_tabs = [UiTab { label: t("plugin.reader.layout.paged"), icon: icons::doc }, UiTab { label: t("plugin.reader.layout.scroll"), icon: icons::align_justify }];
    tabs::paint(cv, &mut me.text, r, &lay_tabs, if s.paged { 0 } else { 1 }, true, |i| fx.get(Hit::Look(Look::Layout(i as u8))));
    for (look, label, on) in [(Look::Justify, t("plugin.reader.settings.justify"), s.justify), (Look::BookStyles, t("plugin.reader.settings.publisherStyles"), s.publisher_styles)] {
        let Some(r) = me.lay.look.iter().find(|(_, l)| *l == look).map(|(r, _)| *r) else { continue };
        lite_ui::field::ToggleRow::new(label, "").paint(cv, &mut me.text, r, if on { 1.0 } else { 0.0 }, fx.get(Hit::Look(look)));
    }
}

fn paint_footnote(me: &mut Reader, cv: &mut Canvas, card: R, go: R) {
    let th = theme::current();
    widgets::card(cv, card, 12.0, th.color("palette.panel"));
    let fg = th.color("palette.text");
    let Some(f) = &me.footnote else { return };
    let mut y = card.1 + 16.0 + 13.5;
    for l in &f.lines {
        me.text.draw(cv, l, card.0 + 14.0, y.round(), 13.5, Weight::Regular, fg);
        y += 20.0;
    }
    Button::new(t("plugin.reader.action.goToNote"), ButtonKind::Ghost).icon(icons::arrow_left).size(13.0).paint(cv, &mut me.text, go, me.fx.get(Hit::FootGo));
}

/// Whether (x, y) is on an open popover (a press there is not on the page).
pub fn on_popover(me: &Reader, x: f32, y: f32) -> bool {
    (me.appearance && inside(me.lay.look_card, x, y)) || me.footnote.as_ref().is_some_and(|f| inside(f.card, x, y)) || me.lay.sel_bar.is_some_and(|r| inside(r, x, y))
}
