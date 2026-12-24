//! Keys, the pointer and the menus of a Terminal window.
//!
//! Keys go to the focused pane's program in xterm's encodings, except the
//! window's shortcuts (LiteAura's): Ctrl+Shift+C / V copy and paste, T a new
//! tab, N a new window, E / O split right / down, W close the pane, F search,
//! Ctrl+Shift+arrows move between panes, Ctrl+Tab and Ctrl+PageUp / PageDown
//! switch tabs, Ctrl + / - / 0 the font size, Shift+PageUp / PageDown /
//! Home / End the scrollback. Ctrl+C copies while there is a selection and
//! Ctrl+V pastes outside full-screen programs.
//!
//! The pointer selects (a drag; double click: words; triple: lines), opens
//! links with Ctrl+click, pastes with the middle button and opens the menu
//! with the right one. A program that asked for the mouse gets it, unless
//! Shift is held. The wheel scrolls the scrollback, or sends arrows to a
//! full-screen program.

use std::time::{Duration, Instant};

use lite_terminal_core::input::{self as enc, Button, KeyCode, Mods, MouseAction};
use lite_terminal_core::panes::Dir;
use lite_terminal_core::settings::{DEFAULT_FONT_SIZE, PALETTES};
use lite_terminal_core::term::select::{self, Point, Selection, Unit};
use lite_terminal_core::term::MouseMode;
use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::dialog::DialogEvent;
use lite_ui::field::FieldEvent;
use lite_ui::geom::{inflate, inside};
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::chrome::{Spot, Title};
use lite_ui::{i18n, Key};

use crate::render::GUTTER;
use crate::{act, view, Dialog, Drag, Hit, Main, Start};

const DOUBLE_CLICK: Duration = Duration::from_millis(400);

