//! Pointer and keyboard: what a press, a drag, the wheel and a key do, the
//! menus' and dialogs' answers, and the `debug …` messages headless tests send.

use std::path::{Path, PathBuf};
use std::time::Instant;

use lite_reader_core::store;
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_RIGHT};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::field::{self, FieldEvent};
use lite_ui::geom::inflate;
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::top;
use lite_ui::richtext;
use lite_ui::{i18n, inside, Key};
use serde_json::json;

use crate::convert::Link;
use crate::data::USER;
use crate::reading::{self, Sel};
use crate::typeset::Job as TJob;
use crate::view::{self, Row};
use crate::{cmd, t, Act, Aloud, Ask, Dialog, Hit, Look, MenuFor, Page, Pane, PromptFor, Reader, Tab, COLORS, FIND_DELAY, LIB_FIND_DELAY, SORTS, TABS};

const FIELD_TEXT: f32 = 13.5;
/// A press that moves this far is a drag (a selection).
const DRAG: f32 = 5.0;
/// Wheel distance that turns a page in paged mode.
const WHEEL_PAGE: f32 = 40.0;

/// What is under (x, y), the menus and dialogs aside.
pub fn hit_at(me: &Reader, x: f32, y: f32) -> Option<Hit> {
    if me.appearance {
        if let Some((_, l)) = me.lay.look.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(Hit::Look(*l));
        }
        if inside(me.lay.look_card, x, y) {
            return None;
        }
    }
    if let Some(f) = &me.footnote {
        if inside(f.go, x, y) {
            return Some(Hit::FootGo);
        }
        if inside(f.card, x, y) {
            return None;
        }
    }
    if let Some((bar, parts)) = me.sel_bar() {
        if inside(bar, x, y) {
            return parts.into_iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| h);
        }
    }
    for (r, k) in me.top.hits() {
        if inside(r, x, y) {
            return Some(k.unwrap_or(Hit::More));
        }
    }
    let stacked_panel = me.nav.is_stacked() && me.panel.is_some() && me.nav.top() == Pane::Panel;
    if let Some((_, h)) = me.lay.parts.iter().rev().find(|(r, h)| inside(*r, x, y) && part_shown(me, *h, stacked_panel)) {
        return Some(*h);
    }
    if y < me.lay.body.1 {
        return None;
    }
    if me.open.is_none() {
        if me.reflowing.is_some() || me.barred() && y < top::H {
            return None;
        }
        if me.page == Page::Store {
            return me.shop_hit(x, y);
        }
        let y = y + me.lib_scroll.offset();
        if me.lay.view.is_some_and(|r| inside(r, x, y)) {
            return Some(Hit::View);
        }
        if me.hero.is_some() && y < me.head.h {
            return Some(me.head.actions.iter().position(|r| inside(*r, x, y)).map_or(Hit::HeadArea, |i| Hit::HeadAct(i as u8)));
        }
        return me.lay.cards.iter().position(|r| inside(*r, x, y)).map(Hit::Card);
    }
    let panel_shown = me.panel.is_some() && (!me.nav.is_stacked() || stacked_panel);
    if panel_shown && inside(me.lay.panel, x, y) {
        let a = me.lay.panel_list;
        if !inside(a, x, y) {
            return None;
        }
        let off = me.panel_scroll.offset();
        for (i, (ry, h, row)) in me.lay.rows.iter().enumerate() {
            let r = (a.0 + 8.0, a.1 + ry - off, a.2 - 16.0, *h);
            if !inside(r, x, y) {
                continue;
            }
            let del = match row {
                Row::Bookmark(..) => Some((r.0 + r.2 - 34.0, r.1 + 6.0, 32.0, 32.0)),
                Row::Highlight(..) => Some((r.0 + r.2 - 34.0, r.1 + 4.0, 32.0, 32.0)),
                _ => None,
            };
            if del.is_some_and(|d| inside(d, x, y)) {
                return Some(Hit::RowDelete(i));
            }
            return matches!(row, Row::Toc(..) | Row::Bookmark(..) | Row::Highlight(..) | Row::Hit(..)).then_some(Hit::Row(i));
        }
        return None;
    }
    if inside(me.lay.page.area, x, y) && !stacked_panel {
        return Some(Hit::Page);
    }
    None
}

/// Whether a laid out part is on screen (the panel's under a stacked book, and the reverse).
fn part_shown(me: &Reader, h: Hit, stacked_panel: bool) -> bool {
    let panel_part = matches!(h, Hit::PanelTab(_) | Hit::PanelClose | Hit::FindField | Hit::FindClear | Hit::Export);
    if me.nav.is_stacked() && me.panel.is_some() {
        panel_part == stacked_panel
    } else {
        true
    }
}

fn hoverable(h: Hit) -> bool {
    !matches!(h, Hit::Page | Hit::HeadArea | Hit::FindField | Hit::Track)
}

fn hover(me: &mut Reader, cx: &mut Cx<Reader>, h: Option<Hit>) {
    for k in me.fx.hover(h) {
        if let Some(r) = view::rect_of(me, k) {
            cx.mark_area(me.id, inflate(r, 4.0));
        }
    }
}

pub fn pointer(me: &mut Reader, cx: &mut Cx<Reader>, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => me.pointer = (x, y),
        _ => {}
    }
    if let Some(fc) = &mut me.chooser {
        let e = fc.pointer(&me.text, ev, cx.modifiers());
        return me.chooser_event(cx, e);
    }
    if me.dialog.is_some() {
        return dialog_pointer(me, cx, ev);
    }
    if let Some((m, _)) = &mut me.menu {
        match ev {
            Pointer::Motion { x, y } => {
                if m.pointer(&me.text, x, y) {
                    cx.mark(me.id);
                }
            }
            Pointer::Press { x, y, .. } => match m.click(&me.text, x, y) {
                Click::Item(id) => {
                    let (_, what) = me.menu.take().expect("menu");
                    cx.mark(me.id);
                    menu_item(me, cx, what, id);
                }
                Click::Inside => {}
                Click::Outside => {
                    me.menu = None;
                    cx.mark(me.id);
                }
            },
            _ => {}
        }
        return;
    }
    if me.top.bar.menu_open() {
        match ev {
            Pointer::Motion { x, y } => {
                let row = me.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8));
                me.fx.hover(row);
                cx.mark(me.id);
            }
            Pointer::Press { x, y, .. } => {
                let row = me.top.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| i);
                let a = {
                    let strip = view::strip();
                    let fill = view::fill(me, &strip);
                    row.and_then(|i| me.top.menu_action(&fill, i))
                };
                me.top.bar.close_menu();
                me.fx.reset();
                cx.mark(me.id);
                if let Some(a) = a {
                    do_hit(me, cx, a, x, y);
                }
            }
            Pointer::Scroll { dy } if me.top.bar.scroll_menu(dy) => cx.mark(me.id),
            _ => {}
        }
        return;
    }
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
            if me.press.is_some() {
                return drag_to(me, cx, x, y);
            }
            let h = hit_at(me, x, y).filter(|h| hoverable(*h));
            hover(me, cx, h);
        }
        Pointer::Leave => hover(me, cx, None),
        Pointer::Release { button, x, y } => {
            if button == BTN_LEFT {
                release(me, cx, x, y);
            }
        }
        Pointer::Scroll { dy } => scroll(me, cx, dy),
        Pointer::Press { button, x, y } => press(me, cx, button, x, y),
    }
}

