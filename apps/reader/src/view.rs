//! Layout and painting: the top of the window, the library (the book being read
//! in the head, the others as cards), the reading view ( the reflow note, the pages or the
//! scrolling column with highlights, search hits and the selection under the
//! text, the footer), the side panel, then the popovers, menus, dialogs, the
//! file chooser and the toast. Every part is placed in [`Reader::relayout`];
//! a paint draws only what the damaged area holds.

use lite_reader_core::store::BookRow;
use lite_ui::app::Cx;
use lite_ui::button::{tool_button, Button, ButtonKind, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect, Canvas};
use lite_ui::color::rgba;
use lite_ui::compact::{self, Action};
use lite_ui::head::{Content, HeadAction, Kind};
use lite_ui::icons::IconFn;
use lite_ui::media::{self, Card, Shape};
use lite_ui::panes::{self, Frame};
use lite_ui::richtext::{self, Colors};
use lite_ui::tabs::{self, Tab as UiTab};
use lite_ui::text::{baseline, Weight};
use lite_ui::tiny_skia::{Color, PixmapPaint, Transform};
use lite_ui::top::{self, Fill, Mini};
use lite_ui::{chrome, data as ldata, feedback, field, i18n, inside, parts, theme, widgets, R};

use crate::data::{Font, Margins, Settings, Theme};
use crate::pictures::{CoverKey, ImageKey};
use crate::reading::{Geo, Open, VPAD};
use crate::{icons, pictures, t, Act, Dialog, Footnote, Hit, Look, Page, Pane, Reader, Tab, COLORS, SORTS, TABS};

/// Where a page without a head has its title, and what the title takes.
pub const PAGE_TOP: f32 = 76.0;
pub const TITLE_H: f32 = 42.0;
/// Under the head, over the title of the shelf.
const FIRST: f32 = 20.0;
/// The least width of a cover.
const COVER: f32 = 140.0;
const BTN: f32 = 32.0;
pub const FOOTER: f32 = 44.0;
const NOTE_H: f32 = 36.0;
pub const PANEL_W: f32 = 320.0;
pub const TABS_H: f32 = 48.0;
const FIND_H: f32 = 48.0;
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
    pub search: R,
    pub body: R,
    /// The library, from the top of its page: the shelf's title, the button beside it and
    /// the cards (none for the book in the head).
    pub shelf_y: Option<f32>,
    pub view: Option<R>,
    pub cards: Vec<R>,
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

/// The strip's pages.
pub fn pages() -> [(Page, &'static str, &'static str); 2] {
    [(Page::Library, t("lite.reader.library"), "ui/book"), (Page::Store, t("lite.reader.store"), "ui/plugins")]
}

/// What the library can do.
fn lib_actions(me: &Reader) -> Vec<Action<'static, Act>> {
    vec![
        Action::named(Act::Import, "ui/plus", t("plugin.reader.action.import")).active(me.importing || me.scanning),
        Action::named(Act::Rescan, "ui/refresh", t("plugin.reader.action.rescan")).disabled(me.scanning),
    ]
}

/// What can be done with the open book.
fn book_actions(me: &Reader) -> Vec<Action<'static, Act>> {
    let has = me.open.as_ref().is_some_and(|o| o.info.is_some());
    let marked = me.open.as_ref().is_some_and(|o| o.bookmark_here(&me.lay.page).is_some());
    let panel = |tab: Tab| me.panel == Some(tab);
    let mut v = vec![
        Action::named(Act::Contents, "ui/list", t("plugin.reader.action.contents")).active(panel(Tab::Contents)).disabled(!has),
        Action::named(Act::Search, "ui/search", t("plugin.reader.action.search")).active(panel(Tab::Search)).disabled(!has),
        Action::named(Act::Bookmark, "ui/pin", t("plugin.reader.action.bookmark")).active(marked).disabled(!has).keep(),
        Action::named(Act::Highlights, "ui/highlight", t("plugin.reader.action.highlights")).active(panel(Tab::Highlights)).disabled(!has),
        Action::named(Act::Appearance, "ui/type", t("plugin.reader.action.appearance")).active(me.appearance).keep(),
        Action::named(Act::Aloud, "ui/volume", t("plugin.reader.tts.start")).active(me.aloud.is_some()).disabled(!has),
        Action::named(Act::Assistant, "ui/message-circle", t("plugin.reader.action.assistant")).disabled(!has),
    ];
    if me.open.as_ref().is_some_and(|o| o.info.as_ref().is_some_and(|i| i.reflowed)) {
        v.push(Action::named(Act::Original, "ui/file", t("plugin.reader.pdf.original")));
    }
    v
}