fn t(key: &'static str) -> &'static str {
    i18n::t(key)
}

// ---------- menus ----------

/// The `⋯` and right-click menu (LiteAura's), with the link's entries first
/// when it opened on one. `context`: opened in a pane.
pub fn menu_entries(me: &Main, wi: usize, link: Option<&str>, _context: bool) -> Vec<Entry> {
    let w = &me.wins[wi];
    let pane = w.focus().and_then(|p| me.pane(p));
    let has_sel = pane.is_some_and(|p| p.selected_text().is_some());
    let split = w.lay.split;
    let mut v = Vec::new();
    if link.is_some() {
        v.push(Entry::Item(Item::new(act::OPEN_LINK, t("lite.terminal.ctx.openLink"), "ui/link")));
        v.push(Entry::Item(Item::new(act::COPY_LINK, t("lite.terminal.ctx.copyLink"), "ui/copy")));
        v.push(Entry::Separator);
    }
    v.push(Entry::Item(Item::new(act::COPY, t("plugin.terminal.ctx.copy"), "ui/copy").disabled(!has_sel)));
    v.push(Entry::Item(Item::new(act::PASTE, t("plugin.terminal.ctx.paste"), "ui/clipboard").disabled(pane.is_none())));
    v.push(Entry::Item(Item::new(act::SELECT_ALL, t("lite.terminal.ctx.selectAll"), "ui/select-all").disabled(pane.is_none())));
    v.push(Entry::Item(Item::new(act::FIND, t("plugin.terminal.find.title"), "ui/search").disabled(pane.is_none())));
    v.push(Entry::Separator);
    v.push(Entry::Item(Item::new(act::NEW_TAB, t("plugin.terminal.tab.new"), "ui/plus")));
    v.push(Entry::Item(Item::new(act::NEW_WINDOW, t("lite.terminal.ctx.newWindow"), "ui/window")));
    v.push(Entry::Item(Item::new(act::SPLIT_RIGHT, t("plugin.terminal.pane.splitRight"), "ui/grid").disabled(pane.is_none())));
    v.push(Entry::Item(Item::new(act::SPLIT_DOWN, t("plugin.terminal.pane.splitDown"), "ui/layers").disabled(pane.is_none())));
    v.push(Entry::Item(Item::new(act::NEXT_PANE, t("plugin.terminal.pane.next"), "ui/chevron-right").disabled(!split)));
    v.push(Entry::Separator);
    let size = me.settings.font_size;
    let font = vec![
        Entry::Item(Item::new(act::BIGGER, t("plugin.terminal.font.bigger"), "ui/zoom-in")),
        Entry::Item(Item::new(act::SMALLER, t("plugin.terminal.font.smaller"), "ui/zoom-out")),
        Entry::Item(Item { id: act::RESET, label: t("plugin.terminal.font.reset").into(), checked: size == DEFAULT_FONT_SIZE, ..Item::default() }),
    ];
    v.push(Entry::Submenu(Item::new(0, i18n::tf("plugin.terminal.font.title", &[("size", &size.to_string())]), "ui/type"), font));
    let palettes = PALETTES
        .iter()
        .enumerate()
        .map(|(i, name)| Entry::Item(Item { id: act::PALETTE + i as u32, label: i18n::tn("plugin.terminal.palette", name).into(), checked: me.settings.palette == *name, ..Item::default() }))
        .collect();
    v.push(Entry::Submenu(Item::new(0, t("plugin.terminal.palette.title"), "ui/palette"), palettes));
    v.push(Entry::Separator);
    v.push(Entry::Item(Item::new(act::CLEAR, t("plugin.terminal.ctx.clearScrollback"), "ui/trash").disabled(pane.is_none())));
    if split {
        v.push(Entry::Item(Item { danger: true, ..Item::new(act::CLOSE_PANE, t("plugin.terminal.pane.close"), "ui/close") }));
    }
    v.push(Entry::Item(Item { danger: true, ..Item::new(act::CLOSE_TAB, t("plugin.terminal.ctx.closeTab"), "ui/close") }));
    v
}

/// Where a row of [`menu_entries`], or a tab, stands in the top bar's menus.
pub fn menu_spot(id: u32, font_size: &str) -> Spot {
    let (file, edit, view, go) = (Spot::new(Title::File), Spot::new(Title::Edit), Spot::new(Title::View), Spot::new(Title::Go));
    let font = |s: Spot| s.sub(&i18n::tf("plugin.terminal.font.title", &[("size", font_size)]));
    match id {
        act::COPY => edit.keys("Ctrl+Shift+C"),
        act::PASTE => edit.keys("Ctrl+Shift+V"),
        act::SELECT_ALL => edit.keys("Ctrl+Shift+A"),
        act::FIND => edit.keys("Ctrl+Shift+F").line(),
        act::CLEAR => edit,
        act::NEW_TAB => file.keys("Ctrl+Shift+T"),
        act::NEW_WINDOW => file.keys("Ctrl+Shift+N"),
        act::SPLIT_RIGHT => file.keys("Ctrl+Shift+E").line(),
        act::SPLIT_DOWN => file.keys("Ctrl+Shift+O"),
        act::CLOSE_PANE => file.keys("Ctrl+Shift+W").line(),
        act::CLOSE_TAB => file,
        act::BIGGER => font(view).keys("Ctrl++"),
        act::SMALLER => font(view).keys("Ctrl+-"),
        act::RESET => font(view).keys("Ctrl+0"),
        act::NEXT_PANE => go.keys("Ctrl+Shift+→"),
        act::TAB => go.line(),
        id if id > act::TAB => go,
        _ => view.sub(t("plugin.terminal.palette.title")),
    }
}

pub fn menu_action(me: &mut Main, cx: &mut Cx<Main>, wi: usize, action: u32, link: Option<String>) {
    let focus = me.wins[wi].focus();
    match action {
        act::OPEN_LINK => {
            if let Some(l) = link {
                open_link(&l);
            }
        }
        act::COPY_LINK => {
            if let Some(l) = link {
                me.copy_text(cx, wi, l);
            }
        }
        act::COPY => {
            me.copy(cx, wi);
        }
        act::PASTE => me.paste(cx, wi),
        act::SELECT_ALL => {
            if let Some(p) = focus.and_then(|p| me.pane_mut(p)) {
                let first = p.term.first_line();
                let last = p.term.end_line().saturating_sub(1);
                let mut s = Selection::new(Point::new(first, 0), Unit::Line, &p.term);
                s.head = Point::new(last, 0);
                p.sel = Some(s);
                p.term.mark_all();
            }
        }
        act::FIND => me.open_find(cx, wi),
        act::NEW_TAB => me.new_tab(cx, wi, Start::default()),
        act::NEW_WINDOW => {
            let cwd = focus.and_then(|p| me.pane(p)).and_then(|p| p.cwd());
            me.open_window(cx, Start { cwd, ..Start::default() });
        }
        act::SPLIT_RIGHT => me.split(cx, wi, Dir::Row),
        act::SPLIT_DOWN => me.split(cx, wi, Dir::Col),
        act::NEXT_PANE => me.focus_pane(cx, wi, 1),
        act::BIGGER => me.set_font(cx, me.settings.font_size + 1),
        act::SMALLER => me.set_font(cx, me.settings.font_size - 1),
        act::RESET => me.set_font(cx, DEFAULT_FONT_SIZE),
        act::CLEAR => {
            if let Some(p) = focus.and_then(|p| me.pane_mut(p)) {
                p.term.clear_history();
                p.sel = None;
                p.matches.clear();
                p.current = None;
                p.term.mark_all();
            }
            if me.wins[wi].find.open {
                me.run_find(wi, true);
                me.relayout(cx, wi);
            }
        }
        act::CLOSE_PANE => {
            if let Some(p) = focus {
                me.close_pane(cx, p, false);
            }
        }
        act::CLOSE_TAB => {
            let a = me.wins[wi].active;
            me.close_tab(cx, wi, a, false);
        }
        a if (act::PALETTE..act::PALETTE + PALETTES.len() as u32).contains(&a) => {
            me.set_palette(cx, PALETTES[(a - act::PALETTE) as usize]);
        }
        _ => {}
    }
}

/// Opens a link with its app.
pub fn open_link(url: &str) {
    // Only what a browser or a file manager can show.
    let ok = ["http://", "https://", "file://", "mailto:", "ftp://"].iter().any(|s| url.starts_with(s));
    if ok {
        lite_core::open::later(url);
    }
}

fn open_menu(me: &mut Main, cx: &mut Cx<Main>, wi: usize, m: ContextMenu, link: Option<String>) {
    let w = &mut me.wins[wi];
    if let Some((old, _)) = &w.menu {
        cx.mark_area(w.id, inflate(old.area(), 16.0));
    }
    cx.mark_area(w.id, inflate(m.area(), 16.0));
    w.menu = Some((m, link));
}

fn close_menu(me: &mut Main, cx: &mut Cx<Main>, wi: usize) {
    let w = &mut me.wins[wi];
    if let Some((m, _)) = w.menu.take() {
        cx.mark_area(w.id, inflate(m.area(), 16.0));
    }
}

// ---------- the pointer ----------

/// The pane of the shown tab under (x, y).
fn pane_at(me: &Main, wi: usize, x: f32, y: f32) -> Option<u32> {
    let tab = me.wins[wi].tab()?;
    tab.layout.leaves().into_iter().find(|id| me.pane(*id).is_some_and(|p| inside(inflate(p.rect, 3.0), x, y)))
}

/// The cell under (x, y) in pane `id`: column and screen row, clamped.
fn cell_at(me: &Main, id: u32, x: f32, y: f32) -> (usize, usize) {
    let Some(p) = me.pane(id) else { return (0, 0) };
    let r = p.rect;
    let col = ((x - r.0 - GUTTER) / me.cells.w).floor().max(0.0) as usize;
    let row = ((y - r.1) / me.cells.h).floor().max(0.0) as usize;
    (col.min(p.term.cols() - 1), row.min(p.term.rows() - 1))
}

fn point_at(me: &Main, id: u32, x: f32, y: f32) -> Point {
    let (col, row) = cell_at(me, id, x, y);
    let line = me.pane(id).map_or(0, |p| p.term.view_line(row));
    Point::new(line, col)
}

/// Repaints the rows of pane `id` showing lines `a` to `b`.
fn mark_lines(me: &Main, cx: &mut Cx<Main>, wi: usize, id: u32, a: u64, b: u64) {
    let Some(p) = me.pane(id) else { return };
    let (a, b) = (a.min(b), a.max(b));
    let top = p.term.view_line(0);
    let rows = p.term.rows() as u64;
    if b < top || a >= top + rows {
        return;
    }
    let ra = a.saturating_sub(top) as f32;
    let rb = (b.min(top + rows - 1) - top) as f32 + 1.0;
    let r = p.rect;
    cx.mark_area(me.wins[wi].id, (r.0, r.1 + ra * me.cells.h, r.2, (rb - ra) * me.cells.h));
}

fn mods(cx: &Cx<Main>) -> Mods {
    let (ctrl, shift) = cx.modifiers();
    Mods { ctrl, shift, alt: false }
}

/// Whether the program in pane `id` takes the mouse now (Shift keeps it).
fn reports(me: &Main, cx: &Cx<Main>, id: u32) -> bool {
    !cx.modifiers().1 && me.pane(id).is_some_and(|p| p.term.modes.mouse != MouseMode::Off)
}

fn report(me: &mut Main, cx: &Cx<Main>, id: u32, b: Button, a: MouseAction, x: f32, y: f32) {
    let (col, row) = cell_at(me, id, x, y);
    let m = mods(cx);
    if let Some(p) = me.pane_mut(id) {
        if let Some(bytes) = enc::mouse(b, a, col, row, m, &p.term.modes) {
            p.write(&bytes);
        }
    }
}

fn set_hover(me: &mut Main, cx: &mut Cx<Main>, wi: usize, h: Option<Hit>) {
    let w = &mut me.wins[wi];
    for k in w.fx.hover(h) {
        if let Some(r) = view::rect_of(w, k) {
            cx.mark_area(w.id, inflate(r, 2.0));
        }
    }
}

/// The link under the pointer while Ctrl is held, underlined.
fn update_link(me: &mut Main, cx: &mut Cx<Main>, wi: usize, x: f32, y: f32) {
    let ctrl = cx.modifiers().0;
    let found = if ctrl {
        pane_at(me, wi, x, y).and_then(|id| {
            let pt = point_at(me, id, x, y);
            let p = me.pane(id)?;
            select::link_at(&p.term, pt).map(|(_, a, b)| (id, a, b))
        })
    } else {
        None
    };
    let old = me.wins[wi].link;
    if old != found {
        me.wins[wi].link = found;
        for (id, a, b) in [old, found].into_iter().flatten() {
            mark_lines(me, cx, wi, id, a.line, b.line);
        }
    }
}

pub fn pointer(me: &mut Main, cx: &mut Cx<Main>, wi: usize, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => motion(me, cx, wi, x, y),
        Pointer::Leave => {
            me.wins[wi].pointer = (-1.0, -1.0);
            set_hover(me, cx, wi, None);
            if let Some((id, a, b)) = me.wins[wi].link.take() {
                mark_lines(me, cx, wi, id, a.line, b.line);
            }
        }
        Pointer::Press { button, x, y } => press(me, cx, wi, button, x, y),
        Pointer::Release { button, x, y } => {
            let w = &mut me.wins[wi];
            w.drag = None;
            if let Some(id) = w.reported.take() {
                let b = match button {
                    BTN_LEFT => Button::Left,
                    BTN_MIDDLE => Button::Middle,
                    _ => Button::Right,
                };
                report(me, cx, id, b, MouseAction::Release, x, y);
            }
        }
        Pointer::Scroll { dy } => scroll(me, cx, wi, dy),
    }
}