fn scroll(me: &mut Reader, cx: &mut Cx<Reader>, dy: f32) {
    let (x, y) = me.pointer;
    if me.open.is_none() {
        let s = if me.page == Page::Store { &mut me.shop.scroll } else { &mut me.lib_scroll };
        if s.by(dy) {
            me.scrolled(cx);
        }
        return;
    }
    let stacked_panel = me.nav.is_stacked() && me.panel.is_some() && me.nav.top() == Pane::Panel;
    if me.panel.is_some() && inside(me.lay.panel, x, y) && (!me.nav.is_stacked() || stacked_panel) {
        if me.panel_scroll.by(dy) {
            cx.mark_scroll(me.id, me.lay.panel_list, &me.panel_scroll);
        }
        return;
    }
    if !inside(me.lay.page.area, x, y) {
        return;
    }
    let g = me.lay.page;
    if g.paged {
        me.wheel += dy;
        if me.wheel.abs() >= WHEEL_PAGE {
            let fwd = me.wheel > 0.0;
            me.wheel = 0.0;
            turn(me, cx, fwd);
        }
        return;
    }
    me.scroll_book(cx, dy);
}

/// Turns a page forwards or back.
pub fn turn(me: &mut Reader, cx: &mut Cx<Reader>, forward: bool) {
    let g = me.lay.page;
    let Some(o) = me.open.as_mut() else { return };
    o.flash = None;
    let moved = if g.paged {
        if forward {
            o.next(&g)
        } else {
            o.prev(&g)
        }
    } else {
        let step = (g.area.3 - 2.0 * 24.0).max(40.0);
        o.scroll_by(&g, if forward { step } else { -step })
    };
    if moved {
        me.turned = Some(Instant::now());
        me.moved(cx);
    }
}

/// The chapter offset under a point of the page, and the layout point.
pub fn page_point(me: &Reader, x: f32, y: f32) -> Option<(f32, f32)> {
    let o = me.open.as_ref()?;
    let l = o.cur()?;
    let g = &me.lay.page;
    if g.paged {
        let mut k = 0;
        for i in 0..g.cols {
            if x >= g.col_x(i) - g.gap / 2.0 {
                k = i;
            }
        }
        let p = o.page + k;
        let (y0, y1) = l.page_range(p.min(l.pages.len().saturating_sub(1)));
        let ly = (y - g.top + y0).clamp(y0, (y1 - 0.5).max(y0));
        Some((x - g.col_x(k), ly))
    } else {
        Some((x - g.x0, y - g.top + o.scroll))
    }
}

fn offset_at(me: &Reader, x: f32, y: f32) -> Option<u32> {
    let (lx, ly) = page_point(me, x, y)?;
    let l = me.open.as_ref()?.cur()?;
    l.layout.offset_at(lx, ly, &me.text)
}

fn link_at(me: &Reader, x: f32, y: f32) -> Option<Link> {
    let (lx, ly) = page_point(me, x, y)?;
    let l = me.open.as_ref()?.cur()?;
    match richtext::hit(&l.layout, lx, ly)? {
        richtext::Hit::Link(i) => l.chapter.links.get(i as usize).cloned(),
        richtext::Hit::Image(_) => None,
    }
}

fn press(me: &mut Reader, cx: &mut Cx<Reader>, button: u32, x: f32, y: f32) {
    let h = hit_at(me, x, y);
    if !matches!(h, Some(Hit::LibSearch | Hit::LibSearchClear | Hit::Find)) && me.page_field().focused {
        // An empty field closes.
        me.page_field().focused = false;
        me.relayout(cx);
    }
    if h != Some(Hit::FindField) && h != Some(Hit::FindClear) && me.find.focused {
        me.find.focused = false;
        cx.mark_area(me.id, me.lay.panel);
    }
    // A press outside an open popover closes it, and does nothing else.
    let on_pop = view::on_popover(me, x, y);
    if !on_pop && (me.appearance || me.footnote.is_some()) && h != Some(Hit::Act(Act::Appearance)) {
        me.appearance = false;
        me.footnote = None;
        cx.mark(me.id);
        if h == Some(Hit::Page) {
            return;
        }
    }
    if button == BTN_RIGHT {
        match h {
            Some(Hit::Card(i)) => card_menu(me, cx, i, None, (x, y)),
            Some(Hit::HeadArea | Hit::HeadAct(_)) => {
                if let Some(i) = me.hero {
                    card_menu(me, cx, i, None, (x, y));
                }
            }
            Some(Hit::ShopItem(i)) => {
                if let Some((m, what)) = me.shop_item_menu(i as usize, (x, y)) {
                    open_menu(me, cx, m, what);
                }
            }
            Some(Hit::ShopSource(i)) => {
                if let Some((id, name)) = me.shop_catalog_at(i as usize) {
                    let mut del = Item::new(cmd::REMOVE, t("plugin.reader.discover.catalog.remove"), "ui/trash");
                    del.danger = true;
                    let m = ContextMenu::at(&me.text, vec![Entry::Item(del)], x, y, (me.w, me.h));
                    open_menu(me, cx, m, MenuFor::Catalog(id, name));
                }
            }
            Some(Hit::Page) => {
                if let Some(id) = offset_at(me, x, y).and_then(|off| me.open.as_ref()?.highlight_at(off)?["highlight_id"].as_str().map(str::to_string)) {
                    highlight_menu(me, cx, id, (x, y));
                }
            }
            _ => {}
        }
        return;
    }
    if button != BTN_LEFT {
        return;
    }
    // The top stands for a title bar, over a page's head too: dragging it moves the window.
    if y < top::H && matches!(h, None | Some(Hit::HeadArea)) {
        cx.begin_move(me.id);
        return;
    }
    let Some(h) = h else { return };
    do_hit(me, cx, h, x, y);
}