pub fn actions(me: &Reader) -> Vec<Action<'static, Act>> {
    if me.open.is_some() {
        book_actions(me)
    } else if me.page == Page::Store {
        vec![Action::named(Act::AddCatalog, "ui/plus", t("plugin.reader.discover.catalog.add"))]
    } else {
        lib_actions(me)
    }
}

/// What the top of the window has now.
pub fn fill<'a>(me: &Reader, strip: &'a [(Hit, &'static str, &'static str); 2]) -> Fill<'a, Hit> {
    let book = me.open.is_some();
    let mut acts = actions(me);
    if book {
        // The search has a place of its own beside the actions.
        acts.retain(|a| a.id != Act::Search);
    } else {
        // The rescan is in the shelf's menu.
        acts.truncate(1);
    }
    let field = if me.page == Page::Store { &me.shop.query } else { &me.query };
    let find = if book { Some((Hit::Act(Act::Search), t("plugin.reader.action.search"))) } else if me.page == Page::Library || me.shop.searchable() { Some((Hit::Find, t("plugin.reader.search"))) } else { None };
    Fill {
        pages: if book { &[] } else { strip },
        page: me.page as usize,
        back: (book || me.in_shop() && me.shop.source.is_some()).then(|| (Hit::Back, t("lite.reader.back"))),
        search: find,
        searching: !book && find.is_some() && (field.focused || !field.is_empty()),
        actions: acts.into_iter().map(|a| a.map(Hit::Act)).collect(),
        ..Fill::default()
    }
}

pub fn strip() -> [(Hit, &'static str, &'static str); 2] {
    pages().map(|(p, name, icon)| (Hit::Go(p), name, icon))
}

/// The filters there are now: their place in [`crate::FILTERS`] and their names.
pub fn filters(me: &Reader) -> Vec<(usize, &'static str)> {
    let names = ["plugin.reader.filter.all", "plugin.reader.filter.reading", "plugin.reader.filter.finished", "plugin.reader.filter.papers"];
    names.into_iter().take(if me.has_papers { 4 } else { 3 }).map(t).enumerate().collect()
}

/// The book for the head: the one being read, or the first not finished.
pub fn hero_of(rows: &[BookRow]) -> Option<usize> {
    let last = |f: &dyn Fn(&BookRow) -> bool| rows.iter().enumerate().filter(|(_, b)| f(b)).max_by(|a, b| a.1.opened_at.cmp(&b.1.opened_at).then(b.0.cmp(&a.0))).map(|(i, _)| i);
    last(&|b| b.progress > 0.0 && !b.finished).or_else(|| last(&|b| !b.finished))
}

/// The small cover in the bar.
pub fn mini_key(b: &BookRow) -> CoverKey {
    let k = lite_ui::canvas::paint_scale();
    CoverKey { id: b.id.clone(), stamp: b.mtime, w: (top::MINI_PX * k).round() as u32, h: (top::MINI_PX * k).round() as u32, r: (top::MINI_R * k).round() as u32 }
}

/// What is left of a book, for somebody who reads 230 words a minute.
fn time_left(b: &BookRow) -> Option<String> {
    let minutes = (b.words as f64 * (1.0 - b.progress) / 230.0).round() as i64;
    match minutes {
        ..=0 => None,
        1..=59 => Some(i18n::tf("lite.reader.minutes", &[("count", &minutes.to_string())])),
        _ => Some(i18n::tp("lite.reader.hours", (minutes + 30) / 60, &[])),
    }
}