fn motion(me: &mut Main, cx: &mut Cx<Main>, wi: usize, x: f32, y: f32) {
    me.wins[wi].pointer = (x, y);
    let Main { wins, text, .. } = me;
    let w = &mut wins[wi];
    if let Some((m, _)) = w.menu.as_mut() {
        let before = m.area();
        if m.pointer(text, x, y) {
            cx.mark_area(w.id, inflate(lite_ui::geom::union(before, m.area()), 16.0));
        }
        return;
    }
    if let Some(d) = &w.dialog {
        let card = match d {
            Dialog::Confirm(c, _) => c.card,
            Dialog::Command(f, ..) => f.card,
        };
        cx.mark_area(w.id, card);
        return;
    }
    let hit = w.lay.parts.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h);
    set_hover(me, cx, wi, hit);
    if let Some(id) = me.wins[wi].reported {
        // A program that asked for drags or every motion gets them.
        report(me, cx, id, Button::Left, MouseAction::Motion, x, y);
        return;
    }
    if let Some(d) = me.wins[wi].drag {
        let pt = point_at(me, d.pane, x, y);
        let Some(p) = me.pane_mut(d.pane) else { return };
        // Past the top or the bottom: the view follows.
        let r = p.rect;
        if y < r.1 && p.term.scroll_view(1) || y > r.1 + r.3 && p.term.scroll_view(-1) {
            p.term.mark_all();
        }
        if p.sel.is_none() && pt != d.at {
            p.sel = Some(Selection::new(d.at, Unit::Cell, &p.term));
        }
        if let Some(s) = p.sel.as_mut() {
            let old = s.head;
            if old != pt {
                s.head = pt;
                let a = old.line.min(pt.line).min(s.anchor.line);
                let b = old.line.max(pt.line).max(s.anchor.line);
                me.wins[wi].drag = Some(Drag { moved: true, ..d });
                mark_lines(me, cx, wi, d.pane, a, b);
            }
        }
        return;
    }
    if let Some(id) = pane_at(me, wi, x, y) {
        if me.pane(id).is_some_and(|p| p.term.modes.mouse == MouseMode::Motion) && !cx.modifiers().1 {
            report(me, cx, id, Button::None, MouseAction::Motion, x, y);
        }
    }
    update_link(me, cx, wi, x, y);
}