/// What a press on `h` does.
fn do_hit(me: &mut Reader, cx: &mut Cx<Reader>, h: Hit, x: f32, y: f32) {
    match h {
        Hit::Act(a) => act(me, cx, a),
        Hit::HeadArea => {}
        Hit::Go(p) => me.show_page(cx, p),
        Hit::Find => {
            me.page_field().focused = true;
            me.relayout(cx);
        }
        Hit::HeadAct(i) => {
            let Some(b) = me.hero.and_then(|i| me.books.get(i)).cloned() else { return };
            me.open_row(cx, b, None);
            if me.open.is_none() {
                return;
            }
            match i {
                1 => me.show_panel(cx, Tab::Contents),
                2 => {
                    me.toggle_aloud(cx);
                    // The place is known when the chapter is laid out.
                    if let Some(a) = me.aloud.as_mut() {
                        *a = Aloud::later();
                    }
                }
                _ => {}
            }
        }
        Hit::View => {
            let anchor = view::rect_of(me, Hit::View).unwrap_or((me.w - 40.0, 40.0, 34.0, 34.0));
            if me.page == Page::Store {
                if let Some((m, what)) = me.shop_view_menu(anchor) {
                    open_menu(me, cx, m, what);
                }
                return;
            }
            let mut v: Vec<Entry> = view::filters(me).into_iter().map(|(i, name)| Entry::Item(Item::new(cmd::FILTER + i as u32, name, ["ui/grid", "ui/eye", "ui/check", "ui/scientific"][i]).checked(i == me.filter))).collect();
            v.push(Entry::Separator);
            v.extend(sort_entries(me));
            v.push(Entry::Separator);
            v.push(Entry::Item(Item::new(cmd::RESCAN, t("plugin.reader.action.rescan"), "ui/refresh").disabled(me.scanning)));
            open_menu(me, cx, ContextMenu::open(&me.text, v, anchor, (me.w, me.h)), MenuFor::View);
        }
        Hit::ShopSource(i) => me.shop_source(cx, i as usize),
        Hit::ShopNav(i) => me.shop_nav(cx, i as usize),
        Hit::ShopItem(i) => me.shop_get(cx, i as usize),
        Hit::ShopMore => me.shop_more(cx),
        Hit::More => {
            let strip = view::strip();
            let fill = view::fill(me, &strip);
            me.top.toggle_menu(&me.text, &fill, (me.w, me.h));
            me.fx.reset();
            cx.mark(me.id);
        }
        Hit::MoreRow(_) => {}
        Hit::Back => {
            if me.nav.is_stacked() && me.panel.is_some() && me.nav.top() == Pane::Panel {
                me.close_panel(cx);
            } else if me.in_shop() {
                me.shop_back(cx);
            } else {
                me.close_book(cx, true);
            }
        }
        Hit::LibSearch => {
            let r = me.lay.search;
            let field = if me.page == Page::Store { &mut me.shop.query } else { &mut me.query };
            field.focused = true;
            let r = field::search_parts(r, !field.is_empty()).field;
            field.click(&me.text, r, x, FIELD_TEXT);
            cx.mark_area(me.id, me.lay.header);
        }
        Hit::LibSearchClear => {
            let field = me.page_field();
            field.set("");
            field.focused = true;
            search_changed(me, cx);
        }
        Hit::Card(i) => {
            if let Some(b) = me.books.get(i).cloned() {
                me.open_row(cx, b, None);
            }
        }
        Hit::EmptyImport => me.import_dialog(cx),
        Hit::Page => {
            me.press = Some((x, y, Instant::now(), false));
            if let Some(o) = me.open.as_mut() {
                if o.sel.take().is_some() {
                    me.mark_book(cx);
                }
            }
        }
        Hit::Track => {
            let tr = me.lay.track;
            let f = ((x - tr.0) / tr.2.max(1.0)).clamp(0.0, 1.0) as f64;
            seek(me, cx, f);
        }
        Hit::NoteClose => {
            if let Some(o) = me.open.as_mut() {
                o.note_closed = true;
            }
            me.relayout(cx);
        }
        Hit::PanelTab(i) => {
            let tab = TABS[i as usize];
            if me.panel != Some(tab) {
                me.panel = Some(tab);
                me.find.focused = tab == Tab::Search;
                me.panel_scroll.reset();
                me.relayout(cx);
                if tab == Tab::Contents {
                    me.reveal_current_toc();
                }
            }
        }
        Hit::PanelClose => me.close_panel(cx),
        Hit::Row(i) => row_press(me, cx, i),
        Hit::RowDelete(i) => row_delete(me, cx, i),
        Hit::Export => me.export_highlights(cx),
        Hit::FindField => {
            me.find.focused = true;
            let r = field::search_parts(me.lay.find, !me.find.is_empty()).field;
            me.find.click(&me.text, r, x, FIELD_TEXT);
            cx.mark_area(me.id, me.lay.panel);
        }
        Hit::FindClear => {
            me.find.set("");
            me.find.focused = true;
            me.run_find();
            me.relayout(cx);
        }
        Hit::Look(l) => look(me, cx, l),
        Hit::SelColor(i) => me.add_highlight(cx, COLORS[i as usize].0, ""),
        Hit::SelNote => {
            let mut p = Prompt::new(t("plugin.reader.prompt.note").to_string(), "", t("plugin.reader.discover.catalog.save"), t("plugin.reader.prompt.cancel"));
            p.layout(&me.text, me.w, me.h);
            me.dialog = Some(Dialog::Prompt(p, PromptFor::NewNote { color: "yellow" }));
            cx.mark(me.id);
        }
        Hit::SelCopy => {
            let s = me.selected_text();
            me.copy(cx, s);
        }
        Hit::SelAsk => {
            let s = me.selected_text();
            let anchor = me.lay.sel_bar.unwrap_or((x, y, 1.0, 1.0));
            let entries = vec![
                Entry::Item(Item::new(cmd::EXPLAIN, t("plugin.reader.ai.explain"), "ui/info")),
                Entry::Item(Item::new(cmd::TRANSLATE, t("plugin.reader.ai.translate"), "ui/globe")),
                Entry::Item(Item::new(cmd::DEFINE, t("plugin.reader.ai.define"), "ui/search")),
            ];
            open_menu(me, cx, ContextMenu::open(&me.text, entries, anchor, (me.w, me.h)), MenuFor::AskSel(s));
        }
        Hit::FootGo => {
            if let Some(f) = me.footnote.take() {
                me.follow_internal(cx, f.chapter, Some(f.anchor));
            }
            cx.mark(me.id);
        }
    }
}

/// The page's search changed: the library shows it, the Store asks its source.
fn search_changed(me: &mut Reader, cx: &mut Cx<Reader>) {
    if me.page == Page::Store {
        return me.shop_browse(cx);
    }
    me.query_due = None;
    me.lib_scroll.reset();
    me.load_library(cx);
}

fn sort_entries(me: &Reader) -> impl Iterator<Item = Entry> {
    let sort = me.sort;
    SORTS.iter().enumerate().map(move |(i, (_, k))| Entry::Item(Item::new(cmd::SORT + i as u32, t(k), "ui/list").checked(i == sort)))
}