/// How far a book is, in a word: Finished, 12%, New.
fn state_of(b: &BookRow) -> String {
    if b.finished {
        t("plugin.reader.finished").to_string()
    } else if b.progress > 0.0 {
        format!("{}%", ((b.progress * 100.0).round() as u32).max(1))
    } else {
        t("lite.reader.new").to_string()
    }
}

/// `n` covers side by side from `y` on, in a page of `room` px from `x`: their places
/// (none where `there` says no) and where they end.
pub fn grid_of(x: f32, room: f32, y: f32, n: usize, there: impl Fn(usize) -> bool) -> (Vec<R>, f32) {
    let (cols, w) = media::grid(room, if room <= chrome::NARROW { media::CARD_MIN_NARROW } else { COVER }, media::GAP);
    let h = media::card_height_for(w, Shape::Tall);
    let mut k = 0;
    let cards = (0..n)
        .map(|i| {
            if !there(i) {
                return R::default();
            }
            let r = (media::grid_x(x, room, cols, media::GAP, k % cols), y + (k / cols) as f32 * (h + media::GAP), w, h);
            k += 1;
            r
        })
        .collect();
    (cards, y + k.div_ceil(cols) as f32 * (h + media::GAP))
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
        Hit::Act(_) | Hit::Back | Hit::Go(_) | Hit::Find => me.top.rect_of(h),
        Hit::More => me.top.bar.more,
        _ if me.in_shop() && matches!(h, Hit::View | Hit::ShopSource(_) | Hit::ShopNav(_) | Hit::ShopItem(_) | Hit::ShopMore) => me.shop_rect(h),
        Hit::HeadAct(i) => me.head.actions.get(i as usize).map(|r| on_page(me, *r)),
        Hit::View => me.lay.view.map(|r| on_page(me, r)),
        Hit::Card(i) => me.lay.cards.get(i).map(|r| on_page(me, *r)),
        Hit::Row(_) | Hit::RowDelete(_) => Some(me.lay.panel_list),
        Hit::Look(_) => Some(me.lay.look_card),
        Hit::SelColor(_) | Hit::SelNote | Hit::SelCopy | Hit::SelAsk => me.lay.sel_bar,
        Hit::FootGo => me.footnote.as_ref().map(|f| f.card),
        _ => me.lay.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r),
    }
}

/// A part of the library's page on screen.
fn on_page(me: &Reader, r: R) -> R {
    (r.0, r.1 - me.lib_scroll.offset(), r.2, r.3)
}

impl Reader {
    /// Whether the top is a bar: over a book always, over a page once it is scrolled.
    pub fn barred(&self) -> bool {
        if self.open.is_some() {
            return true;
        }
        let headed = self.page == Page::Library && self.hero.is_some() && self.reflowing.is_none();
        let off = if self.page == Page::Store { self.shop.scroll.offset() } else { self.lib_scroll.offset() };
        // A page with no head has its title right under the top.
        if headed { top::scrolled(off) } else { off > 14.0 }
    }