fn press(me: &mut Main, cx: &mut Cx<Main>, wi: usize, button: u32, x: f32, y: f32) {
    // An open menu takes the press.
    if me.wins[wi].menu.is_some() {
        let Main { wins, text, .. } = me;
        let wid = wins[wi].id;
        let (m, link) = wins[wi].menu.as_mut().expect("menu");
        let before = m.area();
        match m.click(text, x, y) {
            Click::Item(id) => {
                let link = link.clone();
                close_menu(me, cx, wi);
                menu_action(me, cx, wi, id, link);
            }
            Click::Inside => cx.mark_area(wid, inflate(lite_ui::geom::union(before, m.area()), 16.0)),
            Click::Outside => close_menu(me, cx, wi),
        }
        return;
    }
    if me.wins[wi].dialog.is_some() {
        if button != BTN_LEFT {
            return;
        }
        let Main { wins, text, .. } = me;
        let w = &mut wins[wi];
        let ok = match w.dialog.as_mut() {
            Some(Dialog::Confirm(c, _)) => {
                if inside(c.ok_r, x, y) {
                    Some(true)
                } else if inside(c.cancel_r, x, y) || !inside(c.card, x, y) {
                    Some(false)
                } else {
                    None
                }
            }
            Some(Dialog::Command(f, ..)) => match f.press(text, x, y) {
                DialogEvent::Submit => Some(true),
                DialogEvent::Cancel => Some(false),
                _ => None,
            },
            None => None,
        };
        cx.mark(w.id);
        if let Some(ok) = ok {
            me.answer(cx, wi, ok);
        }
        return;
    }
    let hit = me.wins[wi].lay.parts.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h);
    if let Some(h) = hit {
        if button == BTN_LEFT || matches!(h, Hit::Tab(_)) && button == BTN_MIDDLE {
            press_part(me, cx, wi, h, button, x);
        }
        // The tabs fill the top: dragging one moves the window as well.
        if button == BTN_LEFT && matches!(h, Hit::Tab(_)) {
            cx.begin_move(me.wins[wi].id);
        }
        return;
    }
    // The top stands for a title bar: dragging it moves the window.
    if button == BTN_LEFT && y < view::HEADER {
        cx.begin_move(me.wins[wi].id);
        return;
    }
    let Some(id) = pane_at(me, wi, x, y) else { return };
    if me.wins[wi].find.field.focused {
        me.wins[wi].find.field.focused = false;
        let f = me.wins[wi].lay.find;
        cx.mark_area(me.wins[wi].id, f);
    }
    me.set_focus(cx, wi, id);
    let (ctrl, shift) = cx.modifiers();
    let pt = point_at(me, id, x, y);
    // A program with the mouse gets the press (Shift keeps it for the window).
    if reports(me, cx, id) && !(button == BTN_RIGHT && ctrl) {
        let b = match button {
            BTN_LEFT => Button::Left,
            BTN_MIDDLE => Button::Middle,
            _ => Button::Right,
        };
        report(me, cx, id, b, MouseAction::Press, x, y);
        me.wins[wi].reported = Some(id);
        return;
    }
    match button {
        BTN_RIGHT => {
            let link = me.pane(id).and_then(|p| select::link_at(&p.term, pt)).map(|(u, ..)| u);
            let entries = menu_entries(me, wi, link.as_deref(), true);
            let w = &me.wins[wi];
            let m = ContextMenu::at(&me.text, entries, x, y, (w.w, w.h));
            open_menu(me, cx, wi, m, link);
        }
        BTN_MIDDLE => me.paste(cx, wi),
        BTN_LEFT => {
            if ctrl {
                if let Some((url, ..)) = me.pane(id).and_then(|p| select::link_at(&p.term, pt)) {
                    open_link(&url);
                    return;
                }
            }
            let w = &mut me.wins[wi];
            let (at, last, n) = w.clicks;
            let n = if at.elapsed() < DOUBLE_CLICK && last == (id, pt) { n % 3 + 1 } else { 1 };
            w.clicks = (Instant::now(), (id, pt), n);
            let unit = match n {
                2 => Unit::Word,
                3 => Unit::Line,
                _ => Unit::Cell,
            };
            w.drag = Some(Drag { pane: id, moved: false, at: pt });
            let Some(p) = me.pane_mut(id) else { return };
            let old = p.sel.take().filter(|s| s.valid(&p.term)).map(|s| s.range(&p.term));
            if shift {
                // Shift+click extends the selection.
                if let Some((a, b)) = old {
                    let anchor = if pt < a { b } else { a };
                    let mut s = Selection::new(anchor, Unit::Cell, &p.term);
                    s.head = pt;
                    p.sel = Some(s);
                    mark_lines(me, cx, wi, id, anchor.line.min(pt.line), anchor.line.max(pt.line).max(b.line));
                    return;
                }
            }
            // A plain click clears the selection; a drag starts one.
            if unit != Unit::Cell {
                p.sel = Some(Selection::new(pt, unit, &p.term));
            }
            if let Some((a, b)) = old {
                mark_lines(me, cx, wi, id, a.line, b.line);
            }
            mark_lines(me, cx, wi, id, pt.line, pt.line);
        }
        _ => {}
    }
}