fn drag_to(me: &mut Reader, cx: &mut Cx<Reader>, x: f32, y: f32) {
    let Some((px, py, t0, dragged)) = me.press else { return };
    if !dragged && (x - px).hypot(y - py) < DRAG {
        return;
    }
    let anchor = if dragged { None } else { offset_at(me, px, py) };
    let head = offset_at(me, x, y);
    let Some(o) = me.open.as_mut() else { return };
    let chapter = o.chapter;
    if !dragged {
        let (Some(a), Some(h)) = (anchor, head) else { return };
        o.sel = Some(Sel { chapter, anchor: a, head: h, dragging: true });
        me.press = Some((px, py, t0, true));
    } else if let (Some(s), Some(h)) = (o.sel.as_mut(), head) {
        s.head = h;
    }
    me.mark_book(cx);
}

fn release(me: &mut Reader, cx: &mut Cx<Reader>, x: f32, y: f32) {
    let Some((_, _, _, dragged)) = me.press.take() else { return };
    if dragged {
        if let Some(o) = me.open.as_mut() {
            if let Some(s) = o.sel.as_mut() {
                s.dragging = false;
                if s.anchor == s.head {
                    o.sel = None;
                }
            }
        }
        me.mark_book(cx);
        return;
    }
    // A tap: a link, a highlight, or the page edges.
    if let Some(link) = link_at(me, x, y) {
        return follow(me, cx, link, (x, y));
    }
    if let Some(id) = offset_at(me, x, y).and_then(|off| me.open.as_ref()?.highlight_at(off)?["highlight_id"].as_str().map(str::to_string)) {
        return highlight_menu(me, cx, id, (x, y));
    }
    let a = me.lay.page.area;
    if me.lay.page.paged {
        if x < a.0 + a.2 * 0.3 {
            turn(me, cx, false);
        } else if x > a.0 + a.2 * 0.7 {
            turn(me, cx, true);
        }
    }
}

fn follow(me: &mut Reader, cx: &mut Cx<Reader>, link: Link, at: (f32, f32)) {
    match link {
        Link::External(url) => {
            lite_core::open::later(url);
        }
        Link::Internal { chapter, anchor, note } => match (note, anchor) {
            (true, Some(a)) => {
                if let Some(o) = &me.open {
                    me.typeset.urgent(TJob::Note { gen: o.gen, chapter, anchor: a, from: at });
                }
            }
            (_, anchor) => me.follow_internal(cx, chapter, anchor),
        },
    }
}

/// Goes to a fraction of the book (the progress line).
pub fn seek(me: &mut Reader, cx: &mut Cx<Reader>, f: f64) {
    let g = me.lay.page;
    let Some(o) = me.open.as_mut() else { return };
    if o.lengths.is_empty() {
        return;
    }
    let (ch, frac) = reading::locate_progress(&o.lengths, f);
    let off = (o.lengths.get(ch).copied().unwrap_or(0) as f64 * frac) as u32;
    o.go(&g, ch, off);
    me.moved(cx);
}

/// Where a panel row leads: chapter, offset, anchor, highlight range.
type Target = (usize, u32, Option<String>, Option<(u32, u32)>);

fn row_press(me: &mut Reader, cx: &mut Cx<Reader>, i: usize) {
    let Some((_, _, row)) = me.lay.rows.get(i).cloned() else { return };
    let stacked = me.nav.is_stacked();
    let target: Option<Target> = {
        let Some(o) = &me.open else { return };
        match &row {
            Row::Toc(_, ch, anchor, _) => Some((*ch, 0, anchor.clone(), None)),
            Row::Bookmark(k, _) => o.bookmarks.get(*k).map(|b| (b["chapter"].as_u64().unwrap_or(0) as usize, b["offset"].as_u64().unwrap_or(0) as u32, None, None)),
            Row::Highlight(k, ..) => o.highlights.get(*k).map(|h| (h["chapter"].as_u64().unwrap_or(0) as usize, h["start"].as_u64().unwrap_or(0) as u32, None, None)),
            Row::Hit(k, _) => o.hits.get(*k).map(|h| (h.chapter, h.offset, None, Some((h.offset, h.offset + h.len)))),
            _ => None,
        }
    };
    let Some((ch, off, anchor, flash)) = target else { return };
    if let Some(o) = me.open.as_mut() {
        o.flash = flash.map(|(a, b)| (ch, a, b));
    }
    if anchor.is_some() {
        me.follow_internal(cx, ch, anchor);
    } else {
        let g = me.lay.page;
        if let Some(o) = me.open.as_mut() {
            o.go(&g, ch, off);
        }
        me.moved(cx);
    }
    if stacked {
        me.close_panel(cx);
    } else {
        cx.mark_area(me.id, me.lay.panel);
    }
}

fn row_delete(me: &mut Reader, cx: &mut Cx<Reader>, i: usize) {
    let Some((_, _, row)) = me.lay.rows.get(i) else { return };
    let Some(o) = &me.open else { return };
    match row {
        Row::Bookmark(k, _) => {
            if let Some(id) = o.bookmarks.get(*k).and_then(|b| b["bookmark_id"].as_str()) {
                let _ = store::delete_bookmark(&me.db, USER, id);
            }
        }
        Row::Highlight(k, ..) => {
            if let Some(id) = o.highlights.get(*k).and_then(|h| h["highlight_id"].as_str()) {
                let _ = store::delete_highlight(&me.db, USER, id);
            }
        }
        _ => return,
    }
    me.reload_marks(cx);
}

/// The appearance popover's controls.
fn look(me: &mut Reader, cx: &mut Cx<Reader>, l: Look) {
    let s = me.settings;
    let patch = match l {
        Look::Theme(i) => json!({ "theme": (["auto", "light", "sepia", "dark"][i as usize]) }),
        Look::Font(i) => json!({ "font": (["book", "serif", "sans", "mono"][i as usize]) }),
        Look::Smaller => json!({ "size": s.size.saturating_sub(10) }),
        Look::Larger => json!({ "size": s.size + 10 }),
        Look::Tighter => json!({ "line_height": ((s.line_height - 0.1) * 10.0).round() / 10.0 }),
        Look::Looser => json!({ "line_height": ((s.line_height + 0.1) * 10.0).round() / 10.0 }),
        Look::Margins(i) => json!({ "margins": (["narrow", "normal", "wide"][i as usize]) }),
        Look::Layout(i) => json!({ "layout": (["paged", "scroll"][i as usize]) }),
        Look::Justify => json!({ "justify": !s.justify }),
        Look::BookStyles => json!({ "publisher_styles": !s.publisher_styles }),
    };
    me.set(cx, patch);
}