    /// Repaints the page after a scroll.
    pub fn scrolled(&mut self, cx: &mut Cx<Self>) {
        if self.barred() != self.was_barred {
            self.was_barred = self.barred();
            cx.mark_area(self.id, self.lay.body);
        } else if self.in_shop() {
            cx.mark_scroll(self.id, self.lay.body, &self.shop.scroll);
        } else {
            cx.mark_scroll(self.id, self.lay.body, &self.lib_scroll);
        }
    }

    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        let (w, h) = (self.w, self.h);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let compact = compact::is_compact(w);
        let strip = strip();
        let fill = fill(self, &strip);
        self.top.layout(&self.text, w, &fill);
        let l = &mut self.lay;
        l.compact = compact;
        l.parts.clear();
        l.header = (0.0, 0.0, w, top::H);
        l.search = self.top.field.unwrap_or_default();
        if self.top.field.is_some() {
            l.parts.push((l.search, Hit::LibSearch));
            let empty = if self.page == Page::Store { self.shop.query.is_empty() } else { self.query.is_empty() };
            if let Some(cl) = field::search_parts(l.search, !empty).clear {
                l.parts.push((cl, Hit::LibSearchClear));
            }
        }
        l.body = if self.open.is_some() { (0.0, top::H, w, (h - top::H).max(0.0)) } else { (0.0, 0.0, w, h) };
        if self.open.is_some() {
            self.layout_book();
        } else if self.page == Page::Store {
            self.layout_shop();
        } else {
            self.layout_library();
        }
        self.was_barred = self.barred();
        self.retint(cx);
        if self.appearance {
            self.layout_look();
        }
        self.toast.place(&self.text, w, h);
        self.want();
        self.relayout_panel();
        cx.mark(self.id);
    }

    /// The head of the library: the book being read, or the next one.
    fn layout_head(&mut self, w: f32) {
        let Some(b) = self.hero.and_then(|i| self.books.get(i)) else { return };
        let begun = b.progress > 0.0;
        let mut sub = b.authors.join(", ");
        if begun && b.chapters > 1 {
            if !sub.is_empty() {
                sub.push_str(" · ");
            }
            sub.push_str(&i18n::tf("lite.reader.chapterOf", &[("n", &(b.pos_chapter + 1).min(b.chapters).to_string()), ("total", &b.chapters.to_string())]));
        }
        let actions = vec![
            HeadAction::Pill("ui/book", t(if begun { "lite.reader.continue" } else { "plugin.reader.action.open" }).into()),
            HeadAction::Round("ui/list", t("plugin.reader.action.contents").into(), false),
            HeadAction::Round("ui/volume", t("plugin.reader.tts.start").into(), false),
        ];
        let title = row_title(b);
        let content = Content {
            kind: if b.has_cover { Kind::Right } else { Kind::Plain },
            eyebrow: t(if begun { "lite.reader.now" } else { "lite.reader.new" }),
            title: &title,
            sub: &sub,
            extra: if begun { 16.0 } else { 0.0 },
            actions,
            ..Content::default()
        };
        self.head.layout(&self.text, w, &content);
    }

    fn layout_library(&mut self) {
        let body = self.lay.body;
        let pad = parts::page_pad(body.2);
        let room = body.2 - 2.0 * pad;
        self.lay.cards.clear();
        self.lay.view = None;
        self.lay.shelf_y = None;
        if self.books.is_empty() {
            let searching = !self.query.is_empty() || self.filter != 0;
            let bw = body.2.min(460.0);
            let body_text = if searching { t("plugin.reader.empty.noMatchBody") } else { t("plugin.reader.empty.body") };
            let eh = self.empty.layout(&self.text, body_text, bw);
            let y = ((body.3 - eh - 56.0) / 2.0).max(PAGE_TOP + TITLE_H).round();
            self.lay.empty = ((body.2 - bw) / 2.0, y, bw, eh);
            if searching {
                self.lay.shelf_y = Some(PAGE_TOP);
                self.lay.view = Some((body.2 - pad - 34.0, PAGE_TOP - 4.0, 34.0, 34.0));
            } else {
                let w = Button::new(t("plugin.reader.action.import"), ButtonKind::Primary).named("ui/plus").width(&self.text);
                self.lay.parts.push((((body.2 - w) / 2.0, y + eh + 16.0, w, lite_ui::button::PILL_H), Hit::EmptyImport));
            }
            self.lib_scroll.layout(0.0, body.3);
            return;
        }
        let mut y = PAGE_TOP;
        if self.hero.is_some() {
            self.layout_head(body.2);
            y = self.head.h + if body.2 <= chrome::NARROW { FIRST - 2.0 } else { FIRST };
        }
        self.lay.shelf_y = Some(y);
        self.lay.view = Some((body.2 - pad - 34.0, y - 4.0, 34.0, 34.0));
        let hero = self.hero;
        let (cards, end) = grid_of(pad, room, y + TITLE_H, self.books.len(), |i| Some(i) != hero);
        self.lay.cards = cards;
        self.lib_scroll.layout(end - media::GAP + 30.0, body.3);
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
            let lead = 12.0;
            let close_w = if stacked { 0.0 } else { BTN + 4.0 };
            let tabs_r = (p.0 + lead, p.1 + 8.0, (p.2 - lead - 12.0 - close_w).max(60.0), BTN);
            for i in 0..4 {
                l.parts.push((tabs::rect(tabs_r, 4, i), Hit::PanelTab(i as u8)));
            }
            // Over the book the top's Back closes it.
            if !stacked {
                l.parts.push(((tabs_r.0 + tabs_r.2 + 4.0, p.1 + 8.0, BTN, BTN), Hit::PanelClose));
            }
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
        let anchor = self.top.rect_of(Hit::Act(Act::Appearance)).or(self.top.bar.more).unwrap_or((self.w - 40.0, 8.0, 32.0, 32.0));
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
        let x = (first.0 - 12.0).clamp(a_.0 + 4.0, (a_.0 + a_.2 - bw - 4.0).max(a_.0 + 4.0));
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
    let h = 16.0 + lines.len() as f32 * lite_ui::theme::line(20.0) + 8.0 + 34.0 + 10.0;
    let card = lite_ui::overlay::popover((from.0 - 20.0, from.1 - 10.0, 40.0, 20.0), w, h, (me.w, me.h));
    let go_r = (card.0 + card.2 - 10.0 - gw, card.1 + card.3 - 10.0 - 34.0, gw, 34.0);
    Footnote { lines, chapter, anchor, card, go: go_r }
}