fn press_part(me: &mut Main, cx: &mut Cx<Main>, wi: usize, h: Hit, button: u32, x: f32) {
    match h {
        Hit::Tab(i) if button == BTN_MIDDLE => me.close_tab(cx, wi, i, false),
        Hit::Tab(i) => {
            if me.wins[wi].active != i {
                me.wins[wi].active = i;
                if me.wins[wi].find.open {
                    me.run_find(wi, true);
                }
                me.relayout(cx, wi);
            }
        }
        Hit::TabClose(i) => me.close_tab(cx, wi, i, false),
        Hit::TabAdd => me.new_tab(cx, wi, Start::default()),
        Hit::More => {
            let r = view::rect_of(&me.wins[wi], Hit::More).unwrap_or_default();
            let entries = menu_entries(me, wi, None, false);
            let w = &me.wins[wi];
            let m = ContextMenu::open(&me.text, entries, r, (w.w, w.h));
            open_menu(me, cx, wi, m, None);
        }
        Hit::Search => {
            let r = view::rect_of(&me.wins[wi], Hit::Search).unwrap_or_default();
            let Main { wins, text, .. } = me;
            let f = &mut wins[wi].find.field;
            f.focused = true;
            let parts = lite_ui::field::search_parts(r, !f.is_empty());
            f.click(text, parts.field, x, 13.5);
            cx.mark_area(wins[wi].id, wins[wi].lay.find);
        }
        Hit::SearchClear => {
            me.wins[wi].find.field.set("");
            me.wins[wi].find.field.focused = true;
            me.run_find(wi, true);
            me.relayout(cx, wi);
        }
        Hit::Case | Hit::Regex => {
            let f = &mut me.wins[wi].find;
            if h == Hit::Case {
                f.case = !f.case;
            } else {
                f.regex = !f.regex;
            }
            me.run_find(wi, true);
            let r = me.wins[wi].lay.find;
            cx.mark_area(me.wins[wi].id, r);
        }
        Hit::Prev => me.step_find(cx, wi, -1),
        Hit::Next => me.step_find(cx, wi, 1),
        Hit::FindClose => me.close_find(cx, wi),
        Hit::Dialog(_) => {}
    }
}