pub fn act(me: &mut Reader, cx: &mut Cx<Reader>, a: Act) {
    match a {
        Act::Import => me.import_dialog(cx),
        Act::Rescan => {
            me.rescan(true);
            cx.mark_area(me.id, me.lay.header);
        }
        Act::Sort => {
            let entries = sort_entries(me).collect();
            let anchor = view::rect_of(me, Hit::View).unwrap_or((me.w - 40.0, 8.0, 32.0, 32.0));
            open_menu(me, cx, ContextMenu::open(&me.text, entries, anchor, (me.w, me.h)), MenuFor::Sort);
        }
        Act::Contents => me.show_panel(cx, Tab::Contents),
        Act::Search => me.show_panel(cx, Tab::Search),
        Act::Highlights => me.show_panel(cx, Tab::Highlights),
        Act::Bookmark => me.toggle_bookmark(cx),
        Act::Appearance => {
            if let Some(o) = me.open.as_mut() {
                o.sel = None;
            }
            let on = !me.appearance;
            me.close_popups();
            me.appearance = on;
            me.relayout(cx);
        }
        Act::Assistant => {
            let entries = vec![
                Entry::Item(Item::new(cmd::SUMMARY, t("plugin.reader.ai.summarize"), "ui/doc")),
                Entry::Item(Item::new(cmd::SO_FAR, t("plugin.reader.ai.soFar"), "ui/history")),
                Entry::Item(Item::new(cmd::PAGE, t("plugin.reader.ai.page"), "ui/info")),
            ];
            let anchor = me.top.rect_of(Hit::Act(Act::Assistant)).or(me.top.bar.more).unwrap_or((me.w - 40.0, 8.0, 32.0, 32.0));
            open_menu(me, cx, ContextMenu::open(&me.text, entries, anchor, (me.w, me.h)), MenuFor::Assistant);
        }
        Act::Aloud => me.toggle_aloud(cx),
        Act::AddCatalog => me.shop_ask_catalog(cx),
        Act::Original => {
            if let Some(o) = &me.open {
                crate::spawn_detached("lite-pdf", Path::new(&o.row.path));
            }
        }
    }
}

fn open_menu(me: &mut Reader, cx: &mut Cx<Reader>, m: ContextMenu, what: MenuFor) {
    me.top.bar.close_menu();
    me.appearance = false;
    me.fx.reset();
    me.menu = Some((m, what));
    cx.mark(me.id);
}

/// The book menu (a right click on a cover): LiteAura's card actions.
pub fn card_menu(me: &mut Reader, cx: &mut Cx<Reader>, i: usize, anchor: Option<lite_ui::R>, at: (f32, f32)) {
    let Some(b) = me.books.get(i) else { return };
    let reflowed = b.format == "pdf" && lite_reader_core::reflow::cached_package(Path::new(&b.path)).is_some();
    let mut entries = vec![
        Entry::Item(Item::new(cmd::OPEN, t("plugin.reader.action.open"), "ui/doc")),
        Entry::Item(Item::new(cmd::FINISHED, if b.finished { t("plugin.reader.action.markUnread") } else { t("plugin.reader.action.markFinished") }, "ui/check")),
    ];
    if reflowed {
        entries.push(Entry::Item(Item::new(cmd::ORIGINAL, t("plugin.reader.pdf.original"), "ui/file")));
    }
    entries.push(Entry::Item(Item::new(cmd::SHOW, t("plugin.reader.action.showInFiles"), "ui/folder-open")));
    entries.push(Entry::Separator);
    entries.push(Entry::Item(Item::new(cmd::REMOVE, t("plugin.reader.action.remove"), "ui/close")));
    let mut del = Item::new(cmd::DELETE, t("plugin.reader.action.deleteFile"), "ui/trash");
    del.danger = true;
    entries.push(Entry::Item(del));
    let id = b.id.clone();
    let m = match anchor {
        Some(r) => ContextMenu::open(&me.text, entries, r, (me.w, me.h)),
        None => ContextMenu::at(&me.text, entries, at.0, at.1, (me.w, me.h)),
    };
    open_menu(me, cx, m, MenuFor::Card(id));
}

fn highlight_menu(me: &mut Reader, cx: &mut Cx<Reader>, id: String, at: (f32, f32)) {
    let Some(o) = &me.open else { return };
    let Some(h) = o.highlights.iter().find(|h| h["highlight_id"].as_str() == Some(&id)) else { return };
    let color = h["color"].as_str().unwrap_or("yellow").to_string();
    let has_note = !h["note"].as_str().unwrap_or("").is_empty();
    let mut entries: Vec<Entry> = COLORS
        .iter()
        .enumerate()
        .map(|(i, (name, _, _))| {
            let key = match *name {
                "green" => "plugin.reader.color.green",
                "blue" => "plugin.reader.color.blue",
                "pink" => "plugin.reader.color.pink",
                "purple" => "plugin.reader.color.purple",
                _ => "plugin.reader.color.yellow",
            };
            Entry::Item(Item::new(cmd::COLOR + i as u32, t(key), "ui/droplet").checked(color == *name))
        })
        .collect();
    entries.push(Entry::Separator);
    entries.push(Entry::Item(Item::new(cmd::NOTE, if has_note { t("plugin.reader.action.editNote") } else { t("plugin.reader.action.note") }, "ui/pencil")));
    entries.push(Entry::Item(Item::new(cmd::COPY, t("plugin.reader.action.copy"), "ui/copy")));
    let mut del = Item::new(cmd::DELETE_HL, t("plugin.reader.action.deleteHighlight"), "ui/trash");
    del.danger = true;
    entries.push(Entry::Item(del));
    let m = ContextMenu::at(&me.text, entries, at.0, at.1, (me.w, me.h));
    open_menu(me, cx, m, MenuFor::Highlight(id));
}