// ---------- painting ----------

pub fn paint(me: &mut Reader, cv: &mut Canvas) {
    let th = theme::current();
    let (w, h) = (me.w, me.h);
    lite_ui::glass::fill_window(cv, th.color("palette.panel"));
    let body = me.lay.body;
    if me.open.is_none() {
        if me.reflowing.is_some() {
            paint_reflowing(me, cv);
        } else if me.page == Page::Store {
            me.paint_shop(cv);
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
    paint_top(me, cv);
    // Popovers, menus and dialogs, last.
    if me.appearance {
        paint_look(me, cv);
    }
    if let Some(f) = &me.footnote {
        paint_footnote(me, cv, f.card, f.go);
    }
    if me.top.bar.menu_open() {
        let strip = strip();
        let fill = fill(me, &strip);
        let fx = &me.fx;
        me.top.paint_menu(cv, &mut me.text, &fill, |i| fx.get(Hit::MoreRow(i as u8)));
    }
    if let Some((m, _)) = &me.menu {
        m.paint(cv, &mut me.text);
    }
    match &me.dialog {
        Some(Dialog::Confirm(c, _)) => c.paint(cv, &mut me.text, (0.0, 0.0, w, h), [0.0, 0.0]),
        Some(Dialog::Prompt(p, _)) => p.paint(cv, &mut me.text, (0.0, 0.0, w, h), [0.0, 0.0]),
        Some(Dialog::Catalog(f)) => f.paint(cv, &mut me.text, (0.0, 0.0, w, h), |_| 0.0),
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

fn paint_top(me: &mut Reader, cv: &mut Canvas) {
    let r = me.lay.header;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let strip = strip();
    let fill = fill(me, &strip);
    let bar = me.barred();
    let book = match &me.open {
        Some(o) => Some(o.row.clone()),
        None if bar && me.page == Page::Library => me.hero.and_then(|i| me.books.get(i)).cloned(),
        None => None,
    };
    let picture = book.as_ref().filter(|b| bar && b.has_cover).and_then(|b| me.pictures.cover(&mini_key(b), std::path::Path::new(&b.path)));
    let title = match &book {
        Some(b) => row_title(b),
        None if me.page == Page::Store => me.shop.title(),
        None => t("lite.reader.yours").to_string(),
    };
    let fx = &me.fx;
    me.top.paint(cv, &mut me.text, &fill, Some(Mini { picture: picture.as_deref(), title: &title }), bar, |h| fx.get(h), fx.get(Hit::More));
    if let Some(f) = me.top.field {
        let (field, hint) = if me.page == Page::Store { (&me.shop.query, if me.shop.source == Some(crate::shop::Source::Arxiv) { "plugin.reader.arxiv.search" } else { "plugin.reader.discover.search" }) } else { (&me.query, "plugin.reader.search") };
        field::search_bar(cv, &mut me.text, f, field, if f.2 < 90.0 { "" } else { t(hint) }, fx.get(Hit::LibSearch), fx.get(Hit::LibSearchClear));
    }
}

// ---------- the library ----------

/// The head: the book's cover, title and place, and its actions.
fn paint_head(me: &mut Reader, cv: &mut Canvas, off: f32) {
    let Some(b) = me.hero.and_then(|i| me.books.get(i)) else { return };
    if off > me.head.h {
        return;
    }
    let spec = me.head.spec(cv.scale());
    let made = match &mut me.backs {
        Some(k) if b.has_cover => {
            let path = std::path::PathBuf::from(&b.path);
            k.head(0, &format!("{}:{}", b.id, b.mtime), &spec, move || Box::new(move || pictures::whole(&path)))
        }
        _ => None,
    };
    let fx = &me.fx;
    me.head.paint(cv, &mut me.text, -off, made.as_deref(), |i| fx.get(Hit::HeadAct(i as u8)));
    if b.progress > 0.0 {
        let e = me.head.extra;
        feedback::progress(cv, (e.0, e.1 - off + 18.0, e.2.min(300.0), 4.0), b.progress as f32, false);
        if let Some(last) = me.head.actions.last() {
            let mut note = state_of(b);
            if let Some(l) = time_left(b) {
                note.push_str(" · ");
                note.push_str(&l);
            }
            let x = last.0 + last.2 + 14.0;
            let room = e.0 + e.2 - x;
            if me.text.width(&note, parts::SMALL, Weight::Regular) <= room {
                me.text.draw(cv, &note, x, baseline(last.1 - off, last.3, parts::SMALL), parts::SMALL, Weight::Regular, theme::current().color("palette.muted"));
            }
        }
    }
}

fn paint_library(me: &mut Reader, cv: &mut Canvas) {
    let body = me.lay.body;
    me.lib_scroll.pane(cv, body);
    if !cv.visible(body.0, body.1, body.2, body.3) {
        return;
    }
    let pad = parts::page_pad(body.2);
    let off = me.lib_scroll.offset();
    if me.hero.is_some() {
        paint_head(me, cv, off);
    } else {
        lite_ui::head::tone_down(cv, (0.0, -off, body.2, 330.0));
    }
    if let Some(y) = me.lay.shelf_y {
        let title = if me.filter == 0 { t("lite.reader.yours") } else { filters(me).get(me.filter).map_or("", |f| f.1) };
        media::heading(cv, &mut me.text, pad, baseline(y - off, 27.55, media::HEADING), title, body.2 - 2.0 * pad - 44.0);
    }
    if let Some(r) = me.lay.view {
        IconButton::new("ui/filter").active(me.filter != 0).paint(cv, (r.0, r.1 - off, r.2, r.3), me.fx.get(Hit::View));
    }
    if me.books.is_empty() {
        let searching = !me.query.is_empty() || me.filter != 0;
        let (title, text) = if searching { (t("plugin.reader.empty.noMatch"), t("plugin.reader.empty.noMatchBody")) } else { (t("plugin.reader.empty.title"), t("plugin.reader.empty.body")) };
        me.empty.paint(cv, &mut me.text, me.lay.empty, icons::app, title, text);
        if let Some((r, hit)) = me.lay.parts.iter().find(|(_, h)| *h == Hit::EmptyImport).copied() {
            Button::new(t("plugin.reader.action.import"), ButtonKind::Primary).named("ui/plus").paint(cv, &mut me.text, r, me.fx.get(hit));
        }
        return;
    }
    let k = cv.scale();
    let by_author = SORTS[me.sort].0 == "author";
    let mut wanted = std::collections::HashSet::new();
    if let Some(b) = me.hero.and_then(|i| me.books.get(i)) {
        wanted.insert(mini_key(b));
    }
    let cards = std::mem::take(&mut me.lay.cards);
    for (i, card) in cards.iter().enumerate() {
        let r = (card.0, card.1 - off, card.2, card.3);
        if card.2 <= 0.0 || r.1 > body.3 + 4.0 || r.1 + r.3 < -4.0 {
            continue;
        }
        let Some(b) = me.books.get(i) else { continue };
        // Every cover on screen is wanted, also when only a part is painted.
        let key = CoverKey { id: b.id.clone(), stamp: b.mtime, w: (r.2 * k).round() as u32, h: (r.3 * k).round() as u32, r: (Shape::Tall.radius(r.2) * k).round() as u32 };
        let seen = cv.visible(r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0);
        let title = row_title(b);
        let art = if !seen {
            None
        } else if b.has_cover {
            me.pictures.cover(&key, std::path::Path::new(&b.path))
        } else {
            me.pictures.blank(&key, &title)
        };
        if b.has_cover {
            wanted.insert(key);
        }
        if !seen {
            continue;
        }
        // In the order of the authors their names are what the eye goes by.
        let sub = if by_author && !b.authors.is_empty() { format!("{} · {}", b.authors.join(", "), state_of(b)) } else { state_of(b) };
        Card { art: art.as_deref(), icon: "ui/book", title: &title, sub: &sub, shape: Shape::Tall, lifts: true, hover: me.fx.get(Hit::Card(i)), ..Card::default() }.paint(cv, &mut me.text, r);
        if !matches!(b.format.as_str(), "epub" | "") {
            media::art_badge(cv, &mut me.text, r, &b.format.to_uppercase(), None);
        }
    }
    me.lay.cards = cards;
    me.pictures.keep_covers(&wanted);
    let y0 = if me.was_barred { top::H } else { 0.0 };
    me.lib_scroll.paint_bar(cv, (body.0, y0, body.2, body.3 - y0));
}

fn paint_reflowing(me: &mut Reader, cv: &mut Canvas) {
    let body = me.lay.body;
    let th = theme::current();
    lite_ui::head::tone_down(cv, (0.0, 0.0, body.2, 330.0));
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
    if me.flows() {
        me.flow.pane(cv, area);
    }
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
                draw(cv, (g.x0, g.top - me.flow.offset()), area);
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
    if me.panel.is_some() {
        me.panel_scroll.pane(cv, me.lay.panel_list);
    }
    if !cv.visible(p.0, p.1, p.2, p.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    fill_rect(cv, p.0, p.1, p.2, p.3, th.color("palette.panel"));
    if !me.nav.is_stacked() {
        parts::side_ground(cv, p);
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
                    ldata::row_ground(cv, (r.0, r.1 + 2.0, r.2, r.3 - 4.0), cur == Some(i), fx.get(Hit::Row(i)));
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
        y += lite_ui::theme::line(20.0);
    }
    Button::new(t("plugin.reader.action.goToNote"), ButtonKind::Ghost).icon(icons::arrow_left).size(13.0).paint(cv, &mut me.text, go, me.fx.get(Hit::FootGo));
}

/// Whether (x, y) is on an open popover (a press there is not on the page).
pub fn on_popover(me: &Reader, x: f32, y: f32) -> bool {
    (me.appearance && inside(me.lay.look_card, x, y)) || me.footnote.as_ref().is_some_and(|f| inside(f.card, x, y)) || me.lay.sel_bar.is_some_and(|r| inside(r, x, y))
}