fn scroll(me: &mut Main, cx: &mut Cx<Main>, wi: usize, dy: f32) {
    if me.wins[wi].menu.is_some() || me.wins[wi].dialog.is_some() {
        return;
    }
    let (x, y) = me.wins[wi].pointer;
    let Some(id) = pane_at(me, wi, x, y).or_else(|| me.wins[wi].focus()) else { return };
    let ch = me.cells.h;
    let reporting = reports(me, cx, id);
    let (col, row) = cell_at(me, id, x, y);
    let m = mods(cx);
    let Some(p) = me.pane_mut(id) else { return };
    p.scroll_acc += dy / ch;
    let lines = p.scroll_acc.trunc() as i32;
    if lines == 0 {
        return;
    }
    p.scroll_acc -= lines as f32;
    if reporting {
        let b = if lines < 0 { Button::WheelUp } else { Button::WheelDown };
        for _ in 0..lines.unsigned_abs().min(10) {
            if let Some(bytes) = enc::mouse(b, MouseAction::Press, col, row, m, &p.term.modes) {
                p.write(&bytes);
            }
        }
    } else if p.term.is_alt_screen() && p.term.modes.alt_scroll {
        // less, man, vim without the mouse: the wheel is the arrows.
        let code = if lines < 0 { KeyCode::Up } else { KeyCode::Down };
        for _ in 0..lines.unsigned_abs().min(10) {
            if let Some(bytes) = enc::key(code, Mods::default(), &p.term.modes) {
                p.write(&bytes);
            }
        }
    } else if p.term.scroll_view(-lines as isize) {
        p.term.mark_all();
    }
}