fn menu_item(me: &mut Reader, cx: &mut Cx<Reader>, what: MenuFor, id: u32) {
    match what {
        MenuFor::View if id == cmd::RESCAN => act(me, cx, Act::Rescan),
        MenuFor::View if (cmd::FILTER..cmd::RESCAN).contains(&id) => {
            me.filter = (id - cmd::FILTER) as usize;
            me.lib_scroll.reset();
            me.load_library(cx);
        }
        MenuFor::ShopView => me.shop_view(cx, id),
        MenuFor::ShopItem(i) => me.shop_item_do(cx, i, id),
        MenuFor::Catalog(id, name) => {
            let mut c = Confirm::new(i18n::tf("plugin.reader.discover.catalog.removeConfirm", &[("name", &name)]), t("plugin.reader.discover.catalog.remove"), t("plugin.reader.prompt.cancel"), true);
            c.layout(&me.text, me.w, me.h);
            me.dialog = Some(Dialog::Confirm(c, Ask::Catalog(id)));
            cx.mark(me.id);
        }
        MenuFor::Sort | MenuFor::View => {
            let i = (id - cmd::SORT) as usize;
            if i < SORTS.len() {
                me.sort = i;
                me.lib_scroll.reset();
                me.load_library(cx);
            }
        }
        MenuFor::Card(book) => {
            let Some(b) = me.books.iter().find(|b| b.id == book).cloned() else { return };
            match id {
                cmd::OPEN => me.open_row(cx, b, None),
                cmd::FINISHED => {
                    let _ = store::set_finished(&me.db, USER, &b.id, !b.finished);
                    me.load_library(cx);
                    crate::data::notify_widgets();
                }
                cmd::ORIGINAL => crate::spawn_detached("lite-pdf", Path::new(&b.path)),
                cmd::SHOW => {
                    let dir = Path::new(&b.path).parent().map(Path::to_path_buf).unwrap_or_else(crate::data::home);
                    crate::spawn_detached("lite-files", &dir);
                }
                cmd::REMOVE | cmd::DELETE => {
                    let file = id == cmd::DELETE;
                    let title = view::row_title(&b);
                    let msg = if file { i18n::tf("plugin.reader.confirm.deleteFile", &[("title", &title)]) } else { i18n::tf("plugin.reader.confirm.remove", &[("title", &title)]) };
                    let ok = if file { t("plugin.reader.action.deleteFile") } else { t("plugin.reader.action.remove") };
                    let mut c = Confirm::new(msg, ok, t("plugin.reader.prompt.cancel"), file);
                    c.layout(&me.text, me.w, me.h);
                    me.dialog = Some(Dialog::Confirm(c, Ask::Remove { id: b.id.clone(), file }));
                    cx.mark(me.id);
                }
                _ => {}
            }
        }
        MenuFor::Assistant => {
            let Some(o) = &me.open else { return };
            let title = view::row_title(&o.row);
            let chapter = o.chapter_title(o.chapter);
            let prompt = match id {
                cmd::SUMMARY => i18n::tf("plugin.reader.ai.summarizePrompt", &[("title", &title), ("chapter", &chapter)]),
                cmd::SO_FAR => i18n::tf("plugin.reader.ai.soFarPrompt", &[("title", &title)]),
                _ => i18n::tf("plugin.reader.ai.pagePrompt", &[("title", &title)]),
            };
            me.ask(cx, prompt);
        }
        MenuFor::AskSel(text) => {
            let title = me.open.as_ref().map(|o| view::row_title(&o.row)).unwrap_or_default();
            let prompt = match id {
                cmd::EXPLAIN => i18n::tf("plugin.reader.ai.explainPrompt", &[("title", &title), ("text", &text)]),
                cmd::TRANSLATE => i18n::tf("plugin.reader.ai.translatePrompt", &[("text", &text)]),
                _ => i18n::tf("plugin.reader.ai.definePrompt", &[("title", &title), ("text", &text)]),
            };
            me.ask(cx, prompt);
        }
        MenuFor::Highlight(hid) => match id {
            cmd::NOTE => {
                let note = me.open.as_ref().and_then(|o| o.highlights.iter().find(|h| h["highlight_id"].as_str() == Some(&hid)).map(|h| h["note"].as_str().unwrap_or("").to_string())).unwrap_or_default();
                let mut p = Prompt::new(t("plugin.reader.prompt.note").to_string(), &note, t("plugin.reader.discover.catalog.save"), t("plugin.reader.prompt.cancel"));
                p.layout(&me.text, me.w, me.h);
                me.dialog = Some(Dialog::Prompt(p, PromptFor::EditNote(hid)));
                cx.mark(me.id);
            }
            cmd::COPY => {
                let q = me.open.as_ref().and_then(|o| o.highlights.iter().find(|h| h["highlight_id"].as_str() == Some(&hid)).map(|h| h["quote"].as_str().unwrap_or("").to_string())).unwrap_or_default();
                me.copy(cx, q);
            }
            cmd::DELETE_HL => {
                let _ = store::delete_highlight(&me.db, USER, &hid);
                me.reload_marks(cx);
            }
            c if (cmd::COLOR..cmd::COLOR + COLORS.len() as u32).contains(&c) => {
                let _ = store::update_highlight(&me.db, USER, &hid, None, Some(COLORS[(c - cmd::COLOR) as usize].0));
                me.reload_marks(cx);
            }
            _ => {}
        },
    }
}

fn dialog_pointer(me: &mut Reader, cx: &mut Cx<Reader>, ev: Pointer) {
    let Pointer::Press { x, y, .. } = ev else { return };
    let e = match &mut me.dialog {
        Some(Dialog::Confirm(c, Ask::Reflow(_))) if inside(c.cancel_r, x, y) => {
            // "Open in the PDF app" is the reflow question's other answer.
            if let Some(Dialog::Confirm(_, Ask::Reflow(row))) = me.dialog.take() {
                crate::spawn_detached("lite-pdf", Path::new(&row.path));
                me.toast(cx, t("plugin.reader.toast.pdfOutside").to_string(), false);
            }
            cx.mark(me.id);
            return;
        }
        Some(Dialog::Confirm(c, _)) => {
            if inside(c.ok_r, x, y) {
                DialogEvent::Submit
            } else if inside(c.cancel_r, x, y) || !inside(c.card, x, y) {
                DialogEvent::Cancel
            } else {
                DialogEvent::None
            }
        }
        Some(Dialog::Prompt(p, _)) => {
            if inside(p.card, x, y) {
                p.press(&me.text, x, y)
            } else {
                DialogEvent::Cancel
            }
        }
        Some(Dialog::Catalog(f)) => {
            if inside(f.card, x, y) {
                f.press(&me.text, x, y)
            } else {
                DialogEvent::Cancel
            }
        }
        None => DialogEvent::None,
    };
    dialog_event(me, cx, e);
}

fn dialog_event(me: &mut Reader, cx: &mut Cx<Reader>, e: DialogEvent) {
    match e {
        DialogEvent::None | DialogEvent::Changed => cx.mark(me.id),
        DialogEvent::Cancel => {
            me.dialog = None;
            cx.mark(me.id);
        }
        DialogEvent::Submit => {
            let Some(d) = me.dialog.take() else { return };
            cx.mark(me.id);
            match d {
                Dialog::Confirm(_, Ask::Remove { id, file }) => {
                    if me.open.as_ref().is_some_and(|o| o.row.id == id) {
                        me.close_book(cx, false);
                    }
                    if store::remove(&me.db, USER, &id, file).is_err() {
                        me.toast(cx, t("plugin.reader.toast.failed").to_string(), true);
                    }
                    me.load_library(cx);
                    crate::data::notify_widgets();
                }
                Dialog::Confirm(_, Ask::Catalog(id)) => me.shop_remove_catalog(cx, &id),
                Dialog::Catalog(f) => me.shop_add_catalog(&f),
                Dialog::Confirm(_, Ask::Reflow(row)) => {
                    let path = PathBuf::from(&row.path);
                    me.typeset.urgent(TJob::Reflow { path });
                    me.reflowing = Some((*row, 0, 0, Instant::now()));
                    me.close_book(cx, false);
                    me.relayout(cx);
                }
                Dialog::Prompt(p, PromptFor::NewNote { color }) => {
                    let note = p.value().trim().to_string();
                    me.add_highlight(cx, color, &note);
                }
                Dialog::Prompt(p, PromptFor::EditNote(id)) => {
                    let _ = store::update_highlight(&me.db, USER, &id, Some(p.value().trim()), None);
                    me.reload_marks(cx);
                }
            }
        }
    }
}

// ---------- Keys ----------

pub fn key(me: &mut Reader, cx: &mut Cx<Reader>, k: Key) {
    if let Some(fc) = &mut me.chooser {
        let e = fc.key(k);
        return me.chooser_event(cx, e);
    }
    if matches!(me.dialog, Some(Dialog::Catalog(_))) && k.ctrl && k.letter.is_some_and(|c| c.eq_ignore_ascii_case(&'v')) {
        if let Some(s) = me.clip.as_mut().and_then(|c| c.request()) {
            paste(me, cx, &s);
        }
        return;
    }
    if let Some(d) = &mut me.dialog {
        let e = match d {
            Dialog::Confirm(..) => match k.code {
                code::ESC => DialogEvent::Cancel,
                code::ENTER => DialogEvent::Submit,
                _ => DialogEvent::None,
            },
            Dialog::Prompt(p, _) => p.key(k),
            Dialog::Catalog(f) => f.key(k),
        };
        return dialog_event(me, cx, e);
    }
    if me.menu.is_some() || me.top.bar.menu_open() {
        if k.code == code::ESC {
            me.menu = None;
            me.top.bar.close_menu();
            cx.mark(me.id);
        }
        return;
    }
    let ctrl = k.ctrl;
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    // The search fields.
    if me.open.is_none() && !ctrl && me.page_field().focused {
        if k.code == code::ESC {
            me.page_field().focused = false;
            if !me.page_field().is_empty() {
                me.page_field().set("");
                search_changed(me, cx);
            }
            return me.relayout(cx);
        }
        match me.page_field().key(k) {
            FieldEvent::Changed => {
                // A source is asked with Enter, not at every letter.
                if me.page == Page::Library {
                    me.query_due = Some(Instant::now() + LIB_FIND_DELAY);
                }
                me.relayout(cx);
                return;
            }
            FieldEvent::Moved => return cx.mark_area(me.id, me.lay.header),
            FieldEvent::Submit => return search_changed(me, cx),
            FieldEvent::Ignored => {}
        }
    }
    if me.find.focused && me.panel == Some(Tab::Search) && !ctrl {
        if k.code == code::ESC {
            me.find.focused = false;
            cx.mark_area(me.id, me.lay.panel);
            return;
        }
        match me.find.key(k) {
            FieldEvent::Changed => {
                me.find_due = Some(Instant::now() + FIND_DELAY);
                me.relayout(cx);
                return;
            }
            FieldEvent::Moved => return cx.mark_area(me.id, me.lay.panel),
            FieldEvent::Submit => {
                me.run_find();
                cx.mark_area(me.id, me.lay.panel);
                return;
            }
            FieldEvent::Ignored => {}
        }
    }
    if ctrl {
        match letter {
            Some('f') => {
                if me.open.is_some() {
                    if me.panel != Some(Tab::Search) {
                        me.show_panel(cx, Tab::Search);
                    }
                    me.find.focused = true;
                    cx.mark_area(me.id, me.lay.panel);
                } else {
                    if me.page == Page::Library || me.shop.searchable() {
                        me.page_field().focused = true;
                        me.relayout(cx);
                    }
                }
            }
            Some('d') => me.toggle_bookmark(cx),
            Some('o') => me.import_dialog(cx),
            Some('c') => {
                let s = me.selected_text();
                me.copy(cx, s);
            }
            Some('v') if me.page_field().focused || me.find.focused => {
                if let Some(s) = me.clip.as_mut().and_then(|c| c.request()) {
                    paste(me, cx, &s);
                }
            }
            _ => {}
        }
        return;
    }
    if me.open.is_none() {
        if k.code == code::ESC {
            if me.page == Page::Store {
                me.shop_back(cx);
            } else if !me.query.is_empty() {
                me.query.set("");
                me.load_library(cx);
            }
        }
        return;
    }
    match k.code {
        code::RIGHT | code::PAGE_DOWN => turn(me, cx, true),
        code::LEFT | code::PAGE_UP => turn(me, cx, false),
        code::DOWN => {
            if me.lay.page.paged {
                turn(me, cx, true);
            } else {
                scroll_lines(me, cx, 48.0);
            }
        }
        code::UP => {
            if me.lay.page.paged {
                turn(me, cx, false);
            } else {
                scroll_lines(me, cx, -48.0);
            }
        }
        code::HOME | code::END => {
            let g = me.lay.page;
            if let Some(o) = me.open.as_mut() {
                let ch = o.chapter;
                if k.code == code::HOME {
                    o.go(&g, ch, 0);
                } else {
                    o.to_end = true;
                    o.settle(&g);
                }
            }
            me.moved(cx);
        }
        code::ESC => {
            if me.appearance || me.footnote.is_some() {
                me.close_popups();
                cx.mark(me.id);
            } else if me.open.as_ref().is_some_and(|o| o.sel.is_some()) {
                if let Some(o) = me.open.as_mut() {
                    o.sel = None;
                }
                me.mark_book(cx);
            } else if me.panel.is_some() {
                me.close_panel(cx);
            } else {
                me.close_book(cx, true);
            }
        }
        _ => {
            if k.ch == Some(' ') {
                turn(me, cx, !k.shift);
            }
        }
    }
}

fn scroll_lines(me: &mut Reader, cx: &mut Cx<Reader>, dy: f32) {
    me.scroll_book(cx, dy);
}

/// Pasted text: into the focused field.
pub fn paste(me: &mut Reader, cx: &mut Cx<Reader>, s: &str) {
    match &mut me.dialog {
        // An address, or a password out of a keyring.
        Some(Dialog::Catalog(f)) => {
            if let Some(i) = f.focus() {
                f.fields[i].field.insert(s.trim());
                cx.mark(me.id);
            }
            return;
        }
        Some(_) => return,
        None => {}
    }
    if me.open.is_none() && me.page_field().focused {
        me.page_field().insert(s);
        if me.page == Page::Library {
            me.query_due = Some(Instant::now() + LIB_FIND_DELAY);
        }
        me.relayout(cx);
    } else if me.find.focused {
        me.find.insert(s);
        me.find_due = Some(Instant::now() + FIND_DELAY);
        me.relayout(cx);
    }
}