// ---------- keys ----------

/// The terminal key for a lite-ui key, if any.
fn key_code(k: &Key) -> Option<KeyCode> {
    Some(match k.code {
        code::ESC => KeyCode::Escape,
        code::ENTER => KeyCode::Enter,
        code::BACKSPACE => KeyCode::Backspace,
        code::TAB => KeyCode::Tab,
        code::UP => KeyCode::Up,
        code::DOWN => KeyCode::Down,
        code::LEFT => KeyCode::Left,
        code::RIGHT => KeyCode::Right,
        code::HOME => KeyCode::Home,
        code::END => KeyCode::End,
        code::PAGE_UP => KeyCode::PageUp,
        code::PAGE_DOWN => KeyCode::PageDown,
        code::INSERT => KeyCode::Insert,
        code::DELETE => KeyCode::Delete,
        code::F1 => KeyCode::F(1),
        code::F2 => KeyCode::F(2),
        code::F3 => KeyCode::F(3),
        code::F4 => KeyCode::F(4),
        code::F5 => KeyCode::F(5),
        code::F6 => KeyCode::F(6),
        code::F7 => KeyCode::F(7),
        code::F8 => KeyCode::F(8),
        code::F9 => KeyCode::F(9),
        code::F10 => KeyCode::F(10),
        code::F11 => KeyCode::F(11),
        code::F12 => KeyCode::F(12),
        _ => {
            // Ctrl+letter by the key's plain letter, on any layout.
            let c = if k.ctrl { k.letter.or(k.ch)? } else { k.ch? };
            if !k.ctrl && c.is_control() {
                return None;
            }
            KeyCode::Char(c)
        }
    })
}

/// The window's own shortcuts. True when `k` was one.
fn shortcut(me: &mut Main, cx: &mut Cx<Main>, wi: usize, k: &Key) -> bool {
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    let alt_screen = me.wins[wi].focus().and_then(|p| me.pane(p)).is_some_and(|p| p.term.is_alt_screen());
    if k.ctrl && k.shift && !k.alt {
        match (k.code, letter) {
            (code::LEFT, _) | (code::UP, _) => me.focus_pane(cx, wi, -1),
            (code::RIGHT, _) | (code::DOWN, _) => me.focus_pane(cx, wi, 1),
            (code::TAB, _) => switch_tab(me, cx, wi, -1),
            (code::PAGE_UP, _) | (code::PAGE_DOWN, _) => return false,
            (_, Some('c')) => {
                me.copy(cx, wi);
            }
            (_, Some('v')) => me.paste(cx, wi),
            (_, Some('t')) => me.new_tab(cx, wi, Start::default()),
            (_, Some('n')) => menu_action(me, cx, wi, act::NEW_WINDOW, None),
            (_, Some('w')) => menu_action(me, cx, wi, act::CLOSE_PANE, None),
            (_, Some('e')) => me.split(cx, wi, Dir::Row),
            (_, Some('o')) => me.split(cx, wi, Dir::Col),
            (_, Some('f')) => me.open_find(cx, wi),
            (_, Some('a')) => menu_action(me, cx, wi, act::SELECT_ALL, None),
            // Ctrl+Shift+= is Ctrl++ on most layouts.
            (_, Some('+')) | (_, Some('=')) => me.set_font(cx, me.settings.font_size + 1),
            (_, Some('_')) => me.set_font(cx, me.settings.font_size - 1),
            _ => return false,
        }
        return true;
    }
    if k.ctrl && !k.alt {
        match (k.code, letter, k.ch) {
            (code::TAB, ..) => switch_tab(me, cx, wi, 1),
            (code::PAGE_UP, ..) => switch_tab(me, cx, wi, -1),
            (code::PAGE_DOWN, ..) => switch_tab(me, cx, wi, 1),
            (_, Some('=') | Some('+'), _) | (_, _, Some('+')) => me.set_font(cx, me.settings.font_size + 1),
            (_, Some('-'), _) => me.set_font(cx, me.settings.font_size - 1),
            (_, Some('0'), _) => me.set_font(cx, DEFAULT_FONT_SIZE),
            // Ctrl+C copies while there is a selection, then clears it.
            (_, Some('c'), _) => {
                let p = me.wins[wi].focus();
                if !me.copy(cx, wi) {
                    return false;
                }
                if let Some(p) = p.and_then(|p| me.pane_mut(p)) {
                    p.sel = None;
                    p.term.mark_all();
                }
            }
            // Ctrl+V pastes, but a full-screen program gets the key.
            (_, Some('v'), _) if !alt_screen => me.paste(cx, wi),
            _ => return false,
        }
        return true;
    }
    if k.shift && !k.ctrl && !k.alt && !alt_screen {
        let Some(p) = me.wins[wi].focus().and_then(|p| me.pane_mut(p)) else { return false };
        let page = p.term.rows() as isize - 1;
        let moved = match k.code {
            code::PAGE_UP => p.term.scroll_view(page),
            code::PAGE_DOWN => p.term.scroll_view(-page),
            code::HOME => p.term.scroll_view(isize::MAX / 2),
            code::END => p.term.scroll_to_bottom(),
            _ => return false,
        };
        if moved {
            p.term.mark_all();
        }
        return true;
    }
    false
}