// ---------- debug ----------

/// `debug …` messages: drive the window from headless tests and benches.
pub fn debug(me: &mut Reader, cx: &mut Cx<Reader>, d: &str) {
    let mut it = d.split_whitespace();
    let what = it.next().unwrap_or("");
    let rest: Vec<&str> = it.collect();
    let num = |i: usize| rest.get(i).and_then(|s| s.parse::<f64>().ok());
    match what {
        "click" | "right" => {
            let (x, y) = (num(0).unwrap_or(0.0) as f32, num(1).unwrap_or(0.0) as f32);
            let button = if what == "right" { BTN_RIGHT } else { BTN_LEFT };
            pointer(me, cx, Pointer::Motion { x, y });
            pointer(me, cx, Pointer::Press { button, x, y });
            pointer(me, cx, Pointer::Release { button, x, y });
        }
        "scroll" => {
            let dy = num(0).unwrap_or(0.0) as f32;
            scroll(me, cx, dy);
        }
        "source" => me.shop_source(cx, num(0).unwrap_or(0.0) as usize),
        "find-store" => {
            me.shop.query.set(&rest.join(" "));
            me.shop_browse(cx);
        }
        "hits" => {
            for (r, h) in me.top.hits() {
                eprintln!("hit {h:?} {r:?}");
            }
            let all = [Hit::View, Hit::HeadAct(0), Hit::HeadAct(1), Hit::HeadAct(2), Hit::Card(0), Hit::Card(1), Hit::ShopSource(0), Hit::ShopItem(0), Hit::ShopMore];
            for h in all {
                if let Some(r) = view::rect_of(me, h) {
                    eprintln!("hit {h:?} {r:?}");
                }
            }
        }
        "next" => turn(me, cx, true),
        "prev" => turn(me, cx, false),
        "goto" => {
            if let Some(loc) = rest.first().and_then(|s| crate::parse_location(s)) {
                let g = me.lay.page;
                if let Some(o) = me.open.as_mut() {
                    o.go(&g, loc.0, loc.1);
                }
                me.moved(cx);
            }
        }
        "seek" => seek(me, cx, num(0).unwrap_or(0.0)),
        "set" => {
            // set <key> <json value>, LiteAura's settings keys.
            if let (Some(k), Some(v)) = (rest.first(), rest.get(1)) {
                let v: serde_json::Value = serde_json::from_str(v).unwrap_or_else(|_| json!(v));
                me.set(cx, json!({ *k: v }));
            }
        }
        "panel" => {
            let tab = match rest.first().copied() {
                Some("bookmarks") => Tab::Bookmarks,
                Some("highlights") => Tab::Highlights,
                Some("search") => Tab::Search,
                Some("off") => return me.close_panel(cx),
                _ => Tab::Contents,
            };
            me.panel = None;
            me.show_panel(cx, tab);
        }
        "find" => {
            if me.panel != Some(Tab::Search) {
                me.panel = None;
                me.show_panel(cx, Tab::Search);
            }
            me.find.set(&rest.join(" "));
            me.run_find();
            me.relayout(cx);
        }
        "hit" => {
            if let Some(i) = num(0) {
                let idx = me.lay.rows.iter().position(|(_, _, r)| matches!(r, Row::Hit(k, _) if *k == i as usize));
                if let Some(idx) = idx {
                    row_press(me, cx, idx);
                }
            }
        }
        "select" => {
            if let (Some(a), Some(b)) = (num(0), num(1)) {
                if let Some(o) = me.open.as_mut() {
                    o.sel = Some(Sel { chapter: o.chapter, anchor: a as u32, head: b as u32, dragging: false });
                }
                me.mark_book(cx);
            }
        }
        "highlight" => {
            let color = rest.first().and_then(|c| COLORS.iter().find(|(n, _, _)| n == c)).map_or("yellow", |c| c.0);
            me.add_highlight(cx, color, &rest.get(1..).map(|v| v.join(" ")).unwrap_or_default());
        }
        "bookmark" => me.toggle_bookmark(cx),
        "appearance" => act(me, cx, Act::Appearance),
        "assistant" => act(me, cx, Act::Assistant),
        "menu" => match rest.first().copied() {
            Some("card") => card_menu(me, cx, num(1).unwrap_or(0.0) as usize, None, (me.w / 3.0, me.h / 3.0)),
            Some("sort") => act(me, cx, Act::Sort),
            _ => {
                let strip = view::strip();
                let fill = view::fill(me, &strip);
                me.top.toggle_menu(&me.text, &fill, (me.w, me.h));
                cx.mark(me.id);
            }
        },
        "note" => {
            // note <chapter> <anchor>: a footnote's card, as a press on its call shows it.
            if let (Some(ch), Some(a), Some(o)) = (num(0), rest.get(1), me.open.as_ref()) {
                me.typeset.urgent(TJob::Note { gen: o.gen, chapter: ch as usize, anchor: a.to_string(), from: (me.w / 2.0, me.h / 3.0) });
            }
        }
        "open" => {
            if let Some(i) = num(0) {
                if let Some(b) = me.books.get(i as usize).cloned() {
                    me.open_row(cx, b, None);
                }
            }
        }
        "library" => me.close_book(cx, true),
        "filter" => {
            me.filter = (num(0).unwrap_or(0.0) as usize).min(crate::FILTERS.len() - 1);
            me.load_library(cx);
        }
        "query" => {
            me.query.set(&rest.join(" "));
            me.load_library(cx);
        }
        "import" => me.import_dialog(cx),
        "rescan" => me.rescan(true),
        "ok" | "cancel" => {
            let e = if what == "ok" { DialogEvent::Submit } else { DialogEvent::Cancel };
            dialog_event(me, cx, e);
        }
        "close" => {
            me.close_popups();
            me.dialog = None;
            me.chooser = None;
            cx.mark(me.id);
        }
        "stats" => {
            let o = me.open.as_ref();
            eprintln!(
                "{}: books {} open {:?} chapter {:?} page {:?} laid {:?} lengths {} busy {}",
                crate::APP,
                me.books.len(),
                o.map(|o| o.row.title.clone()),
                o.map(|o| (o.chapter, o.offset)),
                o.map(|o| o.page),
                o.map(|o| o.laid.iter().map(|(c, l)| (*c, l.layout.lines.len(), l.pages.len())).collect::<Vec<_>>()),
                o.map_or(0, |o| o.lengths.len()),
                me.typeset.busy()
            );
        }
        "quit" => {
            me.save_place(true);
            cx.quit();
        }
        _ => eprintln!("{}: unknown debug command {d:?}", crate::APP),
    }
}