fn switch_tab(me: &mut Main, cx: &mut Cx<Main>, wi: usize, step: i32) {
    let n = me.wins[wi].tabs.len() as i32;
    if n < 2 {
        return;
    }
    let a = me.wins[wi].active as i32;
    me.wins[wi].active = (a + step).rem_euclid(n) as usize;
    if me.wins[wi].find.open {
        me.run_find(wi, true);
    }
    me.relayout(cx, wi);
}

pub fn key(me: &mut Main, cx: &mut Cx<Main>, wi: usize, k: Key) {
    // A dialog has the keyboard.
    if me.wins[wi].dialog.is_some() {
        let w = &mut me.wins[wi];
        let ev = match w.dialog.as_mut() {
            Some(Dialog::Confirm(..)) => match k.code {
                code::ENTER => DialogEvent::Submit,
                code::ESC => DialogEvent::Cancel,
                _ => DialogEvent::None,
            },
            Some(Dialog::Command(f, ..)) => f.key(k),
            None => DialogEvent::None,
        };
        cx.mark(w.id);
        match ev {
            DialogEvent::Submit => me.answer(cx, wi, true),
            DialogEvent::Cancel => me.answer(cx, wi, false),
            _ => {}
        }
        return;
    }
    if me.wins[wi].menu.is_some() {
        if k.code == code::ESC {
            close_menu(me, cx, wi);
        }
        return;
    }
    if shortcut(me, cx, wi, &k) {
        return;
    }
    // The find bar's field.
    if me.wins[wi].find.open && me.wins[wi].find.field.focused {
        match k.code {
            code::ESC => me.close_find(cx, wi),
            // Enter: the next older match; Shift+Enter: newer.
            code::ENTER => me.step_find(cx, wi, if k.shift { 1 } else { -1 }),
            _ => {
                let ev = me.wins[wi].find.field.key(k);
                if ev == FieldEvent::Changed {
                    me.run_find(wi, true);
                }
                if ev != FieldEvent::Ignored {
                    let r = me.wins[wi].lay.find;
                    cx.mark_area(me.wins[wi].id, r);
                }
            }
        }
        return;
    }
    let Some(code) = key_code(&k) else { return };
    let m = Mods { shift: k.shift, alt: k.alt, ctrl: k.ctrl };
    let Some(p) = me.wins[wi].focus().and_then(|p| me.pane_mut(p)) else { return };
    // Shift with a typed character is already in the character.
    let m = if matches!(code, KeyCode::Char(_)) && !k.ctrl { Mods { shift: false, ..m } } else { m };
    if let Some(bytes) = enc::key(code, m, &p.term.modes) {
        p.write(&bytes);
        if p.term.scroll_to_bottom() {
            p.term.mark_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: u32, ch: Option<char>, ctrl: bool) -> Key {
        Key { code, ch, letter: ch.filter(|c| c.is_ascii()), ctrl, shift: false, alt: false }
    }

    #[test]
    fn keys_map_to_terminal_keys() {
        assert_eq!(key_code(&k(code::ENTER, None, false)), Some(KeyCode::Enter));
        assert_eq!(key_code(&k(code::F12, None, false)), Some(KeyCode::F(12)));
        assert_eq!(key_code(&k(0, Some('é'), false)), Some(KeyCode::Char('é')));
        assert_eq!(key_code(&k(0, Some('c'), true)), Some(KeyCode::Char('c')));
        assert_eq!(key_code(&k(0, None, false)), None);
        assert_eq!(key_code(&k(0, Some('\u{3}'), false)), None);
    }
}
